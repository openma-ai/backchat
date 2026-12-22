import { mSource, msg } from "gt-react-native";

import {
  checkMobileShellRuntimeInvariants,
  createInitialMobileShellRuntimeState,
  evaluateMobileExecutionRoute,
  stepMobileShellRuntime,
  type MobileExecutionRoute,
  type MobileShellRuntimeEffect,
  type MobileShellRuntimeEvent,
  type MobileShellRuntimeState,
  type MobileWatermarkPolicy,
} from "../../lib/maboxMobileRuntimeFsm";
import type { MobileBackgroundKeepAliveAdapter } from "../../native/maboxBackgroundKeepAlive";
import type {
  MobileHandoffEnvelope,
  MobileSandboxSummary,
  MobileWasmCapabilities,
} from "./mobileWasmProtocol";

export interface MobileCloudEscalationTarget {
  /** Base URL of `mabox-control-server` (e.g. `https://control.mabox.dev`). */
  readonly controlUrl: string;
  /** Optional Cloudflare Workflow relay endpoint for lightweight background jobs. */
  readonly cloudflareWorkflowUrl?: string;
  readonly bearerToken?: string;
  readonly tenant: string;
  readonly environmentId: string;
  readonly brainId: string;
  readonly brainEpoch: number;
}

export interface MobileCloudEscalationResult {
  readonly target: "mabox_cloud" | "cloudflare_workflow";
  readonly sandboxId: string;
  readonly fenceToken: number;
  readonly exitCode: number;
  readonly stdout: string;
  readonly stderr: string;
  readonly durationMs: number;
  readonly updatedUpperTarBase64?: string;
}

export interface MobileWebViewBridgePort {
  readonly capabilities: MobileWasmCapabilities | null;
  rpc<T = unknown>(
    sandboxId: string,
    method: string,
    params?: Record<string, unknown>,
  ): Promise<{ readonly tier: string; readonly durationMs: number; readonly result: T }>;
  exportHandoffEnvelope(input: {
    readonly sandboxId: string;
    readonly code: MobileHandoffEnvelope["code"];
    readonly reason: string;
    readonly command: string;
  }): Promise<MobileHandoffEnvelope>;
  reconcileDiscardStale(input: {
    readonly sandboxId: string;
    readonly authoritativeFence: number;
    readonly remoteTarBase64?: string;
  }): Promise<MobileSandboxSummary>;
}

export interface MobileLocalRuntimeSnapshot {
  readonly enabled: boolean;
  readonly ready: boolean;
  readonly capabilities: MobileWasmCapabilities | null;
  readonly fsm: MobileShellRuntimeState;
  readonly activeSandboxId: string;
  readonly activeCommand: string | null;
  readonly lastEscalation: MobileCloudEscalationResult | null;
  readonly lastError: string | null;
  readonly cloudTargetConfigured: boolean;
}

export type MobileExecOutcome =
  | {
      readonly ok: true;
      readonly route: MobileExecutionRoute;
      readonly exitCode: number;
      readonly stdout: string;
      readonly stderr: string;
      readonly durationMs: number;
      readonly escalatedToCloud: boolean;
      readonly cloudTarget?: "mabox_cloud" | "cloudflare_workflow";
    }
  | {
      readonly ok: false;
      readonly route: MobileExecutionRoute;
      readonly code:
        | "OFFLINE_REQUIRES_LOCAL_UNKERNEL"
        | "CLOUD_TARGET_UNCONFIGURED"
        | "CLOUD_ESCALATION_FAILED"
        | "RUNTIME_NOT_READY"
        | "STALE_FENCE";
      readonly detail: string;
      readonly preservedLocalDirty: boolean;
    };

export interface MobileLocalRuntimeControllerOptions {
  readonly keepAlive: MobileBackgroundKeepAliveAdapter;
  readonly initialNetworkOnline?: boolean;
  readonly cloudTarget?: MobileCloudEscalationTarget | null;
  readonly watermarkPolicy?: MobileWatermarkPolicy;
  readonly fetchImpl?: typeof fetch;
}

export class MobileLocalRuntimeController {
  private enabled = false;
  private bridge: MobileWebViewBridgePort | null = null;
  private capabilities: MobileWasmCapabilities | null = null;
  private fsm: MobileShellRuntimeState;
  private cloudTarget: MobileCloudEscalationTarget | null;
  private activeSandboxId = "sb-main";
  private activeCommand: string | null = null;
  private activeJobNeedsPosixExec = true;
  private activeKeepAliveTaskId: string | null = null;
  private lastEscalation: MobileCloudEscalationResult | null = null;
  private lastError: string | null = null;
  private readonly keepAlive: MobileBackgroundKeepAliveAdapter;
  private readonly fetchImpl: typeof fetch;
  private readonly listeners = new Set<(snapshot: MobileLocalRuntimeSnapshot) => void>();
  private unsubscribeExpiring: (() => void) | null = null;
  private pendingEscalationPromise: Promise<MobileCloudEscalationResult | null> | null = null;
  private cachedSnapshot: MobileLocalRuntimeSnapshot;

  constructor(options: MobileLocalRuntimeControllerOptions) {
    this.keepAlive = options.keepAlive;
    this.cloudTarget = options.cloudTarget ?? null;
    this.fetchImpl = options.fetchImpl ?? globalThis.fetch.bind(globalThis);
    this.fsm = createInitialMobileShellRuntimeState(options.initialNetworkOnline ?? true);
    this.cachedSnapshot = this.buildSnapshot();
    this.unsubscribeExpiring = this.keepAlive.subscribeExpiring((event) => {
      void this.handleKeepAliveExpiring(event.reason);
    });
  }

  private buildSnapshot(): MobileLocalRuntimeSnapshot {
    return {
      enabled: this.enabled,
      ready: this.bridge !== null && this.capabilities?.dormantWasmLoaded === true,
      capabilities: this.capabilities,
      fsm: this.fsm,
      activeSandboxId: this.activeSandboxId,
      activeCommand: this.activeCommand,
      lastEscalation: this.lastEscalation,
      lastError: this.lastError,
      cloudTargetConfigured: this.cloudTarget !== null,
    };
  }

  getSnapshot(): MobileLocalRuntimeSnapshot {
    return this.cachedSnapshot;
  }

  subscribe(listener: (snapshot: MobileLocalRuntimeSnapshot) => void): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  setEnabled(enabled: boolean): void {
    if (this.enabled === enabled) return;
    this.enabled = enabled;
    if (!enabled) {
      this.bridge = null;
      this.capabilities = null;
      void this.keepAlive.releaseAll();
    }
    this.notify();
  }

  setCloudTarget(target: MobileCloudEscalationTarget | null): void {
    this.cloudTarget = target;
    this.notify();
  }

  attachBridge(bridge: MobileWebViewBridgePort, capabilities: MobileWasmCapabilities): void {
    this.enabled = true;
    this.bridge = bridge;
    this.capabilities = capabilities;
    this.lastError = null;
    this.notify();
  }

  detachBridge(): void {
    this.bridge = null;
    this.capabilities = null;
    this.notify();
  }

  dispose(): void {
    this.unsubscribeExpiring?.();
    this.unsubscribeExpiring = null;
    this.bridge = null;
    void this.keepAlive.releaseAll();
    this.listeners.clear();
  }

  private notify(): void {
    const snap = this.buildSnapshot();
    this.cachedSnapshot = snap;
    for (const listener of this.listeners) {
      listener(snap);
    }
  }

  private transition(event: MobileShellRuntimeEvent): ReadonlyArray<MobileShellRuntimeEffect> {
    const outcome = stepMobileShellRuntime(this.fsm, event);
    if (!outcome.ok) {
      throw new Error(`MobileShellRuntimeFsm rejected ${event.type}: ${outcome.errorCode}`);
    }
    const violation = checkMobileShellRuntimeInvariants(outcome.state);
    if (violation !== null) {
      throw new Error(`MobileShellRuntimeFsm invariant violation: ${violation}`);
    }
    this.fsm = outcome.state;
    this.notify();
    return outcome.effects;
  }

  private async runKeepAliveReleaseEffect(): Promise<void> {
    const taskId = this.activeKeepAliveTaskId;
    this.activeKeepAliveTaskId = null;
    if (taskId) {
      await this.keepAlive.release(taskId);
    } else {
      await this.keepAlive.releaseAll();
    }
  }

  async listSandboxes(): Promise<ReadonlyArray<MobileSandboxSummary>> {
    if (!this.bridge) throw new Error("Mobile local runtime bridge is not ready");
    const res = await this.bridge.rpc<{ readonly sandboxes: ReadonlyArray<MobileSandboxSummary> }>(
      this.activeSandboxId,
      "sandbox/list",
    );
    return res.result.sandboxes;
  }

  async listDir(
    sandboxId: string,
    path = "/",
  ): Promise<
    ReadonlyArray<{
      readonly name: string;
      readonly is_dir: boolean;
      readonly is_file: boolean;
      readonly size_bytes: number;
    }>
  > {
    if (!this.bridge) throw new Error("Mobile local runtime bridge is not ready");
    const res = await this.bridge.rpc<{
      readonly entries: ReadonlyArray<{
        readonly name: string;
        readonly is_dir: boolean;
        readonly is_file: boolean;
        readonly size_bytes: number;
      }>;
    }>(sandboxId, "fs/list", { path });
    return res.result.entries;
  }

  async exportUpperTar(sandboxId: string): Promise<{
    readonly bytes: number;
    readonly sha256: string;
    readonly fenceToken: number;
  }> {
    if (!this.bridge) throw new Error("Mobile local runtime bridge is not ready");
    const res = await this.bridge.rpc<{
      readonly bytes: number;
      readonly sha256: string;
      readonly fenceToken: number;
    }>(sandboxId, "fs/export_upper_tar");
    return res.result;
  }

  startTrackedLocalJob(sandboxId: string, label: string): void {
    if (this.fsm.phase === "offline_suspended") {
      this.transition({ type: "resume_from_offline_suspended" });
    }
    if (this.fsm.phase !== "local_dormant") return;
    this.activeSandboxId = sandboxId;
    this.activeCommand = label;
    this.transition({ type: "start_local_unkernel_job" });
  }

  async finishTrackedLocalJob(): Promise<void> {
    if (this.fsm.phase !== "local_unkernel" && this.fsm.phase !== "local_bg_alive") return;
    const effects = this.transition({ type: "finish_local_job" });
    this.activeCommand = null;
    if (effects.some((e) => e.type === "release_os_background_keepalive")) {
      await this.runKeepAliveReleaseEffect();
    }
    this.notify();
  }

  getKeepAliveStatus() {
    return this.keepAlive.getStatus();
  }

  async readText(sandboxId: string, path: string): Promise<string> {
    if (!this.bridge) throw new Error("Mobile local runtime bridge is not ready");
    const res = await this.bridge.rpc<{ readonly text: string }>(sandboxId, "fs/read", { path });
    return res.result.text;
  }

  async writeText(sandboxId: string, path: string, text: string): Promise<void> {
    if (!this.bridge) throw new Error("Mobile local runtime bridge is not ready");
    if (this.fsm.phase === "cloud_active") {
      if (this.fsm.networkOnline) {
        await this.reconcileCloudToLocal(sandboxId);
      } else {
        throw new Error("STALE_FENCE: cannot write locally while offline after cloud handoff");
      }
    }
    this.transition({ type: "local_dormant_write" });
    await this.bridge.rpc(sandboxId, "fs/write", { path, text });
  }

  async grep(
    sandboxId: string,
    path: string,
    pattern: string,
  ): Promise<
    ReadonlyArray<{ readonly path: string; readonly line_number: number; readonly line: string }>
  > {
    if (!this.bridge) throw new Error("Mobile local runtime bridge is not ready");
    const res = await this.bridge.rpc<{
      readonly matches: ReadonlyArray<{
        readonly path: string;
        readonly line_number: number;
        readonly line: string;
      }>;
    }>(sandboxId, "fs/grep", { path, pattern });
    return res.result.matches;
  }

  async forkSandbox(sourceId: string, name?: string): Promise<MobileSandboxSummary> {
    if (!this.bridge) throw new Error("Mobile local runtime bridge is not ready");
    const res = await this.bridge.rpc<{ readonly sandbox: MobileSandboxSummary }>(
      sourceId,
      "sandbox/fork",
      { sourceId, name },
    );
    return res.result.sandbox;
  }

  /** Runs locally in WebView Unkernel when available; escalates online only on watermark/capability bounds. */
  async execCommand(
    sandboxId: string,
    cmd: string,
    options: {
      readonly cwd?: string;
      readonly requiresNativeCloudCompute?: boolean;
      readonly timeoutMs?: number;
    } = {},
  ): Promise<MobileExecOutcome> {
    if (!this.bridge) {
      return {
        ok: false,
        route: "local_dormant_wasm",
        code: "RUNTIME_NOT_READY",
        detail: mSource(msg("Mobile WebView Wasm runtime is not initialized yet")),
        preservedLocalDirty: this.fsm.localDirty,
      };
    }

    if (this.fsm.phase === "cloud_active") {
      if (!this.fsm.networkOnline) {
        return {
          ok: false,
          route: "suspend_offline_preserve_opfs",
          code: "STALE_FENCE",
          detail: mSource(
            msg("Sandbox is cloud-active with a newer fence; reconnect online to hydrate first"),
          ),
          preservedLocalDirty: this.fsm.localDirty,
        };
      }
      await this.reconcileCloudToLocal(sandboxId);
    }

    if (this.fsm.phase === "offline_suspended") {
      this.transition({ type: "resume_from_offline_suspended" });
    }

    const localUnkernelReady = Boolean(this.capabilities?.unkernelLoaded);
    const route = evaluateMobileExecutionRoute({
      networkOnline: this.fsm.networkOnline,
      needsPosixExec: true,
      localUnkernelReady,
      requiresNativeCloudCompute: Boolean(options.requiresNativeCloudCompute),
      appBackgrounded: this.fsm.appBackgrounded,
      bgKeepAliveExpiring: this.fsm.bgKeepAlive === "expiring",
      watermarkExceeded: this.fsm.watermarkExceeded,
    });

    this.activeSandboxId = sandboxId;
    this.activeCommand = cmd;
    this.activeJobNeedsPosixExec = true;

    // Offline and cannot execute locally -> fail closed WITHOUT touching cloud or losing OPFS.
    if (!this.fsm.networkOnline && !localUnkernelReady) {
      this.activeCommand = null;
      return {
        ok: false,
        route,
        code: "OFFLINE_REQUIRES_LOCAL_UNKERNEL",
        detail: mSource(
          msg(
            "Device is offline and local Unkernel module is not loaded; local Dormant OPFS state preserved.",
          ),
        ),
        preservedLocalDirty: this.fsm.localDirty,
      };
    }

    // Start local tracked job in FSM (so backgrounding mid-command automatically triggers keep-alive!).
    if (this.fsm.phase === "local_dormant" && !this.fsm.appBackgrounded) {
      this.transition({ type: "start_local_unkernel_job" });
    }

    if (route === "local_unkernel_wasm") {
      try {
        const res = await this.bridge.rpc<{
          readonly escalated?: boolean;
          readonly exitCode?: number;
          readonly stdout?: string;
          readonly stderr?: string;
          readonly durationMs?: number;
        }>(sandboxId, "exec/run", {
          cmd,
          cwd: options.cwd,
          timeoutMs: options.timeoutMs,
          requiresNativeCloudCompute: false,
        });

        // If background expiry escalated us to cloud while awaiting local execution,
        // return the cloud handoff result cleanly.
        if (this.fsm.phase === "cloud_active" && this.lastEscalation) {
          this.activeCommand = null;
          return {
            ok: true,
            route: "escalate_mabox_cloud_compute",
            exitCode: this.lastEscalation.exitCode,
            stdout: this.lastEscalation.stdout,
            stderr: this.lastEscalation.stderr,
            durationMs: this.lastEscalation.durationMs,
            escalatedToCloud: true,
            cloudTarget: this.lastEscalation.target,
          };
        }

        if (!res.result.escalated) {
          if (this.fsm.phase === "local_unkernel" || this.fsm.phase === "local_bg_alive") {
            const effects = this.transition({ type: "finish_local_job" });
            if (effects.some((e) => e.type === "release_os_background_keepalive")) {
              await this.runKeepAliveReleaseEffect();
            }
          }
          this.activeCommand = null;
          return {
            ok: true,
            route: "local_unkernel_wasm",
            exitCode: res.result.exitCode ?? 0,
            stdout: res.result.stdout ?? "",
            stderr: res.result.stderr ?? "",
            durationMs: res.result.durationMs ?? res.durationMs,
            escalatedToCloud: false,
          };
        }
      } catch (error) {
        if (this.fsm.phase === "local_unkernel" || this.fsm.phase === "local_bg_alive") {
          const effects = this.transition({ type: "finish_local_job" });
          if (effects.some((e) => e.type === "release_os_background_keepalive")) {
            await this.runKeepAliveReleaseEffect();
          }
        }
        this.activeCommand = null;
        this.lastError = String(error);
        this.notify();
        return {
          ok: false,
          route,
          code: "CLOUD_ESCALATION_FAILED",
          detail: String(error),
          preservedLocalDirty: this.fsm.localDirty,
        };
      }
    }

    // Online-only escalation path (either explicit native compute, missing unkernel, or watermark).
    if (!this.fsm.networkOnline) {
      if (this.fsm.phase === "local_unkernel" || this.fsm.phase === "local_bg_alive") {
        const effects = this.transition({ type: "finish_local_job" });
        if (effects.some((e) => e.type === "release_os_background_keepalive")) {
          await this.runKeepAliveReleaseEffect();
        }
      }
      this.activeCommand = null;
      return {
        ok: false,
        route: "suspend_offline_preserve_opfs",
        code: "OFFLINE_REQUIRES_LOCAL_UNKERNEL",
        detail: mSource(msg("Cannot escalate to cloud while offline; local OPFS state preserved.")),
        preservedLocalDirty: this.fsm.localDirty,
      };
    }

    if (!this.cloudTarget) {
      if (this.fsm.phase === "local_unkernel" || this.fsm.phase === "local_bg_alive") {
        const effects = this.transition({ type: "finish_local_job" });
        if (effects.some((e) => e.type === "release_os_background_keepalive")) {
          await this.runKeepAliveReleaseEffect();
        }
      }
      this.activeCommand = null;
      return {
        ok: false,
        route,
        code: "CLOUD_TARGET_UNCONFIGURED",
        detail: mSource(
          msg("Cloud escalation target is not configured; cannot escalate live command."),
        ),
        preservedLocalDirty: this.fsm.localDirty,
      };
    }

    if (
      !this.fsm.watermarkExceeded &&
      (this.fsm.phase === "local_unkernel" || this.fsm.phase === "local_bg_alive")
    ) {
      this.transition({ type: "hit_local_watermark" });
    }

    const cloudRes = await this.escalateCurrentJobToCloud(
      "REQUIRES_LIVE_KERNEL",
      options.requiresNativeCloudCompute
        ? "command requires native cloud compute"
        : "local unkernel unavailable or watermark exceeded",
      cmd,
      options.timeoutMs,
    );

    this.activeCommand = null;
    if (!cloudRes) {
      return {
        ok: false,
        route,
        code: "CLOUD_ESCALATION_FAILED",
        detail: this.lastError ?? mSource(msg("Cloud escalation failed")),
        preservedLocalDirty: this.fsm.localDirty,
      };
    }

    return {
      ok: true,
      route:
        cloudRes.target === "cloudflare_workflow"
          ? "escalate_cloud_workflow"
          : "escalate_mabox_cloud_compute",
      exitCode: cloudRes.exitCode,
      stdout: cloudRes.stdout,
      stderr: cloudRes.stderr,
      durationMs: cloudRes.durationMs,
      escalatedToCloud: true,
      cloudTarget: cloudRes.target,
    };
  }

  /** Acquires OS keep-alive first on backgrounding an active job; releases on foreground return. */
  async handleAppStateChange(nextState: "active" | "background" | "inactive"): Promise<void> {
    if (nextState === "inactive") return;

    if (nextState === "background") {
      if (this.fsm.phase === "local_dormant" && !this.fsm.appBackgrounded && !this.fsm.activeJob) {
        this.transition({ type: "enter_background_idle" });
        return;
      }

      if (this.fsm.phase === "local_unkernel" && this.fsm.activeJob && !this.fsm.appBackgrounded) {
        const reqFence = this.fsm.localFence;
        this.transition({ type: "enter_background_with_job", reqFence });
        const taskId = `mabox-${this.activeSandboxId}-f${reqFence}`;
        this.activeKeepAliveTaskId = taskId;
        const acquired = await this.keepAlive.acquire({
          taskId,
          title: mSource(msg("Mabox local runtime")),
          subtitle: this.activeCommand
            ? mSource(msg`Running ${this.activeCommand.slice(0, 48)}`)
            : mSource(msg("Running on-device sandbox job")),
        });
        if (!acquired.acquired) {
          this.activeKeepAliveTaskId = null;
          await this.handleKeepAliveExpiring(acquired.reason ?? "os_keepalive_rejected");
        }
      }
      return;
    }

    // Returning to active foreground
    if (this.fsm.phase === "local_bg_alive") {
      this.transition({ type: "return_foreground_from_bg_alive" });
      await this.runKeepAliveReleaseEffect();
      return;
    }
    if (this.fsm.phase === "local_dormant" && this.fsm.appBackgrounded) {
      this.transition({ type: "return_foreground_idle" });
      return;
    }
    if (this.fsm.phase === "offline_suspended") {
      this.transition({ type: "resume_from_offline_suspended" });
      return;
    }
    if (this.fsm.phase === "cloud_active" && this.fsm.networkOnline) {
      await this.reconcileCloudToLocal(this.activeSandboxId);
    }
  }

  /**
   * Invoked when iOS `BGContinuedProcessingTask.expirationHandler` or Android
   * `Service.onTimeout` fires before OS suspension:
   * - Offline -> release OS handle + persist OPFS + `offline_suspended` (NEVER drop dirty writes!).
   * - Online -> release OS handle + export `dormant_upper.tar` + escalate to Cloud/Workflow!
   */
  async handleKeepAliveExpiring(reason: string): Promise<void> {
    if (this.fsm.phase !== "local_bg_alive") return;
    if (this.fsm.bgKeepAlive === "active") {
      this.transition({ type: "signal_keepalive_expiring" });
    }
    if (!this.fsm.networkOnline || !this.cloudTarget) {
      this.transition({ type: "suspend_offline_on_keepalive_expiry" });
      await this.runKeepAliveReleaseEffect();
      return;
    }
    await this.escalateCurrentJobToCloud(
      "KEEPALIVE_EXPIRING",
      reason,
      this.activeCommand ?? "continue-background-job",
    );
  }

  /**
   * Handles WebView resource watermark breaches (`evaluateMobileWatermark`):
   * - Offline -> records watermark but stays local (never contacts cloud).
   * - Online -> proactively escalates to cloud before WebView Jetsam kill.
   */
  async handleWatermarkBreach(event: {
    readonly sandboxId: string;
    readonly decision: "relay_memory_step" | "upgrade_durable_object" | "upgrade_compute";
    readonly upperBytes: number;
    readonly memoryBytes: number;
  }): Promise<void> {
    if (
      (this.fsm.phase === "local_unkernel" || this.fsm.phase === "local_bg_alive") &&
      this.fsm.activeJob &&
      !this.fsm.watermarkExceeded
    ) {
      this.transition({ type: "hit_local_watermark" });
    }
    if (!this.fsm.networkOnline || !this.cloudTarget) return;
    if (this.fsm.phase === "local_unkernel" || this.fsm.phase === "local_bg_alive") {
      await this.escalateCurrentJobToCloud(
        "WATERMARK_EXCEEDED",
        `watermark ${event.decision} (mem=${event.memoryBytes}, upper=${event.upperBytes})`,
        this.activeCommand ?? "resume-watermark-job",
      );
    }
  }

  /**
   * Handles online/offline connectivity transitions from `expo-network`.
   */
  async handleNetworkChange(online: boolean): Promise<void> {
    if (online === this.fsm.networkOnline) return;
    if (!online) {
      this.transition({ type: "go_offline" });
      return;
    }
    this.transition({ type: "go_online" });
    if (this.fsm.phase === "cloud_active" && !this.fsm.appBackgrounded) {
      await this.reconcileCloudToLocal(this.activeSandboxId);
    }
  }

  private async escalateCurrentJobToCloud(
    code: MobileHandoffEnvelope["code"],
    reason: string,
    command: string,
    timeoutMs?: number,
  ): Promise<MobileCloudEscalationResult | null> {
    if (this.pendingEscalationPromise) {
      return this.pendingEscalationPromise;
    }
    const target = this.cloudTarget;
    if (!this.fsm.networkOnline || !target || !this.bridge) {
      return null;
    }

    const work = (async (): Promise<MobileCloudEscalationResult | null> => {
      const reqFence = this.fsm.localFence;
      const beginEffects = this.transition({ type: "begin_cloud_escalation", reqFence });
      if (beginEffects.some((e) => e.type === "release_os_background_keepalive")) {
        await this.runKeepAliveReleaseEffect();
      }

      try {
        const envelope = await this.bridge!.exportHandoffEnvelope({
          sandboxId: this.activeSandboxId,
          code,
          reason,
          command,
        });

        const useWorkflow =
          !this.activeJobNeedsPosixExec &&
          Boolean(target.cloudflareWorkflowUrl) &&
          code === "KEEPALIVE_EXPIRING";

        const endpoint = useWorkflow
          ? target.cloudflareWorkflowUrl!
          : `${target.controlUrl.replace(/\/$/, "")}/v1/edge-sandboxes/${encodeURIComponent(envelope.sandboxId)}/escalate`;

        const headers: Record<string, string> = { "Content-Type": "application/json" };
        if (target.bearerToken) {
          headers.Authorization = `Bearer ${target.bearerToken}`;
        }

        const resp = await this.fetchImpl(endpoint, {
          method: "POST",
          headers,
          body: JSON.stringify({
            tenant: target.tenant,
            environment_id: target.environmentId,
            brain_id: target.brainId,
            brain_epoch: target.brainEpoch,
            fence_token: envelope.fenceToken,
            cmd: envelope.command,
            ...(envelope.erofsBase64 ? { erofs_base64: envelope.erofsBase64 } : {}),
            delta_tar_base64: envelope.deltaTarBase64,
            ...(timeoutMs ? { timeout_ms: timeoutMs } : {}),
          }),
        });

        if (!resp.ok) {
          throw new Error(`Cloud escalation HTTP ${resp.status}: ${await resp.text()}`);
        }

        const data = (await resp.json()) as {
          readonly sandbox_id?: string;
          readonly fence_token?: number;
          readonly exit_code?: number;
          readonly stdout?: string;
          readonly stderr?: string;
          readonly duration_ms?: number;
          readonly delta_tar_base64?: string;
        };

        // If network dropped while waiting for the HTTP response, FSM already aborted to local.
        if (this.fsm.phase !== "escalating") {
          return null;
        }

        this.transition({ type: "complete_cloud_handoff", reqFence });

        const result: MobileCloudEscalationResult = {
          target: useWorkflow ? "cloudflare_workflow" : "mabox_cloud",
          sandboxId: data.sandbox_id ?? envelope.sandboxId,
          fenceToken: data.fence_token ?? this.fsm.activeFence,
          exitCode: data.exit_code ?? 0,
          stdout: data.stdout ?? "",
          stderr: data.stderr ?? "",
          durationMs: data.duration_ms ?? 0,
          ...(data.delta_tar_base64 ? { updatedUpperTarBase64: data.delta_tar_base64 } : {}),
        };
        this.lastEscalation = result;
        this.lastError = null;
        this.notify();
        return result;
      } catch (error) {
        this.lastError = String(error);
        if (this.fsm.phase === "escalating") {
          this.transition({ type: "abort_cloud_escalation" });
        }
        this.notify();
        return null;
      } finally {
        this.pendingEscalationPromise = null;
      }
    })();

    this.pendingEscalationPromise = work;
    return work;
  }

  async reconcileCloudToLocal(sandboxId: string, remoteTarBase64?: string): Promise<void> {
    if (!this.bridge || this.fsm.phase !== "cloud_active" || !this.fsm.networkOnline) return;
    const authoritativeFence = this.fsm.activeFence;
    const tar = remoteTarBase64 ?? this.lastEscalation?.updatedUpperTarBase64;
    await this.bridge.reconcileDiscardStale({
      sandboxId,
      authoritativeFence,
      ...(tar ? { remoteTarBase64: tar } : {}),
    });
    this.transition({ type: "reconnect_discard_stale" });
  }
}
