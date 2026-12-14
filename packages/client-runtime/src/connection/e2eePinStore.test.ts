import {
  AuthStandardClientScopes,
  EnvironmentId,
  ORCHESTRATION_PROTOCOL_VERSION,
  type ExecutionEnvironmentDescriptor,
} from "@t3tools/contracts";
import {
  createE2eeIdentityBundle,
  deriveHttpX25519KeyPair,
  encodeBase64Url,
  generateEd25519Identity,
  sealE2eeHttpResponse,
  unsealE2eeHttpRequest,
} from "@t3tools/shared/e2eeChannel";
import { describe, expect, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import * as SubscriptionRef from "effect/SubscriptionRef";

import * as ClientCapabilities from "../platform/capabilities.ts";
import { clearVerifiedE2eeHttpPeers, E2EE_HTTP_ENVELOPE_PATH } from "../rpc/e2eeHttpFetch.ts";
import * as RpcHttp from "../rpc/http.ts";
import {
  E2EE_FINGERPRINT_MISMATCH_DETAIL,
  E2eePinStore,
  makeAsyncE2eePinStore,
  makeInMemoryE2eePinStore,
  makeLocalStorageE2eePinStore,
  parsePairingUrlE2eeFingerprint,
  verifyAndPinDescriptorE2eeIdentity,
  type E2eeFingerprintPin,
} from "./e2eePinStore.ts";
import { ConnectionBlockedError } from "./model.ts";
import { preparePairingRegistration } from "./onboarding.ts";
import * as EnvironmentRegistry from "./registry.ts";

const ENVIRONMENT_ID = EnvironmentId.make("env-e2ee-test");

function makeDescriptor(
  identity?: ReturnType<typeof generateEd25519Identity>,
  options?: {
    readonly environmentId?: EnvironmentId;
    readonly httpE2ee?: boolean;
    readonly wsE2ee?: boolean;
  },
): ExecutionEnvironmentDescriptor {
  const environmentId = options?.environmentId ?? ENVIRONMENT_ID;
  const e2eeIdentity = identity
    ? createE2eeIdentityBundle({
        identityPrivateKey32: identity.privateKey,
        identityPublicKey32: identity.publicKey,
        environmentId,
      })
    : undefined;
  return {
    environmentId,
    label: "Test E2EE Host",
    platform: { os: "darwin", arch: "arm64" },
    serverVersion: "1.0.0",
    orchestrationProtocolVersion: ORCHESTRATION_PROTOCOL_VERSION,
    ...(e2eeIdentity !== undefined ? { e2eeIdentity } : {}),
    capabilities: {
      repositoryIdentity: true,
      ...(options?.httpE2ee ? { httpE2ee: true } : {}),
      ...(options?.wsE2ee ? { wsE2ee: true } : {}),
    },
  };
}

describe("e2eePinStore", () => {
  it("parses #e2ee= fingerprint from pairing URLs and app deep links", () => {
    const id = generateEd25519Identity();
    expect(
      parsePairingUrlE2eeFingerprint(
        `https://host.backchat.test/pair#token=abc123&e2ee=${id.fingerprint}`,
      ),
    ).toBe(id.fingerprint);
    expect(
      parsePairingUrlE2eeFingerprint(
        `backchat://pair?pairingUrl=${encodeURIComponent(`https://host.backchat.test/pair#token=abc123&e2ee=${id.fingerprint}`)}`,
      ),
    ).toBe(id.fingerprint);
    expect(
      parsePairingUrlE2eeFingerprint("https://host.backchat.test/pair#token=abc123"),
    ).toBeNull();
  });

  it.effect("persists pins across localStorage and async storage adapters", () =>
    Effect.gen(function* () {
      const backing = new Map<string, string>();
      const fakeStorage = {
        getItem: (key: string) => backing.get(key) ?? null,
        setItem: (key: string, value: string) => {
          backing.set(key, value);
        },
        removeItem: (key: string) => {
          backing.delete(key);
        },
      };
      const pin: E2eeFingerprintPin = {
        fingerprint: "fp-local-123",
        pinnedAt: "2026-01-01T00:00:00.000Z",
        source: "pairing",
      };

      const webStoreA = makeLocalStorageE2eePinStore(fakeStorage);
      yield* webStoreA.set(ENVIRONMENT_ID, pin);

      const webStoreB = makeLocalStorageE2eePinStore(fakeStorage);
      expect(Option.getOrNull(yield* webStoreB.get(ENVIRONMENT_ID))).toEqual(pin);
      yield* webStoreB.remove(ENVIRONMENT_ID);
      expect(Option.isNone(yield* webStoreB.get(ENVIRONMENT_ID))).toBe(true);

      const asyncRaw = yield* Ref.make<string | null>(null);
      const mobileStoreA = yield* makeAsyncE2eePinStore({
        readRaw: Ref.get(asyncRaw),
        writeRaw: (raw) => Ref.set(asyncRaw, raw),
      });
      yield* mobileStoreA.set(ENVIRONMENT_ID, pin);

      const mobileStoreB = yield* makeAsyncE2eePinStore({
        readRaw: Ref.get(asyncRaw),
        writeRaw: (raw) => Ref.set(asyncRaw, raw),
      });
      expect(Option.getOrNull(yield* mobileStoreB.get(ENVIRONMENT_ID))).toEqual(pin);
      yield* mobileStoreB.remove(ENVIRONMENT_ID);
      expect(Option.isNone(yield* mobileStoreB.get(ENVIRONMENT_ID))).toBe(true);
    }),
  );

  it.effect(
    "pins #e2ee= out-of-band pairing identity, TOFU auto-upgrades unpinned hosts, and fails closed on MITM or downgrade",
    () =>
      Effect.gen(function* () {
        const realHost = generateEd25519Identity();
        const mitmHost = generateEd25519Identity();
        const realDescriptor = makeDescriptor(realHost);
        const mitmDescriptor = makeDescriptor(mitmHost);
        const legacyDescriptor = makeDescriptor(undefined);

        // 1. Out-of-band pairing pin
        const pairingStore = makeInMemoryE2eePinStore();
        const verifiedPairing = yield* verifyAndPinDescriptorE2eeIdentity({
          environmentId: ENVIRONMENT_ID,
          descriptor: realDescriptor,
          expectedPairingFingerprint: realHost.fingerprint,
          pinStore: pairingStore,
          now: () => "2026-02-01T00:00:00.000Z",
        });
        expect(verifiedPairing?.fingerprint).toBe(realHost.fingerprint);
        expect(pairingStore.getSync(ENVIRONMENT_ID)).toEqual({
          fingerprint: realHost.fingerprint,
          pinnedAt: "2026-02-01T00:00:00.000Z",
          source: "pairing",
        });

        // 2. MITM mismatch against existing pin -> fail closed
        const mitmError = yield* verifyAndPinDescriptorE2eeIdentity({
          environmentId: ENVIRONMENT_ID,
          descriptor: mitmDescriptor,
          pinStore: pairingStore,
        }).pipe(Effect.flip);
        expect(mitmError).toBeInstanceOf(ConnectionBlockedError);
        expect(mitmError.reason).toBe("authentication");
        expect(mitmError.detail).toBe(E2EE_FINGERPRINT_MISMATCH_DETAIL);

        // 3. Downgrade attack (existing pin, server drops e2eeIdentity) -> fail closed
        const downgradeError = yield* verifyAndPinDescriptorE2eeIdentity({
          environmentId: ENVIRONMENT_ID,
          descriptor: legacyDescriptor,
          pinStore: pairingStore,
        }).pipe(Effect.flip);
        expect(downgradeError).toBeInstanceOf(ConnectionBlockedError);
        expect(downgradeError.reason).toBe("authentication");
        expect(downgradeError.detail).toBe(E2EE_FINGERPRINT_MISMATCH_DETAIL);

        // 4. Unpinned TOFU auto-upgrade persists source: "tofu"
        const tofuStore = makeInMemoryE2eePinStore();
        const verifiedTofu = yield* verifyAndPinDescriptorE2eeIdentity({
          environmentId: ENVIRONMENT_ID,
          descriptor: realDescriptor,
          pinStore: tofuStore,
          now: () => "2026-02-02T00:00:00.000Z",
        });
        expect(verifiedTofu?.fingerprint).toBe(realHost.fingerprint);
        expect(tofuStore.getSync(ENVIRONMENT_ID)).toEqual({
          fingerprint: realHost.fingerprint,
          pinnedAt: "2026-02-02T00:00:00.000Z",
          source: "tofu",
        });

        // 5. Forged Ed25519 signature -> fail closed without pinning
        const badSigStore = makeInMemoryE2eePinStore();
        const forgedDescriptor: ExecutionEnvironmentDescriptor = {
          ...realDescriptor,
          e2eeIdentity: {
            ...realDescriptor.e2eeIdentity!,
            signature: encodeBase64Url(new Uint8Array(64).fill(7)),
          },
        };
        const forgedError = yield* verifyAndPinDescriptorE2eeIdentity({
          environmentId: ENVIRONMENT_ID,
          descriptor: forgedDescriptor,
          pinStore: badSigStore,
        }).pipe(Effect.flip);
        expect(forgedError.reason).toBe("authentication");
        expect(badSigStore.getSync(ENVIRONMENT_ID)).toBeNull();

        // 6. Legacy host with no pin and no #e2ee= -> null (backwards compatible)
        const legacyStore = makeInMemoryE2eePinStore();
        const legacyResult = yield* verifyAndPinDescriptorE2eeIdentity({
          environmentId: ENVIRONMENT_ID,
          descriptor: legacyDescriptor,
          pinStore: legacyStore,
        });
        expect(legacyResult).toBeNull();
        expect(legacyStore.getSync(ENVIRONMENT_ID)).toBeNull();
      }),
  );

  it.effect(
    "pins #e2ee= before /oauth/token, seals /oauth/token when httpE2ee is advertised, and strips #e2ee= from stored URLs",
    () =>
      Effect.gen(function* () {
        clearVerifiedE2eeHttpPeers();
        const serverIdentity = generateEd25519Identity();
        const serverHttpKeys = deriveHttpX25519KeyPair(serverIdentity.privateKey);
        const descriptor = makeDescriptor(serverIdentity, { httpE2ee: true, wsE2ee: true });
        const pinStore = makeInMemoryE2eePinStore();
        const seenRequests: Array<{ readonly url: string; readonly method: string }> = [];
        let decryptedTokenPath: string | null = null;
        let decryptedTokenBody: string | null = null;

        const fetchFn: typeof fetch = async (input, init) => {
          const url =
            typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
          const parsed = new URL(url);
          const method = (init?.method ?? "GET").toUpperCase();
          seenRequests.push({ url: parsed.pathname, method });

          if (parsed.pathname === "/.well-known/t3/environment") {
            return Response.json(descriptor);
          }
          if (parsed.pathname === E2EE_HTTP_ENVELOPE_PATH) {
            const envelope = new Uint8Array(await new Response(init?.body).arrayBuffer());
            const unsealed = unsealE2eeHttpRequest({
              envelope,
              serverHttpX25519Priv32: serverHttpKeys.privateKey,
              serverHttpX25519Pub32: serverHttpKeys.publicKey,
              environmentId: ENVIRONMENT_ID,
            });
            decryptedTokenPath = unsealed.request.path;
            decryptedTokenBody = unsealed.request.bodyBase64 ?? null;
            const sealedRes = sealE2eeHttpResponse({
              resKey: unsealed.resKey,
              resNonce: unsealed.resNonce,
              requestNonce: unsealed.requestNonce,
              response: {
                status: 200,
                headers: [["content-type", "application/json"]],
                bodyBase64: encodeBase64Url(
                  new TextEncoder().encode(
                    JSON.stringify({
                      access_token: "sealed-bearer-token",
                      issued_token_type: "urn:ietf:params:oauth:token-type:access_token",
                      token_type: "Bearer",
                      expires_in: 3600,
                      scope: AuthStandardClientScopes.join(" "),
                    }),
                  ),
                ),
              },
            });
            return new Response(sealedRes.slice().buffer, {
              status: 200,
              headers: { "content-type": "application/octet-stream" },
            });
          }
          return new Response("unexpected plaintext route", { status: 500 });
        };

        const emptyEntries = yield* SubscriptionRef.make(new Map());
        const testLayer = Layer.mergeAll(
          RpcHttp.layerRemoteHttpClient(fetchFn),
          Layer.succeed(E2eePinStore, pinStore),
          Layer.succeed(
            ClientCapabilities.ClientPresentation,
            ClientCapabilities.ClientPresentation.of({ metadata: {} }),
          ),
          Layer.succeed(
            EnvironmentRegistry.EnvironmentRegistry,
            EnvironmentRegistry.EnvironmentRegistry.of({
              entries: emptyEntries,
              assertKnownAddress: () => Effect.void,
            } as never),
          ),
        );

        const registration = yield* preparePairingRegistration({
          pairingUrl: `https://host.backchat.test/pair#token=one-time-secret&e2ee=${serverIdentity.fingerprint}`,
        }).pipe(Effect.provide(testLayer));

        // Pin persisted as source: "pairing"
        expect(pinStore.getSync(ENVIRONMENT_ID)?.fingerprint).toBe(serverIdentity.fingerprint);
        expect(pinStore.getSync(ENVIRONMENT_ID)?.source).toBe("pairing");
        // Stored URLs have #token and #e2ee stripped cleanly
        expect(registration.profile.httpBaseUrl).toBe("https://host.backchat.test/");
        expect(registration.profile.wsBaseUrl).toBe("wss://host.backchat.test/");
        expect(registration.profile.httpBaseUrl).not.toContain("e2ee");
        // Plaintext /oauth/token never hit the wire — it was 0-RTT sealed!
        expect(seenRequests.map((r) => r.url)).toEqual([
          "/.well-known/t3/environment",
          E2EE_HTTP_ENVELOPE_PATH,
        ]);
        expect(decryptedTokenPath).toBe("/oauth/token");
        expect(decryptedTokenBody).not.toBeNull();
        expect(registration.credential._tag).toBe("BearerConnectionCredential");

        // Now verify MITM pairing URL mismatch fails closed BEFORE /oauth/token!
        clearVerifiedE2eeHttpPeers();
        const wrongPinStore = makeInMemoryE2eePinStore();
        const attacker = generateEd25519Identity();
        let tokenExchangeAttempted = false;
        const mitmFetch: typeof fetch = async (input) => {
          const url =
            typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
          if (new URL(url).pathname === "/.well-known/t3/environment") {
            return Response.json(descriptor);
          }
          tokenExchangeAttempted = true;
          return new Response("should not happen", { status: 500 });
        };
        const mitmLayer = Layer.mergeAll(
          RpcHttp.layerRemoteHttpClient(mitmFetch),
          Layer.succeed(E2eePinStore, wrongPinStore),
          Layer.succeed(
            ClientCapabilities.ClientPresentation,
            ClientCapabilities.ClientPresentation.of({ metadata: {} }),
          ),
          Layer.succeed(
            EnvironmentRegistry.EnvironmentRegistry,
            EnvironmentRegistry.EnvironmentRegistry.of({
              entries: emptyEntries,
              assertKnownAddress: () => Effect.void,
            } as never),
          ),
        );
        const mitmFailure = yield* preparePairingRegistration({
          pairingUrl: `https://host.backchat.test/pair#token=never-sent&e2ee=${attacker.fingerprint}`,
        }).pipe(Effect.provide(mitmLayer), Effect.flip);
        expect(mitmFailure._tag).toBe("ConnectionBlockedError");
        expect(mitmFailure.reason).toBe("authentication");
        expect(tokenExchangeAttempted).toBe(false);
        expect(wrongPinStore.getSync(ENVIRONMENT_ID)).toBeNull();
        clearVerifiedE2eeHttpPeers();
      }),
  );
});
