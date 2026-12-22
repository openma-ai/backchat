import * as NodeFS from "node:fs";
import * as NodeHttp from "node:http";
import * as NodePath from "node:path";
import { describe, expect, it } from "vite-plus/test";

import type {
  MobileBackgroundKeepAliveAdapter,
  NativeKeepAliveExpiringEvent,
} from "../../native/maboxBackgroundKeepAlive";
import {
  MobileLocalRuntimeController,
  type MobileWebViewBridgePort,
} from "./mobileLocalRuntimeController";
import {
  createMemoryOpfsStore,
  createMobileWasmGuestEngine,
  type MobileWasmGuestEngine,
} from "./mobileWasmGuestEngine";

const WASM_PATH = NodePath.resolve(__dirname, "../../../assets/mabox/mabox_dormant_wasm.wasm");

function createFakeKeepAlive(options: { readonly allowAcquire?: boolean } = {}) {
  const allowAcquire = options.allowAcquire ?? true;
  let activeTaskId: string | null = null;
  let acquireCount = 0;
  let releaseCount = 0;
  const listeners = new Set<(event: NativeKeepAliveExpiringEvent) => void>();

  const adapter: MobileBackgroundKeepAliveAdapter = {
    async acquire({ taskId }) {
      acquireCount += 1;
      if (!allowAcquire) {
        return {
          acquired: false,
          taskId,
          mode: "none",
          platform: "ios",
          reason: "ios_bg_denied",
        };
      }
      activeTaskId = taskId;
      return {
        acquired: true,
        taskId,
        mode: "ios_bg_continued_processing",
        platform: "ios",
      };
    },
    updateProgress() {
      return activeTaskId !== null;
    },
    async release(taskId) {
      if (activeTaskId !== taskId) return false;
      activeTaskId = null;
      releaseCount += 1;
      return true;
    },
    async releaseAll() {
      if (activeTaskId !== null) {
        activeTaskId = null;
        releaseCount += 1;
      }
    },
    getStatus() {
      return {
        active: activeTaskId !== null,
        taskId: activeTaskId,
        mode: activeTaskId ? "ios_bg_continued_processing" : "none",
        supportedMode: "ios_bg_continued_processing",
        platform: "ios",
      };
    },
    subscribeExpiring(listener) {
      listeners.add(listener);
      return () => listeners.delete(listener);
    },
  };

  return {
    adapter,
    get activeTaskId() {
      return activeTaskId;
    },
    get acquireCount() {
      return acquireCount;
    },
    get releaseCount() {
      return releaseCount;
    },
    triggerOsExpiring(reason = "ios_bg_continued_expiring") {
      const taskId = activeTaskId ?? "unknown";
      for (const listener of listeners) {
        listener({ taskId, reason, platform: "ios" });
      }
    },
  };
}

function wrapEngineAsBridge(engine: MobileWasmGuestEngine): MobileWebViewBridgePort {
  return {
    get capabilities() {
      return engine.capabilities;
    },
    rpc(sandboxId, method, params) {
      return engine.handleRpc(sandboxId, method, params) as Promise<{
        readonly tier: string;
        readonly durationMs: number;
        readonly result: never;
      }>;
    },
    exportHandoffEnvelope(input) {
      return engine.exportHandoffEnvelope(input);
    },
    reconcileDiscardStale(input) {
      return engine.reconcileDiscardStale(input);
    },
  };
}

describe("MobileLocalRuntimeController (local-first + OS keepalive + online cloud failover)", () => {
  it("stays strictly local while offline, uses OS keep-alive on lock, and preserves dirty OPFS on expiry", async () => {
    const wasmBytes = new Uint8Array(NodeFS.readFileSync(WASM_PATH));
    const opfs = createMemoryOpfsStore();
    let releaseExec!: () => void;
    const engine = await createMobileWasmGuestEngine({
      wasmBytes,
      opfs,
      unkernelAdapter: {
        name: "local-unkernel",
        async exec({ upperTarBase64 }) {
          await new Promise<void>((resolve) => {
            releaseExec = resolve;
          });
          return {
            exitCode: 0,
            stdout: "done-offline",
            stderr: "",
            durationMs: 5,
            updatedUpperTarBase64: upperTarBase64,
          };
        },
      },
    });
    const keepAlive = createFakeKeepAlive();
    let networkCalls = 0;
    const controller = new MobileLocalRuntimeController({
      keepAlive: keepAlive.adapter,
      initialNetworkOnline: false,
      cloudTarget: {
        controlUrl: "http://127.0.0.1:1",
        tenant: "acme",
        environmentId: "env-mobile",
        brainId: "brain-mobile",
        brainEpoch: 1,
      },
      fetchImpl: (async () => {
        networkCalls += 1;
        throw new Error("must never call cloud while offline");
      }) as typeof fetch,
    });

    try {
      controller.attachBridge(wrapEngineAsBridge(engine), engine.capabilities);

      // 1. Offline local write persists to OPFS via real Rust Wasm.
      await controller.writeText("sb-main", "/workspace/notes.md", "offline-draft-v1");
      expect(controller.getSnapshot().fsm.localDirty).toBe(true);

      // 2. Start local Unkernel job, then lock screen (background) while job is active.
      const execPromise = controller.execCommand("sb-main", "python3 analyze.py");
      await Promise.resolve();
      await controller.handleAppStateChange("background");

      expect(controller.getSnapshot().fsm.phase).toBe("local_bg_alive");
      expect(keepAlive.acquireCount).toBe(1);
      expect(keepAlive.activeTaskId).not.toBeNull();
      expect(networkCalls).toBe(0);

      // 3. OS signals keep-alive expiry while offline -> suspends cleanly locally WITHOUT cloud call or losing dirty OPFS!
      await controller.handleKeepAliveExpiring("ios_bg_continued_expiring");
      expect(controller.getSnapshot().fsm.phase).toBe("offline_suspended");
      expect(controller.getSnapshot().fsm.localDirty).toBe(true);
      expect(keepAlive.activeTaskId).toBeNull();
      expect(keepAlive.releaseCount).toBe(1);
      expect(networkCalls).toBe(0);

      // 4. User unlocks phone -> resumes local_dormant with offline file intact.
      await controller.handleAppStateChange("active");
      expect(controller.getSnapshot().fsm.phase).toBe("local_dormant");
      expect(await controller.readText("sb-main", "/workspace/notes.md")).toBe("offline-draft-v1");

      releaseExec();
      await execPromise;
    } finally {
      controller.dispose();
      engine.dispose();
    }
  });

  it("acquires OS keep-alive on lock while online, then seamlessly escalates dormant_upper.tar to mabox-control on expiry and hydrates on unlock", async () => {
    const wasmBytes = new Uint8Array(NodeFS.readFileSync(WASM_PATH));
    const receivedEscalations: Array<Record<string, unknown>> = [];

    // Spin up a real loopback HTTP server speaking `mabox-control` `/v1/edge-sandboxes/{id}/escalate`.
    const server = NodeHttp.createServer(async (req, res) => {
      const chunks: Buffer[] = [];
      for await (const chunk of req) chunks.push(chunk as Buffer);
      const body = JSON.parse(Buffer.concat(chunks).toString("utf8")) as Record<string, unknown>;
      receivedEscalations.push({ url: req.url, ...body });
      res.writeHead(200, { "Content-Type": "application/json" });
      res.end(
        JSON.stringify({
          sandbox_id: "sb-main",
          fence_token: Number(body.fence_token ?? 1) + 1,
          exit_code: 0,
          stdout: "cloud-completed-build\n",
          stderr: "",
          duration_ms: 42,
          materialized_files: 1,
          zero_credential_env: true,
        }),
      );
    });
    await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
    const addr = server.address();
    const port = typeof addr === "object" && addr ? addr.port : 0;

    let releaseLocalExec!: () => void;
    const engine = await createMobileWasmGuestEngine({
      wasmBytes,
      unkernelAdapter: {
        name: "local-unkernel",
        async exec({ upperTarBase64 }) {
          await new Promise<void>((resolve) => {
            releaseLocalExec = resolve;
          });
          return {
            exitCode: 0,
            stdout: "local-finished-late",
            stderr: "",
            durationMs: 99,
            updatedUpperTarBase64: upperTarBase64,
          };
        },
      },
    });
    const keepAlive = createFakeKeepAlive();
    const controller = new MobileLocalRuntimeController({
      keepAlive: keepAlive.adapter,
      initialNetworkOnline: true,
      cloudTarget: {
        controlUrl: `http://127.0.0.1:${port}`,
        tenant: "acme",
        environmentId: "env-ios-1",
        brainId: "brain-ios-1",
        brainEpoch: 1,
      },
    });

    try {
      controller.attachBridge(wrapEngineAsBridge(engine), engine.capabilities);
      await controller.writeText("sb-main", "/workspace/main.rs", "fn main() {}\n");

      const execPromise = controller.execCommand("sb-main", "cargo test --workspace");
      await Promise.resolve();

      // Lock screen -> tries OS keep-alive FIRST, zero cloud calls yet!
      await controller.handleAppStateChange("background");
      expect(controller.getSnapshot().fsm.phase).toBe("local_bg_alive");
      expect(keepAlive.acquireCount).toBe(1);
      expect(receivedEscalations).toHaveLength(0);

      // OS fires keep-alive expiration -> releases OS handle & escalates delta_tar_base64 to cloud!
      await controller.handleKeepAliveExpiring("ios_bg_continued_expiring");
      expect(keepAlive.activeTaskId).toBeNull();
      expect(keepAlive.releaseCount).toBe(1);
      expect(receivedEscalations).toHaveLength(1);
      expect(receivedEscalations[0]?.url).toBe("/v1/edge-sandboxes/sb-main/escalate");
      expect(receivedEscalations[0]?.fence_token).toBe(1);
      expect(String(receivedEscalations[0]?.delta_tar_base64 ?? "").length).toBeGreaterThan(0);

      expect(controller.getSnapshot().fsm.phase).toBe("cloud_active");
      expect(controller.getSnapshot().fsm.activeFence).toBe(2);
      expect(controller.getSnapshot().fsm.localDirty).toBe(false);

      // Local exec promise resolves and reports the cloud result transparently.
      releaseLocalExec();
      const outcome = await execPromise;
      expect(outcome.ok).toBe(true);
      if (outcome.ok) {
        expect(outcome.escalatedToCloud).toBe(true);
        expect(outcome.stdout).toBe("cloud-completed-build\n");
      }

      // User unlocks phone -> unified STALE_FENCE Discard aligns localFence == activeFence == 2.
      await controller.handleAppStateChange("active");
      expect(controller.getSnapshot().fsm.phase).toBe("local_dormant");
      expect(controller.getSnapshot().fsm.localFence).toBe(2);
      expect(controller.getSnapshot().fsm.activeFence).toBe(2);
    } finally {
      controller.dispose();
      engine.dispose();
      await new Promise<void>((resolve) => server.close(() => resolve()));
    }
  });

  it("releases OS keep-alive with zero cloud calls when user unlocks before expiry", async () => {
    const wasmBytes = new Uint8Array(NodeFS.readFileSync(WASM_PATH));
    let releaseExec!: () => void;
    const engine = await createMobileWasmGuestEngine({
      wasmBytes,
      unkernelAdapter: {
        name: "local-unkernel",
        async exec({ upperTarBase64 }) {
          await new Promise<void>((resolve) => {
            releaseExec = resolve;
          });
          return {
            exitCode: 0,
            stdout: "local-ok",
            stderr: "",
            durationMs: 10,
            updatedUpperTarBase64: upperTarBase64,
          };
        },
      },
    });
    const keepAlive = createFakeKeepAlive();
    let cloudCalls = 0;
    const controller = new MobileLocalRuntimeController({
      keepAlive: keepAlive.adapter,
      initialNetworkOnline: true,
      cloudTarget: {
        controlUrl: "http://127.0.0.1:1",
        tenant: "acme",
        environmentId: "env-ios-1",
        brainId: "brain-ios-1",
        brainEpoch: 1,
      },
      fetchImpl: (async () => {
        cloudCalls += 1;
        throw new Error("should not call cloud");
      }) as typeof fetch,
    });

    try {
      controller.attachBridge(wrapEngineAsBridge(engine), engine.capabilities);
      const execPromise = controller.execCommand("sb-main", "pytest");
      await Promise.resolve();

      await controller.handleAppStateChange("background");
      expect(controller.getSnapshot().fsm.phase).toBe("local_bg_alive");
      expect(keepAlive.activeTaskId).not.toBeNull();

      // User unlocks before OS expiry -> releases keep-alive immediately & continues locally!
      await controller.handleAppStateChange("active");
      expect(controller.getSnapshot().fsm.phase).toBe("local_unkernel");
      expect(keepAlive.activeTaskId).toBeNull();
      expect(keepAlive.releaseCount).toBe(1);
      expect(cloudCalls).toBe(0);

      releaseExec();
      const outcome = await execPromise;
      expect(outcome.ok).toBe(true);
      if (outcome.ok) {
        expect(outcome.escalatedToCloud).toBe(false);
        expect(outcome.stdout).toBe("local-ok");
      }
      expect(controller.getSnapshot().fsm.phase).toBe("local_dormant");
    } finally {
      controller.dispose();
      engine.dispose();
    }
  });
});
