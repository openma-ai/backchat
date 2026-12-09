import {
  connectionRouteId,
  connectionRouteKind,
  connectionRoutes,
  routeHttpBaseUrl,
  type ConnectionCatalogEntry,
  type ConnectionRouteKind,
} from "@t3tools/client-runtime/connection";
import {
  AuthStandardClientScopes,
  sessionGrantsScope,
  type AuthGrantScope,
  type AuthSessionState,
} from "@t3tools/contracts";

export interface DesktopShareablePairingRoute {
  readonly id: string;
  readonly baseUrl: string;
  readonly host: string;
  readonly kind: ConnectionRouteKind;
  readonly isHttps: boolean;
}

const ROUTE_SHARE_PRIORITY: Readonly<Record<ConnectionRouteKind, number>> = {
  public: 0,
  tailnet: 1,
  vpn: 2,
  lan: 3,
  loopback: 4,
  relay: 5,
  ssh: 6,
};

function normalizeBaseUrl(raw: string): { baseUrl: string; host: string; isHttps: boolean } | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  try {
    const parsed = new URL(trimmed.includes("://") ? trimmed : `https://${trimmed}`);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return null;
    parsed.pathname = "/";
    parsed.search = "";
    parsed.hash = "";
    return {
      baseUrl: parsed.toString().replace(/\/$/, ""),
      host: parsed.host,
      isHttps: parsed.protocol === "https:",
    };
  } catch {
    return null;
  }
}

function classifyUrlKind(host: string): ConnectionRouteKind {
  const hostname = host
    .replace(/:\d+$/, "")
    .replace(/^\[|\]$/g, "")
    .toLowerCase();
  if (hostname === "localhost" || hostname === "127.0.0.1" || hostname === "::1") {
    return "loopback";
  }
  if (hostname.endsWith(".ts.net")) {
    return "tailnet";
  }
  if (
    /^10\./.test(hostname) ||
    /^192\.168\./.test(hostname) ||
    /^172\.(1[6-9]|2\d|3[01])\./.test(hostname) ||
    hostname.endsWith(".local")
  ) {
    return "lan";
  }
  return "public";
}

function shareRank(route: DesktopShareablePairingRoute): number {
  const base = ROUTE_SHARE_PRIORITY[route.kind] * 2;
  return route.isHttps ? base : base + 1;
}

/**
 * Selects HTTP/HTTPS routes of a connected remote environment ranked for cross-device sharing:
 * public HTTPS (e.g. Backchat Tunnel) first, then Tailnet, VPN, LAN, and loopback last.
 */
export function selectDesktopShareablePairingRoutes(input: {
  readonly entry?: ConnectionCatalogEntry | undefined;
  readonly fallbackDisplayUrl?: string | null | undefined;
}): ReadonlyArray<DesktopShareablePairingRoute> {
  const seen = new Set<string>();
  const collected: Array<DesktopShareablePairingRoute> = [];

  if (input.entry !== undefined) {
    for (const route of connectionRoutes(input.entry)) {
      const httpBaseUrl = routeHttpBaseUrl(route);
      if (httpBaseUrl === null) continue;
      const normalized = normalizeBaseUrl(httpBaseUrl);
      if (normalized === null || seen.has(normalized.baseUrl)) continue;
      seen.add(normalized.baseUrl);
      collected.push({
        id: connectionRouteId(route.target),
        baseUrl: normalized.baseUrl,
        host: normalized.host,
        kind: connectionRouteKind(route),
        isHttps: normalized.isHttps,
      });
    }
  }

  if (collected.length === 0 && input.fallbackDisplayUrl) {
    const normalized = normalizeBaseUrl(input.fallbackDisplayUrl);
    if (normalized !== null) {
      collected.push({
        id: "fallback",
        baseUrl: normalized.baseUrl,
        host: normalized.host,
        kind: classifyUrlKind(normalized.host),
        isHttps: normalized.isHttps,
      });
    }
  }

  const nonLoopback = collected.filter((route) => route.kind !== "loopback");
  const candidates = nonLoopback.length > 0 ? nonLoopback : collected;
  return candidates.toSorted((left, right) => shareRank(left) - shareRank(right));
}

export function buildDesktopShareablePairingUrl(baseUrl: string, credential: string): string {
  const normalized = normalizeBaseUrl(baseUrl);
  const token = credential.trim();
  if (!normalized || !token) return "";
  const url = new URL(`${normalized.baseUrl}/pair`);
  url.hash = new URLSearchParams([["token", token]]).toString();
  return url.toString();
}

export function resolveDesktopDelegatablePairingScopes(
  session: AuthSessionState | null,
): ReadonlyArray<AuthGrantScope> {
  if (session === null || !session.authenticated) return [];
  return AuthStandardClientScopes.filter((scope) => sessionGrantsScope(session, scope));
}
