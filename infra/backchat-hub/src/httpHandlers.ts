import type { ControlHubMethod } from "@t3tools/shared/controlHub";

import { renderHubConsoleHtml } from "./consoleHtml.ts";
import type { ControlHubCore } from "./core.ts";
import { runSuperAgentTurn, type SuperAgentLlmConfig } from "./superagent.ts";

export interface HubHttpConfig {
  readonly adminToken?: string | undefined;
  readonly nodeToken?: string | undefined;
  readonly trustCloudflareAccessHeader?: boolean | undefined;
  readonly llm?: SuperAgentLlmConfig | undefined;
  readonly onSuperAgentUpdated?: (() => void) | undefined;
}

const ALLOWED_RPC_METHODS = new Set<ControlHubMethod>([
  "projects.list",
  "threads.list",
  "threads.read",
  "threads.launch",
  "threads.send",
  "threads.interrupt",
  "pendingRequests.respond",
]);

function constantTimeEquals(a: string, b: string): boolean {
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i += 1) {
    diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
  }
  return diff === 0;
}

export function extractBearerOrQueryToken(request: Request): string {
  const auth = request.headers.get("authorization");
  if (auth && auth.toLowerCase().startsWith("bearer ")) {
    return auth.slice(7).trim();
  }
  const url = new URL(request.url);
  return url.searchParams.get("token")?.trim() ?? "";
}

export function isAuthorizedAdmin(request: Request, config: HubHttpConfig): boolean {
  if (
    config.trustCloudflareAccessHeader &&
    Boolean(request.headers.get("cf-access-authenticated-user-email")?.trim())
  ) {
    return true;
  }
  const expected = config.adminToken?.trim();
  if (!expected) return true;
  const provided = extractBearerOrQueryToken(request);
  return provided.length > 0 && constantTimeEquals(provided, expected);
}

/** Accepts a revocable per-node bearer (`bcn_*`, bound to `nodeId`) or static `HUB_NODE_TOKEN`; rejects `HUB_ADMIN_TOKEN`. */
export async function authorizeNodeRequest(
  request: Request,
  core: ControlHubCore,
  config: HubHttpConfig,
): Promise<
  { readonly ok: true; readonly boundNodeId?: string | undefined } | { readonly ok: false }
> {
  const provided = extractBearerOrQueryToken(request);

  if (provided.length > 0) {
    const paired = await core.verifyPairedNodeToken(provided);
    if (paired.ok) {
      return { ok: true, boundNodeId: paired.nodeId };
    }
  }

  const staticNodeToken = config.nodeToken?.trim();
  if (staticNodeToken) {
    return provided.length > 0 && constantTimeEquals(provided, staticNodeToken)
      ? { ok: true }
      : { ok: false };
  }

  // Dev/unauthenticated local mode when neither adminToken nor nodeToken is set.
  if (!config.adminToken?.trim() && !config.trustCloudflareAccessHeader) {
    return { ok: true };
  }

  return { ok: false };
}

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      "content-type": "application/json; charset=utf-8",
      "cache-control": "no-store",
      "x-content-type-options": "nosniff",
    },
  });
}

export async function handleHubHttpRequest(
  request: Request,
  core: ControlHubCore,
  config: HubHttpConfig,
): Promise<Response> {
  const url = new URL(request.url);
  const path = url.pathname;

  if (request.method === "GET" && path === "/healthz") {
    return jsonResponse({
      ok: true,
      hubName: core.hubName,
      nodes: core.listNodes().length,
      pairedNodes: core.listPairedNodes().length,
    });
  }

  if (request.method === "GET" && (path === "/" || path === "/index.html")) {
    return new Response(renderHubConsoleHtml(core.hubName), {
      status: 200,
      headers: {
        "content-type": "text/html; charset=utf-8",
        "cache-control": "no-store",
      },
    });
  }

  // Public single-use pairing code redemption (authenticated by the 96-bit code itself).
  if (request.method === "POST" && path === "/api/pair/redeem") {
    const rawText = await request.text().catch(() => "");
    if (rawText.length > 2048) {
      return jsonResponse({ error: "Payload too large" }, 413);
    }
    let body: {
      readonly code?: unknown;
      readonly nodeId?: unknown;
      readonly label?: unknown;
      readonly platform?: unknown;
    } | null = null;
    try {
      body = JSON.parse(rawText) as {
        readonly code?: unknown;
        readonly nodeId?: unknown;
        readonly label?: unknown;
        readonly platform?: unknown;
      };
    } catch {
      return jsonResponse({ error: "Invalid JSON payload" }, 400);
    }
    if (
      !body ||
      typeof body.code !== "string" ||
      typeof body.nodeId !== "string" ||
      body.code.trim().length === 0 ||
      body.nodeId.trim().length === 0
    ) {
      return jsonResponse({ error: "Missing 'code' or 'nodeId'" }, 400);
    }
    const result = await core.redeemPairingCode({
      code: body.code,
      nodeId: body.nodeId,
      label: typeof body.label === "string" ? body.label : body.nodeId,
      platform: typeof body.platform === "string" ? body.platform : "unknown",
    });
    if (!result.ok) {
      return jsonResponse({ error: result.error }, result.status);
    }
    return jsonResponse({
      nodeId: result.nodeId,
      nodeToken: result.nodeToken,
      hubName: result.hubName,
      expiresAtMs: result.expiresAtMs,
    });
  }

  if (!path.startsWith("/api/")) {
    return jsonResponse({ error: "Not found" }, 404);
  }

  if (!isAuthorizedAdmin(request, config)) {
    return jsonResponse({ error: "Unauthorized" }, 401);
  }

  if (request.method === "GET" && path === "/api/status") {
    return jsonResponse({
      hubName: core.hubName,
      nodes: core.listNodes(),
      pairedNodes: core.listPairedNodes(),
      pairingCodes: core.listPairingCodes(),
      approvals: core.listApprovals(),
      events: core.listRecentEvents(),
      history: core.listSuperAgentHistory(),
    });
  }

  if (request.method === "GET" && path === "/api/nodes") {
    return jsonResponse({ nodes: core.listNodes(), pairedNodes: core.listPairedNodes() });
  }

  if (request.method === "GET" && path === "/api/paired-nodes") {
    return jsonResponse({
      pairedNodes: core.listPairedNodes(),
      pairingCodes: core.listPairingCodes(),
    });
  }

  if (request.method === "POST" && path === "/api/pair/create") {
    const body = (await request.json().catch(() => ({}))) as {
      readonly label?: unknown;
      readonly ttlSeconds?: unknown;
    };
    const created = await core.createPairingCode({
      label: typeof body.label === "string" ? body.label : undefined,
      ttlSeconds:
        typeof body.ttlSeconds === "number" && Number.isFinite(body.ttlSeconds)
          ? body.ttlSeconds
          : undefined,
    });
    return jsonResponse(created, 201);
  }

  if (request.method === "POST" && path === "/api/pair/cancel") {
    const body = (await request.json().catch(() => ({}))) as { readonly id?: unknown };
    const cancelled = core.cancelPairingCode(typeof body.id === "string" ? body.id : undefined);
    return jsonResponse({ cancelled });
  }

  if (request.method === "GET" && path === "/api/approvals") {
    return jsonResponse({ approvals: core.listApprovals() });
  }

  if (request.method === "POST" && path === "/api/superagent/chat") {
    const body = (await request.json().catch(() => null)) as { readonly prompt?: unknown } | null;
    if (!body || typeof body.prompt !== "string" || body.prompt.trim().length === 0) {
      return jsonResponse({ error: "Missing non-empty 'prompt'" }, 400);
    }
    try {
      const reply = await runSuperAgentTurn(core, body.prompt, config.llm);
      config.onSuperAgentUpdated?.();
      return jsonResponse(reply);
    } catch (error) {
      return jsonResponse({ error: error instanceof Error ? error.message : String(error) }, 502);
    }
  }

  const rpcMatch = /^\/api\/nodes\/([^/]+)\/rpc$/u.exec(path);
  if (request.method === "POST" && rpcMatch) {
    const nodeId = decodeURIComponent(rpcMatch[1]!);
    const body = (await request.json().catch(() => null)) as {
      readonly method?: unknown;
      readonly params?: unknown;
    } | null;
    if (
      !body ||
      typeof body.method !== "string" ||
      !ALLOWED_RPC_METHODS.has(body.method as ControlHubMethod)
    ) {
      return jsonResponse({ error: "Invalid or disallowed Control Hub RPC method" }, 400);
    }
    const params =
      body.params !== null && typeof body.params === "object" && !Array.isArray(body.params)
        ? (body.params as Record<string, unknown>)
        : {};
    try {
      const result = await core.invokeNodeRpc(nodeId, body.method as ControlHubMethod, params);
      if (body.method === "pendingRequests.respond" && typeof params.requestId === "string") {
        core.resolveApprovalLocally(nodeId, params.requestId);
      }
      return jsonResponse(result);
    } catch (error) {
      const message = error instanceof Error ? error.message : String(error);
      const status = message.startsWith("forbidden:")
        ? 403
        : message.includes("not connected")
          ? 404
          : 502;
      return jsonResponse({ error: message }, status);
    }
  }

  const kickMatch = /^\/api\/nodes\/([^/]+)\/kick$/u.exec(path);
  if (request.method === "POST" && kickMatch) {
    const nodeId = decodeURIComponent(kickMatch[1]!);
    const body = (await request.json().catch(() => ({}))) as { readonly reason?: unknown };
    const reason = typeof body.reason === "string" && body.reason.trim() ? body.reason : "Kicked";
    const kicked = core.kickNode(nodeId, reason);
    return jsonResponse({ kicked }, kicked ? 200 : 404);
  }

  const revokeMatch = /^\/api\/nodes\/([^/]+)\/revoke$/u.exec(path);
  if (request.method === "POST" && revokeMatch) {
    const nodeId = decodeURIComponent(revokeMatch[1]!);
    const body = (await request.json().catch(() => ({}))) as { readonly reason?: unknown };
    const reason =
      typeof body.reason === "string" && body.reason.trim()
        ? body.reason
        : "Revoked by administrator";
    const revoked = core.revokePairedNode(nodeId, reason);
    return jsonResponse({ revoked }, revoked ? 200 : 404);
  }

  return jsonResponse({ error: "Not found" }, 404);
}
