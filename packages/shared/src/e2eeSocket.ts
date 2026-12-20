import { bytesToUtf8, utf8ToBytes } from "@noble/hashes/utils";
import * as Arr from "effect/Array";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Schema from "effect/Schema";
import * as Scope from "effect/Scope";
import * as Semaphore from "effect/Semaphore";
import * as Socket from "effect/socket/Socket";

import {
  completeE2eeHandshake,
  createE2eeClientHandshake,
  E2eeVerificationError,
  respondToE2eeHandshake,
  type E2eeClientHello,
  type E2eeServerHello,
  type E2eeSession,
} from "./e2eeChannel.ts";

export const SOCKET_E2EE_QUERY_PARAM = "e2ee";

export const E2EE_FLAG_TEXT = 0x00;
export const E2EE_FLAG_AUTH = 0x01;
export const E2EE_FLAG_BINARY = 0x02;

export interface E2eeAuthPayload {
  readonly t: "e2ee_auth";
  readonly authorization: string;
  readonly dpop?: string | undefined;
  readonly protocolVersion?: number | undefined;
}

export type E2eeAuthPayloadInput =
  | E2eeAuthPayload
  | {
      readonly authorization: string;
      readonly dpop?: string | undefined;
      readonly protocolVersion?: number | undefined;
    };

export interface E2eeAuthOkMessage {
  readonly t: "e2ee_auth_ok";
}

export interface E2eeAuthErrMessage {
  readonly t: "e2ee_auth_err";
  readonly status: number;
  readonly code: string;
  readonly message: string;
  readonly dpopFailureReason?: string | undefined;
  readonly credentialFailureReason?: string | undefined;
}

export type E2eeAuthResult = E2eeAuthOkMessage | E2eeAuthErrMessage;

export type E2eeInBandAuthResult<A> =
  | { readonly ok: true; readonly value: A }
  | {
      readonly ok: false;
      readonly status: number;
      readonly code: string;
      readonly message: string;
      readonly dpopFailureReason?: string | undefined;
      readonly credentialFailureReason?: string | undefined;
    };

export const E2eeSocketErrorReason = Schema.Literals([
  "fingerprint_mismatch",
  "invalid_signature",
  "invalid_handshake",
  "invalid_envelope",
  "decryption_failed",
  "replay_detected",
  "counter_overflow",
  "plaintext_frame_rejected",
  "unexpected_frame_flags",
  "auth_rejected",
  "transport_error",
]);
export type E2eeSocketErrorReason = typeof E2eeSocketErrorReason.Type;

export class E2eeSocketError extends Schema.TaggedError<E2eeSocketError>()("E2eeSocketError", {
  reason: E2eeSocketErrorReason,
  detail: Schema.String,
  status: Schema.optionalKey(Schema.Int),
  code: Schema.optionalKey(Schema.String),
  dpopFailureReason: Schema.optionalKey(Schema.String),
  credentialFailureReason: Schema.optionalKey(Schema.String),
  cause: Schema.optionalKey(Schema.Defect()),
}) {
  override get message(): string {
    return this.detail;
  }
}

const isE2eeSocketError = Schema.is(E2eeSocketError);

const E2eeClientHelloJson = Schema.fromJsonString(
  Schema.Struct({
    v: Schema.Literal(1),
    t: Schema.Literal("e2ee_hello"),
    clientX25519Pub: Schema.String,
    clientNonce: Schema.String,
  }),
);

const E2eeServerHelloJson = Schema.fromJsonString(
  Schema.Struct({
    v: Schema.Literal(1),
    t: Schema.Literal("e2ee_server_hello"),
    serverX25519Pub: Schema.String,
    serverNonce: Schema.String,
    identityPub: Schema.String,
    signature: Schema.String,
  }),
);

const E2eeAuthPayloadJson = Schema.fromJsonString(
  Schema.Struct({
    t: Schema.Literal("e2ee_auth"),
    authorization: Schema.String.check(
      Schema.makeFilter((value: string) => value.trim().length > 0),
    ),
    dpop: Schema.optionalKey(Schema.String),
    protocolVersion: Schema.optionalKey(Schema.Int),
  }),
);

const E2eeAuthOkJson = Schema.fromJsonString(
  Schema.Struct({
    t: Schema.Literal("e2ee_auth_ok"),
  }),
);

const E2eeAuthErrJson = Schema.fromJsonString(
  Schema.Struct({
    t: Schema.Literal("e2ee_auth_err"),
    status: Schema.Int,
    code: Schema.String,
    message: Schema.String,
    dpopFailureReason: Schema.optionalKey(Schema.String),
    credentialFailureReason: Schema.optionalKey(Schema.String),
  }),
);

const E2eeAuthResultJson = Schema.fromJsonString(
  Schema.Union([
    Schema.Struct({
      t: Schema.Literal("e2ee_auth_ok"),
    }),
    Schema.Struct({
      t: Schema.Literal("e2ee_auth_err"),
      status: Schema.Int,
      code: Schema.String,
      message: Schema.String,
      dpopFailureReason: Schema.optionalKey(Schema.String),
      credentialFailureReason: Schema.optionalKey(Schema.String),
    }),
  ]),
);

const encodeClientHelloJson = Schema.encodeEffect(E2eeClientHelloJson);
const decodeClientHelloJson = Schema.decodeEffect(E2eeClientHelloJson);
const encodeServerHelloJson = Schema.encodeEffect(E2eeServerHelloJson);
const decodeServerHelloJson = Schema.decodeEffect(E2eeServerHelloJson);
const encodeAuthPayloadJson = Schema.encodeEffect(E2eeAuthPayloadJson);
const decodeAuthPayloadJson = Schema.decodeEffect(E2eeAuthPayloadJson);
const encodeAuthOkJson = Schema.encodeEffect(E2eeAuthOkJson);
const encodeAuthErrJson = Schema.encodeEffect(E2eeAuthErrJson);
const decodeAuthResultJson = Schema.decodeEffect(E2eeAuthResultJson);

export interface WrapClientE2eeSocketOptions {
  readonly environmentId: string;
  readonly expectedFingerprint?: string | undefined;
  readonly authPayload: E2eeAuthPayloadInput;
  readonly onVerifiedFingerprint?:
    | ((fingerprint: string) => void | Effect.Effect<void>)
    | undefined;
}

export interface HandshakeServerE2eeSocketOptions<A, R = never> {
  readonly environmentId: string;
  readonly identityPrivateKey32: Uint8Array;
  readonly identityPublicKey32: Uint8Array;
  readonly authenticateInBand: (
    payload: E2eeAuthPayload,
  ) => Effect.Effect<E2eeInBandAuthResult<A>, never, R>;
}

export interface ServerE2eeHandshakeSuccess<A> {
  readonly socket: Socket.Socket;
  readonly authResult: A;
}

function toE2eeSocketError(error: unknown): E2eeSocketError {
  if (isE2eeSocketError(error)) {
    return error;
  }
  if (error instanceof E2eeVerificationError) {
    return new E2eeSocketError({
      reason: error.code,
      detail: error.message,
      cause: error,
    });
  }
  return new E2eeSocketError({
    reason: "invalid_envelope",
    detail: error instanceof Error ? error.message : String(error),
    cause: error,
  });
}

function mapTransportError(error: Socket.SocketError): E2eeSocketError {
  return new E2eeSocketError({
    reason: "transport_error",
    detail: error.message,
    cause: error,
  });
}

function decodeClientHelloFrame(
  frame: string | Uint8Array,
): Effect.Effect<E2eeClientHello, E2eeSocketError> {
  if (typeof frame !== "string") {
    return Effect.fail(
      new E2eeSocketError({
        reason: "invalid_handshake",
        detail: "Expected text JSON E2eeClientHello frame.",
      }),
    );
  }
  return decodeClientHelloJson(frame).pipe(
    Effect.mapError(
      (cause) =>
        new E2eeSocketError({
          reason: "invalid_handshake",
          detail: "Invalid E2eeClientHello payload.",
          cause,
        }),
    ),
  );
}

function decodeServerHelloFrame(
  frame: string | Uint8Array,
): Effect.Effect<E2eeServerHello, E2eeSocketError> {
  if (typeof frame !== "string") {
    return Effect.fail(
      new E2eeSocketError({
        reason: "invalid_handshake",
        detail: "Expected text JSON E2eeServerHello frame.",
      }),
    );
  }
  return decodeServerHelloJson(frame).pipe(
    Effect.mapError(
      (cause) =>
        new E2eeSocketError({
          reason: "invalid_handshake",
          detail: "Invalid E2eeServerHello payload.",
          cause,
        }),
    ),
  );
}

function decryptAuthFrame(
  session: E2eeSession,
  frame: string | Uint8Array,
): Effect.Effect<Uint8Array, E2eeSocketError> {
  if (typeof frame === "string") {
    return Effect.fail(
      new E2eeSocketError({
        reason: "plaintext_frame_rejected",
        detail: "Expected encrypted binary auth frame, received plaintext string frame.",
      }),
    );
  }
  return Effect.try({
    try: () => {
      const decrypted = session.decrypt(frame);
      if (decrypted.flags !== E2EE_FLAG_AUTH) {
        throw new E2eeSocketError({
          reason: "unexpected_frame_flags",
          detail: `Expected E2EE auth frame flags (${E2EE_FLAG_AUTH}), got ${decrypted.flags}.`,
        });
      }
      return decrypted.plaintext;
    },
    catch: toE2eeSocketError,
  });
}

function makeBufferedReader(rawReader: Socket.Reader) {
  const pending: Array<string | Uint8Array> = [];

  const nextFrame: Effect.Effect<string | Uint8Array, E2eeSocketError> = Effect.suspend(() => {
    const queued = pending.shift();
    if (queued !== undefined) {
      return Effect.succeed(queued);
    }
    return rawReader.pull.pipe(
      Effect.mapError(mapTransportError),
      Effect.map((batch) => {
        const [first, ...rest] = batch;
        if (rest.length > 0) {
          pending.push(...rest);
        }
        return first;
      }),
    );
  });

  const drainPending = (): Arr.NonEmptyReadonlyArray<string | Uint8Array> | undefined => {
    if (pending.length === 0) {
      return undefined;
    }
    const items = pending.splice(0, pending.length);
    return Arr.isReadonlyArrayNonEmpty(items) ? items : undefined;
  };

  return { nextFrame, drainPending };
}

function makeE2eeDataSocket(input: {
  readonly transportScope: Scope.Closeable;
  readonly rawReader: Socket.Reader;
  readonly rawWriter: Socket.Writer;
  readonly drainPending: () => Arr.NonEmptyReadonlyArray<string | Uint8Array> | undefined;
  readonly session: E2eeSession;
  readonly writeSemaphore: Semaphore.Semaphore;
}): Socket.Socket {
  const { transportScope, rawReader, rawWriter, drainPending, session, writeSemaphore } = input;
  let readerAcquired = false;
  let terminalError: Socket.SocketError | undefined;

  const failClosed = (e2eeError: E2eeSocketError): Effect.Effect<never, Socket.SocketError> =>
    Effect.suspend(() => {
      const socketError = new Socket.SocketError({
        reason: new Socket.SocketReadError({ cause: e2eeError }),
      });
      if (terminalError === undefined) {
        terminalError = socketError;
      }
      return rawWriter
        .write(new Socket.CloseEvent(1008, e2eeError.reason))
        .pipe(
          Effect.ignore,
          Effect.andThen(Scope.close(transportScope, Exit.void).pipe(Effect.ignore)),
          Effect.andThen(Effect.fail(socketError)),
        );
    });

  const decryptDataFrame = (frame: string | Uint8Array): string | Uint8Array => {
    if (typeof frame === "string") {
      throw new E2eeSocketError({
        reason: "plaintext_frame_rejected",
        detail: "Rejected plaintext string frame on E2EE socket during data phase.",
      });
    }
    const decrypted = session.decrypt(frame);
    if (decrypted.flags === E2EE_FLAG_TEXT) {
      return bytesToUtf8(decrypted.plaintext);
    }
    if (decrypted.flags === E2EE_FLAG_BINARY) {
      return decrypted.plaintext;
    }
    throw new E2eeSocketError({
      reason: "unexpected_frame_flags",
      detail: `Rejected E2EE data frame with unexpected flags: ${decrypted.flags}.`,
    });
  };

  const decryptBatch = (
    batch: Arr.NonEmptyReadonlyArray<string | Uint8Array>,
  ): Effect.Effect<Arr.NonEmptyReadonlyArray<string | Uint8Array>, Socket.SocketError> =>
    Effect.try({
      try: () => Arr.map(batch, decryptDataFrame),
      catch: toE2eeSocketError,
    }).pipe(Effect.catch(failClosed));

  const encryptedWriter: Socket.Writer = {
    write: (chunk) =>
      writeSemaphore.withPermits(1)(
        Effect.suspend(() => {
          if (terminalError !== undefined) {
            return Effect.fail(
              new Socket.SocketError({
                reason: new Socket.SocketWriteError({ cause: terminalError }),
              }),
            );
          }
          if (Socket.isCloseEvent(chunk)) {
            return rawWriter.write(chunk);
          }
          return Effect.try({
            try: () =>
              typeof chunk === "string"
                ? session.encrypt(utf8ToBytes(chunk), E2EE_FLAG_TEXT)
                : session.encrypt(chunk, E2EE_FLAG_BINARY),
            catch: (error) =>
              new Socket.SocketError({
                reason: new Socket.SocketWriteError({ cause: toE2eeSocketError(error) }),
              }),
          }).pipe(Effect.flatMap((encrypted) => rawWriter.write(encrypted)));
        }),
      ),
    writeAll: (chunks) =>
      writeSemaphore.withPermits(1)(
        Effect.suspend(() => {
          if (terminalError !== undefined) {
            return Effect.fail(
              new Socket.SocketError({
                reason: new Socket.SocketWriteError({ cause: terminalError }),
              }),
            );
          }
          return Effect.try({
            try: () =>
              Arr.map(chunks, (chunk) =>
                typeof chunk === "string"
                  ? session.encrypt(utf8ToBytes(chunk), E2EE_FLAG_TEXT)
                  : session.encrypt(chunk, E2EE_FLAG_BINARY),
              ),
            catch: (error) =>
              new Socket.SocketError({
                reason: new Socket.SocketWriteError({ cause: toE2eeSocketError(error) }),
              }),
          }).pipe(Effect.flatMap((encryptedBatch) => rawWriter.writeAll(encryptedBatch)));
        }),
      ),
  };

  const reader: Socket.Socket["reader"] = Effect.gen(function* () {
    if (readerAcquired) {
      return yield* new Socket.SocketError({
        reason: new Socket.SocketCloseError({
          code: 1006,
          closeReason: "E2EE socket reader already acquired",
        }),
      });
    }
    readerAcquired = true;
    const readerScope = yield* Effect.scope;
    yield* Scope.addFinalizer(readerScope, Scope.close(transportScope, Exit.void));

    const pull: Socket.Reader["pull"] = Effect.suspend(() => {
      if (terminalError !== undefined) {
        return Effect.fail(terminalError);
      }
      const pendingBatch = drainPending();
      if (pendingBatch !== undefined) {
        return decryptBatch(pendingBatch);
      }
      return Effect.flatMap(rawReader.pull, decryptBatch);
    });

    return {
      pull,
      upgrade: rawReader.upgrade,
    };
  });

  return Socket.make({
    reader,
    writer: Effect.succeed(encryptedWriter),
  });
}

export const wrapClientE2eeSocket = Effect.fn("e2eeSocket.wrapClient")(function* (
  socket: Socket.Socket,
  options: WrapClientE2eeSocketOptions,
): Effect.fn.Return<Socket.Socket, E2eeSocketError> {
  const transportScope = yield* Scope.make();
  let handedOff = false;

  return yield* Effect.gen(function* () {
    const rawReader = yield* Scope.provide(socket.reader, transportScope).pipe(
      Effect.mapError(mapTransportError),
    );
    const rawWriter = yield* Scope.provide(socket.writer, transportScope);
    const { nextFrame, drainPending } = makeBufferedReader(rawReader);
    const writeSemaphore = yield* Semaphore.make(1);

    const handshake = yield* Effect.try({
      try: () => createE2eeClientHandshake(),
      catch: toE2eeSocketError,
    });
    let session: E2eeSession;
    try {
      const clientHelloText = yield* encodeClientHelloJson(handshake.clientHello).pipe(
        Effect.mapError(
          (cause) =>
            new E2eeSocketError({
              reason: "invalid_handshake",
              detail: "Failed to encode E2eeClientHello.",
              cause,
            }),
        ),
      );
      yield* rawWriter.write(clientHelloText).pipe(Effect.mapError(mapTransportError));

      const serverHelloFrame = yield* nextFrame;
      const serverHello = yield* decodeServerHelloFrame(serverHelloFrame);

      session = yield* Effect.try({
        try: () =>
          completeE2eeHandshake({
            handshake,
            serverHello,
            environmentId: options.environmentId,
            ...(options.expectedFingerprint !== undefined
              ? { expectedFingerprint: options.expectedFingerprint }
              : {}),
          }),
        catch: toE2eeSocketError,
      }).pipe(
        Effect.tapError((error) =>
          rawWriter.write(new Socket.CloseEvent(1008, error.reason)).pipe(Effect.ignore),
        ),
      );
    } finally {
      handshake.clientX25519Priv.fill(0);
    }

    if (options.onVerifiedFingerprint !== undefined && session.peerFingerprint !== undefined) {
      const callbackResult = options.onVerifiedFingerprint(session.peerFingerprint);
      if (Effect.isEffect(callbackResult)) {
        yield* callbackResult;
      }
    }

    const authPayloadText = yield* encodeAuthPayloadJson({
      t: "e2ee_auth",
      authorization: options.authPayload.authorization,
      ...(options.authPayload.dpop !== undefined ? { dpop: options.authPayload.dpop } : {}),
      ...(options.authPayload.protocolVersion !== undefined
        ? { protocolVersion: options.authPayload.protocolVersion }
        : {}),
    }).pipe(
      Effect.mapError(
        (cause) =>
          new E2eeSocketError({
            reason: "invalid_handshake",
            detail: "Invalid E2eeAuthPayload.",
            cause,
          }),
      ),
    );

    const encryptedAuth = yield* Effect.try({
      try: () => session.encrypt(utf8ToBytes(authPayloadText), E2EE_FLAG_AUTH),
      catch: toE2eeSocketError,
    });
    yield* rawWriter.write(encryptedAuth).pipe(Effect.mapError(mapTransportError));

    const authReplyFrame = yield* nextFrame;
    const authReplyPlaintext = yield* decryptAuthFrame(session, authReplyFrame);
    const authResult = yield* decodeAuthResultJson(bytesToUtf8(authReplyPlaintext)).pipe(
      Effect.mapError(
        (cause) =>
          new E2eeSocketError({
            reason: "invalid_handshake",
            detail: "Invalid E2eeAuthResult payload.",
            cause,
          }),
      ),
    );

    if (authResult.t === "e2ee_auth_err") {
      return yield* new E2eeSocketError({
        reason: "auth_rejected",
        detail: authResult.message,
        status: authResult.status,
        code: authResult.code,
        ...(authResult.dpopFailureReason !== undefined
          ? { dpopFailureReason: authResult.dpopFailureReason }
          : {}),
        ...(authResult.credentialFailureReason !== undefined
          ? { credentialFailureReason: authResult.credentialFailureReason }
          : {}),
      });
    }

    const dataSocket = makeE2eeDataSocket({
      transportScope,
      rawReader,
      rawWriter,
      drainPending,
      session,
      writeSemaphore,
    });
    handedOff = true;
    return dataSocket;
  }).pipe(
    Effect.onExit((exit) =>
      !handedOff || Exit.isFailure(exit) ? Scope.close(transportScope, exit) : Effect.void,
    ),
  );
});

export const handshakeServerE2eeSocket = Effect.fn("e2eeSocket.handshakeServer")(function* <
  A,
  R = never,
>(
  socket: Socket.Socket,
  options: HandshakeServerE2eeSocketOptions<A, R>,
): Effect.fn.Return<ServerE2eeHandshakeSuccess<A>, E2eeSocketError, R> {
  const transportScope = yield* Scope.make();
  let handedOff = false;

  return yield* Effect.gen(function* () {
    const rawReader = yield* Scope.provide(socket.reader, transportScope).pipe(
      Effect.mapError(mapTransportError),
    );
    const rawWriter = yield* Scope.provide(socket.writer, transportScope);
    const { nextFrame, drainPending } = makeBufferedReader(rawReader);
    const writeSemaphore = yield* Semaphore.make(1);

    const clientHelloFrame = yield* nextFrame;
    const clientHello = yield* decodeClientHelloFrame(clientHelloFrame);

    const { serverHello, session } = yield* Effect.try({
      try: () =>
        respondToE2eeHandshake({
          clientHello,
          identityPrivateKey32: options.identityPrivateKey32,
          identityPublicKey32: options.identityPublicKey32,
          environmentId: options.environmentId,
        }),
      catch: toE2eeSocketError,
    });

    const serverHelloText = yield* encodeServerHelloJson(serverHello).pipe(
      Effect.mapError(
        (cause) =>
          new E2eeSocketError({
            reason: "invalid_handshake",
            detail: "Failed to encode E2eeServerHello.",
            cause,
          }),
      ),
    );
    yield* rawWriter.write(serverHelloText).pipe(Effect.mapError(mapTransportError));

    const authFrame = yield* nextFrame;
    const authPlaintext = yield* decryptAuthFrame(session, authFrame);
    const authPayload = yield* decodeAuthPayloadJson(bytesToUtf8(authPlaintext)).pipe(
      Effect.mapError(
        (cause) =>
          new E2eeSocketError({
            reason: "invalid_handshake",
            detail: "Invalid E2eeAuthPayload.",
            cause,
          }),
      ),
    );

    const decision = yield* options.authenticateInBand(authPayload);
    if (!decision.ok) {
      const errText = yield* encodeAuthErrJson({
        t: "e2ee_auth_err",
        status: decision.status,
        code: decision.code,
        message: decision.message,
        ...(decision.dpopFailureReason !== undefined
          ? { dpopFailureReason: decision.dpopFailureReason }
          : {}),
        ...(decision.credentialFailureReason !== undefined
          ? { credentialFailureReason: decision.credentialFailureReason }
          : {}),
      }).pipe(
        Effect.mapError(
          (cause) =>
            new E2eeSocketError({
              reason: "invalid_handshake",
              detail: "Failed to encode e2ee_auth_err.",
              cause,
            }),
        ),
      );
      const encryptedErr = yield* Effect.try({
        try: () => session.encrypt(utf8ToBytes(errText), E2EE_FLAG_AUTH),
        catch: toE2eeSocketError,
      });
      yield* rawWriter.write(encryptedErr).pipe(Effect.ignore);
      yield* rawWriter.write(new Socket.CloseEvent(4401, decision.code)).pipe(Effect.ignore);
      return yield* new E2eeSocketError({
        reason: "auth_rejected",
        detail: decision.message,
        status: decision.status,
        code: decision.code,
        ...(decision.dpopFailureReason !== undefined
          ? { dpopFailureReason: decision.dpopFailureReason }
          : {}),
        ...(decision.credentialFailureReason !== undefined
          ? { credentialFailureReason: decision.credentialFailureReason }
          : {}),
      });
    }

    const okText = yield* encodeAuthOkJson({ t: "e2ee_auth_ok" }).pipe(
      Effect.mapError(
        (cause) =>
          new E2eeSocketError({
            reason: "invalid_handshake",
            detail: "Failed to encode e2ee_auth_ok.",
            cause,
          }),
      ),
    );
    const encryptedOk = yield* Effect.try({
      try: () => session.encrypt(utf8ToBytes(okText), E2EE_FLAG_AUTH),
      catch: toE2eeSocketError,
    });
    yield* rawWriter.write(encryptedOk).pipe(Effect.mapError(mapTransportError));

    const dataSocket = makeE2eeDataSocket({
      transportScope,
      rawReader,
      rawWriter,
      drainPending,
      session,
      writeSemaphore,
    });
    handedOff = true;
    return {
      socket: dataSocket,
      authResult: decision.value,
    };
  }).pipe(
    Effect.onExit((exit) =>
      !handedOff || Exit.isFailure(exit) ? Scope.close(transportScope, exit) : Effect.void,
    ),
  );
});
