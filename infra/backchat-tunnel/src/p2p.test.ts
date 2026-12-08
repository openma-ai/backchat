import { describe, expect, it, vi } from "vite-plus/test";
import {
  CLIENT_OFFER_TTL_MS,
  DEFAULT_P2P_ALPN,
  HOST_AD_TTL_MS,
  MAX_ACTIVE_OFFERS,
  MAX_CANDIDATES,
  P2pSignalingStore,
  handleP2pInternalRequest,
  isValidCandidateIp,
  isValidCertSha256,
  isValidFingerprint,
  normalizeCandidates,
  type P2pPunchSignal,
  type P2pSignalingStats,
} from "./p2p.ts";

const VALID_HEX_CERT = "0123456789abcdef".repeat(4);
const VALID_B64URL_CERT = "AbCdEf0123456789_-AbCdEf0123456789_-AbCdEf0";
const VALID_FINGERPRINT = "XyZ9876543210_-AbCdEf0123456789_-AbCdEf0123";
const VALID_IDENTITY_PUB = "ed25519_pub_AbCdEf0123456789_-AbCdEf0123456";

function makeJsonRequest(path: string, method: string, body?: unknown): Request {
  return new Request(`https://node.internal${path}`, {
    method,
    headers: body !== undefined ? { "content-type": "application/json" } : undefined,
    body: body !== undefined ? JSON.stringify(body) : undefined,
  });
}

describe("p2p validators and candidate normalization", () => {
  it("validates IPv4 and IPv6 candidate IPs and rejects injection or malformed inputs", () => {
    // Valid IPv4
    expect(isValidCandidateIp("192.168.1.42")).toBe(true);
    expect(isValidCandidateIp("10.0.0.1")).toBe(true);
    expect(isValidCandidateIp("0.0.0.0")).toBe(true);
    expect(isValidCandidateIp("255.255.255.255")).toBe(true);

    // Valid IPv6
    expect(isValidCandidateIp("::1")).toBe(true);
    expect(isValidCandidateIp("::")).toBe(true);
    expect(isValidCandidateIp("fe80::1")).toBe(true);
    expect(isValidCandidateIp("2001:db8:85a3::8a2e:370:7334")).toBe(true);
    expect(isValidCandidateIp("2001:0db8:85a3:0000:0000:8a2e:0370:7334")).toBe(true);
    expect(isValidCandidateIp("::ffff:192.0.2.128")).toBe(true);
    expect(isValidCandidateIp("ffff:ffff:ffff:ffff:ffff:ffff:255.255.255.255")).toBe(true);

    // Invalid IPs, hostnames, URLs, ports, newlines, injection, over-length
    expect(isValidCandidateIp("")).toBe(false);
    expect(isValidCandidateIp("256.0.0.1")).toBe(false);
    expect(isValidCandidateIp("192.168.01.1")).toBe(false);
    expect(isValidCandidateIp("192.168.1")).toBe(false);
    expect(isValidCandidateIp("192.168.1.1.1")).toBe(false);
    expect(isValidCandidateIp("192.168.1.1:4433")).toBe(false);
    expect(isValidCandidateIp("example.com")).toBe(false);
    expect(isValidCandidateIp("https://192.168.1.1")).toBe(false);
    expect(isValidCandidateIp("192.168.1.1\n")).toBe(false);
    expect(isValidCandidateIp("192.168.1.1\r\nX-Injected: 1")).toBe(false);
    expect(isValidCandidateIp(" 192.168.1.1")).toBe(false);
    expect(isValidCandidateIp("[::1]")).toBe(false);
    expect(isValidCandidateIp("fe80::1%en0")).toBe(false);
    expect(isValidCandidateIp("2001:db8::1::2")).toBe(false);
    expect(isValidCandidateIp("2001:db8:::1")).toBe(false);
    expect(isValidCandidateIp(":2001:db8::1")).toBe(false);
    expect(isValidCandidateIp("2001:db8::1:")).toBe(false);
    expect(isValidCandidateIp("2001:db8:1:2:3:4:5:6:7")).toBe(false);
    expect(isValidCandidateIp("gggg::1")).toBe(false);
    expect(isValidCandidateIp("a".repeat(46))).toBe(false);
  });

  it("validates SHA-256 cert hashes and 43-char base64url fingerprints", () => {
    expect(isValidCertSha256(VALID_HEX_CERT)).toBe(true);
    expect(isValidCertSha256(VALID_B64URL_CERT)).toBe(true);

    // Reject uppercase hex, wrong lengths, padding, non-base64url chars
    expect(isValidCertSha256(VALID_HEX_CERT.toUpperCase())).toBe(false);
    expect(isValidCertSha256(VALID_HEX_CERT.slice(0, 63))).toBe(false);
    expect(isValidCertSha256(`${VALID_HEX_CERT}a`)).toBe(false);
    expect(isValidCertSha256(`${VALID_B64URL_CERT}=`)).toBe(false);
    expect(isValidCertSha256(VALID_B64URL_CERT.slice(0, 42))).toBe(false);
    expect(isValidCertSha256(`+${VALID_B64URL_CERT.slice(1)}`)).toBe(false);
    expect(isValidCertSha256(`/${VALID_B64URL_CERT.slice(1)}`)).toBe(false);

    expect(isValidFingerprint(VALID_FINGERPRINT)).toBe(true);
    expect(isValidFingerprint(VALID_HEX_CERT)).toBe(false);
    expect(isValidFingerprint(`${VALID_FINGERPRINT}=`)).toBe(false);
    expect(isValidFingerprint(VALID_FINGERPRINT.slice(0, 42))).toBe(false);
    expect(isValidFingerprint("not a valid fingerprint")).toBe(false);
  });

  it("normalizes, filters, deduplicates, sorts by priority, and caps candidates at 16", () => {
    const raw = [
      // Invalid entries that must be dropped
      null,
      "192.168.1.1",
      { kind: "relay", ip: "192.168.1.10", port: 4433 },
      { kind: "lan", ip: "evil.example.com", port: 4433 },
      { kind: "lan", ip: "192.168.1.10\n", port: 4433 },
      { kind: "lan", ip: "192.168.1.10", port: 0 },
      { kind: "lan", ip: "192.168.1.10", port: 70000 },
      { kind: "lan", ip: "192.168.1.10", port: 4433.5 },
      { kind: "lan", ip: "192.168.1.10", port: Number.NaN },
      { kind: "lan", ip: "192.168.1.10", port: 4433, priority: Number.POSITIVE_INFINITY },
      // Valid entries with default priorities + duplicates
      { kind: "srflx", ip: "203.0.113.5", port: 51820 },
      { kind: "ipv6", ip: "2001:DB8::1", port: 4433 },
      // Duplicate IPv6 (case-insensitive) with higher priority should win
      { kind: "ipv6", ip: "2001:db8::1", port: 4433, priority: 250 },
      { kind: "lan", ip: "192.168.1.20", port: 4433 },
      // Duplicate IPv4 with lower priority should not overwrite default lan (300)
      { kind: "srflx", ip: "192.168.1.20", port: 4433, priority: 50 },
    ];

    const normalized = normalizeCandidates(raw);
    expect(normalized).toEqual([
      { kind: "lan", ip: "192.168.1.20", port: 4433, priority: 300 },
      { kind: "ipv6", ip: "2001:db8::1", port: 4433, priority: 250 },
      { kind: "srflx", ip: "203.0.113.5", port: 51820, priority: 100 },
    ]);

    // Caps at 16 highest-priority candidates
    const many = Array.from({ length: 24 }, (_, idx) => ({
      kind: "srflx" as const,
      ip: `198.51.100.${idx + 1}`,
      port: 40000 + idx,
      priority: 100 + idx,
    }));
    const capped = normalizeCandidates(many);
    expect(capped).toHaveLength(MAX_CANDIDATES);
    expect(capped[0]?.priority).toBe(123);
    expect(capped[MAX_CANDIDATES - 1]?.priority).toBe(108);
  });
});

describe("P2pSignalingStore TTL and capacity limits", () => {
  it("expires host advertisement after 120s and returns null / 503", async () => {
    const store = new P2pSignalingStore();
    const t0 = 1_700_000_000_000;

    const registerRes = await handleP2pInternalRequest(
      makeJsonRequest("/__tunnel/p2p/host", "POST", {
        identityPub: VALID_IDENTITY_PUB,
        e2eeFingerprint: VALID_FINGERPRINT,
        certSha256: VALID_HEX_CERT,
        alpn: DEFAULT_P2P_ALPN,
        candidates: [{ kind: "lan", ip: "192.168.1.15", port: 4433 }],
      }),
      store,
      () => true,
      t0,
    );
    expect(registerRes.status).toBe(200);

    // Still fresh 1ms before expiry
    expect(store.getHostAdvertisement(t0 + HOST_AD_TTL_MS - 1)).not.toBeNull();

    // Expired at exact 120s boundary
    expect(store.getHostAdvertisement(t0 + HOST_AD_TTL_MS)).toBeNull();

    const getRes = await handleP2pInternalRequest(
      makeJsonRequest("/__tunnel/p2p/host", "GET"),
      store,
      () => true,
      t0 + HOST_AD_TTL_MS,
    );
    expect(getRes.status).toBe(404);
    expect(await getRes.json()).toEqual({ error: "p2p_unavailable" });

    const onPunch = vi.fn(() => true);
    const offerRes = await handleP2pInternalRequest(
      makeJsonRequest("/__tunnel/p2p/offer", "POST", {
        sessionId: "sess-expired-host",
        candidates: [{ kind: "srflx", ip: "198.51.100.9", port: 55000 }],
      }),
      store,
      onPunch,
      t0 + HOST_AD_TTL_MS,
    );
    expect(offerRes.status).toBe(503);
    expect(await offerRes.json()).toEqual({ error: "p2p_host_unavailable" });
    expect(onPunch).not.toHaveBeenCalled();
  });

  it("prunes expired client offers after 60s and caps active offers at 32", () => {
    const store = new P2pSignalingStore();
    const t0 = 1_700_000_000_000;

    for (let i = 0; i < MAX_ACTIVE_OFFERS + 8; i += 1) {
      store.recordClientOffer({
        sessionId: `sess-${i}`,
        candidates: [{ kind: "srflx", ip: "203.0.113.10", port: 50000 + i, priority: 100 }],
        createdAt: t0 + i * 100,
      });
    }

    expect(store.getStats(t0 + 4_000).activeOffers).toBe(MAX_ACTIVE_OFFERS);
    // After 60s from the last offer, all offers are pruned
    expect(store.getStats(t0 + 4_000 + CLIENT_OFFER_TTL_MS).activeOffers).toBe(0);
  });
});

describe("handleP2pInternalRequest round-trip and lifecycle", () => {
  it("runs Mac host registration -> iPhone offer -> synchronous punch signal round-trip", async () => {
    const store = new P2pSignalingStore();
    const t0 = 1_700_000_000_000;

    // 1. Mac registers candidates
    const registerRes = await handleP2pInternalRequest(
      makeJsonRequest("/__tunnel/p2p/host", "POST", {
        identityPub: VALID_IDENTITY_PUB,
        e2eeFingerprint: VALID_FINGERPRINT,
        certSha256: VALID_B64URL_CERT,
        alpn: "backchat-quic/1",
        candidates: [
          { kind: "srflx", ip: "203.0.113.7", port: 41234 },
          { kind: "lan", ip: "192.168.1.50", port: 4433 },
          { kind: "ipv6", ip: "2001:DB8::CAFE", port: 4433 },
          { kind: "lan", ip: "bad-host", port: 4433 },
        ],
      }),
      store,
      () => true,
      t0,
    );
    expect(registerRes.status).toBe(200);
    expect(registerRes.headers.get("cache-control")).toBe("no-store");
    expect(await registerRes.json()).toEqual({
      ok: true,
      candidateCount: 3,
      expiresInMs: HOST_AD_TTL_MS,
    });

    // Verify GET /__tunnel/p2p/host returns sorted/normalized host ad
    const hostGetRes = await handleP2pInternalRequest(
      makeJsonRequest("/__tunnel/p2p/host", "GET"),
      store,
      () => true,
      t0 + 500,
    );
    expect(hostGetRes.status).toBe(200);
    expect(await hostGetRes.json()).toEqual({
      ok: true,
      host: {
        identityPub: VALID_IDENTITY_PUB,
        e2eeFingerprint: VALID_FINGERPRINT,
        certSha256: VALID_B64URL_CERT,
        alpn: "backchat-quic/1",
        candidates: [
          { kind: "lan", ip: "192.168.1.50", port: 4433, priority: 300 },
          { kind: "ipv6", ip: "2001:db8::cafe", port: 4433, priority: 200 },
          { kind: "srflx", ip: "203.0.113.7", port: 41234, priority: 100 },
        ],
        updatedAt: t0,
      },
    });

    // 2. iPhone posts offer -> verify onPunchSignal fires synchronously with normalized candidates
    const receivedSignals: Array<P2pPunchSignal> = [];
    const onPunchSignal = vi.fn((signal: P2pPunchSignal) => {
      receivedSignals.push(signal);
      return true;
    });

    const offerRes = await handleP2pInternalRequest(
      makeJsonRequest("/__tunnel/p2p/offer", "POST", {
        sessionId: "iphone-sess-01",
        clientCertSha256: VALID_HEX_CERT,
        candidates: [
          { kind: "srflx", ip: "198.51.100.44", port: 53120 },
          { kind: "lan", ip: "192.168.1.99", port: 53120 },
          { kind: "lan", ip: "192.168.1.99", port: 0 }, // rejected
          { kind: "ipv6", ip: "2001:db8::1234", port: 53120 },
        ],
      }),
      store,
      onPunchSignal,
      t0 + 1_000,
    );

    expect(onPunchSignal).toHaveBeenCalledTimes(1);
    expect(receivedSignals).toEqual([
      {
        t: "p2p_punch",
        sessionId: "iphone-sess-01",
        clientCertSha256: VALID_HEX_CERT,
        candidates: [
          { kind: "lan", ip: "192.168.1.99", port: 53120, priority: 300 },
          { kind: "ipv6", ip: "2001:db8::1234", port: 53120, priority: 200 },
          { kind: "srflx", ip: "198.51.100.44", port: 53120, priority: 100 },
        ],
      },
    ]);

    expect(offerRes.status).toBe(200);
    expect(await offerRes.json()).toEqual({
      ok: true,
      punchDispatched: true,
      host: {
        identityPub: VALID_IDENTITY_PUB,
        e2eeFingerprint: VALID_FINGERPRINT,
        certSha256: VALID_B64URL_CERT,
        alpn: "backchat-quic/1",
        candidates: [
          { kind: "lan", ip: "192.168.1.50", port: 4433, priority: 300 },
          { kind: "ipv6", ip: "2001:db8::cafe", port: 4433, priority: 200 },
          { kind: "srflx", ip: "203.0.113.7", port: 41234, priority: 100 },
        ],
      },
    });
  });

  it("clears state on DELETE /__tunnel/p2p/host and reports cleanly via /__tunnel/p2p/stats", async () => {
    const store = new P2pSignalingStore();
    const t0 = 1_700_000_000_000;

    // Empty stats initially
    const initialStatsRes = await handleP2pInternalRequest(
      makeJsonRequest("/__tunnel/p2p/stats", "GET"),
      store,
      () => true,
      t0,
    );
    expect(initialStatsRes.status).toBe(200);
    expect((await initialStatsRes.json()) as P2pSignalingStats).toEqual({
      hostReady: false,
      candidateCount: 0,
      activeOffers: 0,
      e2eeFingerprint: null,
      certSha256: null,
      updatedAt: null,
    });

    // Register host and post an offer
    await handleP2pInternalRequest(
      makeJsonRequest("/__tunnel/p2p/host", "POST", {
        identityPub: VALID_IDENTITY_PUB,
        e2eeFingerprint: VALID_FINGERPRINT,
        certSha256: VALID_HEX_CERT,
        candidates: [{ kind: "lan", ip: "10.0.0.5", port: 4433 }],
      }),
      store,
      () => true,
      t0,
    );
    await handleP2pInternalRequest(
      makeJsonRequest("/__tunnel/p2p/offer", "POST", {
        sessionId: "sess-active",
        candidates: [{ kind: "srflx", ip: "198.51.100.2", port: 45000 }],
      }),
      store,
      () => false,
      t0 + 2_000,
    );

    const activeStatsRes = await handleP2pInternalRequest(
      makeJsonRequest("/__tunnel/p2p/stats", "GET"),
      store,
      () => true,
      t0 + 3_000,
    );
    expect(activeStatsRes.status).toBe(200);
    expect((await activeStatsRes.json()) as P2pSignalingStats).toEqual({
      hostReady: true,
      candidateCount: 1,
      activeOffers: 1,
      e2eeFingerprint: VALID_FINGERPRINT,
      certSha256: VALID_HEX_CERT,
      updatedAt: new Date(t0).toISOString(),
    });

    // DELETE /__tunnel/p2p/host clears state
    const deleteRes = await handleP2pInternalRequest(
      makeJsonRequest("/__tunnel/p2p/host", "DELETE"),
      store,
      () => true,
      t0 + 4_000,
    );
    expect(deleteRes.status).toBe(200);
    expect(await deleteRes.json()).toEqual({ ok: true });

    const clearedStatsRes = await handleP2pInternalRequest(
      makeJsonRequest("/__tunnel/p2p/stats", "GET"),
      store,
      () => true,
      t0 + 4_000,
    );
    expect(clearedStatsRes.status).toBe(200);
    expect((await clearedStatsRes.json()) as P2pSignalingStats).toEqual({
      hostReady: false,
      candidateCount: 0,
      activeOffers: 0,
      e2eeFingerprint: null,
      certSha256: null,
      updatedAt: null,
    });

    const afterDeleteHostRes = await handleP2pInternalRequest(
      makeJsonRequest("/__tunnel/p2p/host", "GET"),
      store,
      () => true,
      t0 + 4_000,
    );
    expect(afterDeleteHostRes.status).toBe(404);
  });

  it("fails closed on invalid payloads, bad cert hashes, wrong methods, and unknown paths", async () => {
    const store = new P2pSignalingStore();

    // Bad certSha256 on host registration
    const badCertRes = await handleP2pInternalRequest(
      makeJsonRequest("/__tunnel/p2p/host", "POST", {
        identityPub: VALID_IDENTITY_PUB,
        e2eeFingerprint: VALID_FINGERPRINT,
        certSha256: "not-a-sha256",
        candidates: [{ kind: "lan", ip: "192.168.1.5", port: 4433 }],
      }),
      store,
      () => true,
    );
    expect(badCertRes.status).toBe(400);
    expect(await badCertRes.json()).toEqual({ error: "invalid_cert_sha256" });

    // All invalid candidates rejected on host registration
    const noValidCandsRes = await handleP2pInternalRequest(
      makeJsonRequest("/__tunnel/p2p/host", "POST", {
        identityPub: VALID_IDENTITY_PUB,
        e2eeFingerprint: VALID_FINGERPRINT,
        certSha256: VALID_HEX_CERT,
        candidates: [{ kind: "lan", ip: "999.999.999.999", port: 70000 }],
      }),
      store,
      () => true,
    );
    expect(noValidCandsRes.status).toBe(400);
    expect(await noValidCandsRes.json()).toEqual({ error: "no_valid_candidates" });

    // Bad clientCertSha256 on offer
    const badOfferCertRes = await handleP2pInternalRequest(
      makeJsonRequest("/__tunnel/p2p/offer", "POST", {
        sessionId: "sess-bad-cert",
        clientCertSha256: "deadbeef",
        candidates: [],
      }),
      store,
      () => true,
    );
    expect(badOfferCertRes.status).toBe(400);
    expect(await badOfferCertRes.json()).toEqual({ error: "invalid_client_cert_sha256" });

    // Wrong method & unknown route
    const wrongMethodRes = await handleP2pInternalRequest(
      makeJsonRequest("/__tunnel/p2p/offer", "GET"),
      store,
      () => true,
    );
    expect(wrongMethodRes.status).toBe(405);

    const unknownPathRes = await handleP2pInternalRequest(
      makeJsonRequest("/__tunnel/p2p/unknown", "GET"),
      store,
      () => true,
    );
    expect(unknownPathRes.status).toBe(404);
  });
});
