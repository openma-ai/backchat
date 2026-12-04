// @effect-diagnostics nodeBuiltinImport:off globalFetch:off globalDate:off globalTimers:off -- end-to-end integration test starts local HTTP/WS hub server and mock OpenAI server.
import * as NodeHttp from "node:http";

import { afterEach, describe, expect, it } from "vite-plus/test";
import { WebSocket } from "ws";

import {
  CONTROL_HUB_PROTOCOL_VERSION,
  decodeControlHubFrame,
  encodeControlHubFrame,
  isControlHubMethodAllowed,
  type HubToNodeFrame,
} from "@t3tools/shared/controlHub";

import { createNodeControlHubServer, type RunningNodeControlHub } from "./nodeServer.ts";

const activeHubs: RunningNodeControlHub[] = [];
const activeSockets: WebSocket[] = [];
const activeServers: NodeHttp.Server[] = [];

afterEach(async () => {
  while (activeSockets.length > 0) {
    const ws = activeSockets.pop();
    if (ws && ws.readyState === ws.OPEN) ws.close();
  }
  while (activeHubs.length > 0) {
    const hub = activeHubs.pop();
    if (hub) await hub.close();
  }
  while (activeServers.length > 0) {
    const srv = activeServers.pop();
    if (srv) await new Promise<void>((resolve) => srv.close(() => resolve()));
  }
});

async function connectSimulatedNode(input: {
  readonly wsUrl: string;
  readonly token: string;
  readonly nodeId: string;
  readonly label: string;
  readonly accessMode: "read-only" | "chat-only";
}): Promise<{
  readonly ws: WebSocket;
  readonly sentMessages: Array<{ readonly threadId: string; readonly message: string }>;
  readonly answeredRequests: Array<{ readonly requestId: string; readonly answer: string }>;
}> {
  const sentMessages: Array<{ readonly threadId: string; readonly message: string }> = [];
  const answeredRequests: Array<{ readonly requestId: string; readonly answer: string }> = [];
  const ws = new WebSocket(input.wsUrl, {
    headers: { authorization: `Bearer ${input.token}` },
  });
  activeSockets.push(ws);

  await new Promise<void>((resolve, reject) => {
    ws.once("open", () => {
      ws.send(
        encodeControlHubFrame({
          v: CONTROL_HUB_PROTOCOL_VERSION,
          t: "node.hello",
          node: {
            nodeId: input.nodeId,
            label: input.label,
            platform: "darwin",
            egressLevel: "text-only",
            accessMode: input.accessMode,
            dlpEnabled: true,
            maboxAvailable: true,
          },
        }),
      );
    });
    ws.once("error", reject);
    ws.on("message", (raw) => {
      const frame = decodeControlHubFrame(typeof raw === "string" ? raw : raw.toString("utf8"));
      if (!frame) return;
      if (frame.t === "hub.welcome") {
        resolve();
        return;
      }
      if (frame.t === "hub.rpc.req") {
        const req = frame as Extract<HubToNodeFrame, { readonly t: "hub.rpc.req" }>;
        if (!isControlHubMethodAllowed(req.method, input.accessMode)) {
          ws.send(
            encodeControlHubFrame({
              v: 1,
              t: "node.rpc.res",
              id: req.id,
              ok: false,
              code: "forbidden",
              error: `Node is in ${input.accessMode} mode.`,
            }),
          );
          return;
        }
        if (req.method === "threads.list") {
          ws.send(
            encodeControlHubFrame({
              v: 1,
              t: "node.rpc.res",
              id: req.id,
              ok: true,
              redactionCount: 0,
              result: {
                threads: [
                  {
                    id: "thr-1",
                    projectId: "proj-1",
                    title: "Fix Mabox VM boot",
                    status: "running",
                    updatedAt: "2026-12-04T00:00:00.000Z",
                    pendingRequestCount: 1,
                    isMabox: true,
                  },
                ],
              },
            }),
          );
          return;
        }
        if (req.method === "threads.read") {
          ws.send(
            encodeControlHubFrame({
              v: 1,
              t: "node.rpc.res",
              id: req.id,
              ok: true,
              redactionCount: 1,
              result: {
                thread: {
                  id: "thr-1",
                  projectId: "proj-1",
                  title: "Fix Mabox VM boot",
                  status: "running",
                  updatedAt: "2026-12-04T00:00:00.000Z",
                  pendingRequestCount: 0,
                  isMabox: true,
                },
                messages: [
                  {
                    id: "m-1",
                    role: "assistant",
                    text: "Clean text summary [REDACTED]",
                    createdAt: "2026-12-04T00:00:00.000Z",
                  },
                ],
                pendingRequests: [],
                egressLevel: "text-only",
                redactionCount: 1,
              },
            }),
          );
          return;
        }
        if (req.method === "threads.send") {
          sentMessages.push({
            threadId: String(req.params.threadId ?? ""),
            message: String(req.params.message ?? ""),
          });
          ws.send(
            encodeControlHubFrame({
              v: 1,
              t: "node.rpc.res",
              id: req.id,
              ok: true,
              redactionCount: 0,
              result: { delivered: true },
            }),
          );
          return;
        }
        if (req.method === "pendingRequests.respond") {
          answeredRequests.push({
            requestId: String(req.params.requestId ?? ""),
            answer: String(req.params.answer ?? ""),
          });
          ws.send(
            encodeControlHubFrame({
              v: 1,
              t: "node.rpc.res",
              id: req.id,
              ok: true,
              redactionCount: 0,
              result: { answered: true },
            }),
          );
        }
      }
    });
  });

  return { ws, sentMessages, answeredRequests };
}

describe("Backchat Control Hub (Node driver + SuperAgent + Approvals)", () => {
  it("authenticates nodes/consoles, proxies clean RPCs, handles approvals, and runs deterministic SuperAgent", async () => {
    const hub = await createNodeControlHubServer({
      port: 0,
      adminToken: "admin-secret",
      nodeToken: "node-secret",
      hubName: "Test Hub",
    });
    activeHubs.push(hub);

    // Rejects unauthorized API requests
    const unauth = await fetch(`${hub.url}/api/status`);
    expect(unauth.status).toBe(401);

    // Serves Web Console HTML at /
    const htmlRes = await fetch(`${hub.url}/`);
    expect(htmlRes.status).toBe(200);
    expect(await htmlRes.text()).toContain("Test Hub");

    // Connect two simulated nodes: one chat-only, one read-only
    const chatNode = await connectSimulatedNode({
      wsUrl: hub.wsNodeUrl,
      token: "node-secret",
      nodeId: "mac-work",
      label: "MacBook Pro",
      accessMode: "chat-only",
    });
    await connectSimulatedNode({
      wsUrl: hub.wsNodeUrl,
      token: "node-secret",
      nodeId: "linux-ro",
      label: "Linux Readonly",
      accessMode: "read-only",
    });

    const authHeaders = {
      authorization: "Bearer admin-secret",
      "content-type": "application/json",
    };

    const statusRes = await fetch(`${hub.url}/api/status`, { headers: authHeaders });
    const statusBody = (await statusRes.json()) as {
      readonly nodes: ReadonlyArray<{ readonly nodeId: string }>;
    };
    expect(statusBody.nodes.map((n) => n.nodeId).toSorted()).toEqual(["linux-ro", "mac-work"]);

    // Read-only node refuses mutating RPC with 403
    const blockedRes = await fetch(`${hub.url}/api/nodes/linux-ro/rpc`, {
      method: "POST",
      headers: authHeaders,
      body: JSON.stringify({
        method: "threads.send",
        params: { threadId: "thr-1", message: "try mutate" },
      }),
    });
    expect(blockedRes.status).toBe(403);

    // Subscribe a console WebSocket to observe real-time approval pushes deterministically
    const consoleWsUrl = `${hub.url.replace(/^http/u, "ws")}/v1/console?token=admin-secret`;
    const consoleWs = new WebSocket(consoleWsUrl);
    const approvalSeen = new Promise<void>((resolve, reject) => {
      consoleWs.on("error", reject);
      consoleWs.on("message", (raw) => {
        const msg = JSON.parse(String(raw)) as { readonly type?: string };
        if (msg.type === "approvals.updated") {
          resolve();
        }
      });
    });
    await new Promise<void>((resolve, reject) => {
      consoleWs.once("open", () => resolve());
      consoleWs.once("error", reject);
    });

    // Node publishes pending approval event -> appears in approval inbox -> answered via Hub
    chatNode.ws.send(
      encodeControlHubFrame({
        v: 1,
        t: "node.event",
        event: {
          eventType: "pending_request.created",
          nodeId: "mac-work",
          nodeLabel: "MacBook Pro",
          threadId: "thr-1",
          threadTitle: "Fix Mabox VM boot",
          requestId: "req-42",
          summary: "Deploy staging build?",
          options: ["Approve", "Reject"],
          timestampMs: 1_700_000_000_000,
        },
      }),
    );

    await approvalSeen;
    consoleWs.close();
    const approvalsRes = await fetch(`${hub.url}/api/approvals`, { headers: authHeaders });
    const approvalsBody = (await approvalsRes.json()) as {
      readonly approvals: ReadonlyArray<{ readonly requestId: string }>;
    };
    expect(approvalsBody.approvals).toHaveLength(1);
    expect(approvalsBody.approvals[0]?.requestId).toBe("req-42");

    const answerRes = await fetch(`${hub.url}/api/nodes/mac-work/rpc`, {
      method: "POST",
      headers: authHeaders,
      body: JSON.stringify({
        method: "pendingRequests.respond",
        params: { threadId: "thr-1", requestId: "req-42", answer: "Approve" },
      }),
    });
    expect(answerRes.status).toBe(200);
    expect(chatNode.answeredRequests).toEqual([{ requestId: "req-42", answer: "Approve" }]);

    // Deterministic SuperAgent can inspect status and send a message
    const saStatusRes = await fetch(`${hub.url}/api/superagent/chat`, {
      method: "POST",
      headers: authHeaders,
      body: JSON.stringify({ prompt: "status" }),
    });
    const saStatus = (await saStatusRes.json()) as { readonly reply: string };
    expect(saStatus.reply).toContain("MacBook Pro");
    expect(saStatus.reply).toContain("Fix Mabox VM boot");

    const saSendRes = await fetch(`${hub.url}/api/superagent/chat`, {
      method: "POST",
      headers: authHeaders,
      body: JSON.stringify({ prompt: "send mac-work thr-1 Please run tests" }),
    });
    expect(saSendRes.status).toBe(200);
    expect(chatNode.sentMessages).toEqual([{ threadId: "thr-1", message: "Please run tests" }]);

    // Kick disconnects node cleanly
    const kickRes = await fetch(`${hub.url}/api/nodes/mac-work/kick`, {
      method: "POST",
      headers: authHeaders,
      body: JSON.stringify({ reason: "User clicked disconnect" }),
    });
    expect(kickRes.status).toBe(200);
    expect(hub.core.getNode("mac-work")).toBeNull();
  });

  it("executes LLM-driven SuperAgent multi-step tool calling against an OpenAI-compatible endpoint", async () => {
    let llmCallCount = 0;
    const mockLlm = NodeHttp.createServer((req, res) => {
      let raw = "";
      req.on("data", (chunk) => {
        raw += String(chunk);
      });
      req.on("end", () => {
        llmCallCount += 1;
        res.writeHead(200, { "content-type": "application/json" });
        if (llmCallCount === 1) {
          res.end(
            JSON.stringify({
              choices: [
                {
                  message: {
                    content: null,
                    tool_calls: [
                      {
                        id: "tc-1",
                        type: "function",
                        function: { name: "list_nodes", arguments: "{}" },
                      },
                    ],
                  },
                },
              ],
            }),
          );
          return;
        }
        expect(raw).toContain("mac-llm");
        res.end(
          JSON.stringify({
            choices: [
              {
                message: {
                  content: "Mac LLM node is online in text-only mode.",
                },
              },
            ],
          }),
        );
      });
    });
    activeServers.push(mockLlm);
    await new Promise<void>((resolve) => mockLlm.listen(0, "127.0.0.1", () => resolve()));
    const llmPort = (mockLlm.address() as { port: number }).port;

    const hub = await createNodeControlHubServer({
      port: 0,
      adminToken: "tok",
      nodeToken: "node-tok",
      llm: {
        provider: "openai",
        baseUrl: `http://127.0.0.1:${llmPort}/v1`,
        apiKey: "fake-key",
        model: "test-model",
      },
    });
    activeHubs.push(hub);

    await connectSimulatedNode({
      wsUrl: hub.wsNodeUrl,
      token: "node-tok",
      nodeId: "mac-llm",
      label: "Mac LLM",
      accessMode: "chat-only",
    });

    const res = await fetch(`${hub.url}/api/superagent/chat`, {
      method: "POST",
      headers: { authorization: "Bearer tok", "content-type": "application/json" },
      body: JSON.stringify({ prompt: "Which machines are connected?" }),
    });
    const body = (await res.json()) as {
      readonly reply: string;
      readonly mode: string;
      readonly toolCalls: ReadonlyArray<{ readonly name: string }>;
    };
    expect(body.mode).toBe("llm");
    expect(body.toolCalls.map((t) => t.name)).toEqual(["list_nodes"]);
    expect(body.reply).toContain("Mac LLM node is online");
  });

  it("enforces single-use 96-bit pairing codes, per-node identity binding, privilege separation, and revocation", async () => {
    const hub = await createNodeControlHubServer({
      port: 0,
      adminToken: "admin-only-secret",
      hubName: "Paired Hub",
    });
    activeHubs.push(hub);

    const adminHeaders = {
      authorization: "Bearer admin-only-secret",
      "content-type": "application/json",
    };

    // 1. Admin creates a single-use pairing code
    const createRes = await fetch(`${hub.url}/api/pair/create`, {
      method: "POST",
      headers: adminHeaders,
      body: JSON.stringify({ label: "Work MacBook", ttlSeconds: 120 }),
    });
    expect(createRes.status).toBe(201);
    const created = (await createRes.json()) as { readonly id: string; readonly code: string };
    expect(created.code).toMatch(/^bcp_[a-f0-9]{24}$/u);

    // 2. Wrong pairing code fails with 403
    const badRedeem = await fetch(`${hub.url}/api/pair/redeem`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        code: "bcp_000000000000000000000000",
        nodeId: "node-mac-1",
        label: "Mac",
        platform: "darwin",
      }),
    });
    expect(badRedeem.status).toBe(403);

    // 3. Valid pairing code redeems once -> mints 256-bit bcn_ token
    const redeemRes = await fetch(`${hub.url}/api/pair/redeem`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        code: created.code,
        nodeId: "node-mac-1",
        label: "Mac",
        platform: "darwin",
      }),
    });
    expect(redeemRes.status).toBe(200);
    const redeemed = (await redeemRes.json()) as {
      readonly nodeId: string;
      readonly nodeToken: string;
    };
    expect(redeemed.nodeId).toBe("node-mac-1");
    expect(redeemed.nodeToken).toMatch(/^bcn_[a-f0-9]{64}$/u);

    // 4. Reusing the same pairing code is rejected (single-use)
    const replayRes = await fetch(`${hub.url}/api/pair/redeem`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        code: created.code,
        nodeId: "node-mac-2",
        label: "Mac 2",
        platform: "darwin",
      }),
    });
    expect(replayRes.status).toBe(403);

    // 5. Privilege separation: per-node token cannot call admin API; admin token cannot join /v1/node
    const privRes = await fetch(`${hub.url}/api/status`, {
      headers: { authorization: `Bearer ${redeemed.nodeToken}` },
    });
    expect(privRes.status).toBe(401);

    const adminAsNode = new WebSocket(hub.wsNodeUrl, {
      headers: { authorization: "Bearer admin-only-secret" },
    });
    const adminNodeRejected = await new Promise<boolean>((resolve) => {
      adminAsNode.once("unexpected-response", (_req, res) => resolve(res.statusCode === 401));
      adminAsNode.once("open", () => {
        adminAsNode.close();
        resolve(false);
      });
    });
    expect(adminNodeRejected).toBe(true);

    // 6. Identity binding: paired token trying to spoof a different nodeId gets closed with 4003
    const spoofWs = new WebSocket(hub.wsNodeUrl, {
      headers: { authorization: `Bearer ${redeemed.nodeToken}` },
    });
    const spoofCloseCode = await new Promise<number>((resolve, reject) => {
      spoofWs.once("error", reject);
      spoofWs.once("open", () => {
        spoofWs.send(
          encodeControlHubFrame({
            v: 1,
            t: "node.hello",
            node: {
              nodeId: "spoofed-other-node",
              label: "Evil",
              platform: "darwin",
              egressLevel: "text-only",
              accessMode: "chat-only",
              dlpEnabled: true,
              maboxAvailable: false,
            },
          }),
        );
      });
      spoofWs.once("close", (code) => resolve(code));
    });
    expect(spoofCloseCode).toBe(4003);

    // 7. Genuine node connects cleanly, then admin revokes -> kicks live socket & blocks reconnect
    const liveNode = await connectSimulatedNode({
      wsUrl: hub.wsNodeUrl,
      token: redeemed.nodeToken,
      nodeId: "node-mac-1",
      label: "Work MacBook",
      accessMode: "chat-only",
    });

    const kickedPromise = new Promise<number>((resolve) => {
      liveNode.ws.once("close", (code) => resolve(code));
    });
    const revokeRes = await fetch(`${hub.url}/api/nodes/node-mac-1/revoke`, {
      method: "POST",
      headers: adminHeaders,
      body: JSON.stringify({ reason: "Lost laptop" }),
    });
    expect(revokeRes.status).toBe(200);
    expect(await kickedPromise).toBe(4001);

    // Reconnecting with revoked token is rejected with 401
    const revokedWs = new WebSocket(hub.wsNodeUrl, {
      headers: { authorization: `Bearer ${redeemed.nodeToken}` },
    });
    const revokedRejected = await new Promise<boolean>((resolve) => {
      revokedWs.once("unexpected-response", (_req, res) => resolve(res.statusCode === 401));
      revokedWs.once("open", () => {
        revokedWs.close();
        resolve(false);
      });
    });
    expect(revokedRejected).toBe(true);
  });
});
