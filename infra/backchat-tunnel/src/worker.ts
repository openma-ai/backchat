import {
  extractBearerToken,
  isValidSlug,
  parseTunnelSlugFromHost,
  timingSafeEqualStrings,
} from "./protocol.ts";
import { TunnelNodeDO } from "./nodeDo.ts";
import { TunnelRegistryDO, type TunnelRegistryNodeSummary } from "./registryDo.ts";

export { TunnelNodeDO, TunnelRegistryDO };

export interface TunnelWorkerEnv {
  readonly TUNNEL_REGISTRY: DurableObjectNamespace;
  readonly TUNNEL_NODE: DurableObjectNamespace;
  readonly RELAY_ADMIN_SECRET?: string;
  readonly CONTROL_HOST?: string;
  readonly TUNNEL_DOMAIN?: string;
  readonly TUNNEL_SUBDOMAIN_PREFIX?: string;
  readonly CF_API_TOKEN?: string;
  readonly CF_ACCOUNT_ID?: string;
  readonly CF_ZONE_ID?: string;
  readonly CF_WORKER_SERVICE?: string;
}

const DEFAULT_CONTROL_HOST = "api.backchat.openma.dev";
const DEFAULT_TUNNEL_DOMAIN = "openma.dev";
const DEFAULT_SUBDOMAIN_PREFIX = "bc-";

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

async function attachCustomDomainIfConfigured(
  hostname: string,
  env: TunnelWorkerEnv,
): Promise<{ readonly attached: boolean; readonly error?: string }> {
  const token = env.CF_API_TOKEN?.trim();
  const accountId = env.CF_ACCOUNT_ID?.trim();
  const zoneId = env.CF_ZONE_ID?.trim();
  const service = env.CF_WORKER_SERVICE?.trim() || "backchat-tunnel";
  if (!token || !accountId || !zoneId) {
    return { attached: false };
  }
  const response = await fetch(
    `https://api.cloudflare.com/client/v4/accounts/${accountId}/workers/domains`,
    {
      method: "PUT",
      headers: {
        authorization: `Bearer ${token}`,
        "content-type": "application/json",
      },
      body: JSON.stringify({
        environment: "production",
        hostname,
        service,
        zone_id: zoneId,
      }),
    },
  );
  if (!response.ok) {
    return { attached: false, error: `cloudflare_domains_put_${response.status}` };
  }
  return { attached: true };
}

async function detachCustomDomainIfConfigured(
  hostname: string,
  env: TunnelWorkerEnv,
): Promise<void> {
  const token = env.CF_API_TOKEN?.trim();
  const accountId = env.CF_ACCOUNT_ID?.trim();
  if (!token || !accountId) {
    return;
  }
  const listRes = await fetch(
    `https://api.cloudflare.com/client/v4/accounts/${accountId}/workers/domains?hostname=${encodeURIComponent(hostname)}`,
    {
      headers: { authorization: `Bearer ${token}` },
    },
  );
  if (!listRes.ok) {
    return;
  }
  const body = (await listRes.json()) as {
    result?: Array<{ id?: string; hostname?: string }>;
  };
  for (const domain of body.result ?? []) {
    if (domain.id && domain.hostname?.toLowerCase() === hostname.toLowerCase()) {
      await fetch(
        `https://api.cloudflare.com/client/v4/accounts/${accountId}/workers/domains/${domain.id}`,
        {
          method: "DELETE",
          headers: { authorization: `Bearer ${token}` },
        },
      );
    }
  }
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
  const token = extractBearerToken(request.headers.get("authorization"));
  if (!token) {
    return jsonResponse({ error: "unauthorized" }, 401);
  }
  const ok = await timingSafeEqualStrings(token, configuredSecret);
  if (!ok) {
    return jsonResponse({ error: "unauthorized" }, 401);
  }
  return null;
}

async function handleControlRequest(
  request: Request,
  url: URL,
  env: TunnelWorkerEnv,
): Promise<Response> {
  const registry = getRegistryStub(env);

  if (request.method === "GET" && url.pathname === "/healthz") {
    const statsRes = await registry.fetch("https://registry.internal/internal/stats");
    const stats = (await statsRes.json()) as { activeNodes?: number; totalNodes?: number };
    return jsonResponse({
      ok: true,
      service: "backchat-tunnel",
      tunnelDomain: env.TUNNEL_DOMAIN ?? DEFAULT_TUNNEL_DOMAIN,
      subdomainPrefix: env.TUNNEL_SUBDOMAIN_PREFIX ?? DEFAULT_SUBDOMAIN_PREFIX,
      activeNodes: stats.activeNodes ?? 0,
      totalNodes: stats.totalNodes ?? 0,
    });
  }

  if (request.method === "POST" && url.pathname === "/api/admin/join-codes") {
    const denied = await requireAdminAuth(request, env);
    if (denied) {
      return denied;
    }
    return registry.fetch("https://registry.internal/internal/join-codes", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: await request.text(),
    });
  }

  if (request.method === "GET" && url.pathname === "/api/admin/nodes") {
    const denied = await requireAdminAuth(request, env);
    if (denied) {
      return denied;
    }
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
    if (denied) {
      return denied;
    }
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
      await detachCustomDomainIfConfigured(buildPublicHostname(slug, env), env);
    }
    return revokeRes;
  }

  if (request.method === "POST" && url.pathname === "/api/nodes/register") {
    const registerRes = await registry.fetch("https://registry.internal/internal/register", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: await request.text(),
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
    const domainBinding = await attachCustomDomainIfConfigured(hostname, env);
    return jsonResponse(
      {
        ...data,
        publicUrl: `https://${hostname}`,
        domainProvisioned: domainBinding.attached,
        ...(domainBinding.error ? { domainProvisionError: domainBinding.error } : {}),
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
    const controlHost = (env.CONTROL_HOST ?? DEFAULT_CONTROL_HOST).trim().toLowerCase();
    const tunnelDomain = (env.TUNNEL_DOMAIN ?? DEFAULT_TUNNEL_DOMAIN).trim().toLowerCase();
    const subdomainPrefix = (env.TUNNEL_SUBDOMAIN_PREFIX ?? DEFAULT_SUBDOMAIN_PREFIX)
      .trim()
      .toLowerCase();

    const dataSlug = parseTunnelSlugFromHost(hostHeader, tunnelDomain, subdomainPrefix);
    if (dataSlug !== null) {
      return handleDataPlaneRequest(request, url, dataSlug, env);
    }

    if (
      normalizedHost === controlHost ||
      normalizedHost.endsWith(".workers.dev") ||
      normalizedHost === "localhost" ||
      normalizedHost === "127.0.0.1"
    ) {
      return handleControlRequest(request, url, env);
    }

    return jsonResponse({ error: "not_found" }, 404);
  },
};
