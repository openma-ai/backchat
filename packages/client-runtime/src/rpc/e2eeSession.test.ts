import {
  DEFAULT_SERVER_SETTINGS,
  EnvironmentId,
  ORCHESTRATION_PROTOCOL_VERSION,
  ServerConfigStreamEvent,
  type ExecutionEnvironmentDescriptor,
  type ServerConfig,
  WS_METHODS,
} from "@t3tools/contracts";
import { createE2eeIdentityBundle, generateEd25519Identity } from "@t3tools/shared/e2eeChannel";
import {
  handshakeServerE2eeSocket,
  SOCKET_E2EE_QUERY_PARAM,
  type E2eeAuthPayload,
} from "@t3tools/shared/e2eeSocket";
import { describe, expect, it } from "@effect/vitest";
import * as Arr from "effect/Array";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Schema from "effect/Schema";
import * as Scope from "effect/Scope";
import * as Socket from "effect/socket/Socket";

import * as RemoteEnvironmentAuthorization from "../authorization/service.ts";
import * as TokenStore from "../authorization/tokenStore.ts";
import * as ConnectionCredentialStore from "../connection/credentialStore.ts";
import { E2eePinStore, makeInMemoryE2eePinStore } from "../connection/e2eePinStore.ts";
import {
  BearerConnectionTarget,
  ConnectionBlockedError,
  RelayConnectionTarget,
  type PreparedConnection,
} from "../connection/model.ts";
import * as ClientCapabilities from "../platform/capabilities.ts";
import * as ManagedRelay from "../relay/managedRelay.ts";
import { clearVerifiedE2eeHttpPeers } from "./e2eeHttpFetch.ts";
import * as RpcHttp from "./http.ts";
import * as RpcSession from "./session.ts";

type WireFrame = string | Uint8Array;
type SocketEvent = {
  readonly code?: number;
  readonly data?: unknown;
  readonly reason?: string;
  readonly type: "open" | "message" | "close" | "error";
};

const ENVIRONMENT_ID = EnvironmentId.make("env-ws-e2ee");
const REMOTE_HTTP_URL = "https://host.backchat.test/";
const REMOTE_WS_URL = "wss://host.backchat.test/ws";

function makeDescriptor(
  identity: ReturnType<typeof generateEd25519Identity>,
  options?: { readonly wsE2ee?: boolean; readonly httpE2ee?: boolean },
): ExecutionEnvironmentDescriptor {
  return {
    environmentId: ENVIRONMENT_ID,
    label: "E2EE Remote Host",
    platform: { os: "darwin", arch: "arm64" },
    serverVersion: "1.0.0",
    orchestrationProtocolVersion: ORCHESTRATION_PROTOCOL_VERSION,
    e2eeIdentity: createE2eeIdentityBundle({
      identityPrivateKey32: identity.privateKey,
      identityPublicKey32: identity.publicKey,
      environmentId: ENVIRONMENT_ID,
    }),
    capabilities: {
      repositoryIdentity: true,
      connectionProbe: true,
      wsE2ee: options?.wsE2ee ?? true,
      httpE2ee: options?.httpE2ee ?? true,
    },
  };
}

function makeServerConfig(descriptor: ExecutionEnvironmentDescriptor): ServerConfig {
  return {
    environment: descriptor,
    auth: {
      policy: "remote-reachable",
      bootstrapMethods: ["one-time-token"],
      sessionMethods: ["bearer-access-token"],
      sessionCookieName: "t3_session",
    },
    cwd: "/workspace",
    keybindingsConfigPath: "/workspace/keybindings.json",
    keybindings: [],
    issues: [],
    providers: [],
    availableEditors: [],
    observability: {
      logsDirectoryPath: "/tmp/logs",
      localTracingEnabled: false,
      otlpTracesEnabled: false,
      otlpMetricsEnabled: false,
      otlpLogsEnabled: false,
    },
    settings: DEFAULT_SERVER_SETTINGS,
  };
}

const encodeServerConfigEvent = Schema.encodeSync(ServerConfigStreamEvent);

interface MockE2eeWsBridge {
  readonly constructor: typeof Socket.WebSocketConstructor.Service;
  readonly serverSocket: Socket.Socket;
  readonly openedUrls: Array<string>;
  readonly openedOptions: Array<unknown>;
  readonly clientToServerWire: Array<WireFrame>;
  readonly serverToClientWire: Array<WireFrame>;
}

const makeMockE2eeWsBridge = (): Effect.Effect<MockE2eeWsBridge> =>
  Effect.gen(function* () {
    const c2sQueue = yield* Queue.unbounded<WireFrame | { readonly close: number }>();
    const openedUrls: Array<string> = [];
    const openedOptions: Array<unknown> = [];
    const clientToServerWire: Array<WireFrame> = [];
    const serverToClientWire: Array<WireFrame> = [];
    let emitToClient: ((event: SocketEvent) => void) | undefined;

    const constructor: typeof Socket.WebSocketConstructor.Service = (url, options) => {
      openedUrls.push(url);
      openedOptions.push(options);
      const listeners = new Map<string, Set<(event: SocketEvent) => void>>();
      const emit = (event: SocketEvent) => {
        for (const listener of listeners.get(event.type) ?? []) {
          listener(event);
        }
      };
      emitToClient = emit;
      let readyState = 0;

      const ws = {
        binaryType: "arraybuffer",
        get readyState() {
          return readyState;
        },
        addEventListener(type: string, listener: (event: SocketEvent) => void) {
          const set = listeners.get(type) ?? new Set();
          set.add(listener);
          listeners.set(type, set);
        },
        removeEventListener(type: string, listener: (event: SocketEvent) => void) {
          listeners.get(type)?.delete(listener);
        },
        send(data: string | Uint8Array | ArrayBuffer) {
          const frame: WireFrame =
            typeof data === "string"
              ? data
              : data instanceof Uint8Array
                ? data.slice()
                : new Uint8Array(data.slice(0));
          clientToServerWire.push(frame);
          Queue.offerUnsafe(c2sQueue, frame);
        },
        close(code = 1000, reason = "") {
          if (readyState === 3) return;
          readyState = 3;
          Queue.offerUnsafe(c2sQueue, { close: code });
          emit({ type: "close", code, reason });
        },
      };

      queueMicrotask(() => {
        if (readyState === 0) {
          readyState = 1;
          emit({ type: "open" });
        }
      });

      return ws as unknown as globalThis.WebSocket;
    };

    const serverSocket = Socket.make({
      reader: Effect.succeed({
        upgrade: Socket.SocketUpgradeError.unsupported,
        pull: Queue.take(c2sQueue).pipe(
          Effect.flatMap((item) =>
            typeof item === "object" && "close" in item
              ? Effect.fail(
                  new Socket.SocketError({
                    reason: new Socket.SocketCloseError({ code: item.close }),
                  }),
                )
              : Effect.succeed([item] as Arr.NonEmptyReadonlyArray<WireFrame>),
          ),
        ),
      }),
      writer: Effect.succeed({
        write: (chunk) =>
          Effect.sync(() => {
            if (Socket.isCloseEvent(chunk)) {
              emitToClient?.({ type: "close", code: chunk.code, reason: chunk.reason ?? "" });
              return;
            }
            const copy: WireFrame = chunk instanceof Uint8Array ? chunk.slice() : chunk;
            serverToClientWire.push(copy);
            const data =
              typeof copy === "string"
                ? copy
                : copy.buffer.slice(copy.byteOffset, copy.byteOffset + copy.byteLength);
            emitToClient?.({ type: "message", data });
          }),
        writeAll: (chunks) =>
          Effect.sync(() => {
            for (const chunk of chunks) {
              const copy: WireFrame = chunk instanceof Uint8Array ? chunk.slice() : chunk;
              serverToClientWire.push(copy);
              const data =
                typeof copy === "string"
                  ? copy
                  : copy.buffer.slice(copy.byteOffset, copy.byteOffset + copy.byteLength);
              emitToClient?.({ type: "message", data });
            }
          }),
      }),
    });

    return {
      constructor,
      serverSocket,
      openedUrls,
      openedOptions,
      clientToServerWire,
      serverToClientWire,
    };
  });

function runMockRpcServerLoop(
  socket: Socket.Socket,
  serverConfig: ServerConfig,
): Effect.Effect<void, never, Scope.Scope> {
  return Effect.gen(function* () {
    const reader = yield* socket.reader;
    const writer = yield* socket.writer;
    for (;;) {
      const batch = yield* reader.pull;
      for (const frame of batch) {
        if (typeof frame !== "string") continue;
        const raw = JSON.parse(frame) as unknown;
        const messages = Array.isArray(raw) ? raw : [raw];
        for (const item of messages) {
          const parsed = item as {
            readonly _tag?: string;
            readonly id?: string | number;
            readonly tag?: string;
          };
          if (parsed._tag === "Request" && parsed.tag === WS_METHODS.subscribeServerConfig) {
            yield* writer.write(
              JSON.stringify({
                _tag: "Chunk",
                requestId: parsed.id,
                values: [
                  encodeServerConfigEvent({
                    version: 1,
                    type: "snapshot",
                    config: serverConfig,
                  }),
                ],
              }),
            );
          } else if (parsed._tag === "Request" && parsed.tag === WS_METHODS.serverProbe) {
            yield* writer.write(
              JSON.stringify({
                _tag: "Exit",
                requestId: parsed.id,
                exit: {
                  _tag: "Success",
                  value: { serverTime: "2026-02-01T00:00:00.000Z" },
                },
              }),
            );
          }
        }
      }
    }
  }).pipe(Effect.ignore);
}

describe("E2EE WebSocket auto-upgrade", () => {
  it.effect(
    "auto-upgrades Bearer WS to /ws?e2ee=1 with no plaintext credentials on wire, persists TOFU pin, and completes encrypted RPC round-trip",
    () =>
      Effect.scoped(
        Effect.gen(function* () {
          const serverIdentity = generateEd25519Identity();
          const descriptor = makeDescriptor(serverIdentity);
          const serverConfig = makeServerConfig(descriptor);
          const bridge = yield* makeMockE2eeWsBridge();
          const pinStore = makeInMemoryE2eePinStore();
          const capturedAuths: Array<E2eeAuthPayload> = [];

          const serverFiber = yield* Effect.forkScoped(
            Effect.gen(function* () {
              const { socket, authResult } = yield* handshakeServerE2eeSocket(bridge.serverSocket, {
                environmentId: ENVIRONMENT_ID,
                identityPrivateKey32: serverIdentity.privateKey,
                identityPublicKey32: serverIdentity.publicKey,
                authenticateInBand: (payload) => {
                  capturedAuths.push(payload);
                  return Effect.succeed({ ok: true as const, value: payload });
                },
              });
              expect(authResult.authorization).toBe("Bearer top-secret-bearer");
              yield* runMockRpcServerLoop(socket, serverConfig);
            }).pipe(Effect.ignore),
          );

          const prepared: PreparedConnection = {
            environmentId: ENVIRONMENT_ID,
            label: "E2EE Remote Host",
            httpBaseUrl: REMOTE_HTTP_URL,
            socketUrl: `${REMOTE_WS_URL}?orchestrationProtocol=${ORCHESTRATION_PROTOCOL_VERSION}&wsTicket=should-be-stripped`,
            socketHeaders: { authorization: "Bearer should-never-leak" },
            httpAuthorization: { _tag: "Bearer", token: "top-secret-bearer" },
            target: new BearerConnectionTarget({
              environmentId: ENVIRONMENT_ID,
              label: "E2EE Remote Host",
              connectionId: "bearer:env-ws-e2ee:https://host.backchat.test",
            }),
            descriptor,
          };

          const factory = yield* RpcSession.RpcSessionFactory.pipe(
            Effect.provide(
              RpcSession.layer({}).pipe(
                Layer.provide(
                  Layer.mergeAll(
                    Layer.succeed(Socket.WebSocketConstructor, bridge.constructor),
                    Layer.succeed(E2eePinStore, pinStore),
                  ),
                ),
              ),
            ),
          );

          const session = yield* factory.connect(prepared);
          const config = yield* session.initialConfig;
          expect(config.environment.environmentId).toBe(ENVIRONMENT_ID);
          yield* session.probe;

          // Verify upgrade URL & headers carried zero plaintext credentials
          expect(bridge.openedUrls).toHaveLength(1);
          const openedUrl = new URL(bridge.openedUrls[0]!);
          expect(openedUrl.searchParams.get(SOCKET_E2EE_QUERY_PARAM)).toBe("1");
          expect(openedUrl.searchParams.get("wsTicket")).toBeNull();
          expect(openedUrl.searchParams.get("token")).toBeNull();
          expect(openedUrl.searchParams.get("dpop")).toBeNull();
          expect(openedUrl.searchParams.get("frameParts")).toBe("1");
          expect(bridge.openedOptions[0]).toBeUndefined();

          // Verify in-band auth reached server decrypted
          expect(capturedAuths[0]?.authorization).toBe("Bearer top-secret-bearer");

          // Verify TOFU pin persisted after verified handshake
          expect(pinStore.getSync(ENVIRONMENT_ID)?.fingerprint).toBe(serverIdentity.fingerprint);
          expect(pinStore.getSync(ENVIRONMENT_ID)?.source).toBe("tofu");

          // Verify EVERY wire frame after clientHello is binary ciphertext (no plaintext RPC/Bearer)
          expect(typeof bridge.clientToServerWire[0]).toBe("string");
          for (const frame of bridge.clientToServerWire.slice(1)) {
            expect(frame).toBeInstanceOf(Uint8Array);
            const asText = new TextDecoder().decode(frame as Uint8Array);
            expect(asText).not.toContain("top-secret-bearer");
            expect(asText).not.toContain(WS_METHODS.serverProbe);
          }

          yield* Fiber.interrupt(serverFiber);
        }),
      ),
  );

  it.effect("sends fresh ES256 DPoP proof bound to GET /ws inside encrypted e2ee_auth frame", () =>
    Effect.scoped(
      Effect.gen(function* () {
        const serverIdentity = generateEd25519Identity();
        const descriptor = makeDescriptor(serverIdentity);
        const serverConfig = makeServerConfig(descriptor);
        const bridge = yield* makeMockE2eeWsBridge();
        const pinStore = makeInMemoryE2eePinStore();
        const capturedAuths: Array<E2eeAuthPayload> = [];
        const proofCalls: Array<{
          readonly method: string;
          readonly url: string;
          readonly accessToken?: string;
        }> = [];

        const serverFiber = yield* Effect.forkScoped(
          Effect.gen(function* () {
            const { socket } = yield* handshakeServerE2eeSocket(bridge.serverSocket, {
              environmentId: ENVIRONMENT_ID,
              identityPrivateKey32: serverIdentity.privateKey,
              identityPublicKey32: serverIdentity.publicKey,
              authenticateInBand: (payload) => {
                capturedAuths.push(payload);
                return Effect.succeed({ ok: true as const, value: payload });
              },
            });
            yield* runMockRpcServerLoop(socket, serverConfig);
          }).pipe(Effect.ignore),
        );

        const dpopSigner = ManagedRelay.ManagedRelayDpopSigner.of({
          thumbprint: Effect.succeed("thumb-123"),
          createProof: (input) => {
            proofCalls.push(input);
            return Effect.succeed("es256.dpop.proof.jwt");
          },
        });

        const prepared: PreparedConnection = {
          environmentId: ENVIRONMENT_ID,
          label: "E2EE Relay Host",
          httpBaseUrl: REMOTE_HTTP_URL,
          socketUrl: `${REMOTE_WS_URL}?e2ee=1&orchestrationProtocol=${ORCHESTRATION_PROTOCOL_VERSION}`,
          httpAuthorization: {
            _tag: "Dpop",
            accessToken: "dpop-secret-token",
            expiresAtEpochMs: Number.MAX_SAFE_INTEGER,
          },
          target: new RelayConnectionTarget({
            environmentId: ENVIRONMENT_ID,
            label: "E2EE Relay Host",
          }),
          descriptor,
        };

        const factory = yield* RpcSession.RpcSessionFactory.pipe(
          Effect.provide(
            RpcSession.layer({}).pipe(
              Layer.provide(
                Layer.mergeAll(
                  Layer.succeed(Socket.WebSocketConstructor, bridge.constructor),
                  Layer.succeed(E2eePinStore, pinStore),
                  Layer.succeed(ManagedRelay.ManagedRelayDpopSigner, dpopSigner),
                ),
              ),
            ),
          ),
        );

        const session = yield* factory.connect(prepared);
        yield* session.initialConfig;

        expect(proofCalls).toEqual([
          {
            method: "GET",
            url: new URL("/ws", REMOTE_HTTP_URL).toString(),
            accessToken: "dpop-secret-token",
          },
        ]);
        expect(capturedAuths[0]?.authorization).toBe("DPoP dpop-secret-token");
        expect(capturedAuths[0]?.dpop).toBe("es256.dpop.proof.jwt");

        yield* Fiber.interrupt(serverFiber);
      }),
    ),
  );

  it.effect(
    "fails closed with ConnectionBlockedError on MITM fingerprint mismatch and downgrade attacks",
    () =>
      Effect.scoped(
        Effect.gen(function* () {
          const realIdentity = generateEd25519Identity();
          const attackerIdentity = generateEd25519Identity();
          const descriptor = makeDescriptor(realIdentity);
          const bridge = yield* makeMockE2eeWsBridge();
          const pinStore = makeInMemoryE2eePinStore();
          yield* pinStore.set(ENVIRONMENT_ID, {
            fingerprint: realIdentity.fingerprint,
            pinnedAt: "2026-02-01T00:00:00.000Z",
            source: "pairing",
          });

          // Server responds with attacker's Ed25519 key during handshake
          const serverFiber = yield* Effect.forkScoped(
            handshakeServerE2eeSocket(bridge.serverSocket, {
              environmentId: ENVIRONMENT_ID,
              identityPrivateKey32: attackerIdentity.privateKey,
              identityPublicKey32: attackerIdentity.publicKey,
              authenticateInBand: (payload) =>
                Effect.succeed({ ok: true as const, value: payload }),
            }).pipe(Effect.ignore),
          );

          const factory = yield* RpcSession.RpcSessionFactory.pipe(
            Effect.provide(
              RpcSession.layer({}).pipe(
                Layer.provide(
                  Layer.mergeAll(
                    Layer.succeed(Socket.WebSocketConstructor, bridge.constructor),
                    Layer.succeed(E2eePinStore, pinStore),
                  ),
                ),
              ),
            ),
          );

          const mitmError = yield* factory
            .connect({
              environmentId: ENVIRONMENT_ID,
              label: "E2EE Remote Host",
              httpBaseUrl: REMOTE_HTTP_URL,
              socketUrl: `${REMOTE_WS_URL}?e2ee=1`,
              httpAuthorization: { _tag: "Bearer", token: "never-leaked-bearer" },
              target: new BearerConnectionTarget({
                environmentId: ENVIRONMENT_ID,
                label: "E2EE Remote Host",
                connectionId: "bearer:env-ws-e2ee:https://host.backchat.test",
              }),
              descriptor,
            })
            .pipe(Effect.flip);

          expect(mitmError).toBeInstanceOf(ConnectionBlockedError);
          expect(mitmError.reason).toBe("authentication");
          // Auth frame was NEVER sent to attacker!
          expect(bridge.clientToServerWire).toHaveLength(1);
          yield* Fiber.interrupt(serverFiber);

          // Downgrade attack: pinned environment whose descriptor drops wsE2ee/e2eeIdentity
          const downgradedDescriptor: ExecutionEnvironmentDescriptor = {
            environmentId: ENVIRONMENT_ID,
            label: "Downgraded Host",
            platform: { os: "darwin", arch: "arm64" },
            serverVersion: "1.0.0",
            orchestrationProtocolVersion: ORCHESTRATION_PROTOCOL_VERSION,
            capabilities: { repositoryIdentity: true },
          };
          const beforeSocketCount = bridge.openedUrls.length;
          const downgradeError = yield* factory
            .connect({
              environmentId: ENVIRONMENT_ID,
              label: "Downgraded Host",
              httpBaseUrl: REMOTE_HTTP_URL,
              socketUrl: `${REMOTE_WS_URL}?wsTicket=plain`,
              httpAuthorization: { _tag: "Bearer", token: "secret" },
              target: new BearerConnectionTarget({
                environmentId: ENVIRONMENT_ID,
                label: "Downgraded Host",
                connectionId: "bearer:env-ws-e2ee:https://host.backchat.test",
              }),
              descriptor: downgradedDescriptor,
            })
            .pipe(Effect.flip);

          expect(downgradeError).toBeInstanceOf(ConnectionBlockedError);
          expect(downgradeError.reason).toBe("authentication");
          // No WebSocket was even opened!
          expect(bridge.openedUrls.length).toBe(beforeSocketCount);
        }),
      ),
  );

  it.effect(
    "authorizeBearer skips wsTicket and Authorization headers for remote wsE2ee hosts",
    () =>
      Effect.scoped(
        Effect.gen(function* () {
          clearVerifiedE2eeHttpPeers();
          const serverIdentity = generateEd25519Identity();
          const descriptor = makeDescriptor(serverIdentity, { wsE2ee: true, httpE2ee: true });
          const pinStore = makeInMemoryE2eePinStore();
          const requestedPaths: Array<string> = [];

          const fetchFn: typeof fetch = async (input) => {
            const url =
              typeof input === "string"
                ? input
                : input instanceof URL
                  ? input.toString()
                  : input.url;
            requestedPaths.push(new URL(url).pathname);
            if (new URL(url).pathname === "/.well-known/t3/environment") {
              return Response.json(descriptor);
            }
            return new Response("unexpected ticket request", { status: 500 });
          };

          const authService =
            yield* RemoteEnvironmentAuthorization.RemoteEnvironmentAuthorization.pipe(
              Effect.provide(
                RemoteEnvironmentAuthorization.layerWithOptions({
                  directWebSocketHeaders: true,
                }).pipe(
                  Layer.provide(
                    Layer.mergeAll(
                      RpcHttp.layerRemoteHttpClient(fetchFn),
                      Layer.succeed(E2eePinStore, pinStore),
                      Layer.succeed(
                        ManagedRelay.ManagedRelayDpopSigner,
                        ManagedRelay.ManagedRelayDpopSigner.of({
                          thumbprint: Effect.succeed("thumb"),
                          createProof: () => Effect.succeed("proof"),
                        }),
                      ),
                      Layer.succeed(ManagedRelay.ManagedRelayClient, {} as never),
                      Layer.succeed(
                        ClientCapabilities.CloudSession,
                        ClientCapabilities.CloudSession.of({
                          identity: Effect.succeedNone,
                          clerkToken: Effect.succeed("unused-clerk-token"),
                        }),
                      ),
                      Layer.succeed(
                        ClientCapabilities.RelayDeviceIdentity,
                        ClientCapabilities.RelayDeviceIdentity.of({ deviceId: Effect.succeedNone }),
                      ),
                      Layer.succeed(
                        ClientCapabilities.ClientPresentation,
                        ClientCapabilities.ClientPresentation.of({ metadata: {} }),
                      ),
                      Layer.sync(TokenStore.RemoteDpopAccessTokenStore, () => {
                        const tokens = new Map<
                          EnvironmentId,
                          Parameters<TokenStore.RemoteDpopAccessTokenStore["Service"]["put"]>[0]
                        >();
                        return TokenStore.RemoteDpopAccessTokenStore.of({
                          get: (environmentId) =>
                            Effect.sync(() => Option.fromNullishOr(tokens.get(environmentId))),
                          put: (token) =>
                            Effect.sync(() => {
                              tokens.set(token.environmentId, token);
                            }),
                          remove: (environmentId) =>
                            Effect.sync(() => {
                              tokens.delete(environmentId);
                            }),
                        });
                      }),
                      Layer.sync(ConnectionCredentialStore.ConnectionCredentialStore, () => {
                        const credentials = new Map<
                          string,
                          Parameters<
                            ConnectionCredentialStore.ConnectionCredentialStore["Service"]["put"]
                          >[1]
                        >();
                        return ConnectionCredentialStore.ConnectionCredentialStore.of({
                          get: (key) =>
                            Effect.sync(() => Option.fromNullishOr(credentials.get(key))),
                          put: (key, credential) =>
                            Effect.sync(() => {
                              credentials.set(key, credential);
                            }),
                          remove: (key) =>
                            Effect.sync(() => {
                              credentials.delete(key);
                            }),
                        });
                      }),
                    ),
                  ),
                ),
              ),
            );

          const authorized = yield* authService.authorizeBearer({
            expectedEnvironmentId: ENVIRONMENT_ID,
            httpBaseUrl: REMOTE_HTTP_URL,
            wsBaseUrl: REMOTE_WS_URL,
            bearerToken: "bearer-secret",
            connectionMethod: "direct",
          });

          expect(requestedPaths).toEqual(["/.well-known/t3/environment"]);
          const parsed = new URL(authorized.socketUrl);
          expect(parsed.searchParams.get(SOCKET_E2EE_QUERY_PARAM)).toBe("1");
          expect(parsed.searchParams.get("wsTicket")).toBeNull();
          expect(authorized.socketHeaders).toBeUndefined();
          expect(pinStore.getSync(ENVIRONMENT_ID)?.fingerprint).toBe(serverIdentity.fingerprint);
          clearVerifiedE2eeHttpPeers();
        }),
      ),
  );
});
