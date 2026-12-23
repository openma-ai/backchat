import { renderAdminHtml } from "./adminHtml.ts";
import { handleAdminDesktopOtaRequest, handlePublicDesktopOtaRequest } from "./desktopOta.ts";
import { handleDesktopUpdateRequest } from "./desktopUpdates.ts";
import { TunnelNodeDO } from "./nodeDo.ts";
import {
  deriveLocationHint,
  extractBearerToken,
  isValidLocationHint,
  isValidSlug,
  maybeHandleEdgeCorsPreflight,
  parseTunnelSlugFromHost,
  sha256Hex,
  timingSafeEqualStrings,
  type TunnelLane,
  type TunnelLocationHint,
} from "./protocol.ts";
import { isApnsConfigured, type ApnsEnvConfig } from "./push.ts";
import {
  TunnelRegistryDO,
  type TunnelPolicySummary,
  type TunnelRegistryNodeSummary,
} from "./registryDo.ts";

export { TunnelNodeDO, TunnelRegistryDO };

export interface TunnelWorkerEnv extends ApnsEnvConfig {
  readonly TUNNEL_REGISTRY: DurableObjectNamespace;
  readonly TUNNEL_NODE: DurableObjectNamespace;
  readonly RELEASES_BUCKET?: R2Bucket;
  readonly RELAY_ADMIN_SECRET?: string;
  readonly ADMIN_USERNAME?: string;
  readonly CONTROL_HOST?: string;
  readonly EXTRA_CONTROL_HOSTS?: string;
  readonly TUNNEL_DOMAIN?: string;
  readonly TUNNEL_SUBDOMAIN_PREFIX?: string;
  readonly DESKTOP_UPDATE_REPO?: string;
}

const DEFAULT_CONTROL_HOST = "api.backchat.openma.ai";
const LEGACY_CONTROL_HOSTS = ["relay.backchat.openma.ai"] as const;
const DEFAULT_TUNNEL_DOMAIN = "openma.ai";
const DEFAULT_SUBDOMAIN_PREFIX = "bc-";
const DEFAULT_ADMIN_USERNAME = "admin";
const ADMIN_COOKIE_NAME = "bc_relay_admin";
const ADMIN_SESSION_TTL_MS = 24 * 60 * 60 * 1000;
const RESOLVE_CACHE_ACTIVE_TTL_MS = 30_000;
const RESOLVE_CACHE_INACTIVE_TTL_MS = 5_000;
const RESOLVE_EDGE_CACHE_TTL_SECONDS = 300;
const POLICY_CACHE_TTL_MS = 60_000;
const POLICY_EDGE_CACHE_TTL_SECONDS = 60;
const ENTRY_HTML_EDGE_TTL_SECONDS = 30;
const NODE_AUTH_CACHE_TTL_MS = 30_000;
const IMMUTABLE_ASSET_PATH_RE = /^\/assets\/.+-[\w-]{8}\.[^/]+$/;
const SCANNER_PROBE_PATH_RE =
  /(?:^|\/)(?:\.env(?:[._-][^/]*)?|\.git(?:\/|$)|\.vscode(?:\/|$)|\.svn(?:\/|$)|\.hg(?:\/|$)|\.aws(?:\/|$)|\.ds_store$|wp-(?:admin|login|content|includes|config)(?:[./-]|$)|xmlrpc\.php$|phpmyadmin(?:\/|$)|adminer(?:\.php|\/|$)|cgi-bin(?:\/|$)|firebase[^/]*\.json$)|^\/@fs\/|\.(?:php~?|asp|aspx|jsp)$/i;

export function isBlockedScannerPath(pathname: string): boolean {
  return SCANNER_PROBE_PATH_RE.test(pathname);
}

function maybeHandleEdgeDroppedPath(method: string, pathname: string): Response | null {
  if (pathname.startsWith("/cdn-cgi/")) {
    if (method === "OPTIONS") {
      return new Response(null, { status: 204, headers: { "cache-control": "no-store" } });
    }
    return jsonResponse({ error: "not_found" }, 404);
  }
  if (isBlockedScannerPath(pathname)) {
    return jsonResponse({ error: "not_found" }, 404);
  }
  return null;
}

interface EdgeCacheLike {
  match(request: Request): Promise<Response | undefined>;
  put(request: Request, response: Response): Promise<void>;
  delete?(request: Request): Promise<boolean>;
}

function getEdgeCache(): EdgeCacheLike | null {
  const maybeCaches = (globalThis as { readonly caches?: { readonly default?: EdgeCacheLike } })
    .caches;
  return maybeCaches?.default ?? null;
}

function slugResolveEdgeCacheKey(slug: string): Request {
  return new Request(
    `https://backchat-edge-cache.internal/v1/resolve/${encodeURIComponent(slug)}`,
    {
      method: "GET",
    },
  );
}

function isCacheableEntryHtmlPath(pathname: string): boolean {
  return pathname === "/" || pathname === "/index.html";
}

function isPublicImmutableCacheControl(headerValue: string | null): boolean {
  if (!headerValue) {
    return false;
  }
  const directives = new Set(
    headerValue
      .toLowerCase()
      .split(",")
      .map((part) => part.trim().split("=")[0]?.trim() ?? "")
      .filter((part) => part.length > 0),
  );
  return directives.has("public") && directives.has("immutable");
}

interface CachedSlugResolution {
  readonly active: boolean;
  readonly locationHint: TunnelLocationHint | null;
  readonly webhookEncPubKey: string | null;
  readonly expiresAt: number;
}

interface CachedNodeAuth {
  readonly locationHint: TunnelLocationHint | null;
  readonly webhookEncPubKey: string | null;
  readonly popBound: boolean;
  readonly expiresAt: number;
}

const slugResolveCache = new Map<string, CachedSlugResolution>();
const nodeAuthCache = new Map<string, CachedNodeAuth>();
let cachedTunnelPolicy: {
  readonly policy: TunnelPolicySummary;
  readonly expiresAt: number;
} | null = null;

function policyEdgeCacheKey(): Request {
  return new Request("https://backchat-edge-cache.internal/v1/tunnel-policy", { method: "GET" });
}

function invalidatePolicyCache(ctx?: ExecutionContext): void {
  cachedTunnelPolicy = null;
  const edgeCache = getEdgeCache();
  if (edgeCache && typeof edgeCache.delete === "function") {
    const del = edgeCache.delete(policyEdgeCacheKey()).catch(() => false);
    if (ctx && typeof ctx.waitUntil === "function") ctx.waitUntil(del);
    else void del;
  }
}

function invalidateSlugCaches(slug: string, ctx?: ExecutionContext): void {
  slugResolveCache.delete(slug);
  for (const key of nodeAuthCache.keys()) {
    if (key.startsWith(`${slug}:`)) {
      nodeAuthCache.delete(key);
    }
  }
  const edgeCache = getEdgeCache();
  if (edgeCache && typeof edgeCache.delete === "function") {
    const deletePromise = edgeCache.delete(slugResolveEdgeCacheKey(slug)).catch(() => false);
    if (ctx && typeof ctx.waitUntil === "function") {
      ctx.waitUntil(deletePromise);
    } else {
      void deletePromise;
    }
  }
}

function readCloudflareMetadata(request: Request): {
  readonly continent?: string;
  readonly country?: string;
  readonly longitude?: string | number;
  readonly colo?: string;
} | null {
  const raw = (request as Request & { readonly cf?: unknown }).cf;
  if (!raw || typeof raw !== "object") {
    return null;
  }
  const cf = raw as Record<string, unknown>;
  return {
    ...(typeof cf.continent === "string" ? { continent: cf.continent } : {}),
    ...(typeof cf.country === "string" ? { country: cf.country } : {}),
    ...(typeof cf.longitude === "string" || typeof cf.longitude === "number"
      ? { longitude: cf.longitude }
      : {}),
    ...(typeof cf.colo === "string" ? { colo: cf.colo } : {}),
  };
}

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

function getNodeStub(
  env: TunnelWorkerEnv,
  slug: string,
  locationHint?: string | null,
): DurableObjectStub {
  const id = env.TUNNEL_NODE.idFromName(slug);
  if (locationHint && isValidLocationHint(locationHint)) {
    return env.TUNNEL_NODE.get(id, { locationHint });
  }
  return env.TUNNEL_NODE.get(id);
}

async function resolveSlugCached(
  slug: string,
  env: TunnelWorkerEnv,
  ctx?: ExecutionContext,
): Promise<{
  readonly active: boolean;
  readonly locationHint: TunnelLocationHint | null;
  readonly webhookEncPubKey: string | null;
}> {
  const now = Date.now();
  const cached = slugResolveCache.get(slug);
  if (cached && cached.expiresAt > now) {
    return {
      active: cached.active,
      locationHint: cached.locationHint,
      webhookEncPubKey: cached.webhookEncPubKey,
    };
  }

  // Zero-cost Edge Cache lookup avoids a cross-region RegistryDO hop on cold Worker isolates.
  const edgeCache = getEdgeCache();
  const edgeKey = edgeCache ? slugResolveEdgeCacheKey(slug) : null;
  if (edgeCache && edgeKey) {
    try {
      const edgeHit = await edgeCache.match(edgeKey);
      if (edgeHit && edgeHit.ok) {
        const parsed = (await edgeHit.json()) as {
          active?: boolean;
          locationHint?: string | null;
          webhookEncPubKey?: string | null;
        };
        if (parsed.active === true) {
          const locationHint =
            typeof parsed.locationHint === "string" && isValidLocationHint(parsed.locationHint)
              ? parsed.locationHint
              : null;
          const webhookEncPubKey =
            typeof parsed.webhookEncPubKey === "string" && parsed.webhookEncPubKey.trim().length > 0
              ? parsed.webhookEncPubKey.trim()
              : null;
          slugResolveCache.set(slug, {
            active: true,
            locationHint,
            webhookEncPubKey,
            expiresAt: now + RESOLVE_CACHE_ACTIVE_TTL_MS,
          });
          return { active: true, locationHint, webhookEncPubKey };
        }
      }
    } catch {}
  }

  const registry = getRegistryStub(env);
  const resolveRes = await registry.fetch(`https://registry.internal/internal/resolve/${slug}`);
  if (!resolveRes.ok) {
    slugResolveCache.set(slug, {
      active: false,
      locationHint: null,
      webhookEncPubKey: null,
      expiresAt: now + RESOLVE_CACHE_INACTIVE_TTL_MS,
    });
    return { active: false, locationHint: null, webhookEncPubKey: null };
  }
  const resolved = (await resolveRes.json()) as {
    active?: boolean;
    locationHint?: string | null;
    webhookEncPubKey?: string | null;
  };
  const active = resolved.active === true;
  const locationHint =
    typeof resolved.locationHint === "string" && isValidLocationHint(resolved.locationHint)
      ? resolved.locationHint
      : null;
  const webhookEncPubKey =
    typeof resolved.webhookEncPubKey === "string" && resolved.webhookEncPubKey.trim().length > 0
      ? resolved.webhookEncPubKey.trim()
      : null;
  slugResolveCache.set(slug, {
    active,
    locationHint,
    webhookEncPubKey,
    expiresAt: now + (active ? RESOLVE_CACHE_ACTIVE_TTL_MS : RESOLVE_CACHE_INACTIVE_TTL_MS),
  });
  if (active && edgeCache && edgeKey) {
    const edgeResponse = new Response(
      JSON.stringify({ active: true, locationHint, webhookEncPubKey }),
      {
        status: 200,
        headers: {
          "content-type": "application/json; charset=utf-8",
          "cache-control": `public, max-age=${RESOLVE_EDGE_CACHE_TTL_SECONDS}`,
        },
      },
    );
    const putPromise = edgeCache.put(edgeKey, edgeResponse).catch(() => {});
    if (ctx && typeof ctx.waitUntil === "function") {
      ctx.waitUntil(putPromise);
    } else {
      void putPromise;
    }
  }
  return { active, locationHint, webhookEncPubKey };
}

function stripInternalTunnelHeaders(headers: Headers): void {
  const toDelete: Array<string> = [];
  headers.forEach((_value, rawKey) => {
    const key = rawKey.toLowerCase();
    if (
      key.startsWith("x-backchat-internal-") ||
      key === "x-backchat-sealed-webhook" ||
      key === "x-backchat-sealed-webhook-method"
    ) {
      toDelete.push(rawKey);
    }
  });
  for (const key of toDelete) {
    headers.delete(key);
  }
}

async function authenticateNodeRequest(
  request: Request,
  env: TunnelWorkerEnv,
  options: {
    readonly allowCache?: boolean;
    readonly locationHint?: TunnelLocationHint;
    readonly ctx?: ExecutionContext;
  } = {},
): Promise<
  | {
      readonly ok: true;
      readonly slug: string;
      readonly environmentId: string;
      readonly locationHint: TunnelLocationHint | null;
      readonly popBound: boolean;
      readonly webhookEncPubKey: string | null;
    }
  | { readonly ok: false; readonly response: Response }
> {
  const nodeToken = extractBearerToken(request.headers.get("authorization"));
  const slug = request.headers.get("x-backchat-slug")?.trim().toLowerCase() ?? "";
  const environmentId = request.headers.get("x-backchat-environment-id")?.trim() ?? "";
  if (!nodeToken || !isValidSlug(slug) || !environmentId) {
    return { ok: false, response: jsonResponse({ error: "missing_tunnel_credentials" }, 401) };
  }

  const popTs = request.headers.get("x-backchat-pop-ts")?.trim() ?? "";
  const popNonce = request.headers.get("x-backchat-pop-nonce")?.trim() ?? "";
  const popSig = request.headers.get("x-backchat-pop-sig")?.trim() ?? "";
  const instanceId = request.headers.get("x-backchat-instance-id")?.trim() ?? "";
  const identityPubKey = request.headers.get("x-backchat-identity-pubkey")?.trim() ?? "";
  const webhookEncPubKeyHeader = request.headers.get("x-backchat-webhook-enc-pubkey")?.trim() ?? "";
  const hasPopHeaders = popTs.length > 0 || popNonce.length > 0 || popSig.length > 0;
  const hasBindKeyHeaders = identityPubKey.length > 0 || webhookEncPubKeyHeader.length > 0;

  const cacheKey = `${slug}:${environmentId}:${await sha256Hex(nodeToken)}`;
  if (options.allowCache && !hasPopHeaders && !hasBindKeyHeaders) {
    const cached = nodeAuthCache.get(cacheKey);
    if (cached && !cached.popBound && cached.expiresAt > Date.now()) {
      return {
        ok: true,
        slug,
        environmentId,
        locationHint: cached.locationHint,
        popBound: false,
        webhookEncPubKey: cached.webhookEncPubKey,
      };
    }
  }

  const requestUrl = new URL(request.url);
  const registry = getRegistryStub(env);
  const verifyRes = await registry.fetch("https://registry.internal/internal/verify-connect", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      slug,
      environmentId,
      nodeToken,
      popMethod: request.method.toUpperCase(),
      popPath: requestUrl.pathname,
      ...(popTs.length > 0 ? { popTs } : {}),
      ...(popNonce.length > 0 ? { popNonce } : {}),
      ...(popSig.length > 0 ? { popSig } : {}),
      ...(instanceId.length > 0 ? { instanceId } : {}),
      ...(identityPubKey.length > 0 ? { identityPubKey } : {}),
      ...(webhookEncPubKeyHeader.length > 0 ? { webhookEncPubKey: webhookEncPubKeyHeader } : {}),
      ...(options.locationHint ? { locationHint: options.locationHint } : {}),
    }),
  });
  if (!verifyRes.ok) {
    const clonedBody = (await verifyRes
      .clone()
      .json()
      .catch(() => null)) as {
      error?: string;
      revoked?: boolean;
    } | null;
    if (clonedBody?.error === "token_reuse_revoked" && clonedBody.revoked === true) {
      invalidateSlugCaches(slug, options.ctx);
      await getNodeStub(env, slug, options.locationHint).fetch(
        "https://node.internal/__tunnel/revoke",
        { method: "POST" },
      );
    }
    return { ok: false, response: verifyRes };
  }
  const verified = (await verifyRes.json().catch(() => ({}))) as {
    locationHint?: string | null;
    identityPubKey?: string | null;
    webhookEncPubKey?: string | null;
    keysBound?: boolean;
  };
  const locationHint =
    typeof verified.locationHint === "string" && isValidLocationHint(verified.locationHint)
      ? verified.locationHint
      : (options.locationHint ?? null);
  const webhookEncPubKey =
    typeof verified.webhookEncPubKey === "string" && verified.webhookEncPubKey.trim().length > 0
      ? verified.webhookEncPubKey.trim()
      : null;
  const popBound =
    typeof verified.identityPubKey === "string" && verified.identityPubKey.trim().length > 0;

  if (verified.keysBound === true) {
    invalidateSlugCaches(slug, options.ctx);
  }

  if (!popBound) {
    nodeAuthCache.set(cacheKey, {
      locationHint,
      webhookEncPubKey,
      popBound: false,
      expiresAt: Date.now() + NODE_AUTH_CACHE_TTL_MS,
    });
  } else {
    nodeAuthCache.delete(cacheKey);
  }
  return { ok: true, slug, environmentId, locationHint, popBound, webhookEncPubKey };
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
  if (!env.CONTROL_HOST) {
    for (const legacy of LEGACY_CONTROL_HOSTS) hosts.add(legacy);
  }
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
  ctx?: ExecutionContext,
): Promise<Response> {
  const dropped = maybeHandleEdgeDroppedPath(request.method.toUpperCase(), url.pathname);
  if (dropped) {
    return dropped;
  }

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
    const [statsRes, pushStatsRes] = await Promise.all([
      registry.fetch("https://registry.internal/internal/stats"),
      registry.fetch("https://registry.internal/internal/push/stats"),
    ]);
    const stats = (await statsRes.json()) as {
      activeNodes?: number;
      totalNodes?: number;
      openBeta?: boolean;
    };
    const pushStats = (await pushStatsRes.json().catch(() => ({}))) as {
      apnsConfigured?: boolean;
      totalDevices?: number;
      totalLiveActivities?: number;
    };
    return jsonResponse({
      ok: true,
      service: "backchat-tunnel",
      tunnelDomain,
      subdomainPrefix,
      openBeta: stats.openBeta === true,
      activeNodes: stats.activeNodes ?? 0,
      totalNodes: stats.totalNodes ?? 0,
      apnsConfigured: pushStats.apnsConfigured ?? isApnsConfigured(env),
      pushDevices: pushStats.totalDevices ?? 0,
      liveActivities: pushStats.totalLiveActivities ?? 0,
    });
  }

  if (url.pathname.startsWith("/api/desktop-updates/")) {
    const filename = decodeURIComponent(url.pathname.slice("/api/desktop-updates/".length));
    return handleDesktopUpdateRequest(request, filename, {
      ...(env.DESKTOP_UPDATE_REPO ? { repo: env.DESKTOP_UPDATE_REPO } : {}),
      ...(env.RELEASES_BUCKET ? { bucket: env.RELEASES_BUCKET } : {}),
      ...(ctx ? { ctx } : {}),
    });
  }

  if (url.pathname.startsWith("/api/desktop-ota/")) {
    return handlePublicDesktopOtaRequest(request, url, env.RELEASES_BUCKET);
  }

  if (url.pathname.startsWith("/api/admin/desktop-ota/")) {
    const denied = await requireAdminAuth(request, env);
    if (denied) return denied;
    return handleAdminDesktopOtaRequest(request, url, env.RELEASES_BUCKET);
  }

  if (request.method === "GET" && url.pathname === "/api/ota/manifest") {
    const internalUrl = new URL("https://registry.internal/internal/ota/manifest");
    internalUrl.search = url.search;
    return registry.fetch(
      new Request(internalUrl.toString(), {
        method: "GET",
        headers: request.headers,
      }),
    );
  }

  if (
    request.method === "GET" &&
    (url.pathname === "/api/v1/config" || url.pathname === "/api/tunnel/policy")
  ) {
    const now = Date.now();
    if (cachedTunnelPolicy && cachedTunnelPolicy.expiresAt > now) {
      return jsonResponse(
        {
          openBeta: cachedTunnelPolicy.policy.openBeta,
          inviteRequired: cachedTunnelPolicy.policy.inviteRequired,
          tunnelDomain,
          subdomainPrefix,
        },
        200,
        { "cache-control": `public, max-age=${POLICY_EDGE_CACHE_TTL_SECONDS}` },
      );
    }
    const edgeCache = getEdgeCache();
    const edgeKey = edgeCache ? policyEdgeCacheKey() : null;
    if (edgeCache && edgeKey) {
      try {
        const hit = await edgeCache.match(edgeKey);
        if (hit && hit.ok) {
          const policy = (await hit.json()) as TunnelPolicySummary;
          cachedTunnelPolicy = { policy, expiresAt: now + POLICY_CACHE_TTL_MS };
          return jsonResponse(
            {
              openBeta: policy.openBeta,
              inviteRequired: policy.inviteRequired,
              tunnelDomain,
              subdomainPrefix,
            },
            200,
            { "cache-control": `public, max-age=${POLICY_EDGE_CACHE_TTL_SECONDS}` },
          );
        }
      } catch {}
    }
    const policyRes = await registry.fetch("https://registry.internal/internal/policy");
    const policy = (await policyRes.json()) as TunnelPolicySummary;
    cachedTunnelPolicy = { policy, expiresAt: now + POLICY_CACHE_TTL_MS };
    if (edgeCache && edgeKey) {
      const edgeRes = new Response(JSON.stringify(policy), {
        status: 200,
        headers: {
          "content-type": "application/json; charset=utf-8",
          "cache-control": `public, max-age=${POLICY_EDGE_CACHE_TTL_SECONDS}`,
        },
      });
      const putPromise = edgeCache.put(edgeKey, edgeRes).catch(() => {});
      if (ctx && typeof ctx.waitUntil === "function") ctx.waitUntil(putPromise);
      else void putPromise;
    }
    return jsonResponse(
      {
        openBeta: policy.openBeta,
        inviteRequired: policy.inviteRequired,
        tunnelDomain,
        subdomainPrefix,
      },
      200,
      { "cache-control": `public, max-age=${POLICY_EDGE_CACHE_TTL_SECONDS}` },
    );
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
      const res = await registry.fetch("https://registry.internal/internal/policy", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: await request.text(),
      });
      if (res.ok) {
        invalidatePolicyCache(ctx);
      }
      return res;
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
    const [listRes, pushStatsRes] = await Promise.all([
      registry.fetch("https://registry.internal/internal/nodes"),
      registry.fetch("https://registry.internal/internal/push/stats"),
    ]);
    const payload = (await listRes.json()) as { nodes: Array<TunnelRegistryNodeSummary> };
    const pushStats = (await pushStatsRes.json().catch(() => ({}))) as {
      apnsConfigured?: boolean;
      totalDevices?: number;
      totalLiveActivities?: number;
      bySlug?: Record<string, { devices: number; liveActivities: number }>;
    };
    const enriched = await Promise.all(
      payload.nodes.map(async (node) => {
        let online = false;
        let lanes: Array<TunnelLane> = [];
        let resumableSessions = 0;
        let connectedAt: string | null = null;
        let colo: string | null = null;
        let rttMs: number | null = null;
        let reconnectCount = 0;
        let totalRequests = 0;
        let bytesIn = 0;
        let bytesOut = 0;
        let rawBytesIn = 0;
        let rawBytesOut = 0;
        let savedBytes = 0;
        let activeWebSockets = 0;
        let heldWebhooks = 0;
        if (node.active) {
          try {
            const statusRes = await getNodeStub(env, node.slug, node.locationHint).fetch(
              "https://node.internal/__tunnel/status",
            );
            const status = (await statusRes.json()) as {
              online?: boolean;
              lanes?: Array<unknown>;
              resumableSessions?: number;
              connectedAt?: string | null;
              colo?: string | null;
              rttMs?: number | null;
              reconnectCount?: number;
              totalRequests?: number;
              bytesIn?: number;
              bytesOut?: number;
              rawBytesIn?: number;
              rawBytesOut?: number;
              savedBytes?: number;
              activeWebSockets?: number;
              heldWebhooks?: number;
            };
            online = status.online === true;
            lanes = Array.isArray(status.lanes)
              ? status.lanes.filter(
                  (lane): lane is TunnelLane => lane === "interactive" || lane === "bulk",
                )
              : [];
            resumableSessions =
              typeof status.resumableSessions === "number" ? status.resumableSessions : 0;
            connectedAt = status.connectedAt ?? null;
            colo = status.colo ?? null;
            rttMs = typeof status.rttMs === "number" ? status.rttMs : null;
            reconnectCount = status.reconnectCount ?? 0;
            totalRequests = status.totalRequests ?? 0;
            bytesIn = status.bytesIn ?? 0;
            bytesOut = status.bytesOut ?? 0;
            rawBytesIn = status.rawBytesIn ?? 0;
            rawBytesOut = status.rawBytesOut ?? 0;
            savedBytes = status.savedBytes ?? 0;
            activeWebSockets = status.activeWebSockets ?? 0;
            heldWebhooks = status.heldWebhooks ?? 0;
          } catch {}
        }
        const slugPush = pushStats.bySlug?.[node.slug];
        return {
          ...node,
          publicUrl: buildPublicUrl(node.slug, env),
          online,
          lanes,
          resumableSessions,
          connectedAt,
          colo,
          rttMs,
          reconnectCount,
          totalRequests,
          bytesIn,
          bytesOut,
          rawBytesIn,
          rawBytesOut,
          savedBytes,
          activeWebSockets,
          heldWebhooks,
          pushDevices: slugPush?.devices ?? 0,
          liveActivities: slugPush?.liveActivities ?? 0,
        };
      }),
    );
    return jsonResponse({
      nodes: enriched,
      push: {
        apnsConfigured: pushStats.apnsConfigured ?? isApnsConfigured(env),
        totalDevices: pushStats.totalDevices ?? 0,
        totalLiveActivities: pushStats.totalLiveActivities ?? 0,
      },
    });
  }

  if (request.method === "GET" && url.pathname === "/api/admin/push/stats") {
    const denied = await requireAdminAuth(request, env);
    if (denied) return denied;
    return registry.fetch("https://registry.internal/internal/push/stats");
  }

  if (
    url.pathname === "/api/admin/ota/releases" ||
    url.pathname.startsWith("/api/admin/ota/releases/") ||
    url.pathname === "/api/admin/ota/rollback"
  ) {
    const denied = await requireAdminAuth(request, env);
    if (denied) return denied;
    const suffix = url.pathname.slice("/api/admin/ota".length);
    const internalUrl = new URL(`https://registry.internal/internal/ota${suffix}`);
    internalUrl.search = url.search;
    return registry.fetch(internalUrl.toString(), {
      method: request.method,
      headers: { "content-type": request.headers.get("content-type") ?? "application/json" },
      ...(request.method !== "GET" && request.method !== "HEAD"
        ? { body: await request.text() }
        : {}),
    });
  }

  if (request.method === "DELETE" && url.pathname.startsWith("/api/admin/nodes/")) {
    const denied = await requireAdminAuth(request, env);
    if (denied) return denied;
    const slug = url.pathname.slice("/api/admin/nodes/".length).trim().toLowerCase();
    if (!isValidSlug(slug)) {
      return jsonResponse({ error: "invalid_slug" }, 400);
    }
    const resolvedBefore = await resolveSlugCached(slug, env).catch(() => null);
    const revokeRes = await registry.fetch(`https://registry.internal/internal/nodes/${slug}`, {
      method: "DELETE",
    });
    invalidateSlugCaches(slug, ctx);
    if (revokeRes.ok) {
      await getNodeStub(env, slug, resolvedBefore?.locationHint).fetch(
        "https://node.internal/__tunnel/revoke",
        {
          method: "POST",
        },
      );
    }
    return revokeRes;
  }

  if (
    request.method === "POST" &&
    (url.pathname === "/api/v1/devices/register" || url.pathname === "/api/nodes/register")
  ) {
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
    const cf = readCloudflareMetadata(request);
    const locationHint = deriveLocationHint(cf);
    const registerRes = await registry.fetch("https://registry.internal/internal/register", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        ...rawBody,
        clientIpHash,
        ...(locationHint ? { locationHint } : {}),
      }),
    });
    if (!registerRes.ok) {
      return registerRes;
    }
    const data = (await registerRes.json()) as {
      slug: string;
      environmentId: string;
      label: string | null;
      nodeToken: string;
      locationHint?: string | null;
      createdAt: string;
    };
    invalidateSlugCaches(data.slug, ctx);
    const hostname = buildPublicHostname(data.slug, env);
    return jsonResponse(
      {
        ...data,
        publicUrl: `https://${hostname}`,
      },
      201,
    );
  }

  if (
    url.pathname === "/api/push/devices" ||
    url.pathname.startsWith("/api/push/devices/") ||
    url.pathname === "/api/push/live-activities" ||
    url.pathname === "/api/push/publish" ||
    url.pathname === "/api/push/snapshot"
  ) {
    const auth = await authenticateNodeRequest(request, env, {
      allowCache: url.pathname === "/api/push/publish" || url.pathname === "/api/push/snapshot",
    });
    if (!auth.ok) {
      return auth.response;
    }
    if (request.method === "GET" && url.pathname === "/api/push/snapshot") {
      return registry.fetch(`https://registry.internal/internal/push/snapshot/${auth.slug}`);
    }
    if (request.method === "DELETE" && url.pathname.startsWith("/api/push/devices/")) {
      const deviceId = url.pathname.slice("/api/push/devices/".length).trim();
      return registry.fetch(
        `https://registry.internal/internal/push/devices/${auth.slug}/${encodeURIComponent(deviceId)}`,
        { method: "DELETE" },
      );
    }
    if (request.method === "POST") {
      let body: Record<string, unknown>;
      try {
        body = (await request.json()) as Record<string, unknown>;
      } catch {
        return jsonResponse({ error: "invalid_json" }, 400);
      }
      const suffix = url.pathname.slice("/api/push".length);
      return registry.fetch(`https://registry.internal/internal/push${suffix}`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          ...body,
          slug: auth.slug,
          environmentId:
            typeof body.environmentId === "string" && body.environmentId.trim().length > 0
              ? body.environmentId
              : auth.environmentId,
        }),
      });
    }
    return jsonResponse({ error: "method_not_allowed" }, 405);
  }

  if (
    (url.pathname === "/api/v1/bootstrap" || url.pathname === "/api/tunnel/warm-bootstrap") &&
    (request.method === "PUT" || request.method === "DELETE")
  ) {
    const auth = await authenticateNodeRequest(request, env, { allowCache: true });
    if (!auth.ok) {
      return auth.response;
    }
    const nodeStub = getNodeStub(env, auth.slug, auth.locationHint);
    const forwardHeaders = new Headers();
    for (const headerName of [
      "content-type",
      "content-encoding",
      "x-backchat-warm-seq",
      "x-backchat-warm-encrypted",
    ]) {
      const value = request.headers.get(headerName);
      if (value) forwardHeaders.set(headerName, value);
    }
    return nodeStub.fetch("https://node.internal/__tunnel/warm-bootstrap", {
      method: request.method,
      headers: forwardHeaders,
      ...(request.method === "PUT" ? { body: await request.arrayBuffer() } : {}),
    });
  }

  if (
    url.pathname === "/api/p2p/host" ||
    url.pathname === "/api/p2p/offer" ||
    url.pathname === "/api/p2p/stats"
  ) {
    const auth = await authenticateNodeRequest(request, env, {
      allowCache: true,
    });
    if (!auth.ok) {
      return auth.response;
    }
    const suffix = url.pathname.slice("/api/p2p".length);
    const nodeStub = getNodeStub(env, auth.slug, auth.locationHint);
    return nodeStub.fetch(`https://node.internal/__tunnel/p2p${suffix}`, {
      method: request.method,
      headers: { "content-type": request.headers.get("content-type") ?? "application/json" },
      ...(request.method !== "GET" && request.method !== "HEAD"
        ? { body: await request.text() }
        : {}),
    });
  }

  if (request.method === "POST" && url.pathname === "/api/v1/devices/rotate-token") {
    const auth = await authenticateNodeRequest(request, env, {
      allowCache: false,
      ...(ctx ? { ctx } : {}),
    });
    if (!auth.ok) {
      return auth.response;
    }
    const rotateRes = await registry.fetch("https://registry.internal/internal/rotate-token", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        slug: auth.slug,
        environmentId: auth.environmentId,
      }),
    });
    if (rotateRes.ok) {
      invalidateSlugCaches(auth.slug, ctx);
    }
    return rotateRes;
  }

  if (
    request.method === "GET" &&
    (url.pathname === "/api/v1/stream" || url.pathname === "/api/tunnel/connect")
  ) {
    if (request.headers.get("upgrade")?.toLowerCase() !== "websocket") {
      return jsonResponse({ error: "websocket_upgrade_required" }, 426);
    }
    const cf = readCloudflareMetadata(request);
    const derivedLocationHint = deriveLocationHint(cf);
    const auth = await authenticateNodeRequest(request, env, {
      allowCache: false,
      ...(derivedLocationHint ? { locationHint: derivedLocationHint } : {}),
      ...(ctx ? { ctx } : {}),
    });
    if (!auth.ok) {
      return auth.response;
    }

    const effectiveLocationHint = auth.locationHint ?? derivedLocationHint ?? null;
    slugResolveCache.set(auth.slug, {
      active: true,
      locationHint: effectiveLocationHint,
      webhookEncPubKey: auth.webhookEncPubKey,
      expiresAt: Date.now() + RESOLVE_CACHE_ACTIVE_TTL_MS,
    });

    const clientIp =
      request.headers.get("cf-connecting-ip")?.trim() ||
      request.headers.get("x-forwarded-for")?.split(",")[0]?.trim() ||
      "";
    const clientIpHash = clientIp ? await sha256Hex(`ip:${clientIp}`) : "";

    const nodeStub = getNodeStub(env, auth.slug, effectiveLocationHint);
    const wantsSecurityReport =
      request.headers.has("x-backchat-identity-pubkey") ||
      request.headers.has("x-backchat-webhook-enc-pubkey");
    const connectHeaders = new Headers(request.headers);
    stripInternalTunnelHeaders(connectHeaders);
    connectHeaders.delete("x-backchat-identity-pubkey");
    connectHeaders.delete("x-backchat-webhook-enc-pubkey");
    connectHeaders.set("x-backchat-internal-slug", auth.slug);
    if (clientIpHash) {
      connectHeaders.set("x-backchat-internal-client-ip-hash", clientIpHash);
    }
    if (auth.popBound) {
      connectHeaders.set("x-backchat-internal-pop-bound", "1");
    }
    if (wantsSecurityReport) {
      connectHeaders.set("x-backchat-internal-report-security", "1");
    }
    if (auth.webhookEncPubKey) {
      connectHeaders.set("x-backchat-internal-webhook-enc-pubkey", auth.webhookEncPubKey);
    }
    if (cf?.colo) {
      connectHeaders.set("x-backchat-colo", cf.colo);
    }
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
  ctx?: ExecutionContext,
): Promise<Response> {
  const method = request.method.toUpperCase();
  if (method === "CONNECT") {
    return jsonResponse({ error: "method_not_allowed" }, 405);
  }

  // Drop Cloudflare RUM beacons (/cdn-cgi/*) and obvious vulnerability scanner probes at the Worker edge
  // before touching RegistryDO or NodeDO.
  const dropped = maybeHandleEdgeDroppedPath(method, url.pathname);
  if (dropped) {
    return dropped;
  }

  const resolved = await resolveSlugCached(slug, env, ctx);
  if (!resolved.active) {
    return jsonResponse({ error: "not_found" }, 404);
  }

  const edgePreflight = maybeHandleEdgeCorsPreflight(request, url.pathname);
  if (edgePreflight) {
    return edgePreflight;
  }

  const publicHost = (request.headers.get("host") ?? url.host).trim().toLowerCase();
  const isGetOrHead = method === "GET" || method === "HEAD";
  const isNotUpgrade = request.headers.get("upgrade")?.toLowerCase() !== "websocket";
  const isImmutableAssetCandidate =
    isGetOrHead &&
    isNotUpgrade &&
    !request.headers.has("range") &&
    IMMUTABLE_ASSET_PATH_RE.test(url.pathname);
  const isEntryHtmlCandidate =
    isGetOrHead &&
    isNotUpgrade &&
    !request.headers.has("authorization") &&
    !request.headers.has("range") &&
    isCacheableEntryHtmlPath(url.pathname) &&
    url.search === "";

  const edgeCache = isImmutableAssetCandidate || isEntryHtmlCandidate ? getEdgeCache() : null;
  const cacheKey = edgeCache
    ? new Request(`https://${publicHost}${url.pathname}${url.search}`, { method: "GET" })
    : null;

  if (edgeCache && cacheKey) {
    try {
      const cached = await edgeCache.match(cacheKey);
      if (cached) {
        if (method === "HEAD") {
          return new Response(null, {
            status: cached.status,
            statusText: cached.statusText,
            headers: cached.headers,
          });
        }
        return cached;
      }
    } catch {}
  }

  const forwardedHeaders = new Headers(request.headers);
  stripInternalTunnelHeaders(forwardedHeaders);
  forwardedHeaders.set("x-backchat-public-host", publicHost);
  forwardedHeaders.set("x-backchat-internal-slug", slug);
  if (resolved.webhookEncPubKey) {
    forwardedHeaders.set("x-backchat-internal-webhook-enc-pubkey", resolved.webhookEncPubKey);
  }

  const forwardedRequest = new Request(request, {
    headers: forwardedHeaders,
  });
  const response = await getNodeStub(env, slug, resolved.locationHint).fetch(forwardedRequest);

  const contentType = response.headers.get("content-type")?.toLowerCase() ?? "";
  const shouldEdgeCacheImmutable =
    isImmutableAssetCandidate &&
    isPublicImmutableCacheControl(response.headers.get("cache-control"));
  const shouldEdgeCacheEntryHtml =
    isEntryHtmlCandidate &&
    contentType.includes("text/html") &&
    !response.headers.get("cache-control")?.toLowerCase().includes("private");

  if (
    edgeCache &&
    cacheKey &&
    method === "GET" &&
    response.status === 200 &&
    !response.headers.has("set-cookie") &&
    (shouldEdgeCacheImmutable || shouldEdgeCacheEntryHtml)
  ) {
    const cleanHeaders = new Headers(response.headers);
    cleanHeaders.delete("set-cookie");
    if (shouldEdgeCacheEntryHtml) {
      cleanHeaders.set(
        "cache-control",
        `public, max-age=${ENTRY_HTML_EDGE_TTL_SECONDS}, stale-while-revalidate=300`,
      );
    }
    const cacheable = new Response(response.clone().body, {
      status: response.status,
      statusText: response.statusText,
      headers: cleanHeaders,
    });
    const putPromise = edgeCache.put(cacheKey, cacheable).catch(() => {});
    if (ctx && typeof ctx.waitUntil === "function") {
      ctx.waitUntil(putPromise);
    } else {
      void putPromise;
    }
  }

  return response;
}

export default {
  async fetch(request: Request, env: TunnelWorkerEnv, ctx?: ExecutionContext): Promise<Response> {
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
      return handleControlRequest(request, url, env, ctx);
    }

    const dataSlug = parseTunnelSlugFromHost(hostHeader, tunnelDomain, subdomainPrefix);
    if (dataSlug !== null) {
      return handleDataPlaneRequest(request, url, dataSlug, env, ctx);
    }

    // Pass through non-tunnel subdomains on *.openma.ai (e.g. backchat.openma.ai, app.openma.ai, www.openma.ai)
    // untouched to their Custom Domain Workers / origin.
    if (normalizedHost.endsWith(`.${tunnelDomain}`)) {
      return fetch(request);
    }

    return jsonResponse({ error: "not_found" }, 404);
  },
};
