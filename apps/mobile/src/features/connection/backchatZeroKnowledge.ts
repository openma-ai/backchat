import * as Schema from "effect/Schema";

export const BACKCHAT_QUIC_P2P_MODULE_NAME = "BackchatQuicP2p";
export const DEFAULT_BACKCHAT_P2P_ALPN = "backchat-p2p/1";
export const DEFAULT_BACKCHAT_P2P_TIMEOUT_MS = 300;
export const DEFAULT_BACKCHAT_STUN_HOST = "stun.cloudflare.com";
export const DEFAULT_BACKCHAT_STUN_PORT = 3478;

const SHA256_HEX_RE = /^[0-9a-f]{64}$/;

export interface BackchatP2pCandidate {
  readonly kind: string;
  readonly ip: string;
  readonly port: number;
  readonly priority?: number;
}

export interface BackchatP2pConnectOptions {
  readonly candidates: ReadonlyArray<BackchatP2pCandidate>;
  readonly expectedCertSha256: string;
  readonly alpn?: string;
  readonly timeoutMs?: number;
}

export type BackchatP2pConnectResult =
  | {
      readonly connected: true;
      readonly sessionId: string;
      readonly localProxyUrl: string;
      readonly remoteIp: string;
      readonly remotePort: number;
      readonly kind: string;
    }
  | {
      readonly connected: false;
      readonly reason: string;
    };

export interface BackchatQuicP2pNativeModule {
  readonly isAvailable: () => Promise<boolean>;
  readonly discoverCandidates: (
    stunHost: string,
    stunPort: number,
    timeoutMs: number,
  ) => Promise<ReadonlyArray<BackchatP2pCandidate>>;
  readonly connectP2p: (options: BackchatP2pConnectOptions) => Promise<BackchatP2pConnectResult>;
  readonly disconnectP2p: (sessionId: string) => Promise<void>;
}

export interface BackchatTransportSelection {
  readonly mode: "quic_p2p" | "e2ee_relay";
  readonly httpBaseUrl: string;
  readonly wsBaseUrl: string;
  readonly e2eeFingerprint: string | null;
  readonly p2pSessionId?: string;
}

export type BackchatP2pPolicy = "lan_only" | "lan_and_wan" | "relay_only";

export interface BackchatCachedLanTarget {
  readonly candidates: ReadonlyArray<BackchatP2pCandidate>;
  readonly certSha256: string;
  readonly alpn?: string;
}

export interface NegotiateBackchatTransportInput {
  readonly relayPublicUrl: string;
  readonly authHeader: string;
  readonly e2eeFingerprint: string | null;
  /** Default `lan_only`: zero external STUN/UDP traffic; `lan_and_wan` enables opt-in WAN P2P. */
  readonly p2pPolicy?: BackchatP2pPolicy;
  /** Optional cached LAN endpoint for 0-RTT local QUIC connect before touching the overseas relay. */
  readonly cachedLanTarget?: BackchatCachedLanTarget | null;
  readonly p2pTimeoutMs?: number;
  readonly stunHost?: string;
  readonly stunPort?: number;
  readonly fetchFn?: typeof fetch;
  readonly nativeModule?: BackchatQuicP2pNativeModule | null;
}

interface SignaledHostOfferAnswer {
  readonly certSha256: string;
  readonly e2eeFingerprint: string | null;
  readonly candidates: ReadonlyArray<BackchatP2pCandidate>;
  readonly alpn: string;
}

export class BackchatFingerprintMismatchError extends Schema.TaggedError<BackchatFingerprintMismatchError>()(
  "BackchatFingerprintMismatchError",
  {
    expectedFingerprint: Schema.String,
    receivedFingerprint: Schema.NullOr(Schema.String),
  },
) {
  override get message(): string {
    return `Backchat E2EE fingerprint mismatch: expected ${this.expectedFingerprint}, received ${this.receivedFingerprint ?? "<missing>"}`;
  }
}

function normalizeFingerprint(value: string | null | undefined): string | null {
  if (typeof value !== "string") return null;
  const normalized = value.trim().toLowerCase();
  return normalized.length > 0 ? normalized : null;
}

function normalizeBaseUrl(rawUrl: string): string {
  return rawUrl.trim().replace(/\/+$/, "");
}

function toWebSocketBaseUrl(httpBaseUrl: string): string {
  return httpBaseUrl.replace(/^http/i, "ws");
}

function parseCandidateList(value: unknown): ReadonlyArray<BackchatP2pCandidate> {
  if (!Array.isArray(value)) return [];
  const parsed: Array<BackchatP2pCandidate> = [];
  for (const item of value) {
    if (typeof item !== "object" || item === null) continue;
    const record = item as Record<string, unknown>;
    const ip = typeof record.ip === "string" ? record.ip.trim() : "";
    const port = typeof record.port === "number" ? record.port : Number.NaN;
    const kind =
      typeof record.kind === "string" && record.kind.trim().length > 0
        ? record.kind.trim()
        : "unknown";
    if (!ip || !Number.isInteger(port) || port < 1 || port > 65_535) {
      continue;
    }
    const priority =
      typeof record.priority === "number" && Number.isFinite(record.priority)
        ? record.priority
        : undefined;
    parsed.push(priority !== undefined ? { kind, ip, port, priority } : { kind, ip, port });
  }
  return parsed;
}

function parseSignaledAnswer(payload: unknown): SignaledHostOfferAnswer | null {
  if (typeof payload !== "object" || payload === null) return null;
  const record = payload as Record<string, unknown>;
  const certSha256 =
    typeof record.certSha256 === "string" ? record.certSha256.trim().toLowerCase() : "";
  const e2eeFingerprint = normalizeFingerprint(
    typeof record.e2eeFingerprint === "string" ? record.e2eeFingerprint : null,
  );
  const candidates = parseCandidateList(record.candidates);
  const rawAlpn = typeof record.alpn === "string" ? record.alpn.trim() : "";
  const alpn = rawAlpn.length > 0 ? rawAlpn : DEFAULT_BACKCHAT_P2P_ALPN;
  return { certSha256, e2eeFingerprint, candidates, alpn };
}

/**
 * Safely loads the optional `BackchatQuicP2p` Expo native module without crashing on
 * Android, Web, Jest, or Vitest environments where Expo native bindings are unavailable.
 */
export async function loadBackchatQuicP2pNativeModule(): Promise<BackchatQuicP2pNativeModule | null> {
  try {
    const expoModule = (await import("expo")) as {
      readonly requireOptionalNativeModule?: <T>(name: string) => T | null;
    };
    if (typeof expoModule.requireOptionalNativeModule !== "function") {
      return null;
    }
    return (
      expoModule.requireOptionalNativeModule<BackchatQuicP2pNativeModule>(
        BACKCHAT_QUIC_P2P_MODULE_NAME,
      ) ?? null
    );
  } catch {
    return null;
  }
}

/**
 * Extracts `#e2ee=<fingerprint>` from a Backchat pairing URL fragment while preserving the
 * base URL, path, query string, and any other fragment parameters. Never moves or leaks the
 * fingerprint into the query string.
 */
export function parseBackchatPairingUrl(rawUrl: string): {
  cleanUrl: string;
  e2eeFingerprint: string | null;
} {
  const trimmed = rawUrl.trim();
  if (!trimmed) {
    return { cleanUrl: "", e2eeFingerprint: null };
  }

  const hashIndex = trimmed.indexOf("#");
  if (hashIndex === -1) {
    return { cleanUrl: trimmed, e2eeFingerprint: null };
  }

  const beforeHash = trimmed.slice(0, hashIndex);
  const rawFragment = trimmed.slice(hashIndex + 1);
  if (!rawFragment) {
    return { cleanUrl: trimmed, e2eeFingerprint: null };
  }

  const fragmentParams = new URLSearchParams(rawFragment);
  if (!fragmentParams.has("e2ee")) {
    return { cleanUrl: trimmed, e2eeFingerprint: null };
  }

  const e2eeFingerprint = normalizeFingerprint(fragmentParams.get("e2ee"));
  fragmentParams.delete("e2ee");
  const remainingFragment = fragmentParams.toString();
  const cleanUrl = remainingFragment.length > 0 ? `${beforeHash}#${remainingFragment}` : beforeHash;

  return { cleanUrl, e2eeFingerprint };
}

async function fetchWithTimeout(
  fetchFn: typeof fetch,
  url: string,
  init: RequestInit,
  timeoutMs: number,
): Promise<Response> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  try {
    return await fetchFn(url, { ...init, signal: controller.signal });
  } finally {
    clearTimeout(timer);
  }
}

async function connectP2pWithTimeout(
  nativeModule: BackchatQuicP2pNativeModule,
  options: BackchatP2pConnectOptions,
  timeoutMs: number,
): Promise<BackchatP2pConnectResult> {
  let settled = false;
  let timer: ReturnType<typeof setTimeout> | undefined;

  const connectPromise = nativeModule.connectP2p(options).then((result) => {
    if (settled && result.connected) {
      // Timed out before native resolved: tear down the orphaned tunnel cleanly.
      void nativeModule.disconnectP2p(result.sessionId).catch(() => undefined);
    }
    return result;
  });

  const timeoutPromise = new Promise<BackchatP2pConnectResult>((resolve) => {
    timer = setTimeout(() => {
      resolve({ connected: false, reason: "timeout" });
    }, timeoutMs);
  });

  try {
    return await Promise.race([connectPromise, timeoutPromise]);
  } finally {
    settled = true;
    if (timer !== undefined) {
      clearTimeout(timer);
    }
  }
}

function filterCandidatesByP2pPolicy(
  candidates: ReadonlyArray<BackchatP2pCandidate>,
  policy: BackchatP2pPolicy,
): ReadonlyArray<BackchatP2pCandidate> {
  if (policy === "relay_only") return [];
  if (policy === "lan_only") {
    return candidates.filter((candidate) => candidate.kind.toLowerCase() === "lan");
  }
  return candidates;
}

/**
 * Attempts to upgrade a Backchat connection to a direct certificate-pinned QUIC P2P tunnel
 * via the native iOS module. Defaults to `lan_only` (zero external STUN/UDP signature);
 * callers can opt into `lan_and_wan` for WAN IPv6/STUN hole punching or `relay_only` for pure TLS 443.
 */
export async function negotiateBackchatTransport(
  input: NegotiateBackchatTransportInput,
): Promise<BackchatTransportSelection> {
  const relayBaseUrl = normalizeBaseUrl(input.relayPublicUrl);
  const pinnedFingerprint = normalizeFingerprint(input.e2eeFingerprint);
  const p2pPolicy: BackchatP2pPolicy = input.p2pPolicy ?? "lan_only";
  const timeoutMs =
    typeof input.p2pTimeoutMs === "number" &&
    Number.isFinite(input.p2pTimeoutMs) &&
    input.p2pTimeoutMs > 0
      ? Math.floor(input.p2pTimeoutMs)
      : DEFAULT_BACKCHAT_P2P_TIMEOUT_MS;

  const relayFallback: BackchatTransportSelection = {
    mode: "e2ee_relay",
    httpBaseUrl: relayBaseUrl,
    wsBaseUrl: toWebSocketBaseUrl(relayBaseUrl),
    e2eeFingerprint: pinnedFingerprint,
  };

  if (p2pPolicy === "relay_only") {
    return relayFallback;
  }

  const nativeModule =
    input.nativeModule !== undefined ? input.nativeModule : await loadBackchatQuicP2pNativeModule();
  if (!nativeModule) {
    return relayFallback;
  }

  let available = false;
  try {
    available = await nativeModule.isAvailable();
  } catch {
    return relayFallback;
  }
  if (!available) {
    return relayFallback;
  }

  // 0-RTT cached LAN race: connect directly on local Wi-Fi without touching the overseas relay.
  if (input.cachedLanTarget && SHA256_HEX_RE.test(input.cachedLanTarget.certSha256)) {
    const cachedLanCandidates = filterCandidatesByP2pPolicy(
      input.cachedLanTarget.candidates,
      "lan_only",
    );
    if (cachedLanCandidates.length > 0) {
      try {
        const fastLanResult = await connectP2pWithTimeout(
          nativeModule,
          {
            candidates: cachedLanCandidates,
            expectedCertSha256: input.cachedLanTarget.certSha256,
            alpn: input.cachedLanTarget.alpn ?? DEFAULT_BACKCHAT_P2P_ALPN,
            timeoutMs: Math.min(timeoutMs, 150),
          },
          Math.min(timeoutMs, 150),
        );
        if (fastLanResult.connected && fastLanResult.sessionId) {
          const localProxyUrl = normalizeBaseUrl(fastLanResult.localProxyUrl);
          if (localProxyUrl) {
            return {
              mode: "quic_p2p",
              httpBaseUrl: localProxyUrl,
              wsBaseUrl: toWebSocketBaseUrl(localProxyUrl),
              e2eeFingerprint: pinnedFingerprint,
              p2pSessionId: fastLanResult.sessionId,
            };
          }
        }
      } catch {
        // Fall through to relay-signaled negotiation.
      }
    }
  }

  const wanEnabled = p2pPolicy === "lan_and_wan";
  const stunHost = wanEnabled ? input.stunHost?.trim() || DEFAULT_BACKCHAT_STUN_HOST : "";
  const stunPort = wanEnabled
    ? typeof input.stunPort === "number" &&
      Number.isInteger(input.stunPort) &&
      input.stunPort >= 1 &&
      input.stunPort <= 65_535
      ? input.stunPort
      : DEFAULT_BACKCHAT_STUN_PORT
    : 0;

  let localCandidates: ReadonlyArray<BackchatP2pCandidate> = [];
  try {
    const discovered = await nativeModule.discoverCandidates(
      stunHost,
      stunPort,
      Math.min(timeoutMs, DEFAULT_BACKCHAT_P2P_TIMEOUT_MS),
    );
    localCandidates = filterCandidatesByP2pPolicy(discovered, p2pPolicy);
  } catch {
    return relayFallback;
  }

  const fetchImpl = input.fetchFn ?? globalThis.fetch;
  if (typeof fetchImpl !== "function") {
    return relayFallback;
  }

  const headers: Record<string, string> = {
    "content-type": "application/json",
  };
  if (input.authHeader.trim().length > 0) {
    headers.authorization = input.authHeader;
  }

  let response: Response;
  try {
    response = await fetchWithTimeout(
      fetchImpl,
      `${relayBaseUrl}/api/tunnel/p2p/offer`,
      {
        method: "POST",
        headers,
        body: JSON.stringify({ candidates: localCandidates }),
      },
      timeoutMs,
    );
  } catch {
    return relayFallback;
  }

  if (!response.ok) {
    return relayFallback;
  }

  let rawBody: unknown;
  try {
    rawBody = await response.json();
  } catch {
    return relayFallback;
  }

  const hostAnswer = parseSignaledAnswer(rawBody);
  if (!hostAnswer) {
    return relayFallback;
  }

  // Fail-closed MITM protection: if the caller pinned an E2EE fingerprint from the pairing QR,
  // reject immediately whenever the relay-signaled fingerprint is missing or mismatched.
  if (pinnedFingerprint !== null && hostAnswer.e2eeFingerprint !== pinnedFingerprint) {
    throw new BackchatFingerprintMismatchError({
      expectedFingerprint: pinnedFingerprint,
      receivedFingerprint: hostAnswer.e2eeFingerprint,
    });
  }

  const allowedHostCandidates = filterCandidatesByP2pPolicy(hostAnswer.candidates, p2pPolicy);
  if (!SHA256_HEX_RE.test(hostAnswer.certSha256) || allowedHostCandidates.length === 0) {
    return relayFallback;
  }

  let connectResult: BackchatP2pConnectResult;
  try {
    connectResult = await connectP2pWithTimeout(
      nativeModule,
      {
        candidates: allowedHostCandidates,
        expectedCertSha256: hostAnswer.certSha256,
        alpn: hostAnswer.alpn,
        timeoutMs,
      },
      timeoutMs,
    );
  } catch {
    return relayFallback;
  }

  if (!connectResult.connected) {
    return relayFallback;
  }

  const localProxyUrl = normalizeBaseUrl(connectResult.localProxyUrl);
  if (!localProxyUrl || !connectResult.sessionId) {
    return relayFallback;
  }

  return {
    mode: "quic_p2p",
    httpBaseUrl: localProxyUrl,
    wsBaseUrl: toWebSocketBaseUrl(localProxyUrl),
    e2eeFingerprint: pinnedFingerprint ?? hostAnswer.e2eeFingerprint,
    p2pSessionId: connectResult.sessionId,
  };
}

export async function disconnectBackchatP2pSession(
  sessionId: string,
  nativeModule?: BackchatQuicP2pNativeModule | null,
): Promise<void> {
  const trimmed = sessionId.trim();
  if (!trimmed) return;

  const resolvedModule =
    nativeModule !== undefined ? nativeModule : await loadBackchatQuicP2pNativeModule();
  if (!resolvedModule) return;

  try {
    await resolvedModule.disconnectP2p(trimmed);
  } catch {
    // Best-effort teardown when disconnecting an active P2P session.
  }
}
