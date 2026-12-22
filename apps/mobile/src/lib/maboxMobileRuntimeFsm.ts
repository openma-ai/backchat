// Pure Sans-I/O TypeScript mirror of `crates/mabox-core/src/fsm/mobile_shell_runtime.rs`
// and `formal/ilvm/mobile_shell_runtime.ilvm` (ADR-026 Phase 3.5, INV-S36 / INV-L23 / INV-SEC15).

export type MobileShellPhase =
  | "local_dormant"
  | "local_unkernel"
  | "local_bg_alive"
  | "escalating"
  | "cloud_active"
  | "offline_suspended";

export type BgKeepAliveState = "none" | "active" | "expiring";

export interface MobileShellRuntimeState {
  readonly phase: MobileShellPhase;
  readonly bgKeepAlive: BgKeepAliveState;
  readonly networkOnline: boolean;
  readonly appBackgrounded: boolean;
  readonly activeJob: boolean;
  readonly watermarkExceeded: boolean;
  readonly localFence: number;
  readonly activeFence: number;
  readonly localDirty: boolean;
  readonly cloudVersion: number;
  readonly needsReconcile: boolean;
}

export type MobileShellRuntimeEvent =
  | { readonly type: "go_offline" }
  | { readonly type: "go_online" }
  | { readonly type: "local_dormant_write" }
  | { readonly type: "start_local_unkernel_job" }
  | { readonly type: "finish_local_job" }
  | { readonly type: "hit_local_watermark" }
  | { readonly type: "enter_background_idle" }
  | { readonly type: "return_foreground_idle" }
  | { readonly type: "enter_background_with_job"; readonly reqFence: number }
  | { readonly type: "signal_keepalive_expiring" }
  | { readonly type: "return_foreground_from_bg_alive" }
  | { readonly type: "suspend_offline_on_keepalive_expiry" }
  | { readonly type: "resume_from_offline_suspended" }
  | { readonly type: "begin_cloud_escalation"; readonly reqFence: number }
  | { readonly type: "complete_cloud_handoff"; readonly reqFence: number }
  | { readonly type: "abort_cloud_escalation" }
  | { readonly type: "reconnect_discard_stale" }
  | { readonly type: "mark_rpc_ambiguous" }
  | { readonly type: "reconcile_ambiguous_rpc" };

export type MobileShellRuntimeEffect =
  | { readonly type: "acquire_os_background_keepalive"; readonly fence: number }
  | { readonly type: "release_os_background_keepalive" }
  | { readonly type: "persist_local_opfs_checkpoint" }
  | { readonly type: "export_upper_tar_and_escalate_cloud"; readonly fence: number }
  | { readonly type: "advance_cloud_fence"; readonly newFence: number }
  | {
      readonly type: "discard_local_upper_and_hydrate_from_cloud";
      readonly authoritativeFence: number;
    };

export type MobileShellRuntimeErrorCode =
  | "OFFLINE_CLOUD_ESCALATION_FORBIDDEN"
  | "STALE_FENCE"
  | "RECONCILE_REQUIRED"
  | "RECONCILE_NOT_NEEDED"
  | "ILLEGAL_TRANSITION";

export type MobileShellStepResult =
  | {
      readonly ok: true;
      readonly state: MobileShellRuntimeState;
      readonly effects: ReadonlyArray<MobileShellRuntimeEffect>;
    }
  | {
      readonly ok: false;
      readonly errorCode: MobileShellRuntimeErrorCode;
    };

export type MobileExecutionRoute =
  | "local_dormant_wasm"
  | "local_unkernel_wasm"
  | "local_with_os_keepalive"
  | "suspend_offline_preserve_opfs"
  | "escalate_cloud_workflow"
  | "escalate_mabox_cloud_compute";

export interface MobileWatermarkPolicy {
  readonly maxCpuMs: number;
  readonly maxWallMs: number;
  readonly maxUpperBytes: number;
  readonly maxMemoryBytes: number;
  readonly softPercent: number;
}

export type MobileWatermarkDecision =
  | "continue"
  | "relay_memory_step"
  | "upgrade_durable_object"
  | "upgrade_compute";

export const DEFAULT_MOBILE_WATERMARK_POLICY: MobileWatermarkPolicy = {
  maxCpuMs: 300_000,
  maxWallMs: 30 * 60 * 1000,
  maxUpperBytes: 16 * 1024 * 1024,
  // Mobile WebView/WKWebView safe ceiling before Jetsam kill.
  maxMemoryBytes: 256 * 1024 * 1024,
  softPercent: 70,
};

export function createInitialMobileShellRuntimeState(
  networkOnline = true,
): MobileShellRuntimeState {
  return {
    phase: "local_dormant",
    bgKeepAlive: "none",
    networkOnline,
    appBackgrounded: false,
    activeJob: false,
    watermarkExceeded: false,
    localFence: 1,
    activeFence: 1,
    localDirty: false,
    cloudVersion: 0,
    needsReconcile: false,
  };
}

export function stepMobileShellRuntime(
  state: MobileShellRuntimeState,
  event: MobileShellRuntimeEvent,
): MobileShellStepResult {
  if (event.type === "reconcile_ambiguous_rpc") {
    if (!state.needsReconcile) {
      return { ok: false, errorCode: "RECONCILE_NOT_NEEDED" };
    }
    return { ok: true, state: { ...state, needsReconcile: false }, effects: [] };
  }
  if (event.type === "mark_rpc_ambiguous") {
    if (state.needsReconcile) {
      return { ok: false, errorCode: "RECONCILE_REQUIRED" };
    }
    return { ok: true, state: { ...state, needsReconcile: true }, effects: [] };
  }
  if (state.needsReconcile) {
    return { ok: false, errorCode: "RECONCILE_REQUIRED" };
  }

  switch (event.type) {
    case "go_offline": {
      if (!state.networkOnline) return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      if (state.phase === "escalating") {
        return {
          ok: true,
          state: {
            ...state,
            networkOnline: false,
            phase: state.appBackgrounded ? "offline_suspended" : "local_dormant",
            activeJob: false,
            watermarkExceeded: false,
          },
          effects: [{ type: "persist_local_opfs_checkpoint" }],
        };
      }
      return { ok: true, state: { ...state, networkOnline: false }, effects: [] };
    }
    case "go_online": {
      if (state.networkOnline) return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      return { ok: true, state: { ...state, networkOnline: true }, effects: [] };
    }
    case "local_dormant_write": {
      if (state.localFence !== state.activeFence) return { ok: false, errorCode: "STALE_FENCE" };
      if (
        (state.phase !== "local_dormant" && state.phase !== "local_unkernel") ||
        state.appBackgrounded
      ) {
        return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      }
      return {
        ok: true,
        state: { ...state, localDirty: true },
        effects: [{ type: "persist_local_opfs_checkpoint" }],
      };
    }
    case "start_local_unkernel_job": {
      if (state.phase !== "local_dormant" || state.appBackgrounded || state.activeJob) {
        return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      }
      if (state.localFence !== state.activeFence) return { ok: false, errorCode: "STALE_FENCE" };
      return {
        ok: true,
        state: { ...state, phase: "local_unkernel", activeJob: true },
        effects: [],
      };
    }
    case "finish_local_job": {
      if (
        (state.phase !== "local_unkernel" && state.phase !== "local_bg_alive") ||
        !state.activeJob
      ) {
        return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      }
      const hadKeepAlive = state.bgKeepAlive !== "none";
      const effects: MobileShellRuntimeEffect[] = [{ type: "persist_local_opfs_checkpoint" }];
      if (hadKeepAlive) effects.push({ type: "release_os_background_keepalive" });
      return {
        ok: true,
        state: {
          ...state,
          activeJob: false,
          watermarkExceeded: false,
          bgKeepAlive: "none",
          phase: "local_dormant",
        },
        effects,
      };
    }
    case "hit_local_watermark": {
      if (
        (state.phase !== "local_unkernel" && state.phase !== "local_bg_alive") ||
        !state.activeJob ||
        state.watermarkExceeded
      ) {
        return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      }
      return { ok: true, state: { ...state, watermarkExceeded: true }, effects: [] };
    }
    case "enter_background_idle": {
      if (state.phase !== "local_dormant" || state.appBackgrounded || state.activeJob) {
        return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      }
      return {
        ok: true,
        state: { ...state, appBackgrounded: true },
        effects: [{ type: "persist_local_opfs_checkpoint" }],
      };
    }
    case "return_foreground_idle": {
      if (state.phase !== "local_dormant" || !state.appBackgrounded || state.activeJob) {
        return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      }
      return { ok: true, state: { ...state, appBackgrounded: false }, effects: [] };
    }
    case "enter_background_with_job": {
      if (event.reqFence !== state.activeFence || state.localFence !== state.activeFence) {
        return { ok: false, errorCode: "STALE_FENCE" };
      }
      if (
        state.phase !== "local_unkernel" ||
        state.appBackgrounded ||
        !state.activeJob ||
        state.bgKeepAlive !== "none"
      ) {
        return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      }
      return {
        ok: true,
        state: {
          ...state,
          appBackgrounded: true,
          phase: "local_bg_alive",
          bgKeepAlive: "active",
        },
        effects: [
          { type: "persist_local_opfs_checkpoint" },
          { type: "acquire_os_background_keepalive", fence: event.reqFence },
        ],
      };
    }
    case "signal_keepalive_expiring": {
      if (state.phase !== "local_bg_alive" || state.bgKeepAlive !== "active") {
        return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      }
      return { ok: true, state: { ...state, bgKeepAlive: "expiring" }, effects: [] };
    }
    case "return_foreground_from_bg_alive": {
      if (state.phase !== "local_bg_alive" || !state.appBackgrounded || !state.activeJob) {
        return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      }
      return {
        ok: true,
        state: {
          ...state,
          bgKeepAlive: "none",
          appBackgrounded: false,
          phase: "local_unkernel",
        },
        effects: [{ type: "release_os_background_keepalive" }],
      };
    }
    case "suspend_offline_on_keepalive_expiry": {
      if (
        state.phase !== "local_bg_alive" ||
        state.bgKeepAlive !== "expiring" ||
        state.networkOnline
      ) {
        return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      }
      return {
        ok: true,
        state: {
          ...state,
          bgKeepAlive: "none",
          activeJob: false,
          watermarkExceeded: false,
          phase: "offline_suspended",
        },
        effects: [
          { type: "persist_local_opfs_checkpoint" },
          { type: "release_os_background_keepalive" },
        ],
      };
    }
    case "resume_from_offline_suspended": {
      if (state.phase !== "offline_suspended" || state.localFence !== state.activeFence) {
        return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      }
      return {
        ok: true,
        state: {
          ...state,
          appBackgrounded: false,
          watermarkExceeded: false,
          phase: "local_dormant",
        },
        effects: [],
      };
    }
    case "begin_cloud_escalation": {
      if (!state.networkOnline) {
        return { ok: false, errorCode: "OFFLINE_CLOUD_ESCALATION_FORBIDDEN" };
      }
      if (event.reqFence !== state.activeFence || state.localFence !== state.activeFence) {
        return { ok: false, errorCode: "STALE_FENCE" };
      }
      const eligible =
        ((state.phase === "local_unkernel" || state.phase === "local_bg_alive") &&
          state.watermarkExceeded) ||
        (state.phase === "local_bg_alive" && state.bgKeepAlive === "expiring");
      if (!eligible) {
        return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      }
      const effects: MobileShellRuntimeEffect[] = [];
      if (state.bgKeepAlive !== "none") {
        effects.push({ type: "release_os_background_keepalive" });
      }
      effects.push({ type: "export_upper_tar_and_escalate_cloud", fence: event.reqFence });
      return {
        ok: true,
        state: {
          ...state,
          phase: "escalating",
          bgKeepAlive: "none",
          watermarkExceeded: false,
        },
        effects,
      };
    }
    case "complete_cloud_handoff": {
      if (!state.networkOnline) {
        return { ok: false, errorCode: "OFFLINE_CLOUD_ESCALATION_FORBIDDEN" };
      }
      if (state.phase !== "escalating" || event.reqFence !== state.activeFence) {
        return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      }
      const newFence = state.activeFence + 1;
      return {
        ok: true,
        state: {
          ...state,
          cloudVersion: state.localDirty ? state.cloudVersion + 1 : state.cloudVersion,
          localDirty: false,
          activeFence: newFence,
          phase: "cloud_active",
          activeJob: false,
          watermarkExceeded: false,
        },
        effects: [{ type: "advance_cloud_fence", newFence }],
      };
    }
    case "abort_cloud_escalation": {
      if (state.phase !== "escalating") {
        return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      }
      return {
        ok: true,
        state: {
          ...state,
          phase: state.appBackgrounded ? "offline_suspended" : "local_dormant",
          activeJob: false,
          watermarkExceeded: false,
        },
        effects: [{ type: "persist_local_opfs_checkpoint" }],
      };
    }
    case "reconnect_discard_stale": {
      if (!state.networkOnline) {
        return { ok: false, errorCode: "OFFLINE_CLOUD_ESCALATION_FORBIDDEN" };
      }
      if (state.phase !== "cloud_active" || state.localFence >= state.activeFence) {
        return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      }
      return {
        ok: true,
        state: {
          ...state,
          localDirty: false,
          localFence: state.activeFence,
          appBackgrounded: false,
          phase: "local_dormant",
        },
        effects: [
          {
            type: "discard_local_upper_and_hydrate_from_cloud",
            authoritativeFence: state.activeFence,
          },
        ],
      };
    }
  }
}

export function checkMobileShellRuntimeInvariants(state: MobileShellRuntimeState): string | null {
  if (state.phase === "escalating" && !state.networkOnline) {
    return "INV_OFFLINE_CLOUD_ESCALATION_FORBIDDEN";
  }
  if (state.localFence > state.activeFence) {
    return "INV_LOCAL_FENCE_LE_ACTIVE";
  }
  if (
    (state.phase === "local_dormant" ||
      state.phase === "local_unkernel" ||
      state.phase === "local_bg_alive") &&
    state.localFence !== state.activeFence
  ) {
    return "INV_ACTIVE_LOCAL_FENCE_FRESH";
  }
  if (state.phase === "local_unkernel" && (!state.activeJob || state.appBackgrounded)) {
    return "INV_LOCAL_UNKERNEL_REQUIRES_FOREGROUND_JOB";
  }
  if (
    state.watermarkExceeded &&
    ((state.phase !== "local_unkernel" && state.phase !== "local_bg_alive") || !state.activeJob)
  ) {
    return "INV_WATERMARK_ONLY_ON_ACTIVE_LOCAL_JOB";
  }
  if (
    state.bgKeepAlive !== "none" &&
    (state.phase !== "local_bg_alive" || !state.appBackgrounded || !state.activeJob)
  ) {
    return "INV_KEEPALIVE_NO_LEAK";
  }
  if (
    state.phase === "local_bg_alive" &&
    (state.bgKeepAlive === "none" || !state.appBackgrounded || !state.activeJob)
  ) {
    return "INV_LOCAL_BG_ALIVE_REQUIRES_KEEPALIVE";
  }
  return null;
}

export function evaluateMobileExecutionRoute(input: {
  readonly networkOnline: boolean;
  readonly needsPosixExec: boolean;
  readonly localUnkernelReady: boolean;
  readonly requiresNativeCloudCompute: boolean;
  readonly appBackgrounded: boolean;
  readonly bgKeepAliveExpiring: boolean;
  readonly watermarkExceeded: boolean;
}): MobileExecutionRoute {
  if (!input.needsPosixExec && !input.appBackgrounded) {
    return "local_dormant_wasm";
  }
  if (!input.networkOnline) {
    if (input.appBackgrounded && input.bgKeepAliveExpiring) {
      return "suspend_offline_preserve_opfs";
    }
    if (input.appBackgrounded) {
      return "local_with_os_keepalive";
    }
    if (input.needsPosixExec && input.localUnkernelReady) {
      return "local_unkernel_wasm";
    }
    return "local_dormant_wasm";
  }
  if (input.requiresNativeCloudCompute || input.watermarkExceeded) {
    return "escalate_mabox_cloud_compute";
  }
  if (input.appBackgrounded && input.bgKeepAliveExpiring) {
    return input.needsPosixExec ? "escalate_mabox_cloud_compute" : "escalate_cloud_workflow";
  }
  if (input.appBackgrounded) {
    return "local_with_os_keepalive";
  }
  if (input.needsPosixExec) {
    return input.localUnkernelReady ? "local_unkernel_wasm" : "escalate_mabox_cloud_compute";
  }
  return "local_dormant_wasm";
}

export function evaluateMobileWatermark(
  telemetry: {
    readonly cpuMs: number;
    readonly wallMs: number;
    readonly upperBytes: number;
    readonly memoryBytes: number;
  },
  policy: MobileWatermarkPolicy = DEFAULT_MOBILE_WATERMARK_POLICY,
): MobileWatermarkDecision {
  const pct = Math.min(95, Math.max(10, Math.round(policy.softPercent)));
  const exceeded = (used: number, cap: number) => cap > 0 && used * 100 >= cap * pct;
  if (exceeded(telemetry.memoryBytes, policy.maxMemoryBytes)) {
    return "upgrade_compute";
  }
  if (exceeded(telemetry.upperBytes, policy.maxUpperBytes)) {
    return "upgrade_durable_object";
  }
  if (exceeded(telemetry.cpuMs, policy.maxCpuMs) || exceeded(telemetry.wallMs, policy.maxWallMs)) {
    return "relay_memory_step";
  }
  return "continue";
}
