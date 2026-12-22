// Pure Sans-I/O TypeScript mirror of `formal/ilvm/mobile_shell_runtime.ilvm`
// (ADR-026 Phase 3.5, INV-S36 / INV-L23 / INV-SEC15) for T3 Web sandboxes.

export type WebShellPhase =
  | "local_dormant"
  | "local_unkernel"
  | "local_bg_alive"
  | "escalating"
  | "cloud_active"
  | "offline_suspended";

export type WebKeepAliveState = "none" | "active" | "expiring";

export interface MaboxWebRuntimeState {
  readonly phase: WebShellPhase;
  readonly bgKeepAlive: WebKeepAliveState;
  readonly networkOnline: boolean;
  readonly appBackgrounded: boolean;
  readonly activeJob: boolean;
  readonly watermarkExceeded: boolean;
  readonly localFence: number;
  readonly activeFence: number;
  readonly localDirty: boolean;
  readonly cloudVersion: number;
}

export type MaboxWebRuntimeEvent =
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
  | { readonly type: "reconnect_discard_stale" };

export type MaboxWebRuntimeErrorCode =
  | "OFFLINE_CLOUD_ESCALATION_FORBIDDEN"
  | "STALE_FENCE"
  | "ILLEGAL_TRANSITION";

export type MaboxWebStepResult =
  | { readonly ok: true; readonly state: MaboxWebRuntimeState }
  | { readonly ok: false; readonly errorCode: MaboxWebRuntimeErrorCode };

export type MaboxWebExecutionRoute =
  | "local_dormant_wasm"
  | "local_unkernel_wasm"
  | "local_with_os_keepalive"
  | "suspend_offline_preserve_opfs"
  | "escalate_cloud_workflow"
  | "escalate_mabox_cloud_compute";

export function createInitialMaboxWebRuntimeState(networkOnline = true): MaboxWebRuntimeState {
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
  };
}

export function stepMaboxWebRuntime(
  state: MaboxWebRuntimeState,
  event: MaboxWebRuntimeEvent,
): MaboxWebStepResult {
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
        };
      }
      return { ok: true, state: { ...state, networkOnline: false } };
    }
    case "go_online": {
      if (state.networkOnline) return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      return { ok: true, state: { ...state, networkOnline: true } };
    }
    case "local_dormant_write": {
      if (state.localFence !== state.activeFence) return { ok: false, errorCode: "STALE_FENCE" };
      if (
        (state.phase !== "local_dormant" && state.phase !== "local_unkernel") ||
        state.appBackgrounded
      ) {
        return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      }
      return { ok: true, state: { ...state, localDirty: true } };
    }
    case "start_local_unkernel_job": {
      if (state.phase !== "local_dormant" || state.appBackgrounded || state.activeJob) {
        return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      }
      if (state.localFence !== state.activeFence) return { ok: false, errorCode: "STALE_FENCE" };
      return { ok: true, state: { ...state, phase: "local_unkernel", activeJob: true } };
    }
    case "finish_local_job": {
      if (
        (state.phase !== "local_unkernel" && state.phase !== "local_bg_alive") ||
        !state.activeJob
      ) {
        return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      }
      return {
        ok: true,
        state: {
          ...state,
          activeJob: false,
          watermarkExceeded: false,
          bgKeepAlive: "none",
          phase: "local_dormant",
        },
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
      return { ok: true, state: { ...state, watermarkExceeded: true } };
    }
    case "enter_background_idle": {
      if (state.phase !== "local_dormant" || state.appBackgrounded || state.activeJob) {
        return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      }
      return { ok: true, state: { ...state, appBackgrounded: true } };
    }
    case "return_foreground_idle": {
      if (state.phase !== "local_dormant" || !state.appBackgrounded || state.activeJob) {
        return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      }
      return { ok: true, state: { ...state, appBackgrounded: false } };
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
      };
    }
    case "signal_keepalive_expiring": {
      if (state.phase !== "local_bg_alive" || state.bgKeepAlive !== "active") {
        return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      }
      return { ok: true, state: { ...state, bgKeepAlive: "expiring" } };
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
      if (!eligible) return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      return {
        ok: true,
        state: {
          ...state,
          phase: "escalating",
          bgKeepAlive: "none",
          watermarkExceeded: false,
        },
      };
    }
    case "complete_cloud_handoff": {
      if (!state.networkOnline) {
        return { ok: false, errorCode: "OFFLINE_CLOUD_ESCALATION_FORBIDDEN" };
      }
      if (state.phase !== "escalating" || event.reqFence !== state.activeFence) {
        return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      }
      return {
        ok: true,
        state: {
          ...state,
          cloudVersion: state.localDirty ? state.cloudVersion + 1 : state.cloudVersion,
          localDirty: false,
          activeFence: state.activeFence + 1,
          phase: "cloud_active",
          activeJob: false,
          watermarkExceeded: false,
        },
      };
    }
    case "abort_cloud_escalation": {
      if (state.phase !== "escalating") return { ok: false, errorCode: "ILLEGAL_TRANSITION" };
      return {
        ok: true,
        state: {
          ...state,
          phase: state.appBackgrounded ? "offline_suspended" : "local_dormant",
          activeJob: false,
          watermarkExceeded: false,
        },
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
      };
    }
  }
}

export function checkMaboxWebRuntimeInvariants(state: MaboxWebRuntimeState): string | null {
  if (state.phase === "escalating" && !state.networkOnline) {
    return "INV_OFFLINE_CLOUD_ESCALATION_FORBIDDEN";
  }
  if (state.localFence > state.activeFence) return "INV_LOCAL_FENCE_LE_ACTIVE";
  if (
    (state.phase === "local_dormant" ||
      state.phase === "local_unkernel" ||
      state.phase === "local_bg_alive") &&
    state.localFence !== state.activeFence
  ) {
    return "INV_ACTIVE_LOCAL_FENCE_FRESH";
  }
  if (
    state.bgKeepAlive !== "none" &&
    (state.phase !== "local_bg_alive" || !state.appBackgrounded || !state.activeJob)
  ) {
    return "INV_KEEPALIVE_NO_LEAK";
  }
  return null;
}

export function evaluateMaboxWebExecutionRoute(input: {
  readonly networkOnline: boolean;
  readonly needsPosixExec: boolean;
  readonly localUnkernelReady: boolean;
  readonly requiresNativeCloudCompute: boolean;
  readonly appBackgrounded: boolean;
  readonly bgKeepAliveExpiring: boolean;
  readonly watermarkExceeded: boolean;
}): MaboxWebExecutionRoute {
  if (!input.needsPosixExec && !input.appBackgrounded) return "local_dormant_wasm";
  if (!input.networkOnline) {
    if (input.appBackgrounded && input.bgKeepAliveExpiring) return "suspend_offline_preserve_opfs";
    if (input.appBackgrounded) return "local_with_os_keepalive";
    return input.needsPosixExec && input.localUnkernelReady
      ? "local_unkernel_wasm"
      : "local_dormant_wasm";
  }
  if (input.requiresNativeCloudCompute || input.watermarkExceeded) {
    return "escalate_mabox_cloud_compute";
  }
  if (input.appBackgrounded && input.bgKeepAliveExpiring) {
    return input.needsPosixExec ? "escalate_mabox_cloud_compute" : "escalate_cloud_workflow";
  }
  if (input.appBackgrounded) return "local_with_os_keepalive";
  if (input.needsPosixExec) {
    return input.localUnkernelReady ? "local_unkernel_wasm" : "escalate_mabox_cloud_compute";
  }
  return "local_dormant_wasm";
}
