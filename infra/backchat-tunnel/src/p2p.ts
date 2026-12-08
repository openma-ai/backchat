export const HOST_AD_TTL_MS = 120_000;
export const CLIENT_OFFER_TTL_MS = 60_000;
export const MAX_ACTIVE_OFFERS = 32;
export const MAX_CANDIDATES = 16;
export const DEFAULT_P2P_ALPN = "backchat-p2p/1";

const MAX_RAW_CANDIDATES = 256;
const MAX_CANDIDATE_IP_LENGTH = 45;

export type P2pCandidateKind = "lan" | "ipv6" | "srflx";

export const DEFAULT_CANDIDATE_PRIORITIES: Readonly<Record<P2pCandidateKind, number>> = {
  lan: 300,
  ipv6: 200,
  srflx: 100,
};

export interface P2pCandidate {
  readonly kind: P2pCandidateKind;
  readonly ip: string;
  readonly port: number;
  readonly priority: number;
}

export interface P2pHostAdvertisement {
  readonly identityPub: string;
  readonly e2eeFingerprint: string;
  readonly certSha256: string;
  readonly alpn: string;
  readonly candidates: ReadonlyArray<P2pCandidate>;
  readonly updatedAt: number;
}

export interface P2pClientOffer {
  readonly sessionId: string;
  readonly candidates: ReadonlyArray<P2pCandidate>;
  readonly clientCertSha256?: string;
  readonly createdAt: number;
}

export interface P2pPunchSignal {
  readonly t: "p2p_punch";
  readonly sessionId: string;
  readonly candidates: ReadonlyArray<P2pCandidate>;
  readonly clientCertSha256?: string;
}

export interface P2pSignalingStats {
  readonly hostReady: boolean;
  readonly candidateCount: number;
  readonly activeOffers: number;
  readonly e2eeFingerprint: string | null;
  readonly certSha256: string | null;
  readonly updatedAt: string | null;
}

const IPV4_OCTET_RE = /^(?:0|[1-9]\d{0,2})$/;
const IPV6_ALLOWED_CHARS_RE = /^[0-9a-fA-F:.]+$/;
const IPV6_HEXTET_RE = /^[0-9a-fA-F]{1,4}$/;
const SHA256_HEX_RE = /^[0-9a-f]{64}$/;
const BASE64URL_32B_RE = /^[A-Za-z0-9_-]{43}$/;
const IDENTITY_PUB_RE = /^[\x21-\x7e]{1,256}$/;
const ALPN_RE = /^[A-Za-z0-9._:/-]{1,64}$/;
const SESSION_ID_RE = /^[A-Za-z0-9._-]{1,128}$/;

function isValidIpv4(ip: string): boolean {
  const parts = ip.split(".");
  if (parts.length !== 4) {
    return false;
  }
  for (const part of parts) {
    if (!IPV4_OCTET_RE.test(part)) {
      return false;
    }
    const value = Number(part);
    if (value < 0 || value > 255) {
      return false;
    }
  }
  return true;
}

function countIpv6SideGroups(side: string, allowTrailingIpv4: boolean): number | null {
  if (side.length === 0) {
    return 0;
  }
  const segments = side.split(":");
  let groups = 0;
  for (let i = 0; i < segments.length; i += 1) {
    const segment = segments[i]!;
    if (segment.length === 0) {
      return null;
    }
    const isLast = i === segments.length - 1;
    if (segment.includes(".")) {
      if (!allowTrailingIpv4 || !isLast || !isValidIpv4(segment)) {
        return null;
      }
      groups += 2;
    } else if (IPV6_HEXTET_RE.test(segment)) {
      groups += 1;
    } else {
      return null;
    }
  }
  return groups;
}

function isValidIpv6(ip: string): boolean {
  if (!ip.includes(":") || !IPV6_ALLOWED_CHARS_RE.test(ip)) {
    return false;
  }
  if (ip.includes(":::")) {
    return false;
  }
  if ((ip.startsWith(":") && !ip.startsWith("::")) || (ip.endsWith(":") && !ip.endsWith("::"))) {
    return false;
  }

  const compressionParts = ip.split("::");
  if (compressionParts.length > 2) {
    return false;
  }

  if (compressionParts.length === 1) {
    const groups = countIpv6SideGroups(compressionParts[0]!, true);
    return groups === 8;
  }

  const leftSide = compressionParts[0]!;
  const rightSide = compressionParts[1]!;
  const leftGroups = countIpv6SideGroups(leftSide, false);
  if (leftGroups === null) {
    return false;
  }
  const rightGroups = countIpv6SideGroups(rightSide, true);
  if (rightGroups === null) {
    return false;
  }
  return leftGroups + rightGroups < 8;
}

export function isValidCandidateIp(ip: string): boolean {
  if (typeof ip !== "string" || ip.length === 0 || ip.length > MAX_CANDIDATE_IP_LENGTH) {
    return false;
  }
  return ip.includes(":") ? isValidIpv6(ip) : isValidIpv4(ip);
}

export function isValidCertSha256(value: string): boolean {
  if (typeof value !== "string") {
    return false;
  }
  return SHA256_HEX_RE.test(value) || BASE64URL_32B_RE.test(value);
}

export function isValidFingerprint(value: string): boolean {
  if (typeof value !== "string") {
    return false;
  }
  return BASE64URL_32B_RE.test(value);
}

function isValidCandidateKind(value: unknown): value is P2pCandidateKind {
  return value === "lan" || value === "ipv6" || value === "srflx";
}

function isValidIdentityPub(value: unknown): value is string {
  return typeof value === "string" && IDENTITY_PUB_RE.test(value);
}

function isValidAlpn(value: unknown): value is string {
  return typeof value === "string" && ALPN_RE.test(value);
}

function isValidSessionId(value: unknown): value is string {
  return typeof value === "string" && SESSION_ID_RE.test(value);
}

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

export function normalizeCandidates(raw: unknown): Array<P2pCandidate> {
  if (!Array.isArray(raw)) {
    return [];
  }

  const deduped = new Map<string, P2pCandidate>();
  const scanLimit = Math.min(raw.length, MAX_RAW_CANDIDATES);

  for (let i = 0; i < scanLimit; i += 1) {
    const entry: unknown = raw[i];
    if (!isPlainRecord(entry)) {
      continue;
    }

    const { kind, ip, port, priority } = entry;
    if (!isValidCandidateKind(kind)) {
      continue;
    }
    if (typeof ip !== "string" || !isValidCandidateIp(ip)) {
      continue;
    }
    if (typeof port !== "number" || !Number.isInteger(port) || port < 1 || port > 65535) {
      continue;
    }

    let normalizedPriority: number;
    if (priority === undefined) {
      normalizedPriority = DEFAULT_CANDIDATE_PRIORITIES[kind];
    } else if (typeof priority === "number" && Number.isFinite(priority)) {
      normalizedPriority = Math.trunc(priority);
    } else {
      continue;
    }

    const normalizedIp = ip.toLowerCase();
    const key = `${normalizedIp}|${port}`;
    const candidate: P2pCandidate = {
      kind,
      ip: normalizedIp,
      port,
      priority: normalizedPriority,
    };

    const existing = deduped.get(key);
    if (!existing || candidate.priority > existing.priority) {
      deduped.set(key, candidate);
    }
  }

  return Array.from(deduped.values())
    .sort((a, b) => b.priority - a.priority)
    .slice(0, MAX_CANDIDATES);
}

function cloneCandidates(candidates: ReadonlyArray<P2pCandidate>): Array<P2pCandidate> {
  return candidates.map((candidate) => ({
    kind: candidate.kind,
    ip: candidate.ip,
    port: candidate.port,
    priority: candidate.priority,
  }));
}

export class P2pSignalingStore {
  static readonly HOST_AD_TTL_MS = HOST_AD_TTL_MS;
  static readonly CLIENT_OFFER_TTL_MS = CLIENT_OFFER_TTL_MS;
  static readonly MAX_ACTIVE_OFFERS = MAX_ACTIVE_OFFERS;

  private hostAd: P2pHostAdvertisement | null = null;
  private readonly offers = new Map<string, P2pClientOffer>();

  setHostAdvertisement(ad: P2pHostAdvertisement): void {
    this.hostAd = {
      identityPub: ad.identityPub,
      e2eeFingerprint: ad.e2eeFingerprint,
      certSha256: ad.certSha256,
      alpn: ad.alpn,
      candidates: cloneCandidates(ad.candidates),
      updatedAt: ad.updatedAt,
    };
  }

  getHostAdvertisement(now = Date.now()): P2pHostAdvertisement | null {
    if (this.hostAd === null) {
      return null;
    }
    if (now - this.hostAd.updatedAt >= HOST_AD_TTL_MS) {
      this.hostAd = null;
      return null;
    }
    return {
      identityPub: this.hostAd.identityPub,
      e2eeFingerprint: this.hostAd.e2eeFingerprint,
      certSha256: this.hostAd.certSha256,
      alpn: this.hostAd.alpn,
      candidates: cloneCandidates(this.hostAd.candidates),
      updatedAt: this.hostAd.updatedAt,
    };
  }

  clearHostAdvertisement(): void {
    this.hostAd = null;
    this.offers.clear();
  }

  private pruneExpiredOffers(now: number): void {
    for (const [sessionId, offer] of this.offers) {
      if (now - offer.createdAt >= CLIENT_OFFER_TTL_MS) {
        this.offers.delete(sessionId);
      }
    }
  }

  recordClientOffer(offer: P2pClientOffer, now = offer.createdAt): void {
    this.pruneExpiredOffers(now);
    if (now - offer.createdAt >= CLIENT_OFFER_TTL_MS) {
      return;
    }

    this.offers.delete(offer.sessionId);
    this.offers.set(offer.sessionId, {
      sessionId: offer.sessionId,
      candidates: cloneCandidates(offer.candidates),
      ...(offer.clientCertSha256 !== undefined ? { clientCertSha256: offer.clientCertSha256 } : {}),
      createdAt: offer.createdAt,
    });

    while (this.offers.size > MAX_ACTIVE_OFFERS) {
      let oldestKey: string | null = null;
      let oldestCreatedAt = Number.POSITIVE_INFINITY;
      for (const [sessionId, entry] of this.offers) {
        if (entry.createdAt < oldestCreatedAt) {
          oldestCreatedAt = entry.createdAt;
          oldestKey = sessionId;
        }
      }
      if (oldestKey === null) {
        break;
      }
      this.offers.delete(oldestKey);
    }
  }

  getStats(now = Date.now()): P2pSignalingStats {
    const activeHost = this.getHostAdvertisement(now);
    this.pruneExpiredOffers(now);
    return {
      hostReady: activeHost !== null && activeHost.candidates.length > 0,
      candidateCount: activeHost ? activeHost.candidates.length : 0,
      activeOffers: this.offers.size,
      e2eeFingerprint: activeHost ? activeHost.e2eeFingerprint : null,
      certSha256: activeHost ? activeHost.certSha256 : null,
      updatedAt: activeHost ? new Date(activeHost.updatedAt).toISOString() : null,
    };
  }
}

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      "content-type": "application/json; charset=utf-8",
      "cache-control": "no-store",
    },
  });
}

async function readJsonObject(request: Request): Promise<Record<string, unknown> | null> {
  try {
    const parsed: unknown = await request.json();
    return isPlainRecord(parsed) ? parsed : null;
  } catch {
    return null;
  }
}

export async function handleP2pInternalRequest(
  request: Request,
  store: P2pSignalingStore,
  onPunchSignal: (signal: P2pPunchSignal) => boolean,
  now = Date.now(),
): Promise<Response> {
  const { pathname } = new URL(request.url);

  if (pathname === "/__tunnel/p2p/host") {
    if (request.method === "POST") {
      const body = await readJsonObject(request);
      if (body === null) {
        return jsonResponse({ error: "invalid_json" }, 400);
      }

      if (!isValidIdentityPub(body.identityPub)) {
        return jsonResponse({ error: "invalid_identity_pub" }, 400);
      }
      if (typeof body.e2eeFingerprint !== "string" || !isValidFingerprint(body.e2eeFingerprint)) {
        return jsonResponse({ error: "invalid_e2ee_fingerprint" }, 400);
      }
      if (typeof body.certSha256 !== "string" || !isValidCertSha256(body.certSha256)) {
        return jsonResponse({ error: "invalid_cert_sha256" }, 400);
      }

      let alpn = DEFAULT_P2P_ALPN;
      if (body.alpn !== undefined) {
        if (!isValidAlpn(body.alpn)) {
          return jsonResponse({ error: "invalid_alpn" }, 400);
        }
        alpn = body.alpn;
      }

      if (!Array.isArray(body.candidates)) {
        return jsonResponse({ error: "invalid_candidates" }, 400);
      }
      const candidates = normalizeCandidates(body.candidates);
      if (candidates.length === 0) {
        return jsonResponse({ error: "no_valid_candidates" }, 400);
      }

      store.setHostAdvertisement({
        identityPub: body.identityPub,
        e2eeFingerprint: body.e2eeFingerprint,
        certSha256: body.certSha256,
        alpn,
        candidates,
        updatedAt: now,
      });

      return jsonResponse({
        ok: true,
        candidateCount: candidates.length,
        expiresInMs: HOST_AD_TTL_MS,
      });
    }

    if (request.method === "DELETE") {
      store.clearHostAdvertisement();
      return jsonResponse({ ok: true });
    }

    if (request.method === "GET") {
      const activeAd = store.getHostAdvertisement(now);
      if (activeAd === null) {
        return jsonResponse({ error: "p2p_unavailable" }, 404);
      }
      return jsonResponse({ ok: true, host: activeAd });
    }

    return jsonResponse({ error: "method_not_allowed" }, 405);
  }

  if (pathname === "/__tunnel/p2p/offer") {
    if (request.method !== "POST") {
      return jsonResponse({ error: "method_not_allowed" }, 405);
    }

    const body = await readJsonObject(request);
    if (body === null) {
      return jsonResponse({ error: "invalid_json" }, 400);
    }

    if (!isValidSessionId(body.sessionId)) {
      return jsonResponse({ error: "invalid_session_id" }, 400);
    }
    if (!Array.isArray(body.candidates)) {
      return jsonResponse({ error: "invalid_candidates" }, 400);
    }

    let clientCertSha256: string | undefined;
    if (body.clientCertSha256 !== undefined) {
      if (typeof body.clientCertSha256 !== "string" || !isValidCertSha256(body.clientCertSha256)) {
        return jsonResponse({ error: "invalid_client_cert_sha256" }, 400);
      }
      clientCertSha256 = body.clientCertSha256;
    }

    const activeHost = store.getHostAdvertisement(now);
    if (activeHost === null) {
      return jsonResponse({ error: "p2p_host_unavailable" }, 503);
    }

    const candidates = normalizeCandidates(body.candidates);
    const offer: P2pClientOffer = {
      sessionId: body.sessionId,
      candidates,
      ...(clientCertSha256 !== undefined ? { clientCertSha256 } : {}),
      createdAt: now,
    };
    store.recordClientOffer(offer, now);

    const punchSignal: P2pPunchSignal = {
      t: "p2p_punch",
      sessionId: body.sessionId,
      candidates,
      ...(clientCertSha256 !== undefined ? { clientCertSha256 } : {}),
    };
    const punchDispatched = Boolean(onPunchSignal(punchSignal));

    return jsonResponse({
      ok: true,
      punchDispatched,
      host: {
        identityPub: activeHost.identityPub,
        e2eeFingerprint: activeHost.e2eeFingerprint,
        certSha256: activeHost.certSha256,
        alpn: activeHost.alpn,
        candidates: activeHost.candidates,
      },
    });
  }

  if (pathname === "/__tunnel/p2p/stats") {
    if (request.method !== "GET") {
      return jsonResponse({ error: "method_not_allowed" }, 405);
    }
    return jsonResponse(store.getStats(now));
  }

  return jsonResponse({ error: "not_found" }, 404);
}
