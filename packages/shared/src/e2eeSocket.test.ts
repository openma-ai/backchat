import { describe, expect, it } from "@effect/vitest";
import type * as Arr from "effect/Array";
import * as Cause from "effect/Cause";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Fiber from "effect/Fiber";
import * as Queue from "effect/Queue";
import * as Scope from "effect/Scope";
import * as Socket from "effect/socket/Socket";

import {
  generateEd25519Identity,
  respondToE2eeHandshake,
  type E2eeClientHello,
} from "./e2eeChannel.ts";
import {
  E2EE_FLAG_AUTH,
  E2EE_FLAG_BINARY,
  E2EE_FLAG_TEXT,
  E2eeSocketError,
  handshakeServerE2eeSocket,
  SOCKET_E2EE_QUERY_PARAM,
  wrapClientE2eeSocket,
  type E2eeAuthPayload,
} from "./e2eeSocket.ts";

type WireFrame = string | Uint8Array;
type PipeItem =
  | { readonly kind: "frames"; readonly batch: Arr.NonEmptyReadonlyArray<WireFrame> }
  | { readonly kind: "close"; readonly code: number; readonly reason?: string | undefined };

interface DuplexSocketPair {
  readonly clientRaw: Socket.Socket;
  readonly serverRaw: Socket.Socket;
  readonly clientToServerWire: Array<WireFrame>;
  readonly serverToClientWire: Array<WireFrame>;
  readonly clientClosed: () => boolean;
  readonly serverClosed: () => boolean;
  readonly injectToClient: (batch: Arr.NonEmptyReadonlyArray<WireFrame>) => Effect.Effect<void>;
  readonly injectToServer: (batch: Arr.NonEmptyReadonlyArray<WireFrame>) => Effect.Effect<void>;
}

const makeDuplexSocketPair = (options?: {
  readonly interceptClientToServer?: (frame: WireFrame) => ReadonlyArray<WireFrame> | undefined;
  readonly interceptServerToClient?: (frame: WireFrame) => ReadonlyArray<WireFrame> | undefined;
}): Effect.Effect<DuplexSocketPair> =>
  Effect.gen(function* () {
    const c2sQueue = yield* Queue.unbounded<PipeItem>();
    const s2cQueue = yield* Queue.unbounded<PipeItem>();
    const clientToServerWire: Array<WireFrame> = [];
    const serverToClientWire: Array<WireFrame> = [];
    let clientReaderClosed = false;
    let serverReaderClosed = false;

    const makeEndpoint = (
      inbound: Queue.Queue<PipeItem>,
      outbound: Queue.Queue<PipeItem>,
      wireLog: Array<WireFrame>,
      intercept: ((frame: WireFrame) => ReadonlyArray<WireFrame> | undefined) | undefined,
      markClosed: () => void,
    ): Socket.Socket => {
      let terminalClose: Socket.SocketError | undefined;

      const sendFrames = (frames: ReadonlyArray<WireFrame>) =>
        Effect.gen(function* () {
          const out: Array<WireFrame> = [];
          for (const frame of frames) {
            const copy = frame instanceof Uint8Array ? frame.slice() : frame;
            wireLog.push(copy);
            const transformed = intercept ? intercept(copy) : [copy];
            if (transformed !== undefined && transformed.length > 0) {
              out.push(...transformed);
            }
          }
          if (out.length > 0) {
            yield* Queue.offer(outbound, {
              kind: "frames",
              batch: out as unknown as Arr.NonEmptyReadonlyArray<WireFrame>,
            });
          }
        });

      const reader: Socket.Socket["reader"] = Effect.gen(function* () {
        const scope = yield* Effect.scope;
        yield* Scope.addFinalizer(
          scope,
          Effect.sync(() => {
            markClosed();
            terminalClose = new Socket.SocketError({
              reason: new Socket.SocketCloseError({ code: 1006 }),
            });
          }).pipe(
            Effect.andThen(Queue.offer(inbound, { kind: "close", code: 1006 }).pipe(Effect.ignore)),
            Effect.andThen(
              Queue.offer(outbound, { kind: "close", code: 1006 }).pipe(Effect.ignore),
            ),
          ),
        );

        return {
          upgrade: Socket.SocketUpgradeError.unsupported,
          pull: Effect.suspend(() => {
            if (terminalClose !== undefined) {
              return Effect.fail(terminalClose);
            }
            return Queue.take(inbound).pipe(
              Effect.flatMap((item) => {
                if (item.kind === "close") {
                  terminalClose = new Socket.SocketError({
                    reason: new Socket.SocketCloseError({
                      code: item.code,
                      ...(item.reason !== undefined ? { closeReason: item.reason } : {}),
                    }),
                  });
                  return Effect.fail(terminalClose);
                }
                return Effect.succeed(item.batch);
              }),
            );
          }),
        };
      });

      const writer: Socket.Socket["writer"] = Effect.succeed({
        write: (chunk) =>
          Socket.isCloseEvent(chunk)
            ? Queue.offer(outbound, {
                kind: "close",
                code: chunk.code,
                ...(chunk.reason !== undefined ? { reason: chunk.reason } : {}),
              }).pipe(Effect.asVoid)
            : sendFrames([chunk]),
        writeAll: (chunks) => sendFrames(chunks),
      });

      return Socket.make({ reader, writer });
    };

    const clientRaw = makeEndpoint(
      s2cQueue,
      c2sQueue,
      clientToServerWire,
      options?.interceptClientToServer,
      () => {
        clientReaderClosed = true;
      },
    );
    const serverRaw = makeEndpoint(
      c2sQueue,
      s2cQueue,
      serverToClientWire,
      options?.interceptServerToClient,
      () => {
        serverReaderClosed = true;
      },
    );

    return {
      clientRaw,
      serverRaw,
      clientToServerWire,
      serverToClientWire,
      clientClosed: () => clientReaderClosed,
      serverClosed: () => serverReaderClosed,
      injectToClient: (batch) =>
        Queue.offer(s2cQueue, { kind: "frames", batch }).pipe(Effect.asVoid),
      injectToServer: (batch) =>
        Queue.offer(c2sQueue, { kind: "frames", batch }).pipe(Effect.asVoid),
    };
  });

const expectSocketReadE2eeError = (
  exit: Exit.Exit<unknown, Socket.SocketError>,
  expectedReason: E2eeSocketError["reason"],
): void => {
  expect(Exit.isFailure(exit)).toBe(true);
  if (Exit.isSuccess(exit)) return;
  const err = Cause.squash(exit.cause);
  expect(Socket.isSocketError(err)).toBe(true);
  if (!Socket.isSocketError(err)) return;
  expect(err.reason._tag).toBe("SocketReadError");
  if (err.reason._tag !== "SocketReadError") return;
  expect(err.reason.cause).toBeInstanceOf(E2eeSocketError);
  expect((err.reason.cause as E2eeSocketError).reason).toBe(expectedReason);
};

describe("e2eeSocket", () => {
  const environmentId = "env-e2ee-socket-test";

  it("exports expected protocol constants", () => {
    expect(SOCKET_E2EE_QUERY_PARAM).toBe("e2ee");
    expect(E2EE_FLAG_TEXT).toBe(0x00);
    expect(E2EE_FLAG_AUTH).toBe(0x01);
    expect(E2EE_FLAG_BINARY).toBe(0x02);
  });

  it.effect(
    "completes full E2EE handshake + in-band auth and encrypts bidirectional text/binary frames with zero plaintext leakage",
    () =>
      Effect.gen(function* () {
        const serverIdentity = generateEd25519Identity();
        const pair = yield* makeDuplexSocketPair();
        const secretToken = "Bearer super-secret-never-on-wire-token";
        const secretDpop = "eyJhbGciOiJFUzI1NiJ9.dpop-proof-secret.sig";
        let verifiedFp: string | undefined;
        let receivedAuth: E2eeAuthPayload | undefined;

        const serverFiber = yield* Effect.forkChild(
          handshakeServerE2eeSocket(pair.serverRaw, {
            environmentId,
            identityPrivateKey32: serverIdentity.privateKey,
            identityPublicKey32: serverIdentity.publicKey,
            authenticateInBand: (payload) =>
              Effect.sync(() => {
                receivedAuth = payload;
                return { ok: true as const, value: { sessionId: "sess-123" } };
              }),
          }),
        );

        const clientSocket = yield* wrapClientE2eeSocket(pair.clientRaw, {
          environmentId,
          expectedFingerprint: serverIdentity.fingerprint,
          authPayload: {
            t: "e2ee_auth",
            authorization: secretToken,
            dpop: secretDpop,
            protocolVersion: 2,
          },
          onVerifiedFingerprint: (fp) => {
            verifiedFp = fp;
          },
        });
        const { socket: serverSocket, authResult } = yield* Fiber.join(serverFiber);

        expect(verifiedFp).toBe(serverIdentity.fingerprint);
        expect(authResult).toEqual({ sessionId: "sess-123" });
        expect(receivedAuth).toEqual({
          t: "e2ee_auth",
          authorization: secretToken,
          dpop: secretDpop,
          protocolVersion: 2,
        });

        // Verify zero plaintext credentials crossed the wire:
        // Only frame 0 in each direction is text JSON hello; frame 1 (auth) is binary ciphertext.
        expect(typeof pair.clientToServerWire[0]).toBe("string");
        expect(pair.clientToServerWire[1]).toBeInstanceOf(Uint8Array);
        expect(typeof pair.serverToClientWire[0]).toBe("string");
        expect(pair.serverToClientWire[1]).toBeInstanceOf(Uint8Array);
        for (const frame of [...pair.clientToServerWire, ...pair.serverToClientWire]) {
          if (typeof frame === "string") {
            expect(frame).not.toContain(secretToken);
            expect(frame).not.toContain(secretDpop);
          }
        }

        // Bidirectional text, binary, writeAll, and concurrent writes
        const clientReader = yield* clientSocket.reader;
        const clientWriter = yield* clientSocket.writer;
        const serverReader = yield* serverSocket.reader;
        const serverWriter = yield* serverSocket.writer;

        const binPayload = new Uint8Array([0, 1, 2, 127, 128, 255]);
        yield* clientWriter.write('{"_tag":"Request","text":"hello 🔐"}');
        yield* clientWriter.write(binPayload);

        const serverBatch1 = yield* serverReader.pull;
        const serverBatch2 = yield* serverReader.pull;
        expect(serverBatch1).toEqual(['{"_tag":"Request","text":"hello 🔐"}']);
        expect(serverBatch2).toEqual([binPayload]);

        yield* serverWriter.writeAll(["batch-1", new Uint8Array([9, 8, 7]), "batch-3"]);
        const clientBatch = yield* clientReader.pull;
        expect(clientBatch).toEqual(["batch-1", new Uint8Array([9, 8, 7]), "batch-3"]);

        // Concurrent sends serialize cleanly
        yield* Effect.all(
          Array.from({ length: 16 }, (_, i) => clientWriter.write(`concurrent-${i}`)),
          { concurrency: "unbounded" },
        );
        const receivedConcurrent: Array<string | Uint8Array> = [];
        while (receivedConcurrent.length < 16) {
          const batch = yield* serverReader.pull;
          receivedConcurrent.push(...batch);
        }
        expect(receivedConcurrent).toHaveLength(16);
        expect(new Set(receivedConcurrent).size).toBe(16);

        // All data-phase wire frames are encrypted binary envelopes
        for (const frame of pair.clientToServerWire.slice(1)) {
          expect(frame).toBeInstanceOf(Uint8Array);
        }
        for (const frame of pair.serverToClientWire.slice(1)) {
          expect(frame).toBeInstanceOf(Uint8Array);
        }
      }).pipe(Effect.scoped),
  );

  it.effect("supports TOFU handshake when expectedFingerprint is omitted", () =>
    Effect.gen(function* () {
      const serverIdentity = generateEd25519Identity();
      const pair = yield* makeDuplexSocketPair();
      let tofuPin: string | undefined;

      const serverFiber = yield* Effect.forkChild(
        handshakeServerE2eeSocket(pair.serverRaw, {
          environmentId,
          identityPrivateKey32: serverIdentity.privateKey,
          identityPublicKey32: serverIdentity.publicKey,
          authenticateInBand: () => Effect.succeed({ ok: true as const, value: "ok" }),
        }),
      );

      const clientSocket = yield* wrapClientE2eeSocket(pair.clientRaw, {
        environmentId,
        authPayload: { authorization: "Bearer tofu-token" },
        onVerifiedFingerprint: (fp) =>
          Effect.sync(() => {
            tofuPin = fp;
          }),
      });
      const { socket: serverSocket } = yield* Fiber.join(serverFiber);

      expect(tofuPin).toBe(serverIdentity.fingerprint);

      const clientWriter = yield* clientSocket.writer;
      const serverReader = yield* serverSocket.reader;
      yield* clientWriter.write("ping");
      expect(yield* serverReader.pull).toEqual(["ping"]);
    }).pipe(Effect.scoped),
  );

  it.effect("fails cleanly on both sides when in-band auth rejects with e2ee_auth_err", () =>
    Effect.gen(function* () {
      const serverIdentity = generateEd25519Identity();
      const pair = yield* makeDuplexSocketPair();

      const serverFiber = yield* Effect.forkChild(
        Effect.exit(
          handshakeServerE2eeSocket(pair.serverRaw, {
            environmentId,
            identityPrivateKey32: serverIdentity.privateKey,
            identityPublicKey32: serverIdentity.publicKey,
            authenticateInBand: () =>
              Effect.succeed({
                ok: false as const,
                status: 401,
                code: "invalid_dpop",
                message: "DPoP proof expired.",
                dpopFailureReason: "expired",
                credentialFailureReason: "token_revoked",
              }),
          }),
        ),
      );

      const clientExit = yield* Effect.exit(
        wrapClientE2eeSocket(pair.clientRaw, {
          environmentId,
          expectedFingerprint: serverIdentity.fingerprint,
          authPayload: { authorization: "DPoP expired-token", dpop: "stale-proof" },
        }),
      );
      const serverExit = yield* Fiber.join(serverFiber);

      expect(Exit.isFailure(clientExit)).toBe(true);
      if (Exit.isFailure(clientExit)) {
        const err = Cause.squash(clientExit.cause) as E2eeSocketError;
        expect(err).toBeInstanceOf(E2eeSocketError);
        expect(err.reason).toBe("auth_rejected");
        expect(err.status).toBe(401);
        expect(err.code).toBe("invalid_dpop");
        expect(err.message).toBe("DPoP proof expired.");
        expect(err.dpopFailureReason).toBe("expired");
        expect(err.credentialFailureReason).toBe("token_revoked");
      }

      expect(Exit.isFailure(serverExit)).toBe(true);
      if (Exit.isFailure(serverExit)) {
        const err = Cause.squash(serverExit.cause) as E2eeSocketError;
        expect(err).toBeInstanceOf(E2eeSocketError);
        expect(err.reason).toBe("auth_rejected");
        expect(err.status).toBe(401);
        expect(err.code).toBe("invalid_dpop");
      }

      expect(pair.clientClosed()).toBe(true);
      expect(pair.serverClosed()).toBe(true);
    }),
  );

  it.effect(
    "preserves excess frames batched in the same pull during handshake without dropping data",
    () =>
      Effect.gen(function* () {
        const serverIdentity = generateEd25519Identity();
        const s2cQueue = yield* Queue.unbounded<PipeItem>();
        const c2sQueue = yield* Queue.unbounded<PipeItem>();

        const clientRaw = Socket.make({
          reader: Effect.succeed({
            upgrade: Socket.SocketUpgradeError.unsupported,
            pull: Queue.take(s2cQueue).pipe(
              Effect.flatMap((item) =>
                item.kind === "close"
                  ? Effect.fail(
                      new Socket.SocketError({
                        reason: new Socket.SocketCloseError({ code: item.code }),
                      }),
                    )
                  : Effect.succeed(item.batch),
              ),
            ),
          }),
          writer: Effect.succeed({
            write: (chunk) =>
              Socket.isCloseEvent(chunk)
                ? Queue.offer(c2sQueue, { kind: "close", code: chunk.code }).pipe(Effect.asVoid)
                : Queue.offer(c2sQueue, { kind: "frames", batch: [chunk] }).pipe(Effect.asVoid),
            writeAll: (chunks) =>
              Queue.offer(c2sQueue, { kind: "frames", batch: chunks }).pipe(Effect.asVoid),
          }),
        });

        // Simulated server that batches e2ee_auth_ok + 2 encrypted data frames in ONE pull batch!
        const serverFiber = yield* Effect.forkChild(
          Effect.gen(function* () {
            const helloItem = yield* Queue.take(c2sQueue);
            if (helloItem.kind !== "frames" || typeof helloItem.batch[0] !== "string") {
              throw new Error("Expected clientHello");
            }
            const clientHello = JSON.parse(helloItem.batch[0]) as E2eeClientHello;
            const { serverHello, session } = respondToE2eeHandshake({
              clientHello,
              identityPrivateKey32: serverIdentity.privateKey,
              identityPublicKey32: serverIdentity.publicKey,
              environmentId,
            });
            yield* Queue.offer(s2cQueue, {
              kind: "frames",
              batch: [JSON.stringify(serverHello)],
            });

            const authItem = yield* Queue.take(c2sQueue);
            if (authItem.kind !== "frames" || !(authItem.batch[0] instanceof Uint8Array)) {
              throw new Error("Expected encrypted auth frame");
            }
            const decryptedAuth = session.decrypt(authItem.batch[0]);
            expect(decryptedAuth.flags).toBe(E2EE_FLAG_AUTH);

            const authOkEnv = session.encrypt(
              new TextEncoder().encode(JSON.stringify({ t: "e2ee_auth_ok" })),
              E2EE_FLAG_AUTH,
            );
            const data1Env = session.encrypt(
              new TextEncoder().encode("pipelined-text-1"),
              E2EE_FLAG_TEXT,
            );
            const data2Env = session.encrypt(new Uint8Array([42, 43]), E2EE_FLAG_BINARY);

            // Deliver all 3 frames in ONE pull batch
            yield* Queue.offer(s2cQueue, {
              kind: "frames",
              batch: [authOkEnv, data1Env, data2Env],
            });
          }),
        );

        const clientSocket = yield* wrapClientE2eeSocket(clientRaw, {
          environmentId,
          expectedFingerprint: serverIdentity.fingerprint,
          authPayload: { authorization: "Bearer batched-ok" },
        });
        yield* Fiber.join(serverFiber);

        const clientReader = yield* clientSocket.reader;
        const firstDataBatch = yield* clientReader.pull;
        expect(firstDataBatch).toEqual(["pipelined-text-1", new Uint8Array([42, 43])]);
      }).pipe(Effect.scoped),
  );

  it.effect("rejects MITM fingerprint mismatch and forged signature before sending auth", () =>
    Effect.gen(function* () {
      const legitimateServer = generateEd25519Identity();
      const mitmAttacker = generateEd25519Identity();
      const pair = yield* makeDuplexSocketPair();
      let callbackCalled = false;

      const attackerFiber = yield* Effect.forkChild(
        Effect.exit(
          handshakeServerE2eeSocket(pair.serverRaw, {
            environmentId,
            identityPrivateKey32: mitmAttacker.privateKey,
            identityPublicKey32: mitmAttacker.publicKey,
            authenticateInBand: () =>
              Effect.succeed({ ok: true as const, value: "should-not-run" }),
          }),
        ),
      );

      const clientExit = yield* Effect.exit(
        wrapClientE2eeSocket(pair.clientRaw, {
          environmentId,
          expectedFingerprint: legitimateServer.fingerprint,
          authPayload: { authorization: "Bearer never-send-to-mitm" },
          onVerifiedFingerprint: () => {
            callbackCalled = true;
          },
        }),
      );
      yield* Fiber.join(attackerFiber);

      expect(callbackCalled).toBe(false);
      // Client sent ONLY clientHello (1 frame) — NEVER sent auth frame to MITM!
      expect(pair.clientToServerWire).toHaveLength(1);
      expect(Exit.isFailure(clientExit)).toBe(true);
      if (Exit.isFailure(clientExit)) {
        const err = Cause.squash(clientExit.cause) as E2eeSocketError;
        expect(err).toBeInstanceOf(E2eeSocketError);
        expect(err.reason).toBe("fingerprint_mismatch");
      }

      // Forged signature test
      const forgedPair = yield* makeDuplexSocketPair({
        interceptServerToClient: (frame) => {
          if (typeof frame === "string") {
            const parsed = JSON.parse(frame) as Record<string, unknown>;
            if (parsed["t"] === "e2ee_server_hello") {
              const sig = String(parsed["signature"]);
              const flipped = (sig.startsWith("A") ? "B" : "A") + sig.slice(1);
              return [JSON.stringify({ ...parsed, signature: flipped })];
            }
          }
          return [frame];
        },
      });

      const forgedServerFiber = yield* Effect.forkChild(
        Effect.exit(
          handshakeServerE2eeSocket(forgedPair.serverRaw, {
            environmentId,
            identityPrivateKey32: legitimateServer.privateKey,
            identityPublicKey32: legitimateServer.publicKey,
            authenticateInBand: () => Effect.succeed({ ok: true as const, value: "nope" }),
          }),
        ),
      );

      const forgedClientExit = yield* Effect.exit(
        wrapClientE2eeSocket(forgedPair.clientRaw, {
          environmentId,
          expectedFingerprint: legitimateServer.fingerprint,
          authPayload: { authorization: "Bearer never-send-to-forged" },
        }),
      );
      yield* Fiber.join(forgedServerFiber);

      expect(forgedPair.clientToServerWire).toHaveLength(1);
      expect(Exit.isFailure(forgedClientExit)).toBe(true);
      if (Exit.isFailure(forgedClientExit)) {
        const err = Cause.squash(forgedClientExit.cause) as E2eeSocketError;
        expect(err).toBeInstanceOf(E2eeSocketError);
        expect(err.reason).toBe("invalid_signature");
      }
    }),
  );

  it.effect("rejects plaintext frame injection during data phase and fails closed", () =>
    Effect.gen(function* () {
      const serverIdentity = generateEd25519Identity();
      const pair = yield* makeDuplexSocketPair();

      const serverFiber = yield* Effect.forkChild(
        handshakeServerE2eeSocket(pair.serverRaw, {
          environmentId,
          identityPrivateKey32: serverIdentity.privateKey,
          identityPublicKey32: serverIdentity.publicKey,
          authenticateInBand: () => Effect.succeed({ ok: true as const, value: "ok" }),
        }),
      );

      const clientSocket = yield* wrapClientE2eeSocket(pair.clientRaw, {
        environmentId,
        expectedFingerprint: serverIdentity.fingerprint,
        authPayload: { authorization: "Bearer ok" },
      });
      yield* Fiber.join(serverFiber);

      const clientReader = yield* clientSocket.reader;
      yield* pair.injectToClient(['{"_tag":"PlaintextInjection"}']);

      const pullExit = yield* Effect.exit(clientReader.pull);
      expectSocketReadE2eeError(pullExit, "plaintext_frame_rejected");
      expect(pair.clientClosed()).toBe(true);

      // Subsequent pulls remain failed closed
      const secondExit = yield* Effect.exit(clientReader.pull);
      expectSocketReadE2eeError(secondExit, "plaintext_frame_rejected");
    }).pipe(Effect.scoped),
  );

  it.effect("rejects tampered ciphertext during data phase and fails closed", () =>
    Effect.gen(function* () {
      const serverIdentity = generateEd25519Identity();
      let seenDataFrames = 0;
      const pair = yield* makeDuplexSocketPair({
        interceptServerToClient: (frame) => {
          if (frame instanceof Uint8Array) {
            seenDataFrames += 1;
            // Frame 1 is e2ee_auth_ok; tamper frame 2 (first data frame)
            if (seenDataFrames === 2) {
              const tampered = frame.slice();
              tampered[tampered.byteLength - 1] = tampered[tampered.byteLength - 1]! ^ 0x01;
              return [tampered];
            }
          }
          return [frame];
        },
      });

      const serverFiber = yield* Effect.forkChild(
        handshakeServerE2eeSocket(pair.serverRaw, {
          environmentId,
          identityPrivateKey32: serverIdentity.privateKey,
          identityPublicKey32: serverIdentity.publicKey,
          authenticateInBand: () => Effect.succeed({ ok: true as const, value: "ok" }),
        }),
      );

      const clientSocket = yield* wrapClientE2eeSocket(pair.clientRaw, {
        environmentId,
        expectedFingerprint: serverIdentity.fingerprint,
        authPayload: { authorization: "Bearer ok" },
      });
      const { socket: serverSocket } = yield* Fiber.join(serverFiber);

      const clientReader = yield* clientSocket.reader;
      const serverWriter = yield* serverSocket.writer;

      yield* serverWriter.write("authentic-but-tampered-in-flight");
      const pullExit = yield* Effect.exit(clientReader.pull);
      expectSocketReadE2eeError(pullExit, "decryption_failed");
      expect(pair.clientClosed()).toBe(true);
    }).pipe(Effect.scoped),
  );

  it.effect("rejects replayed encrypted frames during data phase and fails closed", () =>
    Effect.gen(function* () {
      const serverIdentity = generateEd25519Identity();
      const pair = yield* makeDuplexSocketPair();

      const serverFiber = yield* Effect.forkChild(
        handshakeServerE2eeSocket(pair.serverRaw, {
          environmentId,
          identityPrivateKey32: serverIdentity.privateKey,
          identityPublicKey32: serverIdentity.publicKey,
          authenticateInBand: () => Effect.succeed({ ok: true as const, value: "ok" }),
        }),
      );

      const clientSocket = yield* wrapClientE2eeSocket(pair.clientRaw, {
        environmentId,
        expectedFingerprint: serverIdentity.fingerprint,
        authPayload: { authorization: "Bearer ok" },
      });
      const { socket: serverSocket } = yield* Fiber.join(serverFiber);

      const clientWriter = yield* clientSocket.writer;
      const serverReader = yield* serverSocket.reader;

      yield* clientWriter.write("once-only-command");
      expect(yield* serverReader.pull).toEqual(["once-only-command"]);

      // Capture the exact encrypted envelope from wire and replay it to server
      const capturedEnvelope = pair.clientToServerWire.at(-1);
      expect(capturedEnvelope).toBeInstanceOf(Uint8Array);
      yield* pair.injectToServer([(capturedEnvelope as Uint8Array).slice()]);

      const replayExit = yield* Effect.exit(serverReader.pull);
      expectSocketReadE2eeError(replayExit, "replay_detected");
      expect(pair.serverClosed()).toBe(true);
    }).pipe(Effect.scoped),
  );

  it.effect("rejects unexpected frame flags (such as E2EE_FLAG_AUTH) during data phase", () =>
    Effect.gen(function* () {
      const serverIdentity = generateEd25519Identity();
      const s2cQueue = yield* Queue.unbounded<PipeItem>();
      const c2sQueue = yield* Queue.unbounded<PipeItem>();

      const clientRaw = Socket.make({
        reader: Effect.succeed({
          upgrade: Socket.SocketUpgradeError.unsupported,
          pull: Queue.take(s2cQueue).pipe(
            Effect.flatMap((item) =>
              item.kind === "close"
                ? Effect.fail(
                    new Socket.SocketError({
                      reason: new Socket.SocketCloseError({ code: item.code }),
                    }),
                  )
                : Effect.succeed(item.batch),
            ),
          ),
        }),
        writer: Effect.succeed({
          write: (chunk) =>
            Socket.isCloseEvent(chunk)
              ? Queue.offer(c2sQueue, { kind: "close", code: chunk.code }).pipe(Effect.asVoid)
              : Queue.offer(c2sQueue, { kind: "frames", batch: [chunk] }).pipe(Effect.asVoid),
          writeAll: (chunks) =>
            Queue.offer(c2sQueue, { kind: "frames", batch: chunks }).pipe(Effect.asVoid),
        }),
      });

      const serverFiber = yield* Effect.forkChild(
        Effect.gen(function* () {
          const helloItem = yield* Queue.take(c2sQueue);
          if (helloItem.kind !== "frames" || typeof helloItem.batch[0] !== "string") {
            throw new Error("Expected clientHello");
          }
          const clientHello = JSON.parse(helloItem.batch[0]) as E2eeClientHello;
          const { serverHello, session } = respondToE2eeHandshake({
            clientHello,
            identityPrivateKey32: serverIdentity.privateKey,
            identityPublicKey32: serverIdentity.publicKey,
            environmentId,
          });
          yield* Queue.offer(s2cQueue, { kind: "frames", batch: [JSON.stringify(serverHello)] });

          const authItem = yield* Queue.take(c2sQueue);
          if (authItem.kind !== "frames" || !(authItem.batch[0] instanceof Uint8Array)) {
            throw new Error("Expected encrypted auth frame");
          }
          session.decrypt(authItem.batch[0]);

          yield* Queue.offer(s2cQueue, {
            kind: "frames",
            batch: [
              session.encrypt(
                new TextEncoder().encode(JSON.stringify({ t: "e2ee_auth_ok" })),
                E2EE_FLAG_AUTH,
              ),
            ],
          });

          // Send an auth-flagged frame during data phase -> must fail closed!
          yield* Queue.offer(s2cQueue, {
            kind: "frames",
            batch: [session.encrypt(new TextEncoder().encode("late-auth"), E2EE_FLAG_AUTH)],
          });
        }),
      );

      const clientSocket = yield* wrapClientE2eeSocket(clientRaw, {
        environmentId,
        expectedFingerprint: serverIdentity.fingerprint,
        authPayload: { authorization: "Bearer ok" },
      });
      yield* Fiber.join(serverFiber);

      const clientReader = yield* clientSocket.reader;
      const pullExit = yield* Effect.exit(clientReader.pull);
      expectSocketReadE2eeError(pullExit, "unexpected_frame_flags");
    }).pipe(Effect.scoped),
  );
});
