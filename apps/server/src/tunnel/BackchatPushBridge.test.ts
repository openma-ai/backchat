// oxlint-disable effecttsgo/node-builtin-import -- Uses temp directories for persisted tunnel config tests.
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import type { EnvironmentId, ThreadId } from "@t3tools/contracts";
import type {
  RelayAgentActivityState,
  RelayDeviceRegistrationRequest,
  RelayLiveActivityRegistrationRequest,
} from "@t3tools/contracts/relay";
import { afterEach, describe, expect, it } from "vite-plus/test";

import {
  backchatPushPublishIdentity,
  createBackchatPushPublisher,
  fetchBackchatPushSnapshot,
  forwardLiveActivityRegistration,
  forwardPushDeviceRegistration,
  forwardPushDeviceUnregistration,
  publishBackchatAgentActivity,
  shouldPublishBackchatAwarenessEvent,
} from "./BackchatPushBridge.ts";
import {
  fetchBackchatTunnelPolicy,
  readPersistedTunnelConfig,
  resetBackchatTunnelPolicyCacheForTest,
  writePersistedTunnelConfig,
} from "./BackchatTunnelState.ts";

const tempDirs: Array<string> = [];

function createTempStateDir(): string {
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "backchat-push-bridge-"));
  tempDirs.push(dir);
  return dir;
}

function writeSampleTunnelConfig(stateDir: string, slug = "abcdef1234567890abcd") {
  writePersistedTunnelConfig(stateDir, {
    relayUrl: "https://relay.backchat.openma.ai",
    slug,
    publicUrl: `https://bc-${slug}.openma.ai`,
    nodeToken: "bcn_test_node_token_123",
    environmentId: "env-local-1",
    label: "MacBook Pro",
    registeredAt: "2026-12-08T00:00:00.000Z",
  });
}

function makeActivityState(
  overrides: Partial<RelayAgentActivityState> = {},
): RelayAgentActivityState {
  return {
    environmentId: "env-local-1" as EnvironmentId,
    threadId: "thread-1" as ThreadId,
    projectTitle: "mabox",
    threadTitle: "Add push bridge",
    phase: "running",
    headline: "Running tests",
    modelTitle: "Claude Opus",
    updatedAt: "2026-12-08T00:00:00.000Z",
    deepLink: "/env-local-1/thread-1",
    ...overrides,
  };
}

describe("BackchatPushBridge", () => {
  afterEach(() => {
    while (tempDirs.length > 0) {
      const dir = tempDirs.pop()!;
      NodeFS.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("gracefully no-ops without calling fetch when tunnel config is missing", async () => {
    const stateDir = createTempStateDir();
    let fetchCalls = 0;
    const mockFetch: typeof fetch = async () => {
      fetchCalls += 1;
      return new Response("{}", { status: 200 });
    };

    const pub = await publishBackchatAgentActivity(
      stateDir,
      {
        environmentId: "env-local-1",
        threadId: "thread-1",
        state: makeActivityState(),
      },
      { fetchFn: mockFetch },
    );
    expect(pub).toEqual({ ok: true, configured: false, skipped: true });

    const dev = await forwardPushDeviceRegistration(
      stateDir,
      {
        deviceId: "dev-1",
        label: "iPhone",
        platform: "ios",
        iosMajorVersion: 18,
        pushToken: "apns-tok",
        preferences: {
          liveActivitiesEnabled: true,
          notificationsEnabled: true,
          notifyOnApproval: true,
          notifyOnInput: true,
          notifyOnCompletion: true,
          notifyOnFailure: true,
        },
      } satisfies RelayDeviceRegistrationRequest,
      { fetchFn: mockFetch },
    );
    expect(dev.ok).toBe(false);
    expect(dev.configured).toBe(false);
    expect(dev.status).toBe(503);

    const snap = await fetchBackchatPushSnapshot(stateDir, { fetchFn: mockFetch });
    expect(snap.configured).toBe(false);
    expect(snap.aggregate).toBeNull();
    expect(fetchCalls).toBe(0);
  });

  it("sends canonical Backchat Tunnel auth headers for device, live activity, snapshot, and publish endpoints", async () => {
    const stateDir = createTempStateDir();
    writeSampleTunnelConfig(stateDir);

    const calls: Array<{
      url: string;
      method: string;
      headers: Record<string, string>;
      body: string | null;
    }> = [];

    const mockFetch: typeof fetch = async (input, init) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
      const headers: Record<string, string> = {};
      new Headers(init?.headers).forEach((value, key) => {
        headers[key] = value;
      });
      calls.push({
        url,
        method: init?.method ?? "GET",
        headers,
        body: typeof init?.body === "string" ? init.body : null,
      });
      if (url.endsWith("/api/push/snapshot")) {
        return new Response(
          JSON.stringify({
            ok: true,
            aggregate: {
              title: "Backchat",
              subtitle: "Agent work in progress",
              activeCount: 1,
              updatedAt: "2026-12-08T00:00:00.000Z",
              activities: [],
            },
          }),
          { status: 200 },
        );
      }
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    };

    const devicePayload: RelayDeviceRegistrationRequest = {
      deviceId: "iphone/dev 1",
      label: "Alice iPhone",
      platform: "ios",
      iosMajorVersion: 18,
      bundleId: "ai.openma.backchat",
      apsEnvironment: "production",
      pushToken: "apns-tok-1",
      preferences: {
        liveActivitiesEnabled: true,
        notificationsEnabled: true,
        notifyOnApproval: true,
        notifyOnInput: true,
        notifyOnCompletion: true,
        notifyOnFailure: true,
      },
    };
    const regRes = await forwardPushDeviceRegistration(stateDir, devicePayload, {
      fetchFn: mockFetch,
    });
    expect(regRes.ok).toBe(true);

    const laPayload: RelayLiveActivityRegistrationRequest = {
      deviceId: "iphone/dev 1",
      activityPushToken: "la-tok-1",
    };
    const laRes = await forwardLiveActivityRegistration(stateDir, laPayload, {
      fetchFn: mockFetch,
    });
    expect(laRes.ok).toBe(true);

    const snapRes = await fetchBackchatPushSnapshot(stateDir, { fetchFn: mockFetch });
    expect(snapRes.ok).toBe(true);
    expect(snapRes.aggregate?.activeCount).toBe(1);

    const delRes = await forwardPushDeviceUnregistration(stateDir, "iphone/dev 1", {
      fetchFn: mockFetch,
    });
    expect(delRes.ok).toBe(true);

    expect(calls).toHaveLength(4);
    expect(calls[0]!.url).toBe("https://api.backchat.openma.ai/api/push/devices");
    expect(calls[0]!.method).toBe("POST");
    expect(calls[1]!.url).toBe("https://api.backchat.openma.ai/api/push/live-activities");
    expect(calls[1]!.method).toBe("POST");
    expect(calls[2]!.url).toBe("https://api.backchat.openma.ai/api/push/snapshot");
    expect(calls[2]!.method).toBe("GET");
    expect(calls[3]!.url).toBe(
      `https://api.backchat.openma.ai/api/push/devices/${encodeURIComponent("iphone/dev 1")}`,
    );
    expect(calls[3]!.method).toBe("DELETE");

    for (const call of calls) {
      expect(call.headers.authorization).toBe("Bearer bcn_test_node_token_123");
      expect(call.headers["x-backchat-slug"]).toBe("abcdef1234567890abcd");
      expect(call.headers["x-backchat-environment-id"]).toBe("env-local-1");
    }
  });

  it("deduplicates unchanged states across timestamp ticks and redacts failure detail", async () => {
    const stateDir = createTempStateDir();
    writeSampleTunnelConfig(stateDir);

    const publishedBodies: Array<Record<string, unknown>> = [];
    const mockFetch: typeof fetch = async (_input, init) => {
      publishedBodies.push(JSON.parse(String(init?.body ?? "{}")) as Record<string, unknown>);
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    };

    const publisher = createBackchatPushPublisher({ fetchFn: mockFetch });

    // First publish goes through
    const r1 = await publisher.publishIfChanged(stateDir, {
      environmentId: "env-local-1",
      threadId: "thread-1",
      state: makeActivityState({ phase: "running", updatedAt: "2026-12-08T00:00:01.000Z" }),
    });
    expect(r1.ok).toBe(true);
    expect(r1.skipped).toBeUndefined();
    expect(publishedBodies).toHaveLength(1);

    // Same state with newer updatedAt is deduplicated -> ZERO HTTP calls
    const r2 = await publisher.publishIfChanged(stateDir, {
      environmentId: "env-local-1",
      threadId: "thread-1",
      state: makeActivityState({ phase: "running", updatedAt: "2026-12-08T00:00:59.000Z" }),
    });
    expect(r2.ok).toBe(true);
    expect(r2.skipped).toBe(true);
    expect(publishedBodies).toHaveLength(1);

    // Phase change to failed publishes AND redacts sensitive failure detail
    const r3 = await publisher.publishIfChanged(stateDir, {
      environmentId: "env-local-1",
      threadId: "thread-1",
      state: makeActivityState({
        phase: "failed",
        detail: "secret stack trace with API key sk-1234",
        updatedAt: "2026-12-08T00:01:00.000Z",
      }),
    });
    expect(r3.ok).toBe(true);
    expect(publishedBodies).toHaveLength(2);
    const failedState = publishedBodies[1]!.state as RelayAgentActivityState;
    expect(failedState.detail).toBe("The agent run failed.");

    // Rotating tunnel slug clears dedup map so next publish succeeds
    writeSampleTunnelConfig(stateDir, "1234567890abcdef1234");
    const r4 = await publisher.publishIfChanged(stateDir, {
      environmentId: "env-local-1",
      threadId: "thread-1",
      state: makeActivityState({
        phase: "failed",
        detail: "different secret",
        updatedAt: "2026-12-08T00:01:05.000Z",
      }),
    });
    expect(r4.ok).toBe(true);
    expect(r4.skipped).toBeUndefined();
    expect(publishedBodies).toHaveLength(3);
  });

  it("never throws on network failures and filters awareness domain events accurately", async () => {
    const stateDir = createTempStateDir();
    writeSampleTunnelConfig(stateDir);

    const failingFetch: typeof fetch = async () => {
      throw new Error("ECONNREFUSED");
    };
    const res = await publishBackchatAgentActivity(
      stateDir,
      {
        environmentId: "env-local-1",
        threadId: "thread-1",
        state: makeActivityState(),
      },
      { fetchFn: failingFetch },
    );
    expect(res.ok).toBe(false);
    expect(res.configured).toBe(true);
    expect(res.error).toContain("ECONNREFUSED");

    expect(shouldPublishBackchatAwarenessEvent({ type: "run.updated" })).toBe(true);
    expect(shouldPublishBackchatAwarenessEvent({ type: "runtime-request.updated" })).toBe(true);
    expect(shouldPublishBackchatAwarenessEvent({ type: "message.updated" })).toBe(false);
    expect(
      shouldPublishBackchatAwarenessEvent({
        type: "thread.created",
        payload: { historyOrigin: "v1_import" },
      }),
    ).toBe(false);
    expect(backchatPushPublishIdentity(null)).toBe("null");
  });

  it("backs off publish calls when relay reports zero registered devices and clears backoff upon registration", async () => {
    const stateDir = createTempStateDir();
    writeSampleTunnelConfig(stateDir, "fedcba0987654321fedc");

    let publishCalls = 0;
    const mockFetch: typeof fetch = async (input) => {
      const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
      if (url.endsWith("/api/push/publish")) {
        publishCalls += 1;
        return new Response(
          JSON.stringify({ ok: true, apnsConfigured: true, registeredDevices: 0 }),
          { status: 200 },
        );
      }
      return new Response(JSON.stringify({ ok: true }), { status: 200 });
    };

    const first = await publishBackchatAgentActivity(
      stateDir,
      { environmentId: "env-local-1", threadId: "thread-1", state: makeActivityState() },
      { fetchFn: mockFetch },
    );
    expect(first.ok).toBe(true);
    expect(publishCalls).toBe(1);

    // Second publish is skipped locally without hitting the relay while registeredDevices === 0.
    const second = await publishBackchatAgentActivity(
      stateDir,
      { environmentId: "env-local-1", threadId: "thread-2", state: makeActivityState() },
      { fetchFn: mockFetch },
    );
    expect(second).toEqual({ ok: true, configured: false, skipped: true });
    expect(publishCalls).toBe(1);

    // Registering a device immediately clears the zero-device backoff.
    await forwardPushDeviceRegistration(
      stateDir,
      {
        deviceId: "iphone-1",
        label: "iPhone",
        platform: "ios",
        iosMajorVersion: 18,
        pushToken: "tok",
        preferences: {
          liveActivitiesEnabled: true,
          notificationsEnabled: true,
          notifyOnApproval: true,
          notifyOnInput: true,
          notifyOnCompletion: true,
          notifyOnFailure: true,
        },
      },
      { fetchFn: mockFetch },
    );

    const third = await publishBackchatAgentActivity(
      stateDir,
      { environmentId: "env-local-1", threadId: "thread-2", state: makeActivityState() },
      { fetchFn: mockFetch },
    );
    expect(third.ok).toBe(true);
    expect(third.skipped).toBeUndefined();
    expect(publishCalls).toBe(2);
  });

  it("auto-migrates legacy relay.backchat.openma.ai on disk and caches policy fetches", async () => {
    const stateDir = createTempStateDir();
    writeSampleTunnelConfig(stateDir, "11223344556677889900");

    const loaded = readPersistedTunnelConfig(stateDir);
    expect(loaded?.relayUrl).toBe("https://api.backchat.openma.ai");

    // Verify on-disk file was also migrated away from legacy relay host.
    const onDisk = JSON.parse(
      NodeFS.readFileSync(NodePath.join(stateDir, "backchat-tunnel.json"), "utf8"),
    ) as { relayUrl?: string };
    expect(onDisk.relayUrl).toBe("https://api.backchat.openma.ai");

    // Verify fetchBackchatTunnelPolicy caches repeated polls in memory.
    resetBackchatTunnelPolicyCacheForTest();
    const originalFetch = globalThis.fetch;
    let configCalls = 0;
    globalThis.fetch = (async () => {
      configCalls += 1;
      return new Response(
        JSON.stringify({
          openBeta: true,
          inviteRequired: false,
          tunnelDomain: "openma.ai",
          subdomainPrefix: "bc-",
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      );
    }) as typeof fetch;
    try {
      const p1 = await fetchBackchatTunnelPolicy("https://api.backchat.openma.ai");
      const p2 = await fetchBackchatTunnelPolicy("https://relay.backchat.openma.ai");
      expect(p1?.openBeta).toBe(true);
      expect(p2?.openBeta).toBe(true);
      expect(configCalls).toBe(1);
    } finally {
      globalThis.fetch = originalFetch;
      resetBackchatTunnelPolicyCacheForTest();
    }
  });
});
