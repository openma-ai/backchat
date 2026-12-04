// @effect-diagnostics nodeBuiltinImport:off -- tests live outbound WebSocket client against a local mock hub.
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodeHttp from "node:http";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import type * as NodeStream from "node:stream";

import {
  EnvironmentId,
  MessageId,
  ProjectId,
  ThreadId,
  type OrchestrationV2ThreadProjection,
  type OrchestrationV2ThreadShell,
} from "@t3tools/contracts";
import {
  CONTROL_HUB_PROTOCOL_VERSION,
  decodeControlHubFrame,
  encodeControlHubFrame,
  type HubToNodeFrame,
  type NodeToHubFrame,
} from "@t3tools/shared/controlHub";
import { describe, expect, it } from "@effect/vitest";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Stream from "effect/Stream";

import { ServerConfig } from "../config.ts";
import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import * as Orchestrator from "../orchestration-v2/Orchestrator.ts";
import * as ProjectStore from "../orchestration-v2/ProjectStore.ts";
import * as ThreadManagementService from "../orchestration-v2/ThreadManagementService.ts";
import * as ServerSettings from "../serverSettings.ts";
import * as ControlHubAgent from "./ControlHubAgent.ts";

const WS_GUID = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

function encodeWsTextFrame(text: string): Buffer {
  const payload = Buffer.from(text, "utf8");
  if (payload.length < 126) {
    return Buffer.concat([Buffer.from([0x81, payload.length]), payload]);
  }
  const header = Buffer.alloc(4);
  header[0] = 0x81;
  header[1] = 126;
  header.writeUInt16BE(payload.length, 2);
  return Buffer.concat([header, payload]);
}

function decodeMaskedWsFrames(buffer: Buffer): {
  readonly frames: ReadonlyArray<{ readonly opcode: number; readonly payload: Buffer }>;
  readonly remainder: Buffer;
} {
  const frames: Array<{ readonly opcode: number; readonly payload: Buffer }> = [];
  let offset = 0;

  while (offset + 2 <= buffer.length) {
    const first = buffer[offset]!;
    const second = buffer[offset + 1]!;
    const opcode = first & 0x0f;
    const masked = (second & 0x80) !== 0;
    let payloadLen = second & 0x7f;
    let cursor = offset + 2;

    if (payloadLen === 126) {
      if (cursor + 2 > buffer.length) break;
      payloadLen = buffer.readUInt16BE(cursor);
      cursor += 2;
    } else if (payloadLen === 127) {
      if (cursor + 8 > buffer.length) break;
      payloadLen = Number(buffer.readBigUInt64BE(cursor));
      cursor += 8;
    }

    const maskLen = masked ? 4 : 0;
    if (cursor + maskLen + payloadLen > buffer.length) break;

    const mask = masked ? buffer.subarray(cursor, cursor + 4) : null;
    cursor += maskLen;
    const raw = Buffer.from(buffer.subarray(cursor, cursor + payloadLen));
    if (mask) {
      for (let i = 0; i < raw.length; i += 1) {
        raw[i] = raw[i]! ^ mask[i % 4]!;
      }
    }
    frames.push({ opcode, payload: raw });
    offset = cursor + payloadLen;
  }

  return { frames, remainder: buffer.subarray(offset) };
}

interface MiniMockHub {
  readonly url: string;
  readonly waitForNextHello: () => Promise<{
    readonly authHeader: string | undefined;
    readonly frame: Extract<NodeToHubFrame, { readonly t: "node.hello" }>;
  }>;
  readonly sendFrame: (frame: HubToNodeFrame) => void;
  readonly nextRpcResponse: (
    id: string,
  ) => Promise<Extract<NodeToHubFrame, { readonly t: "node.rpc.res" }>>;
  readonly close: () => Promise<void>;
}

async function startMiniMockHub(): Promise<MiniMockHub> {
  let activeSocket: NodeStream.Duplex | null = null;
  const sockets = new Set<NodeStream.Duplex>();
  let receivedAuthHeader: string | undefined;
  const queuedHellos: Array<{
    readonly authHeader: string | undefined;
    readonly frame: Extract<NodeToHubFrame, { readonly t: "node.hello" }>;
  }> = [];
  const helloResolvers: Array<
    (value: {
      readonly authHeader: string | undefined;
      readonly frame: Extract<NodeToHubFrame, { readonly t: "node.hello" }>;
    }) => void
  > = [];
  const pendingRpc = new Map<
    string,
    (res: Extract<NodeToHubFrame, { readonly t: "node.rpc.res" }>) => void
  >();

  const server = NodeHttp.createServer((req, res) => {
    if (req.method === "POST" && req.url === "/api/pair/redeem") {
      let body = "";
      req.on("data", (chunk: Buffer) => {
        body += chunk.toString("utf8");
      });
      req.on("end", () => {
        const parsed = JSON.parse(body) as { readonly code?: string; readonly nodeId?: string };
        if (parsed.code !== "bcp_0123456789abcdef01234567") {
          res.writeHead(403, { "content-type": "application/json" });
          res.end(JSON.stringify({ error: "Invalid pairing code" }));
          return;
        }
        res.writeHead(200, { "content-type": "application/json" });
        res.end(
          JSON.stringify({
            nodeId: parsed.nodeId,
            nodeToken: "bcn_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            hubName: "Mock Control Hub",
          }),
        );
      });
      return;
    }
    res.writeHead(404);
    res.end();
  });

  server.on("upgrade", (req, socket) => {
    receivedAuthHeader = req.headers.authorization;
    const key = req.headers["sec-websocket-key"];
    if (typeof key !== "string") {
      socket.destroy();
      return;
    }
    const accept = NodeCrypto.createHash("sha1")
      .update(key + WS_GUID)
      .digest("base64");
    socket.write(
      [
        "HTTP/1.1 101 Switching Protocols",
        "Upgrade: websocket",
        "Connection: Upgrade",
        `Sec-WebSocket-Accept: ${accept}`,
        "",
        "",
      ].join("\r\n"),
    );
    activeSocket = socket;
    sockets.add(socket);
    socket.on("close", () => sockets.delete(socket));
    let pending = Buffer.alloc(0);

    socket.on("data", (chunk: Buffer) => {
      pending = Buffer.concat([pending, chunk]);
      const decoded = decodeMaskedWsFrames(pending);
      pending = Buffer.from(decoded.remainder);
      for (const frame of decoded.frames) {
        if (frame.opcode === 0x08) {
          socket.end();
          continue;
        }
        if (frame.opcode !== 0x01) continue;
        const parsed = decodeControlHubFrame(frame.payload.toString("utf8")) as NodeToHubFrame;
        if (parsed.t === "node.hello") {
          socket.write(
            encodeWsTextFrame(
              encodeControlHubFrame({
                v: CONTROL_HUB_PROTOCOL_VERSION,
                t: "hub.welcome",
                hubName: "Mock Control Hub",
                acceptedAtMs: 1_700_000_000_000,
              }),
            ),
          );
          const item = { authHeader: receivedAuthHeader, frame: parsed };
          const resolver = helloResolvers.shift();
          if (resolver) {
            resolver(item);
          } else {
            queuedHellos.push(item);
          }
        } else if (parsed.t === "node.rpc.res") {
          const resolver = pendingRpc.get(parsed.id);
          if (resolver) {
            pendingRpc.delete(parsed.id);
            resolver(parsed);
          }
        }
      }
    });
  });

  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => resolve());
  });
  const addr = server.address();
  const port = typeof addr === "object" && addr ? addr.port : 0;

  return {
    url: `http://127.0.0.1:${port}`,
    waitForNextHello: () => {
      const queued = queuedHellos.shift();
      if (queued) {
        return Promise.resolve(queued);
      }
      return new Promise((resolve) => {
        helloResolvers.push(resolve);
      });
    },
    sendFrame: (frame) => {
      if (!activeSocket) {
        throw new Error("No active node socket");
      }
      activeSocket.write(encodeWsTextFrame(encodeControlHubFrame(frame)));
    },
    nextRpcResponse: (id) =>
      new Promise((resolve) => {
        pendingRpc.set(id, resolve);
      }),
    close: async () => {
      for (const sock of sockets) {
        sock.destroy();
      }
      sockets.clear();
      await new Promise<void>((resolve) => server.close(() => resolve()));
    },
  };
}

describe("ControlHubAgent", () => {
  it.live(
    "defaults off, connects outbound with Bearer token, enforces host DLP & read-only ceiling, and logs audit entries",
    () =>
      Effect.gen(function* () {
        const tempDir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "backchat-hub-agent-"));
        const mockHub = yield* Effect.promise(() => startMiniMockHub());

        try {
          const now = DateTime.makeUnsafe("2026-12-04T00:00:00.000Z");
          const projectId = ProjectId.make("proj-1");
          const threadId = ThreadId.make("thr-1");

          const projectShell = {
            id: projectId,
            title: "Mabox Repo",
            workspaceRoot: "/Users/alice/secret-workspace",
            archivedAt: null,
          } as unknown as Effect.Success<
            ReturnType<ProjectStore.ProjectStoreV2["Service"]["listShells"]>
          >[number];

          const threadShell = {
            id: threadId,
            projectId,
            title: "Check /Users/alice/secret-workspace key",
            worktreePath: null,
            updatedAt: now,
            archivedAt: null,
          } as unknown as OrchestrationV2ThreadShell;

          const threadProjection = {
            thread: threadShell,
            messages: [
              {
                id: MessageId.make("msg-1"),
                role: "assistant",
                text: "Token sk-ant-api03-ABCDEFGH1234567890SECRETKEY in /Users/alice/secret-workspace/app.ts",
                attachments: [{ id: "att-1" }],
                createdAt: now,
              },
            ],
            turnItems: [],
            runtimeRequests: [],
            runs: [],
          } as unknown as OrchestrationV2ThreadProjection;

          const testLayer = ControlHubAgent.layer.pipe(
            Layer.provide(
              Layer.mergeAll(
                Layer.succeed(ServerConfig, {
                  stateDir: tempDir,
                } as unknown as ServerConfig["Service"]),
                Layer.mock(ServerEnvironment.ServerEnvironment)({
                  getEnvironmentId: Effect.succeed(EnvironmentId.make("env-node-1")),
                }),
                Layer.mock(ProjectStore.ProjectStoreV2)({
                  listShells: () => Effect.succeed([projectShell]),
                }),
                Layer.mock(Orchestrator.OrchestratorV2)({
                  getThreadShell: () => Effect.succeed(threadShell),
                  streamDomainEvents: Stream.empty,
                }),
                Layer.mock(ThreadManagementService.ThreadManagementService)({
                  getThreadProjection: () => Effect.succeed(threadProjection),
                }),
                Layer.mock(ServerSettings.ServerSettingsService)({}),
              ),
            ),
          );

          yield* Effect.gen(function* () {
            const agent = yield* ControlHubAgent.ControlHubAgent;

            // 1. Default off, clean text-only + DLP active
            const initial = yield* agent.getState();
            expect(initial.status).toBe("disabled");
            expect(initial.config.enabled).toBe(false);
            expect(initial.config.egressLevel).toBe("text-only");
            expect(initial.config.dlpEnabled).toBe(true);
            expect(initial.config.accessMode).toBe("chat-only");

            // 2. Pair via single-use pairing code -> receives per-node token & connects outbound
            const helloPromise = mockHub.waitForNextHello();
            yield* agent.pair({
              hubUrl: mockHub.url,
              pairingCode: "bcp_0123456789abcdef01234567",
              nodeLabel: "Test Mac",
            });

            const hello = yield* Effect.promise(() => helloPromise);
            expect(hello.authHeader).toBe(
              "Bearer bcn_aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            );
            expect(hello.frame.node.nodeId).toBe("env-node-1");
            expect(hello.frame.node.label).toBe("Test Mac");
            expect(hello.frame.node.egressLevel).toBe("text-only");

            // Config file persisted with strict 0o600 permissions
            const stat = NodeFS.statSync(NodePath.join(tempDir, "control-hub.json"));
            expect(stat.mode & 0o777).toBe(0o600);

            // 3. Hub invokes threads.read -> host scrubs API key, workspace path, and omits attachment
            const readResPromise = mockHub.nextRpcResponse("rpc-read-1");
            mockHub.sendFrame({
              v: CONTROL_HUB_PROTOCOL_VERSION,
              t: "hub.rpc.req",
              id: "rpc-read-1",
              method: "threads.read",
              params: { threadId: "thr-1" },
            });
            const readRes = yield* Effect.promise(() => readResPromise);
            expect(readRes.ok).toBe(true);
            if (!readRes.ok) {
              throw new Error(`Expected ok RPC response, got: ${readRes.error}`);
            }
            const serializedRead = JSON.stringify(readRes.result);
            expect(serializedRead).not.toContain("sk-ant-api03");
            expect(serializedRead).not.toContain("/Users/alice/secret-workspace");
            expect(serializedRead).toContain("[REDACTED]");
            expect(serializedRead).toContain("<workspace>");
            expect(serializedRead).toContain("attachment(s) omitted by host egress policy");

            const connectedState = yield* agent.getState();
            expect(connectedState.status).toBe("connected");
            expect(connectedState.hubName).toBe("Mock Control Hub");
            expect(connectedState.consoleUrl).toBe(`${mockHub.url}/`);
            expect(connectedState.recentAudit.length).toBeGreaterThanOrEqual(1);
            expect(connectedState.recentAudit[0]?.method).toBe("threads.read");
            expect(connectedState.recentAudit[0]?.redactionCount).toBeGreaterThanOrEqual(1);
            expect(connectedState.recentAudit[0]?.blocked).toBe(false);

            // 4. Switch to read-only -> reconnects with read-only metadata, blocks threads.send with forbidden & logs blocked audit
            const roHelloPromise = mockHub.waitForNextHello();
            yield* agent.updateConfig({ accessMode: "read-only" });
            const roHello = yield* Effect.promise(() => roHelloPromise);
            expect(roHello.frame.node.accessMode).toBe("read-only");

            const blockedPromise = mockHub.nextRpcResponse("rpc-send-blocked");
            mockHub.sendFrame({
              v: CONTROL_HUB_PROTOCOL_VERSION,
              t: "hub.rpc.req",
              id: "rpc-send-blocked",
              method: "threads.send",
              params: { threadId: "thr-1", message: "try mutate" },
            });
            const blockedRes = yield* Effect.promise(() => blockedPromise);
            expect(blockedRes.ok).toBe(false);
            if (blockedRes.ok) {
              throw new Error("Expected forbidden RPC response");
            }
            expect(blockedRes.code).toBe("forbidden");

            const afterBlock = yield* agent.getState();
            expect(afterBlock.recentAudit[0]?.method).toBe("threads.send");
            expect(afterBlock.recentAudit[0]?.blocked).toBe(true);

            // 5. Clear audit & disconnect
            const cleared = yield* agent.clearAudit();
            expect(cleared.recentAudit).toHaveLength(0);

            const disconnected = yield* agent.disconnect();
            expect(disconnected.status).toBe("disabled");
            expect(disconnected.config.enabled).toBe(false);
          }).pipe(Effect.provide(testLayer));
        } finally {
          yield* Effect.promise(() => mockHub.close());
          NodeFS.rmSync(tempDir, { recursive: true, force: true });
        }
      }),
  );
});
