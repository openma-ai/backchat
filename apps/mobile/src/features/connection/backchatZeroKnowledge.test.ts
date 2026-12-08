import { describe, expect, it, vi } from "vite-plus/test";

import {
  BackchatFingerprintMismatchError,
  type BackchatP2pCandidate,
  type BackchatQuicP2pNativeModule,
  disconnectBackchatP2pSession,
  negotiateBackchatTransport,
  parseBackchatPairingUrl,
} from "./backchatZeroKnowledge";

const VALID_CERT_SHA256 = "a".repeat(64);
const VALID_E2EE_FINGERPRINT = "0123456789abcdef".repeat(4);
const ATTACKER_E2EE_FINGERPRINT = "fedcba9876543210".repeat(4);

function createMockNativeModule(
  overrides: Partial<BackchatQuicP2pNativeModule> = {},
): BackchatQuicP2pNativeModule {
  return {
    isAvailable: vi.fn(async () => true),
    discoverCandidates: vi.fn(async (): Promise<ReadonlyArray<BackchatP2pCandidate>> => [
      { kind: "srflx", ip: "203.0.113.10", port: 51234, priority: 100 },
      { kind: "lan", ip: "192.168.1.42", port: 51234, priority: 90 },
    ]),
    connectP2p: vi.fn(async () => ({
      connected: true as const,
      sessionId: "quic-session-1",
      localProxyUrl: "http://127.0.0.1:49152",
      remoteIp: "198.51.100.7",
      remotePort: 4433,
      kind: "srflx",
    })),
    disconnectP2p: vi.fn(async () => undefined),
    ...overrides,
  };
}

describe("parseBackchatPairingUrl", () => {
  it("extracts #e2ee fingerprint and preserves clean URL without leaking into query string", () => {
    const result = parseBackchatPairingUrl(
      `https://relay.backchat.dev/pair?host=mac.local#e2ee=${VALID_E2EE_FINGERPRINT.toUpperCase()}`,
    );

    expect(result).toEqual({
      cleanUrl: "https://relay.backchat.dev/pair?host=mac.local",
      e2eeFingerprint: VALID_E2EE_FINGERPRINT,
    });
    const parsedClean = new URL(result.cleanUrl);
    expect(parsedClean.searchParams.has("e2ee")).toBe(false);
    expect(parsedClean.searchParams.get("host")).toBe("mac.local");
    expect(parsedClean.hash).toBe("");
  });

  it("strips only e2ee from multi-parameter fragments while preserving token and query string", () => {
    const result = parseBackchatPairingUrl(
      `https://relay.backchat.dev/pair?env=prod#token=secret-token&e2ee=${VALID_E2EE_FINGERPRINT}`,
    );

    expect(result).toEqual({
      cleanUrl: "https://relay.backchat.dev/pair?env=prod#token=secret-token",
      e2eeFingerprint: VALID_E2EE_FINGERPRINT,
    });
    const parsedClean = new URL(result.cleanUrl);
    expect(parsedClean.searchParams.has("e2ee")).toBe(false);
    expect(parsedClean.searchParams.get("env")).toBe("prod");
    expect(new URLSearchParams(parsedClean.hash.slice(1)).get("token")).toBe("secret-token");
    expect(new URLSearchParams(parsedClean.hash.slice(1)).has("e2ee")).toBe(false);
  });

  it("ignores URLs without an #e2ee fragment and never trusts query-string e2ee values", () => {
    const raw = `https://relay.backchat.dev/pair?e2ee=${VALID_E2EE_FINGERPRINT}#token=abc`;
    const result = parseBackchatPairingUrl(raw);

    expect(result).toEqual({
      cleanUrl: raw,
      e2eeFingerprint: null,
    });
  });
});

describe("negotiateBackchatTransport", () => {
  it("upgrades to quic_p2p with localProxyUrl when native QUIC handshake succeeds", async () => {
    const nativeModule = createMockNativeModule();
    const hostCandidates: ReadonlyArray<BackchatP2pCandidate> = [
      { kind: "srflx", ip: "198.51.100.7", port: 4433, priority: 100 },
    ];
    const fetchFn = vi.fn<typeof fetch>(async (input, init) => {
      expect(input).toBe("https://relay.backchat.dev/api/tunnel/p2p/offer");
      expect(init?.method).toBe("POST");
      const headers = init?.headers as Record<string, string> | undefined;
      expect(headers?.authorization).toBe("Bearer test-token");
      const sentBody = JSON.parse(String(init?.body)) as {
        candidates: ReadonlyArray<BackchatP2pCandidate>;
      };
      expect(sentBody.candidates).toHaveLength(2);

      return new Response(
        JSON.stringify({
          certSha256: VALID_CERT_SHA256,
          e2eeFingerprint: VALID_E2EE_FINGERPRINT,
          candidates: hostCandidates,
          alpn: "backchat-p2p/1",
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    });

    const selection = await negotiateBackchatTransport({
      relayPublicUrl: "https://relay.backchat.dev/",
      authHeader: "Bearer test-token",
      e2eeFingerprint: VALID_E2EE_FINGERPRINT,
      p2pPolicy: "lan_and_wan",
      p2pTimeoutMs: 300,
      fetchFn,
      nativeModule,
    });

    expect(selection).toEqual({
      mode: "quic_p2p",
      httpBaseUrl: "http://127.0.0.1:49152",
      wsBaseUrl: "ws://127.0.0.1:49152",
      e2eeFingerprint: VALID_E2EE_FINGERPRINT,
      p2pSessionId: "quic-session-1",
    });
    expect(nativeModule.connectP2p).toHaveBeenCalledWith({
      candidates: hostCandidates,
      expectedCertSha256: VALID_CERT_SHA256,
      alpn: "backchat-p2p/1",
      timeoutMs: 300,
    });
  });

  it("fails closed with BackchatFingerprintMismatchError when relay signals a mismatched e2eeFingerprint", async () => {
    const nativeModule = createMockNativeModule();
    const fetchFn = vi.fn<typeof fetch>(
      async () =>
        new Response(
          JSON.stringify({
            certSha256: VALID_CERT_SHA256,
            e2eeFingerprint: ATTACKER_E2EE_FINGERPRINT,
            candidates: [{ kind: "srflx", ip: "198.51.100.7", port: 4433, priority: 100 }],
            alpn: "backchat-p2p/1",
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        ),
    );

    await expect(
      negotiateBackchatTransport({
        relayPublicUrl: "https://relay.backchat.dev",
        authHeader: "Bearer test-token",
        e2eeFingerprint: VALID_E2EE_FINGERPRINT,
        fetchFn,
        nativeModule,
      }),
    ).rejects.toThrow(BackchatFingerprintMismatchError);

    expect(nativeModule.connectP2p).not.toHaveBeenCalled();
  });

  it("fails closed with BackchatFingerprintMismatchError when caller pinned a fingerprint and relay omits it", async () => {
    const nativeModule = createMockNativeModule();
    const fetchFn = vi.fn<typeof fetch>(
      async () =>
        new Response(
          JSON.stringify({
            certSha256: VALID_CERT_SHA256,
            candidates: [{ kind: "srflx", ip: "198.51.100.7", port: 4433, priority: 100 }],
            alpn: "backchat-p2p/1",
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        ),
    );

    await expect(
      negotiateBackchatTransport({
        relayPublicUrl: "https://relay.backchat.dev",
        authHeader: "Bearer test-token",
        e2eeFingerprint: VALID_E2EE_FINGERPRINT,
        fetchFn,
        nativeModule,
      }),
    ).rejects.toThrow(BackchatFingerprintMismatchError);

    expect(nativeModule.connectP2p).not.toHaveBeenCalled();
  });

  it("falls back to e2ee_relay when the native module is absent", async () => {
    const fetchFn = vi.fn<typeof fetch>();

    const selection = await negotiateBackchatTransport({
      relayPublicUrl: "https://relay.backchat.dev",
      authHeader: "Bearer test-token",
      e2eeFingerprint: VALID_E2EE_FINGERPRINT,
      fetchFn,
      nativeModule: null,
    });

    expect(selection).toEqual({
      mode: "e2ee_relay",
      httpBaseUrl: "https://relay.backchat.dev",
      wsBaseUrl: "wss://relay.backchat.dev",
      e2eeFingerprint: VALID_E2EE_FINGERPRINT,
    });
    expect(fetchFn).not.toHaveBeenCalled();
  });

  it("gracefully falls back to e2ee_relay in non-native runtimes when nativeModule is omitted", async () => {
    const fetchFn = vi.fn<typeof fetch>();

    const selection = await negotiateBackchatTransport({
      relayPublicUrl: "https://relay.backchat.dev",
      authHeader: "Bearer test-token",
      e2eeFingerprint: VALID_E2EE_FINGERPRINT,
      fetchFn,
    });

    expect(selection).toEqual({
      mode: "e2ee_relay",
      httpBaseUrl: "https://relay.backchat.dev",
      wsBaseUrl: "wss://relay.backchat.dev",
      e2eeFingerprint: VALID_E2EE_FINGERPRINT,
    });
    expect(fetchFn).not.toHaveBeenCalled();
  });

  it("falls back to e2ee_relay when signaling returns 503", async () => {
    const nativeModule = createMockNativeModule();
    const fetchFn = vi.fn<typeof fetch>(async () => new Response("Unavailable", { status: 503 }));

    const selection = await negotiateBackchatTransport({
      relayPublicUrl: "https://relay.backchat.dev",
      authHeader: "Bearer test-token",
      e2eeFingerprint: VALID_E2EE_FINGERPRINT,
      fetchFn,
      nativeModule,
    });

    expect(selection).toEqual({
      mode: "e2ee_relay",
      httpBaseUrl: "https://relay.backchat.dev",
      wsBaseUrl: "wss://relay.backchat.dev",
      e2eeFingerprint: VALID_E2EE_FINGERPRINT,
    });
    expect(nativeModule.connectP2p).not.toHaveBeenCalled();
  });

  it("falls back to e2ee_relay when P2P hole punch reports timeout", async () => {
    const nativeModule = createMockNativeModule({
      connectP2p: vi.fn(async () => ({
        connected: false as const,
        reason: "timeout",
      })),
    });
    const fetchFn = vi.fn<typeof fetch>(
      async () =>
        new Response(
          JSON.stringify({
            certSha256: VALID_CERT_SHA256,
            e2eeFingerprint: VALID_E2EE_FINGERPRINT,
            candidates: [{ kind: "srflx", ip: "198.51.100.7", port: 4433, priority: 100 }],
            alpn: "backchat-p2p/1",
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        ),
    );

    const selection = await negotiateBackchatTransport({
      relayPublicUrl: "https://relay.backchat.dev",
      authHeader: "Bearer test-token",
      e2eeFingerprint: VALID_E2EE_FINGERPRINT,
      p2pPolicy: "lan_and_wan",
      p2pTimeoutMs: 100,
      fetchFn,
      nativeModule,
    });

    expect(selection).toEqual({
      mode: "e2ee_relay",
      httpBaseUrl: "https://relay.backchat.dev",
      wsBaseUrl: "wss://relay.backchat.dev",
      e2eeFingerprint: VALID_E2EE_FINGERPRINT,
    });
    expect(nativeModule.connectP2p).toHaveBeenCalledOnce();
  });

  it("defaults to lan_only with zero external STUN and drops WAN srflx candidates", async () => {
    const nativeModule = createMockNativeModule();
    const fetchFn = vi.fn<typeof fetch>(async (_input, init) => {
      const sentBody = JSON.parse(String(init?.body)) as {
        candidates: ReadonlyArray<BackchatP2pCandidate>;
      };
      expect(sentBody.candidates).toEqual([
        { kind: "lan", ip: "192.168.1.42", port: 51234, priority: 90 },
      ]);
      return new Response(
        JSON.stringify({
          certSha256: VALID_CERT_SHA256,
          e2eeFingerprint: VALID_E2EE_FINGERPRINT,
          candidates: [
            { kind: "srflx", ip: "198.51.100.7", port: 4433, priority: 100 },
            { kind: "lan", ip: "192.168.1.99", port: 4433, priority: 300 },
          ],
          alpn: "backchat-p2p/1",
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    });

    const selection = await negotiateBackchatTransport({
      relayPublicUrl: "https://relay.backchat.dev",
      authHeader: "Bearer test-token",
      e2eeFingerprint: VALID_E2EE_FINGERPRINT,
      fetchFn,
      nativeModule,
    });

    expect(nativeModule.discoverCandidates).toHaveBeenCalledWith("", 0, 300);
    expect(nativeModule.connectP2p).toHaveBeenCalledWith({
      candidates: [{ kind: "lan", ip: "192.168.1.99", port: 4433, priority: 300 }],
      expectedCertSha256: VALID_CERT_SHA256,
      alpn: "backchat-p2p/1",
      timeoutMs: 300,
    });
    expect(selection.mode).toBe("quic_p2p");
  });

  it("connects via 0-RTT cachedLanTarget without touching the overseas relay", async () => {
    const nativeModule = createMockNativeModule();
    const fetchFn = vi.fn<typeof fetch>();

    const selection = await negotiateBackchatTransport({
      relayPublicUrl: "https://relay.backchat.dev",
      authHeader: "Bearer test-token",
      e2eeFingerprint: VALID_E2EE_FINGERPRINT,
      cachedLanTarget: {
        candidates: [{ kind: "lan", ip: "192.168.1.99", port: 4433, priority: 300 }],
        certSha256: VALID_CERT_SHA256,
      },
      fetchFn,
      nativeModule,
    });

    expect(selection.mode).toBe("quic_p2p");
    expect(fetchFn).not.toHaveBeenCalled();
    expect(nativeModule.discoverCandidates).not.toHaveBeenCalled();
  });

  it("skips P2P completely when p2pPolicy is relay_only", async () => {
    const nativeModule = createMockNativeModule();
    const fetchFn = vi.fn<typeof fetch>();

    const selection = await negotiateBackchatTransport({
      relayPublicUrl: "https://relay.backchat.dev",
      authHeader: "Bearer test-token",
      e2eeFingerprint: VALID_E2EE_FINGERPRINT,
      p2pPolicy: "relay_only",
      fetchFn,
      nativeModule,
    });

    expect(selection.mode).toBe("e2ee_relay");
    expect(nativeModule.isAvailable).not.toHaveBeenCalled();
    expect(fetchFn).not.toHaveBeenCalled();
  });
});

describe("disconnectBackchatP2pSession", () => {
  it("delegates session teardown to the native module and handles null modules safely", async () => {
    const nativeModule = createMockNativeModule();

    await disconnectBackchatP2pSession("quic-session-1", nativeModule);
    expect(nativeModule.disconnectP2p).toHaveBeenCalledWith("quic-session-1");

    await expect(disconnectBackchatP2pSession("quic-session-1", null)).resolves.toBeUndefined();
    await expect(disconnectBackchatP2pSession("   ", nativeModule)).resolves.toBeUndefined();
  });
});
