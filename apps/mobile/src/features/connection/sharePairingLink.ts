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
import { QrCode } from "@t3tools/shared/qrCode";

export interface ShareablePairingRoute {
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

function shareRank(route: ShareablePairingRoute): number {
  const base = ROUTE_SHARE_PRIORITY[route.kind] * 2;
  return route.isHttps ? base : base + 1;
}

/**
 * Selects HTTP/HTTPS routes of a connected environment ranked for cross-device sharing:
 * public HTTPS (e.g. Backchat Tunnel) first, then Tailnet, VPN, LAN, and loopback last.
 */
export function selectShareablePairingRoutes(
  entry: ConnectionCatalogEntry | undefined,
  fallbackDisplayUrl?: string,
): ReadonlyArray<ShareablePairingRoute> {
  const seen = new Set<string>();
  const collected: Array<ShareablePairingRoute> = [];

  if (entry !== undefined) {
    for (const route of connectionRoutes(entry)) {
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

  if (collected.length === 0 && fallbackDisplayUrl) {
    const normalized = normalizeBaseUrl(fallbackDisplayUrl);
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
  return [...candidates].sort((left, right) => shareRank(left) - shareRank(right));
}

/**
 * Builds the canonical universal pairing URL (`https://host/pair#token=CODE`)
 * accepted by mobile QR scanning, mobile/desktop paste, and direct browser opening.
 */
export function buildShareablePairingUrl(baseUrl: string, credential: string): string {
  const normalized = normalizeBaseUrl(baseUrl);
  const token = credential.trim();
  if (!normalized || !token) return "";
  const url = new URL(`${normalized.baseUrl}/pair`);
  url.hash = new URLSearchParams([["token", token]]).toString();
  return url.toString();
}

/**
 * Restricts newly minted pairing credentials to scopes the current client session
 * actually holds, avoiding privilege escalation or scope-rejected issuance.
 */
export function resolveDelegatablePairingScopes(
  session: AuthSessionState | null,
): ReadonlyArray<AuthGrantScope> {
  if (session === null || !session.authenticated) return [];
  return AuthStandardClientScopes.filter((scope) => sessionGrantsScope(session, scope));
}

/**
 * Encodes `value` into a compact single-path SVG QR representation for `react-native-svg`.
 */
export function buildQrSvgPath(
  value: string,
  marginSize = 2,
): { readonly viewBoxSize: number; readonly pathData: string } {
  const qr = QrCode.encodeText(value, QrCode.Ecc.MEDIUM);
  const commands: Array<string> = [];
  for (let y = 0; y < qr.size; y += 1) {
    let runStart = -1;
    for (let x = 0; x <= qr.size; x += 1) {
      const dark = x < qr.size && qr.getModule(x, y);
      if (dark && runStart === -1) {
        runStart = x;
      } else if (!dark && runStart !== -1) {
        const width = x - runStart;
        commands.push(`M${runStart + marginSize},${y + marginSize}h${width}v1h-${width}z`);
        runStart = -1;
      }
    }
  }
  return {
    viewBoxSize: qr.size + marginSize * 2,
    pathData: commands.join(""),
  };
}
