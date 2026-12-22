import { describe, expect, it } from "vite-plus/test";

import {
  checkMobileShellRuntimeInvariants,
  createInitialMobileShellRuntimeState,
  evaluateMobileExecutionRoute,
  evaluateMobileWatermark,
  stepMobileShellRuntime,
  type MobileShellRuntimeEvent,
  type MobileShellRuntimeState,
} from "./maboxMobileRuntimeFsm";

function stateKey(state: MobileShellRuntimeState): string {
  return JSON.stringify(state);
}

describe("maboxMobileRuntimeFsm", () => {
  it("exhaustive BFS satisfies every ILVM-mirrored safety invariant across all reachable states", () => {
    const initial = createInitialMobileShellRuntimeState(true);
    expect(checkMobileShellRuntimeInvariants(initial)).toBeNull();

    const visited = new Set<string>([stateKey(initial)]);
    const queue: MobileShellRuntimeState[] = [initial];
    let transitionsChecked = 0;

    while (queue.length > 0) {
      const s = queue.shift()!;
      const events: MobileShellRuntimeEvent[] = [
        { type: "go_offline" },
        { type: "go_online" },
        { type: "local_dormant_write" },
        { type: "start_local_unkernel_job" },
        { type: "finish_local_job" },
        { type: "hit_local_watermark" },
        { type: "enter_background_idle" },
        { type: "return_foreground_idle" },
        { type: "signal_keepalive_expiring" },
        { type: "return_foreground_from_bg_alive" },
        { type: "suspend_offline_on_keepalive_expiry" },
        { type: "resume_from_offline_suspended" },
        { type: "abort_cloud_escalation" },
        { type: "reconnect_discard_stale" },
        { type: "mark_rpc_ambiguous" },
        { type: "reconcile_ambiguous_rpc" },
      ];
      if (s.activeFence < 3) {
        events.push(
          { type: "enter_background_with_job", reqFence: s.localFence },
          { type: "begin_cloud_escalation", reqFence: s.localFence },
          { type: "complete_cloud_handoff", reqFence: s.activeFence },
        );
      }

      for (const ev of events) {
        transitionsChecked += 1;
        const res = stepMobileShellRuntime(s, ev);
        const replay = stepMobileShellRuntime(s, ev);
        expect(res).toEqual(replay);
        if (!res.ok) continue;
        expect(checkMobileShellRuntimeInvariants(res.state)).toBeNull();
        const key = stateKey(res.state);
        if (!visited.has(key)) {
          visited.add(key);
          queue.push(res.state);
        }
      }
    }

    expect(visited.size).toBeGreaterThan(80);
    expect(transitionsChecked).toBeGreaterThan(1000);
  });

  it("anti-vacuity rejects offline escalation, keepalive leaks, and stale local fences", () => {
    const base = createInitialMobileShellRuntimeState(false);
    expect(
      checkMobileShellRuntimeInvariants({ ...base, phase: "escalating", networkOnline: false }),
    ).toBe("INV_OFFLINE_CLOUD_ESCALATION_FORBIDDEN");
    expect(
      checkMobileShellRuntimeInvariants({
        ...base,
        phase: "local_dormant",
        bgKeepAlive: "active",
      }),
    ).toBe("INV_KEEPALIVE_NO_LEAK");
    expect(
      checkMobileShellRuntimeInvariants({
        ...base,
        phase: "local_unkernel",
        activeJob: true,
        localFence: 1,
        activeFence: 2,
      }),
    ).toBe("INV_ACTIVE_LOCAL_FENCE_FRESH");
  });

  it("enforces local-first routing and online-only escalation policy", () => {
    // Offline: NEVER routes to cloud regardless of watermark or native compute flags.
    expect(
      evaluateMobileExecutionRoute({
        networkOnline: false,
        needsPosixExec: true,
        localUnkernelReady: true,
        requiresNativeCloudCompute: true,
        appBackgrounded: false,
        bgKeepAliveExpiring: false,
        watermarkExceeded: true,
      }),
    ).toBe("local_unkernel_wasm");

    expect(
      evaluateMobileExecutionRoute({
        networkOnline: false,
        needsPosixExec: true,
        localUnkernelReady: true,
        requiresNativeCloudCompute: true,
        appBackgrounded: true,
        bgKeepAliveExpiring: true,
        watermarkExceeded: true,
      }),
    ).toBe("suspend_offline_preserve_opfs");

    // Online foreground: runs locally when under watermark.
    expect(
      evaluateMobileExecutionRoute({
        networkOnline: true,
        needsPosixExec: false,
        localUnkernelReady: false,
        requiresNativeCloudCompute: false,
        appBackgrounded: false,
        bgKeepAliveExpiring: false,
        watermarkExceeded: false,
      }),
    ).toBe("local_dormant_wasm");

    // Online background: tries OS keep-alive first, escalates only on expiry.
    expect(
      evaluateMobileExecutionRoute({
        networkOnline: true,
        needsPosixExec: true,
        localUnkernelReady: true,
        requiresNativeCloudCompute: false,
        appBackgrounded: true,
        bgKeepAliveExpiring: false,
        watermarkExceeded: false,
      }),
    ).toBe("local_with_os_keepalive");

    expect(
      evaluateMobileExecutionRoute({
        networkOnline: true,
        needsPosixExec: false,
        localUnkernelReady: true,
        requiresNativeCloudCompute: false,
        appBackgrounded: true,
        bgKeepAliveExpiring: true,
        watermarkExceeded: false,
      }),
    ).toBe("escalate_cloud_workflow");

    expect(
      evaluateMobileExecutionRoute({
        networkOnline: true,
        needsPosixExec: true,
        localUnkernelReady: true,
        requiresNativeCloudCompute: false,
        appBackgrounded: true,
        bgKeepAliveExpiring: true,
        watermarkExceeded: false,
      }),
    ).toBe("escalate_mabox_cloud_compute");
  });

  it("triggers proactive watermark decisions at 70% soft threshold", () => {
    expect(
      evaluateMobileWatermark({
        cpuMs: 10_000,
        wallMs: 10_000,
        upperBytes: 1024,
        memoryBytes: 1024,
      }),
    ).toBe("continue");
    expect(
      evaluateMobileWatermark({
        cpuMs: 220_000,
        wallMs: 10_000,
        upperBytes: 1024,
        memoryBytes: 1024,
      }),
    ).toBe("relay_memory_step");
    expect(
      evaluateMobileWatermark({
        cpuMs: 10_000,
        wallMs: 10_000,
        upperBytes: 12 * 1024 * 1024,
        memoryBytes: 1024,
      }),
    ).toBe("upgrade_durable_object");
    expect(
      evaluateMobileWatermark({
        cpuMs: 10_000,
        wallMs: 10_000,
        upperBytes: 1024,
        memoryBytes: 200 * 1024 * 1024,
      }),
    ).toBe("upgrade_compute");
  });
});
