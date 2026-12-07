import { renderAdminHtml } from "./adminHtml.ts";
import { TunnelNodeDO } from "./nodeDo.ts";
import {
  extractBearerToken,
  isValidSlug,
  parseTunnelSlugFromHost,
  sha256Hex,
  timingSafeEqualStrings,
} from "./protocol.ts";
import {
  TunnelRegistryDO,
  type TunnelPolicySummary,
  type TunnelRegistryNodeSummary,
} from "./registryDo.ts";

export { TunnelNodeDO, TunnelRegistryDO };

export interface TunnelWorkerEnv {
  readonly TUNNEL_REGISTRY: DurableObjectNamespace;
  readonly TUNNEL_NODE: DurableObjectNamespace;
  readonly RELAY_ADMIN_SECRET?: string;
  readonly ADMIN_USERNAME?: string;
  readonly CONTROL_HOST?: string;
  readonly EXTRA_CONTROL_HOSTS?: string;
  readonly TUNNEL_DOMAIN?: string;
  readonly TUNNEL_SUBDOMAIN_PREFIX?: string;
}

const DEFAULT_CONTROL_HOST = "relay.backchat.openma.ai";
const DEFAULT_TUNNEL_DOMAIN = "openma.ai";
const DEFAULT_SUBDOMAIN_PREFIX = "bc-";
const DEFAULT_ADMIN_USERNAME = "admin";
const ADMIN_COOKIE_NAME = "bc_relay_admin";
const ADMIN_SESSION_TTL_MS = 24 * 60 * 60 * 1000;

function jsonResponse(
  body: unknown,
  status = 200,
  extraHeaders: Record<string, string> = {},
): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      "content-type": "application/json; charset=utf-8",
      "cache-control": "no-store",
      "x-content-type-options": "nosniff",
      ...extraHeaders,
    },
  });
}

function getRegistryStub(env: TunnelWorkerEnv): DurableObjectStub {
  return env.TUNNEL_REGISTRY.get(env.TUNNEL_REGISTRY.idFromName("global"));
}

function getNodeStub(env: TunnelWorkerEnv, slug: string): DurableObjectStub {
  return env.TUNNEL_NODE.get(env.TUNNEL_NODE.idFromName(slug));
}

function buildPublicHostname(slug: string, env: TunnelWorkerEnv): string {
  const domain = (env.TUNNEL_DOMAIN ?? DEFAULT_TUNNEL_DOMAIN).trim().toLowerCase();
  const prefix = (env.TUNNEL_SUBDOMAIN_PREFIX ?? DEFAULT_SUBDOMAIN_PREFIX).trim().toLowerCase();
  return `${prefix}${slug}.${domain}`;
}

function buildPublicUrl(slug: string, env: TunnelWorkerEnv): string {
  return `https://${buildPublicHostname(slug, env)}`;
}

function getControlHosts(env: TunnelWorkerEnv): Set<string> {
  const hosts = new Set<string>();
  const primary = (env.CONTROL_HOST ?? DEFAULT_CONTROL_HOST).trim().toLowerCase();
  if (primary) hosts.add(primary);
  for (const extra of (env.EXTRA_CONTROL_HOSTS ?? "").split(",")) {
    const normalized = extra.trim().toLowerCase();
    if (normalized) hosts.add(normalized);
  }
  return hosts;
}

function readCookie(request: Request, name: string): string | null {
  const header = request.headers.get("cookie");
  if (!header) return null;
  for (const part of header.split(";")) {
    const idx = part.indexOf("=");
    if (idx <= 0) continue;
    const key = part.slice(0, idx).trim();
    if (key === name) {
      return part.slice(idx + 1).trim();
    }
  }
  return null;
}

async function signAdminSession(expiresAtMs: number, secret: string): Promise<string> {
  const payload = String(expiresAtMs);
  const sig = await sha256Hex(`bc-admin-v1:${payload}:${secret}`);
  return `${payload}.${sig}`;
}

async function verifyAdminSessionCookie(cookieValue: string, secret: string): Promise<boolean> {
  const dot = cookieValue.indexOf(".");
  if (dot <= 0) return false;
  const payload = cookieValue.slice(0, dot);
  const sig = cookieValue.slice(dot + 1);
  const expiresAtMs = Number.parseInt(payload, 10);
  if (!Number.isFinite(expiresAtMs) || expiresAtMs <= Date.now()) {
    return false;
  }
  const expected = await sha256Hex(`bc-admin-v1:${payload}:${secret}`);
  return timingSafeEqualStrings(sig, expected);
}

async function requireAdminAuth(request: Request, env: TunnelWorkerEnv): Promise<Response | null> {
  const configuredSecret = env.RELAY_ADMIN_SECRET?.trim();
  if (!configuredSecret) {
    return jsonResponse(
      {
        error: "relay_admin_secret_unconfigured",
        message: "RELAY_ADMIN_SECRET must be configured on the Worker.",
      },
      503,
    );
  }

  const bearer = extractBearerToken(request.headers.get("authorization"));
  if (bearer && (await timingSafeEqualStrings(bearer, configuredSecret))) {
    return null;
  }

  const sessionCookie = readCookie(request, ADMIN_COOKIE_NAME);
  if (sessionCookie && (await verifyAdminSessionCookie(sessionCookie, configuredSecret))) {
    return null;
  }

  return jsonResponse({ error: "unauthorized" }, 401);
}

async function handleControlRequest(
  request: Request,
  url: URL,
  env: TunnelWorkerEnv,
): Promise<Response> {
  const registry = getRegistryStub(env);
  const tunnelDomain = (env.TUNNEL_DOMAIN ?? DEFAULT_TUNNEL_DOMAIN).trim().toLowerCase();
  const subdomainPrefix = (env.TUNNEL_SUBDOMAIN_PREFIX ?? DEFAULT_SUBDOMAIN_PREFIX)
    .trim()
    .toLowerCase();

  if (request.method === "GET" && (url.pathname === "/" || url.pathname === "/admin")) {
    return new Response(renderAdminHtml(tunnelDomain, subdomainPrefix), {
      status: 200,
      headers: {
        "content-type": "text/html; charset=utf-8",
        "cache-control": "no-store",
        "x-content-type-options": "nosniff",
      },
    });
  }

  if (request.method === "GET" && url.pathname === "/healthz") {
    const statsRes = await registry.fetch("https://registry.internal/internal/stats");
    const stats = (await statsRes.json()) as {
      activeNodes?: number;
      totalNodes?: number;
      openBeta?: boolean;
    };
    return jsonResponse({
      ok: true,
      service: "backchat-tunnel",
      tunnelDomain,
      subdomainPrefix,
      openBeta: stats.openBeta === true,
      activeNodes: stats.activeNodes ?? 0,
      totalNodes: stats.totalNodes ?? 0,
    });
  }

  if (request.method === "GET" && url.pathname === "/api/tunnel/policy") {
    const policyRes = await registry.fetch("https://registry.internal/internal/policy");
    const policy = (await policyRes.json()) as TunnelPolicySummary;
    return jsonResponse({
      openBeta: policy.openBeta,
      inviteRequired: policy.inviteRequired,
      tunnelDomain,
      subdomainPrefix,
    });
  }

  if (request.method === "POST" && url.pathname === "/api/admin/login") {
    const configuredSecret = env.RELAY_ADMIN_SECRET?.trim();
    if (!configuredSecret) {
      return jsonResponse({ error: "relay_admin_secret_unconfigured" }, 503);
    }
    let body: { username?: unknown; password?: unknown };
    try {
      body = (await request.json()) as { username?: unknown; password?: unknown };
    } catch {
      return jsonResponse({ error: "invalid_json" }, 400);
    }
    const expectedUsername = (env.ADMIN_USERNAME ?? DEFAULT_ADMIN_USERNAME).trim();
    const username = typeof body.username === "string" ? body.username.trim() : "";
    const password = typeof body.password === "string" ? body.password.trim() : "";
    const [userOk, passOk] = await Promise.all([
      timingSafeEqualStrings(username, expectedUsername),
      timingSafeEqualStrings(password, configuredSecret),
    ]);
    if (!userOk || !passOk) {
      return jsonResponse({ error: "invalid_credentials", message: "账号或密码错误" }, 401);
    }
    const expiresAtMs = Date.now() + ADMIN_SESSION_TTL_MS;
    const token = await signAdminSession(expiresAtMs, configuredSecret);
    const secureFlag = url.protocol === "https:" ? "; Secure" : "";
    return jsonResponse(
      { ok: true, username: expectedUsername, expiresAt: new Date(expiresAtMs).toISOString() },
      200,
      {
        "set-cookie": `${ADMIN_COOKIE_NAME}=${token}; Path=/; HttpOnly; SameSite=Strict; Max-Age=${Math.floor(ADMIN_SESSION_TTL_MS / 1000)}${secureFlag}`,
      },
    );
  }

  if (request.method === "POST" && url.pathname === "/api/admin/logout") {
    const secureFlag = url.protocol === "https:" ? "; Secure" : "";
    return jsonResponse({ ok: true }, 200, {
      "set-cookie": `${ADMIN_COOKIE_NAME}=; Path=/; HttpOnly; SameSite=Strict; Max-Age=0${secureFlag}`,
    });
  }

  if (url.pathname === "/api/admin/policy") {
    const denied = await requireAdminAuth(request, env);
    if (denied) return denied;
    if (request.method === "GET") {
      return registry.fetch("https://registry.internal/internal/policy");
    }
    if (request.method === "POST") {
      return registry.fetch("https://registry.internal/internal/policy", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: await request.text(),
      });
    }
  }

  if (url.pathname === "/api/admin/join-codes") {
    const denied = await requireAdminAuth(request, env);
    if (denied) return denied;
    if (request.method === "GET") {
      return registry.fetch("https://registry.internal/internal/join-codes");
    }
    if (request.method === "POST") {
      return registry.fetch("https://registry.internal/internal/join-codes", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: await request.text(),
      });
    }
  }

  if (request.method === "DELETE" && url.pathname.startsWith("/api/admin/join-codes/")) {
    const denied = await requireAdminAuth(request, env);
    if (denied) return denied;
    const codeHash = url.pathname.slice("/api/admin/join-codes/".length).trim().toLowerCase();
    return registry.fetch(`https://registry.internal/internal/join-codes/${codeHash}`, {
      method: "DELETE",
    });
  }

  if (request.method === "GET" && url.pathname === "/api/admin/nodes") {
    const denied = await requireAdminAuth(request, env);
    if (denied) return denied;
    const listRes = await registry.fetch("https://registry.internal/internal/nodes");
    const payload = (await listRes.json()) as { nodes: Array<TunnelRegistryNodeSummary> };
    const enriched = await Promise.all(
      payload.nodes.map(async (node) => {
        let online = false;
        let connectedAt: string | null = null;
        if (node.active) {
          try {
            const statusRes = await getNodeStub(env, node.slug).fetch(
              "https://node.internal/__tunnel/status",
            );
            const status = (await statusRes.json()) as {
              online?: boolean;
              connectedAt?: string | null;
            };
            online = status.online === true;
            connectedAt = status.connectedAt ?? null;
          } catch {}
        }
        return {
          ...node,
          publicUrl: buildPublicUrl(node.slug, env),
          online,
          connectedAt,
        };
      }),
    );
    return jsonResponse({ nodes: enriched });
  }

  if (request.method === "DELETE" && url.pathname.startsWith("/api/admin/nodes/")) {
    const denied = await requireAdminAuth(request, env);
    if (denied) return denied;
    const slug = url.pathname.slice("/api/admin/nodes/".length).trim().toLowerCase();
    if (!isValidSlug(slug)) {
      return jsonResponse({ error: "invalid_slug" }, 400);
    }
    const revokeRes = await registry.fetch(`https://registry.internal/internal/nodes/${slug}`, {
      method: "DELETE",
    });
    if (revokeRes.ok) {
      await getNodeStub(env, slug).fetch("https://node.internal/__tunnel/revoke", {
        method: "POST",
      });
    }
    return revokeRes;
  }

  if (request.method === "POST" && url.pathname === "/api/nodes/register") {
    let rawBody: Record<string, unknown>;
    try {
      rawBody = (await request.json()) as Record<string, unknown>;
    } catch {
      return jsonResponse({ error: "invalid_json" }, 400);
    }
    const clientIp =
      request.headers.get("cf-connecting-ip")?.trim() ||
      request.headers.get("x-forwarded-for")?.split(",")[0]?.trim() ||
      "";
    const clientIpHash = clientIp ? await sha256Hex(`ip:${clientIp}`) : "";
    const registerRes = await registry.fetch("https://registry.internal/internal/register", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ ...rawBody, clientIpHash }),
    });
    if (!registerRes.ok) {
      return registerRes;
    }
    const data = (await registerRes.json()) as {
      slug: string;
      environmentId: string;
      label: string | null;
      nodeToken: string;
      createdAt: string;
    };
    const hostname = buildPublicHostname(data.slug, env);
    return jsonResponse(
      {
        ...data,
        publicUrl: `https://${hostname}`,
      },
      201,
    );
  }

  if (request.method === "GET" && url.pathname === "/api/tunnel/connect") {
    if (request.headers.get("upgrade")?.toLowerCase() !== "websocket") {
      return jsonResponse({ error: "websocket_upgrade_required" }, 426);
    }
    const nodeToken = extractBearerToken(request.headers.get("authorization"));
    const slug = request.headers.get("x-backchat-slug")?.trim().toLowerCase() ?? "";
    const environmentId = request.headers.get("x-backchat-environment-id")?.trim() ?? "";
    if (!nodeToken || !isValidSlug(slug) || !environmentId) {
      return jsonResponse({ error: "missing_tunnel_credentials" }, 401);
    }

    const verifyRes = await registry.fetch("https://registry.internal/internal/verify-connect", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ slug, environmentId, nodeToken }),
    });
    if (!verifyRes.ok) {
      return verifyRes;
    }

    const nodeStub = getNodeStub(env, slug);
    const connectHeaders = new Headers(request.headers);
    return nodeStub.fetch("https://node.internal/__tunnel/connect", {
      method: "GET",
      headers: connectHeaders,
    });
  }

  return jsonResponse({ error: "not_found" }, 404);
}

async function handleDataPlaneRequest(
  request: Request,
  url: URL,
  slug: string,
  env: TunnelWorkerEnv,
): Promise<Response> {
  if (request.method.toUpperCase() === "CONNECT") {
    return jsonResponse({ error: "method_not_allowed" }, 405);
  }

  const registry = getRegistryStub(env);
  const resolveRes = await registry.fetch(`https://registry.internal/internal/resolve/${slug}`);
  if (!resolveRes.ok) {
    return jsonResponse({ error: "not_found" }, 404);
  }
  const resolved = (await resolveRes.json()) as { active?: boolean };
  if (!resolved.active) {
    return jsonResponse({ error: "not_found" }, 404);
  }

  const publicHost = (request.headers.get("host") ?? url.host).trim().toLowerCase();
  const forwardedHeaders = new Headers(request.headers);
  forwardedHeaders.set("x-backchat-public-host", publicHost);

  const forwardedRequest = new Request(request, {
    headers: forwardedHeaders,
  });
  return getNodeStub(env, slug).fetch(forwardedRequest);
}

export default {
  async fetch(request: Request, env: TunnelWorkerEnv): Promise<Response> {
    const url = new URL(request.url);
    const hostHeader = request.headers.get("host") ?? url.host;
    const normalizedHost = hostHeader.trim().toLowerCase().replace(/:\d+$/, "");
    const controlHosts = getControlHosts(env);
    const tunnelDomain = (env.TUNNEL_DOMAIN ?? DEFAULT_TUNNEL_DOMAIN).trim().toLowerCase();
    const subdomainPrefix = (env.TUNNEL_SUBDOMAIN_PREFIX ?? DEFAULT_SUBDOMAIN_PREFIX)
      .trim()
      .toLowerCase();

    if (
      controlHosts.has(normalizedHost) ||
      normalizedHost.endsWith(".workers.dev") ||
      normalizedHost === "localhost" ||
      normalizedHost === "127.0.0.1"
    ) {
      return handleControlRequest(request, url, env);
    }

    const dataSlug = parseTunnelSlugFromHost(hostHeader, tunnelDomain, subdomainPrefix);
    if (dataSlug !== null) {
      return handleDataPlaneRequest(request, url, dataSlug, env);
    }

    // Pass through non-tunnel subdomains on *.openma.ai (e.g. backchat.openma.ai, app.openma.ai, www.openma.ai)
    // untouched to their Custom Domain Workers / origin.
    if (normalizedHost.endsWith(`.${tunnelDomain}`)) {
      return fetch(request);
    }

    return jsonResponse({ error: "not_found" }, 404);
  },
};
