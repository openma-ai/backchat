// oxlint-disable effecttsgo/node-builtin-import, effecttsgo/global-fetch, effecttsgo/global-fetch-in-effect -- Integration harness binds local Node HTTP/WS servers and exercises real fetch/WebSocket round-trips.
import * as NodeHttp from "node:http";
import type * as NodeNet from "node:net";
import * as NodeZlib from "node:zlib";
import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeHttpServer from "@effect/platform-node/NodeHttpServer";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as NodeWS from "@effect/platform-node/NodeWS";
import {
  AuthAccessReadScope,
  AuthAccessWriteScope,
  AuthStandardClientScopes,
  type ExecutionEnvironmentDescriptor,
} from "@t3tools/contracts";
import {
  appendE2eeFingerprintToUrl,
  createE2eeIdentityBundle,
  generateEd25519Identity,
  sealE2eeHttpRequest,
  unsealE2eeHttpResponse,
  verifyE2eeIdentityBundle,
} from "@t3tools/shared/e2eeChannel";
import {
  handshakeServerE2eeSocket,
  SOCKET_E2EE_QUERY_PARAM,
  wrapClientE2eeSocket,
  type E2eeInBandAuthResult,
} from "@t3tools/shared/e2eeSocket";
import { afterEach, describe, expect, it } from "@effect/vitest";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Socket from "effect/socket/Socket";
import {
  FetchHttpClient,
  HttpRouter,
  HttpServer,
  HttpServerRequest,
  HttpServerResponse,
} from "effect/http";

import {
  makeInMemoryE2eePinStore,
  parsePairingUrlE2eeFingerprint,
  verifyAndPinDescriptorE2eeIdentity,
} from "../../../../packages/client-runtime/src/connection/e2eePinStore.ts";
import {
  clearVerifiedE2eeHttpPeers,
  E2EE_HTTP_ENVELOPE_PATH,
  registerVerifiedE2eeHttpPeer,
  wrapFetchWithE2eeHttp,
} from "../../../../packages/client-runtime/src/rpc/e2eeHttpFetch.ts";

import { makeDpopKey } from "../auth/dpop.testkit.ts";
import * as EnvironmentAuth from "../auth/EnvironmentAuth.ts";
import * as ServerSecretStore from "../auth/ServerSecretStore.ts";
import * as ServerConfig from "../config.ts";
import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import * as SqlitePersistence from "../persistence/Sqlite.ts";
import * as ManagedPolicy from "../policy/ManagedPolicy.ts";
import * as ServerSettings from "../serverSettings.ts";
import { getOrCreateBackchatE2eeIdentity } from "./BackchatE2eeIdentity.ts";
import { BackchatTunnelClient } from "./BackchatTunnelClient.ts";
import {
  decodeBinaryFrame,
  decodeWsTextBatch,
  encodeBinaryFrame,
  FRAME_HTTP_REQ_BODY,
  FRAME_HTTP_RES_BODY,
  FRAME_WS_BIN,
  FRAME_WS_TXT,
  FRAME_WS_TXT_BATCH,
  parseControlMessage,
  type TunnelControlMessage,
  type TunnelHeaderEntry,
} from "./BackchatTunnelProtocol.ts";
import { readPersistedTunnelConfig, writePersistedTunnelConfig } from "./BackchatTunnelState.ts";
import * as BackchatTunnelHttp from "./http.ts";

const makeTestHttpRoutes = Layer.mergeAll(
  HttpRouter.add(
    "GET",
    "/.well-known/t3/environment",
    Effect.gen(function* () {
      const envService = yield* ServerEnvironment.ServerEnvironment;
      const descriptor = yield* envService.getDescriptor;
      return HttpServerResponse.jsonUnsafe(descriptor);
    }),
  ),
  HttpRouter.add(
    "GET",
    "/ws",
    Effect.gen(function* () {
      const request = yield* HttpServerRequest.HttpServerRequest;
      const auth = yield* EnvironmentAuth.EnvironmentAuth;
      const envService = yield* ServerEnvironment.ServerEnvironment;
      const config = yield* ServerConfig.ServerConfig;
      const environmentId = yield* envService.getEnvironmentId;
      const identity = getOrCreateBackchatE2eeIdentity(config.stateDir);
      const rawSocket = yield* request.upgrade;
      const handshakeResult = yield* handshakeServerE2eeSocket(rawSocket, {
        environmentId,
        identityPrivateKey32: identity.privateKey,
        identityPublicKey32: identity.publicKey,
        authenticateInBand: (payload) =>
          auth
            .authenticateInBandWebSocket({
              request,
              authorization: payload.authorization,
              dpop: payload.dpop,
            })
            .pipe(
              Effect.map((session): E2eeInBandAuthResult<EnvironmentAuth.AuthenticatedSession> => ({
                ok: true,
                value: session,
              })),
              Effect.catchIf(EnvironmentAuth.isServerAuthCredentialError, (error) => {
                const dpopFailureReason = EnvironmentAuth.serverAuthDpopFailureReason(error);
                const credentialFailureReason =
                  EnvironmentAuth.serverAuthCredentialFailureReason(error);
                return Effect.succeed<E2eeInBandAuthResult<EnvironmentAuth.AuthenticatedSession>>({
                  ok: false,
                  status: 401,
                  code: EnvironmentAuth.serverAuthCredentialReason(error),
                  message: error.message,
                  ...(dpopFailureReason === undefined ? {} : { dpopFailureReason }),
                  ...(credentialFailureReason === undefined ? {} : { credentialFailureReason }),
                });
              }),
              Effect.catchIf(EnvironmentAuth.isServerAuthInternalError, () =>
                Effect.succeed<E2eeInBandAuthResult<EnvironmentAuth.AuthenticatedSession>>({
                  ok: false,
                  status: 500,
                  code: "internal_error",
                  message: "Internal authentication error.",
                }),
              ),
            ),
      }).pipe(Effect.result);

      if (handshakeResult._tag === "Failure") {
        return HttpServerResponse.empty();
      }

      const { socket: e2eeSocket, authResult: session } = handshakeResult.success;
      yield* Effect.scoped(
        Effect.gen(function* () {
          const reader = yield* e2eeSocket.reader;
          const writer = yield* e2eeSocket.writer;
          while (true) {
            const pulled = yield* reader.pull.pipe(Effect.result);
            if (pulled._tag === "Failure") {
              break;
            }
            for (const item of pulled.success) {
              const text = typeof item === "string" ? item : new TextDecoder().decode(item);
              yield* writer.write(
                JSON.stringify({
                  echo: text,
                  method: session.method,
                  sessionId: session.sessionId,
                  host: request.headers.host ?? null,
                  proto: request.headers["x-forwarded-proto"] ?? null,
                }),
              );
            }
          }
        }),
      ).pipe(Effect.ignore);
      return HttpServerResponse.empty();
    }),
  ),
  HttpRouter.add(
    "GET",
    "/api/test/protected",
    Effect.gen(function* () {
      const request = yield* HttpServerRequest.HttpServerRequest;
      const auth = yield* EnvironmentAuth.EnvironmentAuth;
      const session = yield* auth.authenticateHttpRequest(request).pipe(Effect.result);
      if (session._tag === "Failure") {
        return HttpServerResponse.jsonUnsafe(
          { error: "unauthorized", tag: session.failure._tag },
          { status: 401 },
        );
      }
      return HttpServerResponse.jsonUnsafe({
        ok: true,
        sessionId: session.success.sessionId,
        method: session.success.method,
        host: request.headers.host ?? null,
        proto: request.headers["x-forwarded-proto"] ?? null,
      });
    }),
  ),
  HttpRouter.add(
    "POST",
    "/api/test/echo",
    Effect.gen(function* () {
      const request = yield* HttpServerRequest.HttpServerRequest;
      const auth = yield* EnvironmentAuth.EnvironmentAuth;
      const session = yield* auth.authenticateHttpRequest(request).pipe(Effect.result);
      if (session._tag === "Failure") {
        return HttpServerResponse.jsonUnsafe({ error: "unauthorized" }, { status: 401 });
      }
      const body = yield* request.text.pipe(Effect.orElseSucceed(() => ""));
      return HttpServerResponse.jsonUnsafe(
        {
          echoed: body,
          contentType: request.headers["content-type"] ?? null,
          sessionId: session.success.sessionId,
        },
        { status: 201, headers: { "x-inner-marker": "sealed-ok" } },
      );
    }),
  ),
  HttpRouter.add(
    "GET",
    "/api/test/boom",
    Effect.succeed(
      HttpServerResponse.jsonUnsafe(
        { error: "inner_boom" },
        { status: 500, headers: { "x-boom": "yes" } },
      ),
    ),
  ),
);

const buildTestServer = Effect.gen(function* () {
  const baseLayer = Layer.mergeAll(
    Layer.fresh(SqlitePersistence.layerMemory),
    ManagedPolicy.layerTest(),
  ).pipe(
    Layer.provideMerge(
      Layer.fresh(ServerConfig.layerTest(process.cwd(), { prefix: "t3-e2ee-http-test-" })),
    ),
    Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer, FetchHttpClient.layer)),
  );

  const coreLayer = ServerSettings.layer.pipe(
    Layer.provideMerge(ServerSecretStore.layer),
    Layer.provideMerge(baseLayer),
  );

  const envAndAuthLayer = EnvironmentAuth.layer.pipe(
    Layer.provideMerge(ServerEnvironment.layer),
    Layer.provideMerge(coreLayer),
  );

  const httpServerLayer = NodeHttpServer.layer(NodeHttp.createServer, {
    host: "127.0.0.1",
    port: 0,
  });

  const fullLayer = HttpRouter.serve(Layer.mergeAll(BackchatTunnelHttp.layer, makeTestHttpRoutes), {
    disableListenLog: true,
  }).pipe(Layer.provideMerge(httpServerLayer), Layer.provideMerge(envAndAuthLayer));

  const context = yield* Layer.build(fullLayer);
  const server = Context.get(context, HttpServer.HttpServer);
  const config = Context.get(context, ServerConfig.ServerConfig);
  const envService = Context.get(context, ServerEnvironment.ServerEnvironment);
  const auth = Context.get(context, EnvironmentAuth.EnvironmentAuth);
  const descriptor = yield* envService.getDescriptor;
  const httpOrigin = HttpServer.formatAddress(server.address);
  const identity = getOrCreateBackchatE2eeIdentity(config.stateDir);

  return {
    httpOrigin,
    stateDir: config.stateDir,
    environmentId: descriptor.environmentId,
    descriptor,
    identity,
    auth,
  };
});

interface BlindRelayHttpRecord {
  readonly method: string;
  readonly path: string;
  readonly headers: ReadonlyArray<TunnelHeaderEntry>;
  readonly requestBody: Uint8Array;
  responseStatus: number;
  responseHeaders: ReadonlyArray<TunnelHeaderEntry>;
  responseBody: Uint8Array;
}

interface BlindRelayWsFrameRecord {
  readonly direction: "c2s" | "s2c";
  readonly isBinary: boolean;
  readonly bytes: Uint8Array;
  readonly text?: string;
  readonly tunnelCompressed?: boolean;
}

interface BlindRelayWsRecord {
  readonly path: string;
  readonly headers: ReadonlyArray<TunnelHeaderEntry>;
  rejectedStatus?: number;
  rejectedMessage?: string;
  readonly frames: Array<BlindRelayWsFrameRecord>;
}

function rawWsDataToUint8Array(data: NodeWS.RawData): Uint8Array {
  if (Buffer.isBuffer(data)) {
    return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
  }
  if (Array.isArray(data)) {
    const joined = Buffer.concat(data);
    return new Uint8Array(joined.buffer, joined.byteOffset, joined.byteLength);
  }
  return new Uint8Array(data);
}

function collectNodeHeaders(rawHeaders: ReadonlyArray<string>): Array<TunnelHeaderEntry> {
  const out: Array<TunnelHeaderEntry> = [];
  for (let i = 0; i + 1 < rawHeaders.length; i += 2) {
    const name = rawHeaders[i]?.toLowerCase() ?? "";
    const value = rawHeaders[i + 1] ?? "";
    if (name.length > 0) {
      out.push([name, value]);
    }
  }
  return out;
}

async function createBlindRelaySpy() {
  const observedHttp: Array<BlindRelayHttpRecord> = [];
  const observedWs: Array<BlindRelayWsRecord> = [];

  const tunnelWss = new NodeWS.WebSocketServer({ noServer: true });
  const publicWss = new NodeWS.WebSocketServer({ noServer: true });
  let tunnelSocket: NodeWS.WebSocket | null = null;
  let resolveTunnelReady!: () => void;
  const tunnelReady = new Promise<void>((resolve) => {
    resolveTunnelReady = resolve;
  });

  let nextStreamId = 1;
  const pendingHttp = new Map<
    number,
    {
      readonly res: NodeHttp.ServerResponse;
      readonly record: BlindRelayHttpRecord;
      readonly chunks: Array<Uint8Array>;
      headersSent: boolean;
      finished: boolean;
    }
  >();
  const pendingWs = new Map<
    number,
    {
      readonly req: NodeHttp.IncomingMessage;
      readonly socket: NodeNet.Socket;
      readonly head: Buffer;
      readonly record: BlindRelayWsRecord;
      clientWs: NodeWS.WebSocket | null;
      closed: boolean;
    }
  >();

  const sendTunnelControl = (msg: TunnelControlMessage) => {
    if (tunnelSocket && tunnelSocket.readyState === NodeWS.WebSocket.OPEN) {
      tunnelSocket.send(JSON.stringify(msg));
    }
  };

  const sendTunnelBinary = (frameType: number, streamId: number, payload: Uint8Array) => {
    if (tunnelSocket && tunnelSocket.readyState === NodeWS.WebSocket.OPEN) {
      tunnelSocket.send(encodeBinaryFrame(frameType, streamId, payload), { binary: true });
    }
  };

  const server = NodeHttp.createServer((req, res) => {
    const streamId = nextStreamId++;
    const method = (req.method ?? "GET").toUpperCase();
    const path = req.url ?? "/";
    const headers = collectNodeHeaders(req.rawHeaders);
    const bodyChunks: Array<Buffer> = [];

    req.on("data", (chunk: Buffer) => {
      bodyChunks.push(chunk);
    });
    req.on("end", () => {
      const joined = Buffer.concat(bodyChunks);
      const requestBody = new Uint8Array(joined.buffer, joined.byteOffset, joined.byteLength);
      const record: BlindRelayHttpRecord = {
        method,
        path,
        headers,
        requestBody,
        responseStatus: 0,
        responseHeaders: [],
        responseBody: new Uint8Array(0),
      };
      observedHttp.push(record);
      pendingHttp.set(streamId, {
        res,
        record,
        chunks: [],
        headersSent: false,
        finished: false,
      });

      const hasBody = requestBody.byteLength > 0;
      sendTunnelControl({
        t: "http_req",
        id: streamId,
        method,
        path,
        headers,
        hasBody,
      });
      if (hasBody) {
        sendTunnelBinary(FRAME_HTTP_REQ_BODY, streamId, requestBody);
        sendTunnelControl({ t: "http_req_end", id: streamId });
      }
    });
  });

  server.on("upgrade", (req, socket, head) => {
    const netSocket = socket as NodeNet.Socket;
    const path = req.url ?? "/";
    if (path === "/api/v1/stream" || path === "/api/tunnel/connect") {
      tunnelWss.handleUpgrade(req, netSocket, head, (ws) => {
        tunnelSocket = ws;
        ws.on("message", (raw, isBinary) => {
          if (!isBinary) {
            const parsed = parseControlMessage(raw.toString("utf8"));
            if (!parsed) return;
            switch (parsed.t) {
              case "ping": {
                sendTunnelControl(
                  parsed.ts !== undefined ? { t: "pong", ts: parsed.ts } : { t: "pong" },
                );
                return;
              }
              case "http_res": {
                const entry = pendingHttp.get(parsed.id);
                if (!entry || entry.finished) return;
                entry.record.responseStatus = parsed.status;
                entry.record.responseHeaders = parsed.headers;
                entry.headersSent = true;
                entry.res.statusCode = parsed.status;
                for (const [k, v] of parsed.headers) {
                  if (k === "content-length" || k === "transfer-encoding") continue;
                  const existing = entry.res.getHeader(k);
                  if (existing === undefined) {
                    entry.res.setHeader(k, v);
                  } else if (Array.isArray(existing)) {
                    entry.res.setHeader(k, [...existing, v]);
                  } else {
                    entry.res.setHeader(k, [String(existing), v]);
                  }
                }
                if (!parsed.hasBody) {
                  entry.finished = true;
                  pendingHttp.delete(parsed.id);
                  entry.res.end();
                }
                return;
              }
              case "http_res_end": {
                const entry = pendingHttp.get(parsed.id);
                if (!entry || entry.finished) return;
                entry.finished = true;
                pendingHttp.delete(parsed.id);
                const full = Buffer.concat(entry.chunks.map((c) => Buffer.from(c)));
                entry.record.responseBody = new Uint8Array(
                  full.buffer,
                  full.byteOffset,
                  full.byteLength,
                );
                entry.res.end(full);
                return;
              }
              case "http_err": {
                const entry = pendingHttp.get(parsed.id);
                if (!entry || entry.finished) return;
                entry.finished = true;
                pendingHttp.delete(parsed.id);
                const status = parsed.status ?? 502;
                const body = Buffer.from(parsed.message, "utf8");
                entry.record.responseStatus = status;
                entry.record.responseBody = new Uint8Array(
                  body.buffer,
                  body.byteOffset,
                  body.byteLength,
                );
                if (!entry.headersSent) {
                  entry.res.statusCode = status;
                  entry.res.setHeader("content-type", "text/plain; charset=utf-8");
                }
                entry.res.end(body);
                return;
              }
              case "ws_opened": {
                const entry = pendingWs.get(parsed.id);
                if (!entry || entry.closed) return;
                publicWss.handleUpgrade(entry.req, entry.socket, entry.head, (clientWs) => {
                  entry.clientWs = clientWs;
                  clientWs.on("message", (clientRaw, clientIsBinary) => {
                    const bytes = rawWsDataToUint8Array(clientRaw);
                    if (clientIsBinary) {
                      entry.record.frames.push({
                        direction: "c2s",
                        isBinary: true,
                        bytes: bytes.slice(),
                      });
                      sendTunnelBinary(FRAME_WS_BIN, parsed.id, bytes);
                    } else {
                      const text = Buffer.from(bytes).toString("utf8");
                      entry.record.frames.push({
                        direction: "c2s",
                        isBinary: false,
                        bytes: bytes.slice(),
                        text,
                      });
                      sendTunnelControl({ t: "ws_txt", id: parsed.id, data: text });
                    }
                  });
                  clientWs.on("close", (code, reasonBuf) => {
                    if (entry.closed) return;
                    entry.closed = true;
                    pendingWs.delete(parsed.id);
                    sendTunnelControl({
                      t: "ws_close",
                      id: parsed.id,
                      code,
                      reason: reasonBuf.toString("utf8"),
                    });
                  });
                });
                return;
              }
              case "ws_reject": {
                const entry = pendingWs.get(parsed.id);
                if (!entry || entry.closed) return;
                entry.closed = true;
                pendingWs.delete(parsed.id);
                entry.record.rejectedStatus = parsed.status;
                entry.record.rejectedMessage = parsed.message ?? "";
                const body = parsed.message ?? "rejected";
                entry.socket.write(
                  [
                    `HTTP/1.1 ${parsed.status} Rejected`,
                    "Content-Type: text/plain; charset=utf-8",
                    `Content-Length: ${Buffer.byteLength(body, "utf8")}`,
                    "Connection: close",
                    "",
                    body,
                  ].join("\r\n"),
                );
                entry.socket.end();
                return;
              }
              case "ws_close": {
                const entry = pendingWs.get(parsed.id);
                if (!entry || entry.closed) return;
                entry.closed = true;
                pendingWs.delete(parsed.id);
                if (entry.clientWs && entry.clientWs.readyState === NodeWS.WebSocket.OPEN) {
                  entry.clientWs.close(parsed.code, parsed.reason);
                } else {
                  entry.socket.destroy();
                }
                return;
              }
              default:
                return;
            }
          }

          const frameBytes = rawWsDataToUint8Array(raw);
          const decoded = decodeBinaryFrame(frameBytes);
          if (!decoded) return;
          const payload = decoded.compressed
            ? new Uint8Array(NodeZlib.inflateRawSync(decoded.payload))
            : decoded.payload;

          if (decoded.frameType === FRAME_HTTP_RES_BODY) {
            const entry = pendingHttp.get(decoded.streamId);
            if (entry && !entry.finished) {
              entry.chunks.push(payload.slice());
            }
            return;
          }

          const wsEntry = pendingWs.get(decoded.streamId);
          if (!wsEntry || wsEntry.closed || !wsEntry.clientWs) return;
          if (wsEntry.clientWs.readyState !== NodeWS.WebSocket.OPEN) return;

          if (decoded.frameType === FRAME_WS_TXT) {
            const text = Buffer.from(payload).toString("utf8");
            wsEntry.record.frames.push({
              direction: "s2c",
              isBinary: false,
              bytes: payload.slice(),
              text,
              tunnelCompressed: decoded.compressed,
            });
            wsEntry.clientWs.send(text);
          } else if (decoded.frameType === FRAME_WS_TXT_BATCH) {
            const textChunks = decodeWsTextBatch(payload);
            if (textChunks) {
              for (const textBytes of textChunks) {
                const text = Buffer.from(textBytes).toString("utf8");
                wsEntry.record.frames.push({
                  direction: "s2c",
                  isBinary: false,
                  bytes: textBytes.slice(),
                  text,
                  tunnelCompressed: decoded.compressed,
                });
                wsEntry.clientWs.send(text);
              }
            }
          } else if (decoded.frameType === FRAME_WS_BIN) {
            wsEntry.record.frames.push({
              direction: "s2c",
              isBinary: true,
              bytes: payload.slice(),
              tunnelCompressed: decoded.compressed,
            });
            wsEntry.clientWs.send(payload, { binary: true });
          }
        });
        resolveTunnelReady();
      });
      return;
    }

    const streamId = nextStreamId++;
    const headers = collectNodeHeaders(req.rawHeaders);
    const record: BlindRelayWsRecord = {
      path,
      headers,
      frames: [],
    };
    observedWs.push(record);
    pendingWs.set(streamId, {
      req,
      socket: netSocket,
      head,
      record,
      clientWs: null,
      closed: false,
    });
    const protocolHeader = req.headers["sec-websocket-protocol"];
    const protocols =
      typeof protocolHeader === "string"
        ? protocolHeader
            .split(",")
            .map((part) => part.trim())
            .filter(Boolean)
        : undefined;
    sendTunnelControl({
      t: "ws_open",
      id: streamId,
      path,
      headers,
      ...(protocols && protocols.length > 0 ? { protocols } : {}),
    });
  });

  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const port = (server.address() as NodeNet.AddressInfo).port;

  return {
    port,
    relayUrl: `http://127.0.0.1:${port}`,
    tunnelReady,
    observedHttp,
    observedWs,
    close: async () => {
      for (const entry of pendingWs.values()) {
        entry.closed = true;
        entry.clientWs?.terminate();
        entry.socket.destroy();
      }
      pendingWs.clear();
      pendingHttp.clear();
      tunnelSocket?.terminate();
      tunnelWss.close();
      publicWss.close();
      server.closeAllConnections();
      await new Promise<void>((resolve) => server.close(() => resolve()));
    },
  };
}

describe("Zero-Knowledge E2EE Sealed HTTP & Policy Routes", () => {
  afterEach(() => {
    clearVerifiedE2eeHttpPeers();
  });
  it.live(
    "round-trips 0-RTT sealed HTTP requests (Bearer + DPoP), forwards inner 4xx/5xx, and rejects replays/tampering/recursion/oversize",
    () =>
      Effect.gen(function* () {
        const env = yield* buildTestServer;
        expect(env.descriptor.capabilities.httpE2ee).toBe(true);
        expect(env.descriptor.capabilities.wsE2ee).toBe(true);
        expect(env.descriptor.e2eeIdentity).toBeDefined();

        const verifiedBundle = verifyE2eeIdentityBundle({
          bundle: env.descriptor.e2eeIdentity!,
          environmentId: env.environmentId,
          expectedFingerprint: env.identity.fingerprint,
        });

        const bearer = yield* env.auth.issueSession({
          scopes: AuthStandardClientScopes,
          label: "e2ee-http-bearer",
        });

        const pairing = yield* env.auth.createPairingLink({
          scopes: AuthStandardClientScopes,
          label: "e2ee-http-dpop",
        });
        const dpopKey = makeDpopKey();
        const dpopToken = yield* env.auth.exchangeBootstrapCredentialForAccessToken(
          pairing.credential,
          undefined,
          { label: "e2ee-dpop-client", deviceType: "desktop" },
          { proofKeyThumbprint: dpopKey.thumbprint },
        );

        // 1. Authenticated POST with Bearer inside sealed envelope
        const postBodyText = JSON.stringify({ secret: "zero-knowledge-payload" });
        const sealedPost = sealE2eeHttpRequest({
          serverHttpX25519Pub32: verifiedBundle.httpX25519Pub,
          environmentId: env.environmentId,
          request: {
            method: "POST",
            path: "/api/test/echo",
            headers: [
              ["authorization", `Bearer ${bearer.token}`],
              ["content-type", "application/json"],
            ],
            bodyBase64: Buffer.from(postBodyText, "utf8").toString("base64"),
          },
        });
        const postRes = yield* Effect.promise(() =>
          fetch(`${env.httpOrigin}/api/tunnel/e2ee/http`, {
            method: "POST",
            headers: { "content-type": "application/octet-stream" },
            body: sealedPost.envelope,
          }),
        );
        expect(postRes.status).toBe(200);
        expect(postRes.headers.get("content-type")).toContain("application/octet-stream");
        const postResBytes = new Uint8Array(yield* Effect.promise(() => postRes.arrayBuffer()));
        const unsealedPost = unsealE2eeHttpResponse({
          envelope: postResBytes,
          resKey: sealedPost.resKey,
          resNonce: sealedPost.resNonce,
          expectedRequestNonce: sealedPost.requestNonce,
        });
        expect(unsealedPost.status).toBe(201);
        expect(
          unsealedPost.headers.some(([k, v]) => k === "x-inner-marker" && v === "sealed-ok"),
        ).toBe(true);
        const parsedEcho = JSON.parse(
          Buffer.from(unsealedPost.bodyBase64 ?? "", "base64").toString("utf8"),
        ) as { echoed: string; sessionId: string };
        expect(parsedEcho.echoed).toBe(postBodyText);
        expect(parsedEcho.sessionId).toBe(bearer.sessionId);

        // 2. Replay of the exact same sealed HTTP envelope is rejected with 409 replay_detected
        const replayRes = yield* Effect.promise(() =>
          fetch(`${env.httpOrigin}/api/tunnel/e2ee/http`, {
            method: "POST",
            headers: { "content-type": "application/octet-stream" },
            body: sealedPost.envelope,
          }),
        );
        expect(replayRes.status).toBe(409);
        const replayJson = (yield* Effect.promise(() => replayRes.json())) as { error: string };
        expect(replayJson.error).toBe("replay_detected");

        // 3. Authenticated GET with DPoP + preserved outer X-Forwarded-Proto & Host
        const nowSec = Math.floor((yield* DateTime.now).epochMilliseconds / 1_000);
        const publicOrigin = `https://${new URL(env.httpOrigin).host}`;
        const dpopProof = dpopKey.sign({
          method: "GET",
          url: `${publicOrigin}/api/test/protected`,
          token: dpopToken.access_token,
          iat: nowSec,
        });
        const sealedDpop = sealE2eeHttpRequest({
          serverHttpX25519Pub32: verifiedBundle.httpX25519Pub,
          environmentId: env.environmentId,
          request: {
            method: "GET",
            path: "/api/test/protected",
            headers: [
              ["authorization", `DPoP ${dpopToken.access_token}`],
              ["dpop", dpopProof],
            ],
          },
        });
        const dpopRes = yield* Effect.promise(() =>
          fetch(`${env.httpOrigin}/api/tunnel/e2ee/http`, {
            method: "POST",
            headers: {
              "content-type": "application/octet-stream",
              "x-forwarded-proto": "https",
            },
            body: sealedDpop.envelope,
          }),
        );
        expect(dpopRes.status).toBe(200);
        const unsealedDpop = unsealE2eeHttpResponse({
          envelope: new Uint8Array(yield* Effect.promise(() => dpopRes.arrayBuffer())),
          resKey: sealedDpop.resKey,
          resNonce: sealedDpop.resNonce,
          expectedRequestNonce: sealedDpop.requestNonce,
        });
        expect(unsealedDpop.status).toBe(200);
        const parsedDpop = JSON.parse(
          Buffer.from(unsealedDpop.bodyBase64 ?? "", "base64").toString("utf8"),
        ) as { ok: boolean; method: string; proto: string };
        expect(parsedDpop.ok).toBe(true);
        expect(parsedDpop.method).toBe("dpop-access-token");
        expect(parsedDpop.proto).toBe("https");

        // 4. Inner 401 and 500 responses return outer HTTP 200 application/octet-stream with sealed inner status
        for (const [path, expectedInnerStatus] of [
          ["/api/test/protected", 401],
          ["/api/test/boom", 500],
        ] as const) {
          const sealedReq = sealE2eeHttpRequest({
            serverHttpX25519Pub32: verifiedBundle.httpX25519Pub,
            environmentId: env.environmentId,
            request: { method: "GET", path, headers: [] },
          });
          const outerRes = yield* Effect.promise(() =>
            fetch(`${env.httpOrigin}/api/tunnel/e2ee/http`, {
              method: "POST",
              headers: { "content-type": "application/octet-stream" },
              body: sealedReq.envelope,
            }),
          );
          expect(outerRes.status).toBe(200);
          const unsealed = unsealE2eeHttpResponse({
            envelope: new Uint8Array(yield* Effect.promise(() => outerRes.arrayBuffer())),
            resKey: sealedReq.resKey,
            resNonce: sealedReq.resNonce,
            expectedRequestNonce: sealedReq.requestNonce,
          });
          expect(unsealed.status).toBe(expectedInnerStatus);
        }

        // 5. Tampered envelope is rejected with 400
        const tampered = sealedPost.envelope.slice();
        tampered[tampered.byteLength - 1] = tampered[tampered.byteLength - 1]! ^ 0xff;
        const tamperedRes = yield* Effect.promise(() =>
          fetch(`${env.httpOrigin}/api/tunnel/e2ee/http`, {
            method: "POST",
            headers: { "content-type": "application/octet-stream" },
            body: tampered,
          }),
        );
        expect(tamperedRes.status).toBe(400);

        // 6. Recursive /api/tunnel/e2ee/http and traversal paths are rejected
        for (const [badPath, expectedStatus] of [
          ["/api/tunnel/e2ee/http", 403],
          ["/api/tunnel/e2ee/http?x=1", 403],
          ["/api/tunnel/../tunnel/e2ee/http", 400],
          ["//evil.example/api", 400],
        ] as const) {
          const sealedBad = sealE2eeHttpRequest({
            serverHttpX25519Pub32: verifiedBundle.httpX25519Pub,
            environmentId: env.environmentId,
            request: { method: "POST", path: badPath, headers: [] },
          });
          const badRes = yield* Effect.promise(() =>
            fetch(`${env.httpOrigin}/api/tunnel/e2ee/http`, {
              method: "POST",
              headers: { "content-type": "application/octet-stream" },
              body: sealedBad.envelope,
            }),
          );
          expect(badRes.status).toBe(expectedStatus);
        }

        // 7. Declared Content-Length > 16 MiB is rejected with 413
        const oversizeStatus = yield* Effect.promise(
          () =>
            new Promise<number>((resolve, reject) => {
              const url = new URL(`${env.httpOrigin}/api/tunnel/e2ee/http`);
              const req = NodeHttp.request(
                {
                  hostname: url.hostname,
                  port: Number(url.port),
                  path: url.pathname,
                  method: "POST",
                  headers: {
                    "content-type": "application/octet-stream",
                    "content-length": String(16 * 1024 * 1024 + 1),
                  },
                },
                (res) => {
                  res.resume();
                  resolve(res.statusCode ?? 0);
                },
              );
              req.on("error", reject);
              req.write(Buffer.alloc(64));
            }),
        );
        expect(oversizeStatus).toBe(413);
      }).pipe(Effect.scoped),
  );

  it.live(
    "exposes strictE2eeOnly & e2eeFingerprint in GET /api/tunnel/status and persists POST /api/tunnel/e2ee/policy",
    () =>
      Effect.gen(function* () {
        const env = yield* buildTestServer;
        const admin = yield* env.auth.issueSession({
          scopes: [AuthAccessReadScope, AuthAccessWriteScope],
          label: "tunnel-policy-admin",
        });
        const readOnly = yield* env.auth.issueSession({
          scopes: [AuthAccessReadScope],
          label: "tunnel-policy-reader",
        });

        // 1. Before tunnel is configured, POST /api/tunnel/e2ee/policy returns 503
        const unconfiguredPolicyRes = yield* Effect.promise(() =>
          fetch(`${env.httpOrigin}/api/tunnel/e2ee/policy`, {
            method: "POST",
            headers: {
              authorization: `Bearer ${admin.token}`,
              "content-type": "application/json",
            },
            body: JSON.stringify({ strictE2eeOnly: true }),
          }),
        );
        expect(unconfiguredPolicyRes.status).toBe(503);
        expect(
          (yield* Effect.promise(() => unconfiguredPolicyRes.json())) as { error: string },
        ).toEqual({ error: "tunnel_not_configured" });

        // 2. Insufficient scope returns 403
        const forbiddenRes = yield* Effect.promise(() =>
          fetch(`${env.httpOrigin}/api/tunnel/e2ee/policy`, {
            method: "POST",
            headers: {
              authorization: `Bearer ${readOnly.token}`,
              "content-type": "application/json",
            },
            body: JSON.stringify({ strictE2eeOnly: true }),
          }),
        );
        expect(forbiddenRes.status).toBe(403);

        // 3. Configure tunnel, check status, then toggle strictE2eeOnly live
        writePersistedTunnelConfig(env.stateDir, {
          relayUrl: "http://127.0.0.1:1",
          slug: "bc-policy-test",
          publicUrl: "https://bc-policy-test.openma.ai",
          nodeToken: "test-node-token",
          environmentId: env.environmentId,
          registeredAt: "2026-06-20T00:00:00.000Z",
        });

        const initialStatusRes = yield* Effect.promise(() =>
          fetch(`${env.httpOrigin}/api/tunnel/status`, {
            headers: { authorization: `Bearer ${admin.token}` },
          }),
        );
        expect(initialStatusRes.status).toBe(200);
        const initialStatus = (yield* Effect.promise(() => initialStatusRes.json())) as {
          strictE2eeOnly: boolean;
          e2eeFingerprint: string;
        };
        expect(initialStatus.strictE2eeOnly).toBe(false);
        expect(initialStatus.e2eeFingerprint).toBe(env.identity.fingerprint);

        const enableStrictRes = yield* Effect.promise(() =>
          fetch(`${env.httpOrigin}/api/tunnel/e2ee/policy`, {
            method: "POST",
            headers: {
              authorization: `Bearer ${admin.token}`,
              "content-type": "application/json",
            },
            body: JSON.stringify({ strictE2eeOnly: true }),
          }),
        );
        expect(enableStrictRes.status).toBe(200);
        expect(yield* Effect.promise(() => enableStrictRes.json())).toEqual({
          ok: true,
          strictE2eeOnly: true,
        });
        expect(readPersistedTunnelConfig(env.stateDir)?.strictE2eeOnly).toBe(true);

        const updatedStatusRes = yield* Effect.promise(() =>
          fetch(`${env.httpOrigin}/api/tunnel/status`, {
            headers: { authorization: `Bearer ${admin.token}` },
          }),
        );
        const updatedStatus = (yield* Effect.promise(() => updatedStatusRes.json())) as {
          strictE2eeOnly: boolean;
          e2eeFingerprint: string;
        };
        expect(updatedStatus.strictE2eeOnly).toBe(true);
        expect(updatedStatus.e2eeFingerprint).toBe(env.identity.fingerprint);
      }).pipe(Effect.scoped),
  );

  it.live(
    "proves cross-package zero-knowledge E2EE interop (client-runtime <-> blind Relay <-> strictE2eeOnly tunnel <-> real server)",
    () =>
      Effect.gen(function* () {
        const env = yield* buildTestServer;
        const localPort = Number(new URL(env.httpOrigin).port);
        const publicHost = "e2ee-interop.openma.ai";
        const publicOrigin = `https://${publicHost}`;

        const relay = yield* Effect.promise(() => createBlindRelaySpy());
        const tunnelClient = new BackchatTunnelClient({
          relayUrl: relay.relayUrl,
          slug: "e2ee-interop",
          publicUrl: publicOrigin,
          nodeToken: "bcn_e2ee_interop_token",
          environmentId: env.environmentId,
          localPort,
          dualLane: false,
          strictE2eeOnly: true,
          wsBatchFlushMs: 1,
        });

        // Base HTTP transport that sends requests for `publicOrigin` over real TCP to the blind Relay.
        const relayHttpTransport: typeof globalThis.fetch = (input, init) => {
          const rawUrl =
            typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
          const parsed = new URL(rawUrl);
          if (parsed.origin === publicOrigin) {
            const target = `${relay.relayUrl}${parsed.pathname}${parsed.search}`;
            return fetch(target, init);
          }
          return fetch(input, init);
        };

        const makeRelayWsConstructor = (
          extraHeaders?: Record<string, string>,
        ): Socket.WebSocketConstructor["Service"] => {
          return (url, protocols) => {
            const parsed = new URL(url);
            const target =
              parsed.host === publicHost
                ? `ws://127.0.0.1:${relay.port}${parsed.pathname}${parsed.search}`
                : url;
            const wsOptions = extraHeaders ? { headers: extraHeaders } : {};
            const ws =
              typeof protocols === "string" || Array.isArray(protocols)
                ? new NodeWS.WebSocket(
                    target,
                    Array.isArray(protocols) ? [...protocols] : protocols,
                    wsOptions,
                  )
                : new NodeWS.WebSocket(target, wsOptions);
            return ws as unknown as globalThis.WebSocket;
          };
        };

        try {
          tunnelClient.start();
          yield* Effect.promise(() => relay.tunnelReady);

          // 1. Discovery & Pinning: GET /.well-known/t3/environment succeeds through strictE2eeOnly tunnel
          const wrappedFetch = wrapFetchWithE2eeHttp(relayHttpTransport);
          const discoveryRes = yield* Effect.promise(() =>
            wrappedFetch(`${publicOrigin}/.well-known/t3/environment`),
          );
          expect(discoveryRes.status).toBe(200);
          const discoveredDescriptor = (yield* Effect.promise(() =>
            discoveryRes.json(),
          )) as ExecutionEnvironmentDescriptor;
          expect(discoveredDescriptor.environmentId).toBe(env.environmentId);
          expect(discoveredDescriptor.capabilities.httpE2ee).toBe(true);
          expect(discoveredDescriptor.capabilities.wsE2ee).toBe(true);
          expect(discoveredDescriptor.e2eeIdentity).toBeDefined();

          // 1a. Out-of-band #e2ee= pairing link pin succeeds
          const pairingUrl = appendE2eeFingerprintToUrl(
            `${publicOrigin}/pair?token=bootstrap-cred`,
            env.identity.fingerprint,
          );
          const pairingFp = parsePairingUrlE2eeFingerprint(pairingUrl);
          expect(pairingFp).toBe(env.identity.fingerprint);

          const pairingPinStore = makeInMemoryE2eePinStore();
          const verifiedPairing = yield* verifyAndPinDescriptorE2eeIdentity({
            environmentId: discoveredDescriptor.environmentId,
            descriptor: discoveredDescriptor,
            expectedPairingFingerprint: pairingFp!,
            pinStore: pairingPinStore,
            via: "relay",
          });
          expect(verifiedPairing?.fingerprint).toBe(env.identity.fingerprint);
          expect(
            Option.getOrUndefined(yield* pairingPinStore.get(discoveredDescriptor.environmentId))
              ?.source,
          ).toBe("pairing");

          // 1b. TOFU auto-upgrade pin succeeds on a fresh pin store
          const tofuPinStore = makeInMemoryE2eePinStore();
          const verifiedTofu = yield* verifyAndPinDescriptorE2eeIdentity({
            environmentId: discoveredDescriptor.environmentId,
            descriptor: discoveredDescriptor,
            pinStore: tofuPinStore,
            via: "relay",
          });
          expect(verifiedTofu?.fingerprint).toBe(env.identity.fingerprint);
          expect(
            Option.getOrUndefined(yield* tofuPinStore.get(discoveredDescriptor.environmentId))
              ?.source,
          ).toBe("tofu");

          // Register verified peer in client-runtime's origin registry for automatic 0-RTT HTTP sealing
          registerVerifiedE2eeHttpPeer({
            httpBaseUrl: publicOrigin,
            environmentId: discoveredDescriptor.environmentId,
            verified: verifiedPairing!,
          });

          // Issue real Bearer and DPoP credentials on apps/server
          const bearer = yield* env.auth.issueSession({
            scopes: AuthStandardClientScopes,
            label: "e2ee-interop-bearer",
          });
          const pairing = yield* env.auth.createPairingLink({
            scopes: AuthStandardClientScopes,
            label: "e2ee-interop-dpop",
          });
          const dpopKey = makeDpopKey();
          const dpopToken = yield* env.auth.exchangeBootstrapCredentialForAccessToken(
            pairing.credential,
            undefined,
            { label: "e2ee-interop-mobile", deviceType: "mobile" },
            { proofKeyThumbprint: dpopKey.thumbprint },
          );
          const nowSec = Math.floor((yield* DateTime.now).epochMilliseconds / 1_000);

          // 2. 0-RTT Sealed HTTP (Bearer + DPoP) through blind Relay
          const httpStartIndex = relay.observedHttp.length;
          const secretPostPayload = JSON.stringify({
            prompt: "zero-knowledge-client-secret-payload",
          });
          const echoRes = yield* Effect.promise(() =>
            wrappedFetch(`${publicOrigin}/api/test/echo`, {
              method: "POST",
              headers: {
                authorization: `Bearer ${bearer.token}`,
                "content-type": "application/json",
              },
              body: secretPostPayload,
            }),
          );
          expect(echoRes.status).toBe(201);
          expect(echoRes.headers.get("x-inner-marker")).toBe("sealed-ok");
          const echoJson = (yield* Effect.promise(() => echoRes.json())) as {
            echoed: string;
            sessionId: string;
          };
          expect(echoJson.echoed).toBe(secretPostPayload);
          expect(echoJson.sessionId).toBe(bearer.sessionId);

          const httpDpopProof = dpopKey.sign({
            method: "GET",
            url: `${publicOrigin}/api/test/protected`,
            token: dpopToken.access_token,
            iat: nowSec,
          });
          const protectedRes = yield* Effect.promise(() =>
            wrappedFetch(`${publicOrigin}/api/test/protected`, {
              method: "GET",
              headers: {
                authorization: `DPoP ${dpopToken.access_token}`,
                dpop: httpDpopProof,
              },
            }),
          );
          expect(protectedRes.status).toBe(200);
          const protectedJson = (yield* Effect.promise(() => protectedRes.json())) as {
            ok: boolean;
            sessionId: string;
            method: string;
            host: string | null;
            proto: string | null;
          };
          expect(protectedJson).toMatchObject({
            ok: true,
            method: "dpop-access-token",
            host: publicHost,
            proto: "https",
          });
          expect(protectedJson.sessionId.length).toBeGreaterThan(0);

          // Verify blind Relay HTTP spy saw ZERO plaintext credentials, inner paths, or bodies
          const sealedHttpRecords = relay.observedHttp.slice(httpStartIndex);
          expect(sealedHttpRecords).toHaveLength(2);
          for (const rec of sealedHttpRecords) {
            expect(rec.method).toBe("POST");
            expect(rec.path).toBe(E2EE_HTTP_ENVELOPE_PATH);
            expect(rec.responseStatus).toBe(200);
            const reqHeaderNames = rec.headers.map(([k]) => k.toLowerCase());
            expect(reqHeaderNames).not.toContain("authorization");
            expect(reqHeaderNames).not.toContain("dpop");
            const reqContentType = rec.headers.find(([k]) => k === "content-type")?.[1] ?? "";
            expect(reqContentType).toContain("application/octet-stream");
            const resContentType =
              rec.responseHeaders.find(([k]) => k === "content-type")?.[1] ?? "";
            expect(resContentType).toContain("application/octet-stream");

            const reqWire = new TextDecoder().decode(rec.requestBody);
            const resWire = new TextDecoder().decode(rec.responseBody);
            for (const forbidden of [
              bearer.token,
              dpopToken.access_token,
              httpDpopProof,
              "/api/test/echo",
              "/api/test/protected",
              "zero-knowledge-client-secret-payload",
              "sealed-ok",
              "dpop-access-token",
            ]) {
              expect(reqWire).not.toContain(forbidden);
              expect(resWire).not.toContain(forbidden);
            }
          }

          // 3. Zero-Knowledge E2EE WebSocket (Bearer + DPoP) through blind Relay
          const runEncryptedWsExchange = (
            authPayload: { readonly authorization: string; readonly dpop?: string },
            message: string,
          ) =>
            Effect.gen(function* () {
              const rawSocket = yield* Socket.makeWebSocket(
                `wss://${publicHost}/ws?${SOCKET_E2EE_QUERY_PARAM}=1`,
              ).pipe(Effect.provideService(Socket.WebSocketConstructor, makeRelayWsConstructor()));
              let verifiedFp: string | undefined;
              const e2eeSocket = yield* wrapClientE2eeSocket(rawSocket, {
                environmentId: env.environmentId,
                expectedFingerprint: verifiedPairing!.fingerprint,
                authPayload,
                onVerifiedFingerprint: (fp) => {
                  verifiedFp = fp;
                },
              });
              expect(verifiedFp).toBe(env.identity.fingerprint);

              const reader = yield* e2eeSocket.reader;
              const writer = yield* e2eeSocket.writer;
              yield* writer.write(message);
              const pulled = yield* reader.pull;
              const replyText =
                typeof pulled[0] === "string" ? pulled[0] : new TextDecoder().decode(pulled[0]!);
              yield* writer.write(new Socket.CloseEvent(1000, "done")).pipe(Effect.ignore);
              return JSON.parse(replyText) as {
                echo: string;
                method: string;
                sessionId: string;
                host: string | null;
                proto: string | null;
              };
            }).pipe(Effect.scoped);

          const wsStartIndex = relay.observedWs.length;
          const bearerWsReply = yield* runEncryptedWsExchange(
            { authorization: `Bearer ${bearer.token}` },
            "secret-ws-ping-bearer",
          );
          expect(bearerWsReply).toEqual({
            echo: "secret-ws-ping-bearer",
            method: "bearer-access-token",
            sessionId: bearer.sessionId,
            host: publicHost,
            proto: "https",
          });

          const wsDpopProof = dpopKey.sign({
            method: "GET",
            url: `${publicOrigin}/ws`,
            token: dpopToken.access_token,
            iat: nowSec,
          });
          const dpopWsReply = yield* runEncryptedWsExchange(
            { authorization: `DPoP ${dpopToken.access_token}`, dpop: wsDpopProof },
            "secret-ws-ping-dpop",
          );
          expect(dpopWsReply).toEqual({
            echo: "secret-ws-ping-dpop",
            method: "dpop-access-token",
            sessionId: protectedJson.sessionId,
            host: publicHost,
            proto: "https",
          });

          // Verify blind Relay WS spy saw ZERO credential headers/params and ONLY ciphertext after hello
          const e2eeWsRecords = relay.observedWs.slice(wsStartIndex);
          expect(e2eeWsRecords).toHaveLength(2);
          for (const wsRec of e2eeWsRecords) {
            expect(wsRec.path).toBe(`/ws?${SOCKET_E2EE_QUERY_PARAM}=1`);
            const parsedUrl = new URL(wsRec.path, publicOrigin);
            expect(parsedUrl.searchParams.has("wsTicket")).toBe(false);
            expect(parsedUrl.searchParams.has("token")).toBe(false);
            expect(parsedUrl.searchParams.has("ticket")).toBe(false);
            const wsHeaderNames = wsRec.headers.map(([k]) => k.toLowerCase());
            expect(wsHeaderNames).not.toContain("authorization");
            expect(wsHeaderNames).not.toContain("dpop");

            // Frame 0 (c2s) is e2ee_hello, Frame 1 (s2c) is e2ee_server_hello; every frame after is binary ciphertext
            expect(wsRec.frames.length).toBeGreaterThanOrEqual(6);
            expect(wsRec.frames[0]?.direction).toBe("c2s");
            expect(wsRec.frames[0]?.isBinary).toBe(false);
            expect(JSON.parse(wsRec.frames[0]!.text!).t).toBe("e2ee_hello");
            expect(wsRec.frames[1]?.direction).toBe("s2c");
            expect(wsRec.frames[1]?.isBinary).toBe(false);
            expect(JSON.parse(wsRec.frames[1]!.text!).t).toBe("e2ee_server_hello");

            for (const postHelloFrame of wsRec.frames.slice(2)) {
              expect(postHelloFrame.isBinary).toBe(true);
              if (postHelloFrame.direction === "s2c") {
                expect(postHelloFrame.tunnelCompressed).toBe(false);
              }
              const wireText = new TextDecoder().decode(postHelloFrame.bytes);
              for (const forbidden of [
                bearer.token,
                dpopToken.access_token,
                wsDpopProof,
                "e2ee_auth",
                "secret-ws-ping-bearer",
                "secret-ws-ping-dpop",
                "dpop-access-token",
              ]) {
                expect(wireText).not.toContain(forbidden);
              }
            }
          }

          // 4. Strict Policy & MITM Fail-Closed Proof
          // 4a. Plaintext HTTP paths (SPA root, index.html, assets, API) are blocked with 403 e2ee_required
          for (const blockedPath of ["/", "/index.html", "/assets/app.js", "/api/test/protected"]) {
            const blockedRes = yield* Effect.promise(() =>
              fetch(`${relay.relayUrl}${blockedPath}`, {
                headers: { authorization: `Bearer ${bearer.token}` },
              }),
            );
            expect(blockedRes.status).toBe(403);
            expect(yield* Effect.promise(() => blockedRes.text())).toContain("e2ee_required");
          }

          // 4b. Plaintext WS ticket upgrade and /ws?e2ee=1 with Authorization header are blocked with 403 e2ee_required
          const attemptRawWsUpgrade = (
            path: string,
            headers?: Record<string, string>,
          ): Promise<{ readonly status: number; readonly body: string }> =>
            new Promise((resolve, reject) => {
              const ws = new NodeWS.WebSocket(
                `ws://127.0.0.1:${relay.port}${path}`,
                headers ? { headers } : undefined,
              );
              ws.once("open", () => {
                ws.close();
                reject(new Error(`Expected 403 rejection for ${path}, but upgrade succeeded`));
              });
              ws.once("unexpected-response", (_req, res) => {
                const chunks: Array<Buffer> = [];
                res.on("data", (chunk: Buffer) => chunks.push(chunk));
                res.on("end", () => {
                  resolve({
                    status: res.statusCode ?? 0,
                    body: Buffer.concat(chunks).toString("utf8"),
                  });
                });
              });
              ws.once("error", reject);
            });

          const ticketWsReject = yield* Effect.promise(() =>
            attemptRawWsUpgrade("/ws?wsTicket=abc"),
          );
          expect(ticketWsReject.status).toBe(403);
          expect(ticketWsReject.body).toContain("e2ee_required");

          const headerWsReject = yield* Effect.promise(() =>
            attemptRawWsUpgrade(`/ws?${SOCKET_E2EE_QUERY_PARAM}=1`, {
              authorization: `Bearer ${bearer.token}`,
            }),
          );
          expect(headerWsReject.status).toBe(403);
          expect(headerWsReject.body).toContain("e2ee_required");

          // 4c. Rogue Relay MITM (substituted or tampered e2eeIdentity) and downgrade (stripped e2eeIdentity) fail closed
          const rogueIdentity = generateEd25519Identity();
          const rogueBundle = createE2eeIdentityBundle({
            identityPrivateKey32: rogueIdentity.privateKey,
            identityPublicKey32: rogueIdentity.publicKey,
            environmentId: env.environmentId,
          });
          const substitutedDescriptor: ExecutionEnvironmentDescriptor = {
            ...discoveredDescriptor,
            e2eeIdentity: rogueBundle,
          };
          const originalSig = discoveredDescriptor.e2eeIdentity!.signature;
          const tamperedDescriptor: ExecutionEnvironmentDescriptor = {
            ...discoveredDescriptor,
            e2eeIdentity: {
              ...discoveredDescriptor.e2eeIdentity!,
              signature: `${originalSig.slice(0, -1)}${originalSig.endsWith("A") ? "B" : "A"}`,
            },
          };
          const strippedDescriptor: ExecutionEnvironmentDescriptor = {
            environmentId: discoveredDescriptor.environmentId,
            label: discoveredDescriptor.label,
            platform: discoveredDescriptor.platform,
            serverVersion: discoveredDescriptor.serverVersion,
            capabilities: discoveredDescriptor.capabilities,
          };

          const httpCountBeforeMitm = relay.observedHttp.length;
          for (const attackDescriptor of [
            substitutedDescriptor,
            tamperedDescriptor,
            strippedDescriptor,
          ]) {
            const pinnedAttackResult = yield* verifyAndPinDescriptorE2eeIdentity({
              environmentId: env.environmentId,
              descriptor: attackDescriptor,
              pinStore: tofuPinStore,
              via: "relay",
            }).pipe(Effect.result);
            expect(pinnedAttackResult._tag).toBe("Failure");
            if (pinnedAttackResult._tag === "Failure") {
              expect(pinnedAttackResult.failure._tag).toBe("ConnectionBlockedError");
              expect(pinnedAttackResult.failure.reason).toBe("authentication");
            }

            const freshPairingAttackResult = yield* verifyAndPinDescriptorE2eeIdentity({
              environmentId: env.environmentId,
              descriptor: attackDescriptor,
              expectedPairingFingerprint: env.identity.fingerprint,
              pinStore: makeInMemoryE2eePinStore(),
              via: "relay",
            }).pipe(Effect.result);
            expect(freshPairingAttackResult._tag).toBe("Failure");
            if (freshPairingAttackResult._tag === "Failure") {
              expect(freshPairingAttackResult.failure._tag).toBe("ConnectionBlockedError");
              expect(freshPairingAttackResult.failure.reason).toBe("authentication");
            }
          }
          // No credential or follow-up HTTP traffic was ever sent after MITM/downgrade detection
          expect(relay.observedHttp.length).toBe(httpCountBeforeMitm);
        } finally {
          clearVerifiedE2eeHttpPeers();
          tunnelClient.stop();
          yield* Effect.promise(() => relay.close());
        }
      }).pipe(Effect.scoped),
  );
});
