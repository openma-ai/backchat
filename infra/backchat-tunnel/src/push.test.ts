import * as NodeSqlite from "node:sqlite";
import { afterEach, beforeEach, describe, expect, it, vi } from "vite-plus/test";
import {
  buildAlertPushRequest,
  buildLiveActivityRequest,
  clearApnsJwtCache,
  DEFAULT_APNS_BUNDLE_ID,
  handlePushInternalRequest,
  initPushSchema,
  isApnsConfigured,
  LIVE_ACTIVITY_ATTRIBUTES_TYPE,
  LIVE_ACTIVITY_NAME,
  MAX_LIVE_ACTIVITY_PAYLOAD_BYTES,
  signApnsJwt,
  type ApnsEnvConfig,
  type PushAgentActivityAggregateState,
  type PushAgentActivityState,
  type PushPublishSummary,
  type PushStatsSummary,
} from "./push.ts";

/** Minimal Cloudflare SqlStorage adapter backed by Node's built-in in-memory SQLite. */
function createInMemorySqlStorage(): SqlStorage {
  const db = new NodeSqlite.DatabaseSync(":memory:");
  const sql = {
    exec<T extends Record<string, SqlStorageValue> = Record<string, SqlStorageValue>>(
      query: string,
      ...bindings: Array<unknown>
    ): SqlStorageCursor<T> {
      const trimmed = query.trim();
      if (bindings.length === 0 && trimmed.includes(";")) {
        const statements = trimmed
          .split(";")
          .map((s) => s.trim())
          .filter((s) => s.length > 0);
        for (const stmt of statements) {
          db.exec(stmt);
        }
        return {
          toArray: () => [],
        } as unknown as SqlStorageCursor<T>;
      }
      const stmt = db.prepare(trimmed);
      const isSelect = /^\s*(SELECT|PRAGMA|WITH)\b/i.test(trimmed);
      const rows = isSelect
        ? (stmt.all(
            ...(bindings as Array<null | number | bigint | string | Uint8Array>),
          ) as Array<T>)
        : (() => {
            stmt.run(...(bindings as Array<null | number | bigint | string | Uint8Array>));
            return [] as Array<T>;
          })();
      return {
        toArray: () => rows,
      } as unknown as SqlStorageCursor<T>;
    },
  };
  return sql as unknown as SqlStorage;
}

function base64UrlToBytes(input: string): Uint8Array<ArrayBuffer> {
  const padded =
    input.replace(/-/g, "+").replace(/_/g, "/") + "=".repeat((4 - (input.length % 4)) % 4);
  const binary = atob(padded);
  const buffer = new ArrayBuffer(binary.length);
  const bytes = new Uint8Array(buffer);
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
}

function bytesToPem(bytes: Uint8Array, label: string): string {
  let binary = "";
  for (const b of bytes) {
    binary += String.fromCharCode(b);
  }
  const base64 = btoa(binary);
  const lines = base64.match(/.{1,64}/g) ?? [];
  return `-----BEGIN ${label}-----\n${lines.join("\n")}\n-----END ${label}-----`;
}

async function generateEphemeralApnsKeyPair(): Promise<{
  readonly privateKeyPem: string;
  readonly publicKey: CryptoKey;
}> {
  const pair = (await crypto.subtle.generateKey({ name: "ECDSA", namedCurve: "P-256" }, true, [
    "sign",
    "verify",
  ])) as CryptoKeyPair;
  const pkcs8 = new Uint8Array(await crypto.subtle.exportKey("pkcs8", pair.privateKey));
  return {
    privateKeyPem: bytesToPem(pkcs8, "PRIVATE KEY"),
    publicKey: pair.publicKey,
  };
}

const FIXED_TEST_NOW_ISO = "2026-12-08T00:00:00.000Z";

function makeActivityState(
  overrides: Partial<PushAgentActivityState> = {},
): PushAgentActivityState {
  return {
    environmentId: "env-macbook-1",
    threadId: "thread-1",
    projectTitle: "mabox",
    threadTitle: "Implement push notifications",
    phase: "running",
    headline: "Working on push module",
    modelTitle: "Claude Opus",
    updatedAt: FIXED_TEST_NOW_ISO,
    deepLink: "/env-macbook-1/thread-1",
    ...overrides,
  };
}

const VALID_SLUG = "abcdef1234567890abcd";

describe("backchat-tunnel push", () => {
  beforeEach(() => {
    clearApnsJwtCache();
    vi.useFakeTimers();
    vi.setSystemTime(new Date(FIXED_TEST_NOW_ISO));
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("signs a cryptographically verifiable ES256 APNs JWT from PKCS8 PEM (including escaped \\n) and caches it for 50 minutes", async () => {
    const { privateKeyPem, publicKey } = await generateEphemeralApnsKeyPair();
    const escapedPem = privateKeyPem.replace(/\n/g, "\\n");

    const t0 = 1_700_000_000;
    const jwt1 = await signApnsJwt({
      keyId: "KEY1234567",
      teamId: "TEAM123456",
      privateKeyPem: escapedPem,
      nowEpochSeconds: t0,
    });

    const parts = jwt1.split(".");
    expect(parts).toHaveLength(3);
    const [headerB64, payloadB64, sigB64] = parts as [string, string, string];
    const header = JSON.parse(new TextDecoder().decode(base64UrlToBytes(headerB64)));
    const payload = JSON.parse(new TextDecoder().decode(base64UrlToBytes(payloadB64)));
    expect(header).toEqual({ alg: "ES256", kid: "KEY1234567" });
    expect(payload).toEqual({ iss: "TEAM123456", iat: t0 });

    const verified = await crypto.subtle.verify(
      { name: "ECDSA", hash: "SHA-256" },
      publicKey,
      base64UrlToBytes(sigB64),
      new TextEncoder().encode(`${headerB64}.${payloadB64}`),
    );
    expect(verified).toBe(true);

    // Within 50 minutes -> returns cached JWT verbatim
    const jwtCached = await signApnsJwt({
      keyId: "KEY1234567",
      teamId: "TEAM123456",
      privateKeyPem: escapedPem,
      nowEpochSeconds: t0 + 2_999,
    });
    expect(jwtCached).toBe(jwt1);

    // At 50 minutes -> mints fresh JWT
    const jwtRefreshed = await signApnsJwt({
      keyId: "KEY1234567",
      teamId: "TEAM123456",
      privateKeyPem: escapedPem,
      nowEpochSeconds: t0 + 3_000,
    });
    expect(jwtRefreshed).not.toBe(jwt1);
    const refreshedPayload = JSON.parse(
      new TextDecoder().decode(base64UrlToBytes(jwtRefreshed.split(".")[1]!)),
    );
    expect(refreshedPayload.iat).toBe(t0 + 3_000);
  });

  it("fits oversized multibyte Live Activity payloads within APNs 4096-byte limit", () => {
    const longCjk = "中文代理状态更新测试".repeat(120);
    const oversizedAggregate: PushAgentActivityAggregateState = {
      title: "Backchat",
      subtitle: "Agent work in progress",
      activeCount: 5,
      updatedAt: "2026-12-08T00:00:00.000Z",
      activities: Array.from({ length: 5 }, (_, idx) => ({
        environmentId: "env-1",
        threadId: `thread-${idx}`,
        projectTitle: longCjk,
        threadTitle: longCjk,
        modelTitle: longCjk,
        phase: idx === 0 ? "waiting_for_approval" : "running",
        status: idx === 0 ? "Approval" : "Working",
        updatedAt: "2026-12-08T00:00:00.000Z",
        deepLink: `/env-1/thread-${idx}/` + "segment/".repeat(50),
      })),
    };

    const built = buildLiveActivityRequest({
      token: "la-token-1",
      event: "update",
      state: oversizedAggregate,
      nowEpochSeconds: 1_700_000_000,
      alert: { title: longCjk, body: longCjk },
    });

    const bytes = new TextEncoder().encode(JSON.stringify(built.payload)).byteLength;
    expect(bytes).toBeLessThanOrEqual(MAX_LIVE_ACTIVITY_PAYLOAD_BYTES);
    expect(built.priority).toBe("10");
    const contentState = built.payload.aps["content-state"] as { name: string; props: string };
    expect(contentState.name).toBe(LIVE_ACTIVITY_NAME);
    expect(() => JSON.parse(contentState.props)).not.toThrow();
  });

  it("builds standard alert push payload matching Expo iOS userInfo.body contract", () => {
    const req = buildAlertPushRequest({
      token: "apns-dev-token",
      notification: {
        title: "Deploy PR #42",
        body: "Approval: mabox",
        environmentId: "env-1",
        threadId: "thread-42",
        deepLink: "/env-1/thread-42",
        phase: "waiting_for_approval",
        updatedAt: "2026-12-08T00:00:00.000Z",
      },
    });
    expect(req.payload.aps.alert).toEqual({ title: "Deploy PR #42", body: "Approval: mabox" });
    expect(req.payload.aps.sound).toBe("default");
    expect(req.payload.aps["thread-id"]).toBe("env-1/thread-42");
    expect(req.payload.body).toEqual({
      environmentId: "env-1",
      threadId: "thread-42",
      deepLink: "/env-1/thread-42",
    });
  });

  it("filters alert pushes by device preferences and handles Live Activity start/update/end lifecycle", async () => {
    const { privateKeyPem } = await generateEphemeralApnsKeyPair();
    const sql = createInMemorySqlStorage();
    initPushSchema(sql);

    const env: ApnsEnvConfig = {
      APNS_KEY_ID: "KEY9999999",
      APNS_TEAM_ID: "TEAM999999",
      APNS_PRIVATE_KEY: privateKeyPem,
      APNS_BUNDLE_ID: DEFAULT_APNS_BUNDLE_ID,
    };
    expect(isApnsConfigured(env)).toBe(true);
    expect(isApnsConfigured({})).toBe(false);

    // Register device 1: approval enabled, completion disabled, pushToStartToken set
    await handlePushInternalRequest(
      new Request("https://registry.internal/internal/push/devices", {
        method: "POST",
        body: JSON.stringify({
          slug: VALID_SLUG,
          deviceId: "iphone-1",
          label: "Alice iPhone",
          platform: "ios",
          apsEnvironment: "sandbox",
          pushToken: "tok-alert-1",
          pushToStartToken: "tok-start-1",
          preferences: {
            liveActivitiesEnabled: true,
            notificationsEnabled: true,
            notifyOnApproval: true,
            notifyOnInput: true,
            notifyOnCompletion: false,
            notifyOnFailure: true,
          },
        }),
      }),
      sql,
      env,
    );

    // Register device 2: completion enabled, approval disabled, notifications enabled
    await handlePushInternalRequest(
      new Request("https://registry.internal/internal/push/devices", {
        method: "POST",
        body: JSON.stringify({
          slug: VALID_SLUG,
          deviceId: "iphone-2",
          label: "Bob iPhone",
          platform: "ios",
          apsEnvironment: "production",
          pushToken: "tok-alert-2",
          preferences: {
            liveActivitiesEnabled: true,
            notificationsEnabled: true,
            notifyOnApproval: false,
            notifyOnInput: false,
            notifyOnCompletion: true,
            notifyOnFailure: true,
          },
        }),
      }),
      sql,
      env,
    );

    const sentRequests: Array<{
      url: string;
      headers: Record<string, string>;
      body: Record<string, unknown>;
    }> = [];
    const mockFetch: typeof fetch = async (input, init) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
      const headersObj: Record<string, string> = {};
      new Headers(init?.headers).forEach((v, k) => {
        headersObj[k] = v;
      });
      sentRequests.push({
        url,
        headers: headersObj,
        body: JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>,
      });
      return new Response("", { status: 200, headers: { "apns-id": "apns-uuid-1" } });
    };

    // 1. Publish running -> triggers push-to-start on iphone-1 (no alert push)
    const runRes = await handlePushInternalRequest(
      new Request("https://registry.internal/internal/push/publish", {
        method: "POST",
        body: JSON.stringify({
          slug: VALID_SLUG,
          environmentId: "env-macbook-1",
          threadId: "thread-1",
          state: makeActivityState({ phase: "running" }),
        }),
      }),
      sql,
      env,
      mockFetch,
    );
    const runSummary = (await runRes.json()) as PushPublishSummary;
    expect(runSummary.ok).toBe(true);
    expect(runSummary.alertsSent).toBe(0);
    expect(runSummary.liveActivitiesSent).toBe(1);
    expect(sentRequests).toHaveLength(1);
    expect(sentRequests[0]!.url).toBe("https://api.sandbox.push.apple.com/3/device/tok-start-1");
    expect(sentRequests[0]!.headers["apns-push-type"]).toBe("liveactivity");
    expect(sentRequests[0]!.headers["apns-topic"]).toBe(
      `${DEFAULT_APNS_BUNDLE_ID}.push-type.liveactivity`,
    );
    const startAps = sentRequests[0]!.body.aps as Record<string, unknown>;
    expect(startAps.event).toBe("start");
    expect(startAps["attributes-type"]).toBe(LIVE_ACTIVITY_ATTRIBUTES_TYPE);

    // Now iphone-1 registers its active Live Activity push token
    await handlePushInternalRequest(
      new Request("https://registry.internal/internal/push/live-activities", {
        method: "POST",
        body: JSON.stringify({
          slug: VALID_SLUG,
          deviceId: "iphone-1",
          activityPushToken: "tok-la-active-1",
        }),
      }),
      sql,
      env,
    );

    sentRequests.length = 0;

    // 2. Publish waiting_for_approval -> alert sent ONLY to iphone-1 (iphone-2 has notifyOnApproval=false),
    //    AND Live Activity update sent to tok-la-active-1 with priority 10 & alert dict
    const approvalRes = await handlePushInternalRequest(
      new Request("https://registry.internal/internal/push/publish", {
        method: "POST",
        body: JSON.stringify({
          slug: VALID_SLUG,
          environmentId: "env-macbook-1",
          threadId: "thread-1",
          state: makeActivityState({ phase: "waiting_for_approval" }),
        }),
      }),
      sql,
      env,
      mockFetch,
    );
    const approvalSummary = (await approvalRes.json()) as PushPublishSummary;
    expect(approvalSummary.alertsSent).toBe(1);
    expect(approvalSummary.liveActivitiesSent).toBe(1);
    expect(sentRequests).toHaveLength(2);
    expect(sentRequests[0]!.url).toBe("https://api.sandbox.push.apple.com/3/device/tok-alert-1");
    expect(sentRequests[0]!.headers["apns-push-type"]).toBe("alert");
    expect(sentRequests[1]!.url).toBe(
      "https://api.sandbox.push.apple.com/3/device/tok-la-active-1",
    );
    expect(sentRequests[1]!.headers["apns-priority"]).toBe("10");
    expect((sentRequests[1]!.body.aps as Record<string, unknown>).event).toBe("update");

    sentRequests.length = 0;

    // 3. Publish completed -> alert sent ONLY to iphone-2 (notifyOnCompletion=true),
    //    AND Live Activity END sent to tok-la-active-1 (and then removed from push_live_activities!)
    const doneRes = await handlePushInternalRequest(
      new Request("https://registry.internal/internal/push/publish", {
        method: "POST",
        body: JSON.stringify({
          slug: VALID_SLUG,
          environmentId: "env-macbook-1",
          threadId: "thread-1",
          state: makeActivityState({ phase: "completed" }),
        }),
      }),
      sql,
      env,
      mockFetch,
    );
    const doneSummary = (await doneRes.json()) as PushPublishSummary;
    expect(doneSummary.alertsSent).toBe(1);
    expect(doneSummary.liveActivitiesSent).toBe(1);
    expect(doneSummary.aggregate?.activeCount).toBe(0);

    const endReq = sentRequests.find((r) => r.url.endsWith("/tok-la-active-1"));
    expect(endReq).toBeDefined();
    expect((endReq!.body.aps as Record<string, unknown>).event).toBe("end");
    expect((endReq!.body.aps as Record<string, unknown>)["dismissal-date"]).toBeTypeOf("number");

    const alertReq = sentRequests.find((r) => r.url.endsWith("/tok-alert-2"));
    expect(alertReq).toBeDefined();
    expect(alertReq!.url).toBe("https://api.push.apple.com/3/device/tok-alert-2");

    // Verify ended Live Activity token was cleaned up and stats reflect 2 devices, 0 live activities
    const statsRes = await handlePushInternalRequest(
      new Request("https://registry.internal/internal/push/stats"),
      sql,
      env,
    );
    const stats = (await statsRes.json()) as PushStatsSummary;
    expect(stats.apnsConfigured).toBe(true);
    expect(stats.totalDevices).toBe(2);
    expect(stats.totalLiveActivities).toBe(0);
    expect(stats.bySlug[VALID_SLUG]).toEqual({ devices: 2, liveActivities: 0 });

    // Verify snapshot endpoint
    const snapRes = await handlePushInternalRequest(
      new Request(`https://registry.internal/internal/push/snapshot/${VALID_SLUG}`),
      sql,
      env,
    );
    const snap = (await snapRes.json()) as {
      ok: boolean;
      deviceCount: number;
      aggregate: PushAgentActivityAggregateState | null;
    };
    expect(snap.ok).toBe(true);
    expect(snap.deviceCount).toBe(2);
    expect(snap.aggregate?.activeCount).toBe(0);
  });

  it("auto-prunes push tokens on APNs 410 Unregistered and 400 BadDeviceToken responses", async () => {
    const { privateKeyPem } = await generateEphemeralApnsKeyPair();
    const sql = createInMemorySqlStorage();
    initPushSchema(sql);

    const env: ApnsEnvConfig = {
      APNS_KEY_ID: "KEY4100000",
      APNS_TEAM_ID: "TEAM410000",
      APNS_PRIVATE_KEY: privateKeyPem,
    };

    await handlePushInternalRequest(
      new Request("https://registry.internal/internal/push/devices", {
        method: "POST",
        body: JSON.stringify({
          slug: VALID_SLUG,
          deviceId: "iphone-dead",
          platform: "ios",
          pushToken: "dead-alert-token",
          preferences: {
            liveActivitiesEnabled: true,
            notificationsEnabled: true,
            notifyOnApproval: true,
            notifyOnInput: true,
            notifyOnCompletion: true,
            notifyOnFailure: true,
          },
        }),
      }),
      sql,
      env,
    );
    await handlePushInternalRequest(
      new Request("https://registry.internal/internal/push/live-activities", {
        method: "POST",
        body: JSON.stringify({
          slug: VALID_SLUG,
          deviceId: "iphone-dead",
          activityPushToken: "dead-la-token",
        }),
      }),
      sql,
      env,
    );

    const failingFetch: typeof fetch = async (input) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
      if (url.endsWith("/dead-alert-token")) {
        return new Response(JSON.stringify({ reason: "Unregistered" }), { status: 410 });
      }
      return new Response(JSON.stringify({ reason: "BadDeviceToken" }), { status: 400 });
    };

    const res = await handlePushInternalRequest(
      new Request("https://registry.internal/internal/push/publish", {
        method: "POST",
        body: JSON.stringify({
          slug: VALID_SLUG,
          environmentId: "env-1",
          threadId: "thread-1",
          state: makeActivityState({ phase: "waiting_for_approval" }),
        }),
      }),
      sql,
      env,
      failingFetch,
    );
    const summary = (await res.json()) as PushPublishSummary;
    expect(summary.alertsSent).toBe(0);
    expect(summary.liveActivitiesSent).toBe(0);
    expect(summary.prunedTokens).toBe(2);

    // Subsequent publish should make 0 APNs calls because both tokens were pruned
    let calledAgain = false;
    const secondRes = await handlePushInternalRequest(
      new Request("https://registry.internal/internal/push/publish", {
        method: "POST",
        body: JSON.stringify({
          slug: VALID_SLUG,
          environmentId: "env-1",
          threadId: "thread-2",
          state: makeActivityState({ threadId: "thread-2", phase: "waiting_for_input" }),
        }),
      }),
      sql,
      env,
      async () => {
        calledAgain = true;
        return new Response("", { status: 200 });
      },
    );
    const secondSummary = (await secondRes.json()) as PushPublishSummary;
    expect(calledAgain).toBe(false);
    expect(secondSummary.prunedTokens).toBe(0);

    // Unregistering device cleans up the row
    const delRes = await handlePushInternalRequest(
      new Request(`https://registry.internal/internal/push/devices/${VALID_SLUG}/iphone-dead`, {
        method: "DELETE",
      }),
      sql,
      env,
    );
    expect(delRes.status).toBe(200);
    const statsRes = await handlePushInternalRequest(
      new Request("https://registry.internal/internal/push/stats"),
      sql,
      env,
    );
    const stats = (await statsRes.json()) as PushStatsSummary;
    expect(stats.totalDevices).toBe(0);
    expect(stats.totalLiveActivities).toBe(0);
  });
});
