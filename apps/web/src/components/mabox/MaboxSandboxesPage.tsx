import type { MaboxWorktreeInfo } from "@t3tools/contracts";
import { T, useGT, Var } from "gt-react";
import {
  BoxIcon,
  CloudUploadIcon,
  CpuIcon,
  FileCode2Icon,
  FilePlus2Icon,
  GitForkIcon,
  HardDriveIcon,
  LockIcon,
  PlayIcon,
  PlugIcon,
  RefreshCwIcon,
  SaveIcon,
  SearchIcon,
  ShieldCheckIcon,
  TimerIcon,
  UnlockIcon,
  WifiIcon,
  WifiOffIcon,
  ZapIcon,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { isElectron } from "~/env";
import { useStableCallback } from "~/hooks/useStableCallback";
import { cn } from "../../lib/utils";
import { usePrimaryEnvironment } from "../../state/environments";
import { maboxEnvironment } from "../../state/mabox";
import { useAtomCommand } from "../../state/use-atom-command";
import { Badge } from "../ui/badge";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { ScrollArea } from "../ui/scroll-area";
import { SidebarInset } from "../ui/sidebar";
import { Spinner } from "../ui/spinner";
import { Switch } from "../ui/switch";
import { WorkspaceBreadcrumb, WorkspaceBreadcrumbText } from "../WorkspaceBreadcrumb";
import { WorkspacePageHeader } from "../WorkspacePageHeader";
import {
  createExtensionMaboxSandboxBackend,
  createLocalFallbackMaboxSandboxBackend,
  fetchViaExtensionBrain,
  probeMaboxExtension,
  subscribeMaboxExtensionReady,
  type MaboxExtensionProbeResult,
  type MaboxSandboxBackend,
} from "./maboxExtensionBridge";
import {
  checkMaboxWebRuntimeInvariants,
  createInitialMaboxWebRuntimeState,
  evaluateMaboxWebExecutionRoute,
  stepMaboxWebRuntime,
  type MaboxWebRuntimeEvent,
  type MaboxWebRuntimeState,
  type WebShellPhase,
} from "./maboxWebRuntimeFsm";
import {
  createMaboxWebWasmEngineFromAssets,
  type MaboxWebCapabilities,
  type MaboxWebFileNode,
  type MaboxWebGrepHit,
  type MaboxWebSandboxSummary,
} from "./maboxWebWasmEngine";

interface TraceEntry {
  readonly id: number;
  readonly time: string;
  readonly tag: string;
  readonly tone: "info" | "ok" | "warn" | "err";
  readonly detail: string;
}

const KEEPALIVE_WINDOW_SEC = 8;

async function postCloudEscalation(input: {
  readonly escalateUrl: string;
  readonly requestBody: string;
  readonly useExtensionBrain: boolean;
}): Promise<{
  readonly stdout: string;
  readonly exitCode: number;
  readonly remoteTarBase64?: string;
}> {
  let statusCode = 200;
  let responseText = "";
  if (input.useExtensionBrain) {
    const brainResp = await fetchViaExtensionBrain({
      url: input.escalateUrl,
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: input.requestBody,
    });
    statusCode = brainResp.status;
    responseText = brainResp.bodyText;
    if (!brainResp.ok) throw new Error(`HTTP ${statusCode}: ${responseText}`);
  } else {
    const resp = await fetch(input.escalateUrl, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: input.requestBody,
    });
    statusCode = resp.status;
    responseText = await resp.text();
    if (!resp.ok) throw new Error(`HTTP ${statusCode}: ${responseText}`);
  }
  const payload = JSON.parse(responseText) as {
    stdout?: string;
    stderr?: string;
    exit_code?: number;
    delta_tar_base64?: string;
  };
  return {
    stdout: payload.stdout || payload.stderr || "cloud sandbox completed job (zero-credential env)",
    exitCode: payload.exit_code ?? 0,
    ...(payload.delta_tar_base64 ? { remoteTarBase64: payload.delta_tar_base64 } : {}),
  };
}

function phaseBadgeVariant(phase: WebShellPhase): "success" | "warning" | "error" | "info" {
  switch (phase) {
    case "local_dormant":
      return "success";
    case "local_unkernel":
    case "cloud_active":
      return "info";
    case "local_bg_alive":
    case "escalating":
      return "warning";
    case "offline_suspended":
      return "error";
  }
}

export function MaboxSandboxesPage() {
  const gt = useGT();
  const primaryEnv = usePrimaryEnvironment();
  const runHostList = useAtomCommand(maboxEnvironment.list, { reportFailure: false });

  const backendRef = useRef<MaboxSandboxBackend | null>(null);
  const longJobTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  const keepAliveTimerRef = useRef<ReturnType<typeof setInterval> | null>(null);
  const traceSeqRef = useRef(0);
  const activeCommandRef = useRef<string | null>(null);
  const activeFilePathRef = useRef("");

  const [booting, setBooting] = useState(true);
  const [bootError, setBootError] = useState<string | null>(null);
  const [capabilities, setCapabilities] = useState<MaboxWebCapabilities | null>(null);
  const [fsm, setFsm] = useState<MaboxWebRuntimeState>(() =>
    createInitialMaboxWebRuntimeState(
      typeof navigator === "undefined" ? true : navigator.onLine !== false,
    ),
  );
  const fsmRef = useRef<MaboxWebRuntimeState>(fsm);
  const [sandboxes, setSandboxes] = useState<ReadonlyArray<MaboxWebSandboxSummary>>([]);
  const [activeSandboxId, setActiveSandboxId] = useState("sb-main");
  const [files, setFiles] = useState<ReadonlyArray<MaboxWebFileNode>>([]);
  const [activeFilePath, setActiveFilePath] = useState("");
  const [activeFileLayer, setActiveFileLayer] = useState<"erofs-lower" | "opfs-upper">(
    "erofs-lower",
  );
  const [editorText, setEditorText] = useState("");
  const [grepQuery, setGrepQuery] = useState("");
  const [grepHits, setGrepHits] = useState<ReadonlyArray<MaboxWebGrepHit>>([]);
  const [unkernelEnabled, setUnkernelEnabled] = useState(true);
  const [forceCloudCompute, setForceCloudCompute] = useState(false);
  const [controlUrl, setControlUrl] = useState("");
  const [cmdText, setCmdText] = useState("python3 -c 'print(40 + 2)'");
  const [execOutput, setExecOutput] = useState(
    () =>
      gt`Pure file reads, writes, grep, and CoW forks run in 0-VM Rust Wasm Dormant. Commands stay local-first in Unkernel and escalate online only on OS keep-alive expiry or watermark breach.`,
  );
  const [keepAliveRemaining, setKeepAliveRemaining] = useState(0);
  const [traces, setTraces] = useState<ReadonlyArray<TraceEntry>>([]);
  const [hostWorktrees, setHostWorktrees] = useState<ReadonlyArray<MaboxWorktreeInfo>>([]);
  const [hostLoading, setHostLoading] = useState(false);
  const [extensionState, setExtensionState] = useState<MaboxExtensionProbeResult>({
    connected: false,
    mode: "none",
  });
  const [connectingExtension, setConnectingExtension] = useState(false);

  const appendTrace = useStableCallback(
    (tag: string, detail: string, tone: TraceEntry["tone"] = "info") => {
      traceSeqRef.current += 1;
      const entry: TraceEntry = {
        id: traceSeqRef.current,
        time: new Date().toTimeString().slice(0, 8),
        tag,
        tone,
        detail,
      };
      setTraces((prev) => [entry, ...prev].slice(0, 40));
    },
  );

  const applyFsm = useStableCallback((event: MaboxWebRuntimeEvent): MaboxWebRuntimeState | null => {
    const res = stepMaboxWebRuntime(fsmRef.current, event);
    if (!res.ok) {
      appendTrace("FSM_REJECT", `${event.type} -> ${res.errorCode}`, "err");
      return null;
    }
    const inv = checkMaboxWebRuntimeInvariants(res.state);
    if (inv !== null) {
      appendTrace("INV_FAIL", inv, "err");
      return null;
    }
    fsmRef.current = res.state;
    setFsm(res.state);
    return res.state;
  });

  const clearTimers = useStableCallback(() => {
    if (keepAliveTimerRef.current) {
      clearInterval(keepAliveTimerRef.current);
      keepAliveTimerRef.current = null;
    }
    setKeepAliveRemaining(0);
  });

  const clearLongJob = useStableCallback(() => {
    if (longJobTimerRef.current) {
      clearTimeout(longJobTimerRef.current);
      longJobTimerRef.current = null;
    }
  });

  const refreshSandboxViews = useStableCallback(
    async (targetSandboxId: string, preferredFile?: string) => {
      const backend = backendRef.current;
      if (!backend) return;
      const nextSandboxes = await backend.listSandboxes();
      const resolvedSandboxId = nextSandboxes.some((sb) => sb.id === targetSandboxId)
        ? targetSandboxId
        : (nextSandboxes[0]?.id ?? "sb-main");
      const nextFiles = await backend.listFiles(resolvedSandboxId);
      setSandboxes(nextSandboxes);
      setActiveSandboxId(resolvedSandboxId);
      setFiles(nextFiles);

      const currentPath = activeFilePathRef.current;
      const pick =
        (preferredFile && nextFiles.some((f) => f.path === preferredFile) ? preferredFile : null) ??
        (nextFiles.some((f) => f.path === currentPath) ? currentPath : null) ??
        nextFiles[0]?.path ??
        "";
      if (pick) {
        const read = await backend.readText(resolvedSandboxId, pick);
        activeFilePathRef.current = pick;
        setActiveFilePath(pick);
        setActiveFileLayer(read.layer);
        setEditorText(read.text);
      } else {
        activeFilePathRef.current = "";
        setActiveFilePath("");
        setEditorText("");
      }
    },
  );

  const connectToMaboxExtension = useStableCallback(
    async (quietOnMiss = false): Promise<boolean> => {
      setConnectingExtension(true);
      try {
        const probe = await probeMaboxExtension(quietOnMiss ? 600 : 1_500);
        if (!probe.connected) {
          if (!quietOnMiss) {
            appendTrace(
              "EXT_MISS",
              "Mabox Chrome Extension not detected on this origin; staying on Static Web fallback",
              "warn",
            );
          }
          setConnectingExtension(false);
          return false;
        }
        const nextBackend = createExtensionMaboxSandboxBackend(probe);
        backendRef.current?.dispose();
        backendRef.current = nextBackend;
        setExtensionState(probe);
        setCapabilities(nextBackend.capabilities);
        setBooting(false);
        setBootError(null);
        appendTrace(
          "EXT_LINK",
          `Connected T3 Web -> Mabox Extension v${probe.version ?? "dev"} (Offscreen Hand OPFS + 0-CORS Brain SW)`,
          "ok",
        );
        await refreshSandboxViews("sb-main");
        setConnectingExtension(false);
        return true;
      } catch (error: unknown) {
        setConnectingExtension(false);
        appendTrace("EXT_ERR", `Mabox Extension handshake failed: ${String(error)}`, "err");
        return false;
      }
    },
  );

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- connects to the Mabox Chrome Extension first, falling back to Static Web Wasm, and wires network listeners on mount
  useEffect(() => {
    let cancelled = false;
    void (async () => {
      const attached = await connectToMaboxExtension(true);
      if (cancelled || attached) return;
      try {
        const localEngine = await createMaboxWebWasmEngineFromAssets("/mabox");
        if (cancelled) {
          localEngine.dispose();
          return;
        }
        const fallback = createLocalFallbackMaboxSandboxBackend(localEngine);
        backendRef.current = fallback;
        setCapabilities(fallback.capabilities);
        setBooting(false);
        const cap = fallback.capabilities;
        appendTrace(
          "BOOT_WEB",
          `Mabox Extension not installed -> Static Web fallback ready (${Math.round(cap.wasmSizeBytes / 1024)} KiB Wasm + EROFS '${cap.erofsVolumeName}' in ${cap.bootMs} ms)`,
          "info",
        );
        await refreshSandboxViews("sb-main");
      } catch (error: unknown) {
        if (cancelled) return;
        setBooting(false);
        setBootError(String(error));
      }
    })();

    const unsubscribeReady = subscribeMaboxExtensionReady(() => {
      if (!cancelled && backendRef.current?.transport !== "mabox-extension") {
        void connectToMaboxExtension(true);
      }
    });

    const handleOnline = () => {
      if (!fsmRef.current.networkOnline) {
        applyFsm({ type: "go_online" });
        appendTrace("NETWORK", "Browser online event -> online", "ok");
      }
    };
    const handleOffline = () => {
      if (fsmRef.current.networkOnline) {
        applyFsm({ type: "go_offline" });
        appendTrace("NETWORK", "Browser offline event -> offline (local-first locked)", "warn");
      }
    };
    window.addEventListener("online", handleOnline);
    window.addEventListener("offline", handleOffline);

    return () => {
      cancelled = true;
      unsubscribeReady();
      clearTimers();
      clearLongJob();
      window.removeEventListener("online", handleOnline);
      window.removeEventListener("offline", handleOffline);
      backendRef.current?.dispose();
      backendRef.current = null;
    };
  }, [
    appendTrace,
    applyFsm,
    clearLongJob,
    clearTimers,
    connectToMaboxExtension,
    refreshSandboxViews,
  ]);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- loads live host MicroVMs from connected T3 Server when available
  useEffect(() => {
    const envId = primaryEnv?.environmentId;
    if (!envId) return;
    let cancelled = false;
    void runHostList({ environmentId: envId, input: {} }).then((res) => {
      if (!cancelled && res._tag === "Success") {
        setHostWorktrees(res.value.worktrees);
      }
    });
    return () => {
      cancelled = true;
    };
  }, [primaryEnv?.environmentId, runHostList]);

  const refreshHostWorktrees = async () => {
    const envId = primaryEnv?.environmentId;
    if (!envId || hostLoading) return;
    setHostLoading(true);
    const res = await runHostList({ environmentId: envId, input: {} });
    if (res._tag === "Success") setHostWorktrees(res.value.worktrees);
    setHostLoading(false);
  };

  const reconcileFromCloud = async (sandboxId: string, remoteTarBase64?: string) => {
    const backend = backendRef.current;
    if (!backend || fsmRef.current.phase !== "cloud_active") return;
    if (!fsmRef.current.networkOnline) {
      appendTrace("STALE_FENCE", "Offline while cloud_active; reconnect online to hydrate", "err");
      return;
    }
    const targetFence = fsmRef.current.activeFence;
    await backend.reconcileDiscardStale(sandboxId, targetFence, remoteTarBase64);
    applyFsm({ type: "reconnect_discard_stale" });
    appendTrace(
      "RECONCILE",
      `Unified STALE_FENCE Discard -> local_fence aligned to ${targetFence}`,
      "ok",
    );
    await refreshSandboxViews(sandboxId);
  };

  const escalateToCloud = async (reason: string, cmd: string) => {
    const backend = backendRef.current;
    if (!backend) return;
    if (!fsmRef.current.networkOnline) {
      appendTrace("OFFLINE_GUARD", `Blocked cloud escalation (${reason}); OPFS preserved`, "err");
      setExecOutput(
        gt`[OFFLINE_CLOUD_ESCALATION_FORBIDDEN] Device is offline. Cloud escalation refused; uncommitted OPFS edits remain intact.`,
      );
      return;
    }
    clearTimers();
    clearLongJob();
    const reqFence = fsmRef.current.localFence;
    if (!applyFsm({ type: "begin_cloud_escalation", reqFence })) return;

    const exported = await backend.exportUpperTar(activeSandboxId);
    const trimmedControlUrl = controlUrl.trim().replace(/\/$/, "");
    appendTrace(
      "ESCALATE",
      `Released OS keep-alive -> exported dormant_upper.tar (${exported.bytes} B, sha256=${exported.sha256.slice(0, 10)}) -> ${trimmedControlUrl ? `${trimmedControlUrl}/v1/edge-sandboxes/${activeSandboxId}/escalate` : "simulated mabox-control"}`,
      "warn",
    );

    try {
      let stdout = "cloud sandbox completed job (zero-credential env)";
      let exitCode = 0;
      let remoteTarBase64: string | undefined;

      if (trimmedControlUrl) {
        const escalateUrl = `${trimmedControlUrl}/v1/edge-sandboxes/${encodeURIComponent(activeSandboxId)}/escalate`;
        const requestBody = JSON.stringify({
          tenant: "t3-web",
          environment_id: primaryEnv?.environmentId ?? "t3-web-local",
          brain_id: "t3-web-brain",
          brain_epoch: 1,
          fence_token: reqFence,
          cmd,
          ...(exported.erofsBase64 ? { erofs_base64: exported.erofsBase64 } : {}),
          delta_tar_base64: exported.tarBase64,
        });
        const remote = await postCloudEscalation({
          escalateUrl,
          requestBody,
          useExtensionBrain: extensionState.connected,
        });
        stdout = remote.stdout;
        exitCode = remote.exitCode;
        remoteTarBase64 = remote.remoteTarBase64;
      } else {
        await new Promise((resolve) => setTimeout(resolve, 260));
      }

      if (fsmRef.current.phase !== "escalating") return;
      const doneState = applyFsm({ type: "complete_cloud_handoff", reqFence });
      if (!doneState) return;
      appendTrace(
        "CLOUD_OK",
        `CloudActive (fence ${reqFence} -> ${doneState.activeFence}, exit=${exitCode})`,
        "ok",
      );
      setExecOutput(
        [
          `[mabox Cloud Escalation · ${trimmedControlUrl ? "LIVE" : "LOCAL PREVIEW"}]`,
          `reason      : ${reason}`,
          `sandbox_id  : ${activeSandboxId}`,
          `fence_token : ${reqFence} -> ${doneState.activeFence}`,
          `delta_tar   : ${exported.bytes} B (sha256 ${exported.sha256.slice(0, 16)})`,
          `command     : ${cmd}`,
          `exit_code   : ${exitCode}`,
          `stdout      : ${stdout}`,
        ].join("\n"),
      );
      if (remoteTarBase64 && !doneState.appBackgrounded) {
        await reconcileFromCloud(activeSandboxId, remoteTarBase64);
      }
    } catch (error: unknown) {
      if (fsmRef.current.phase === "escalating") {
        applyFsm({ type: "abort_cloud_escalation" });
      }
      appendTrace("ABORT", `Escalation failed -> rolled back safely: ${String(error)}`, "err");
      setExecOutput(String(error));
    }
  };

  const handleKeepAliveExpiring = async () => {
    if (fsmRef.current.phase !== "local_bg_alive") return;
    clearTimers();
    if (fsmRef.current.bgKeepAlive === "active") {
      applyFsm({ type: "signal_keepalive_expiring" });
    }
    if (!fsmRef.current.networkOnline) {
      clearLongJob();
      applyFsm({ type: "suspend_offline_on_keepalive_expiry" });
      if (backendRef.current) await backendRef.current.exportUpperTar(activeSandboxId);
      appendTrace(
        "OFFLINE_SUSPEND",
        "Keep-alive expired offline -> released OS handle + persisted OPFS -> OfflineSuspended (0 cloud calls)",
        "warn",
      );
      setExecOutput(
        gt`OS background keep-alive expired while offline. Handle released and OPFS edits preserved locally without contacting cloud.`,
      );
      return;
    }
    await escalateToCloud("os_keepalive_expiring", activeCommandRef.current ?? "background-job");
  };

  const startKeepAliveCountdown = () => {
    clearTimers();
    let remaining = KEEPALIVE_WINDOW_SEC;
    setKeepAliveRemaining(remaining);
    keepAliveTimerRef.current = setInterval(() => {
      remaining -= 1;
      if (remaining <= 0) {
        void handleKeepAliveExpiring();
      } else {
        setKeepAliveRemaining(remaining);
      }
    }, 1_000);
  };

  const handleSelectFile = async (path: string) => {
    const backend = backendRef.current;
    if (!backend) return;
    const read = await backend.readText(activeSandboxId, path);
    activeFilePathRef.current = path;
    setActiveFilePath(path);
    setActiveFileLayer(read.layer);
    setEditorText(read.text);
    appendTrace("DORMANT", `fs/read ${path} (${read.layer}) in ${read.durationMs} ms`, "ok");
  };

  const handleSaveFile = async () => {
    const backend = backendRef.current;
    if (!backend || !activeFilePath) return;
    if (fsmRef.current.phase === "cloud_active") {
      await reconcileFromCloud(activeSandboxId);
      if (fsmRef.current.phase === "cloud_active") return;
    }
    if (!applyFsm({ type: "local_dormant_write" })) return;
    const res = await backend.writeText(activeSandboxId, activeFilePath, editorText);
    appendTrace(
      "DORMANT",
      `fs/write ${activeFilePath} -> OPFS (${res.opfsBytes} B tar, sha256=${res.sha256.slice(0, 10)}) in ${res.durationMs} ms`,
      "ok",
    );
    await refreshSandboxViews(activeSandboxId, activeFilePath);
  };

  const handleCreateFile = async () => {
    const backend = backendRef.current;
    if (!backend) return;
    if (fsmRef.current.phase === "cloud_active") {
      await reconcileFromCloud(activeSandboxId);
      if (fsmRef.current.phase === "cloud_active") return;
    }
    if (!applyFsm({ type: "local_dormant_write" })) return;
    const nextPath = `/local-note-${Date.now().toString(36).slice(-4)}.md`;
    await backend.writeText(
      activeSandboxId,
      nextPath,
      "# Mabox Local-First Note\nWritten in 0-VM Rust Wasm Dormant + OPFS.\n",
    );
    appendTrace("DORMANT", `Created ${nextPath} in OPFS upper`, "ok");
    await refreshSandboxViews(activeSandboxId, nextPath);
  };

  const handleForkSandbox = async () => {
    const backend = backendRef.current;
    if (!backend) return;
    const { sandbox, durationMs } = await backend.forkSandbox(activeSandboxId);
    setActiveSandboxId(sandbox.id);
    appendTrace(
      "COW_FORK",
      `O(1) CoW Fork ${activeSandboxId} -> ${sandbox.id} in ${durationMs} ms (shared EROFS, isolated OPFS)`,
      "ok",
    );
    await refreshSandboxViews(sandbox.id);
  };

  const handleGrep = async () => {
    const backend = backendRef.current;
    const q = grepQuery.trim();
    if (!backend || !q) {
      setGrepHits([]);
      return;
    }
    const { hits, durationMs } = await backend.grep(activeSandboxId, q);
    setGrepHits(hits);
    appendTrace("GREP", `Rust Wasm grep "${q}" -> ${hits.length} hits in ${durationMs} ms`, "ok");
  };

  const handleRunCommand = async (cmd: string, durationMs: number) => {
    const backend = backendRef.current;
    if (!backend) return;
    const cleanCmd = cmd.trim();
    if (!cleanCmd) return;

    if (fsmRef.current.phase === "cloud_active") {
      await reconcileFromCloud(activeSandboxId);
      if (fsmRef.current.phase === "cloud_active") return;
    }
    if (fsmRef.current.phase === "offline_suspended") {
      applyFsm({ type: "resume_from_offline_suspended" });
    }

    activeCommandRef.current = cleanCmd;
    const route = evaluateMaboxWebExecutionRoute({
      networkOnline: fsmRef.current.networkOnline,
      needsPosixExec: true,
      localUnkernelReady: unkernelEnabled,
      requiresNativeCloudCompute: forceCloudCompute,
      appBackgrounded: fsmRef.current.appBackgrounded,
      bgKeepAliveExpiring: fsmRef.current.bgKeepAlive === "expiring",
      watermarkExceeded: fsmRef.current.watermarkExceeded,
    });

    if (!fsmRef.current.networkOnline && !unkernelEnabled) {
      appendTrace("OFFLINE_GUARD", "Offline without local Unkernel -> fail closed", "err");
      setExecOutput(
        gt`[OFFLINE_REQUIRES_LOCAL_UNKERNEL] Device is offline and local Unkernel is disabled. Dormant OPFS file operations remain available.`,
      );
      return;
    }

    if (route === "escalate_mabox_cloud_compute" && fsmRef.current.networkOnline) {
      if (fsmRef.current.phase === "local_dormant") {
        applyFsm({ type: "start_local_unkernel_job" });
      }
      if (!fsmRef.current.watermarkExceeded) {
        applyFsm({ type: "hit_local_watermark" });
      }
      await escalateToCloud(
        forceCloudCompute ? "requires_native_cloud_compute" : "local_unkernel_disabled",
        cleanCmd,
      );
      return;
    }

    if (fsmRef.current.phase === "local_dormant") {
      if (!applyFsm({ type: "start_local_unkernel_job" })) return;
    }
    appendTrace("UNKERNEL", `Started local WebView/Browser Unkernel job: ${cleanCmd}`, "ok");
    setExecOutput(
      durationMs > 500
        ? gt`Running locally in Unkernel: ${{ cmd: cleanCmd }}\nClick "Simulate Lock" while running to test native OS keep-alive and automatic cloud failover on expiry.`
        : gt`Running locally in Unkernel: ${{ cmd: cleanCmd }}`,
    );

    clearLongJob();
    longJobTimerRef.current = setTimeout(() => {
      longJobTimerRef.current = null;
      if (fsmRef.current.phase !== "local_unkernel" && fsmRef.current.phase !== "local_bg_alive") {
        return;
      }
      const hadKeepAlive = fsmRef.current.bgKeepAlive !== "none";
      clearTimers();
      applyFsm({ type: "finish_local_job" });
      appendTrace(
        "LOCAL_DONE",
        `Local Unkernel job finished (0 cloud cost${hadKeepAlive ? ", released keep-alive" : ""})`,
        "ok",
      );
      setExecOutput(`$ ${cleanCmd}\n42\n[exit 0 · local-unkernel-wasm · $0 server cost]`);
    }, durationMs);
  };

  const handleToggleNetwork = async () => {
    if (fsmRef.current.networkOnline) {
      applyFsm({ type: "go_offline" });
      appendTrace("NETWORK", "Switched offline -> cloud escalation blocked", "warn");
    } else {
      applyFsm({ type: "go_online" });
      appendTrace("NETWORK", "Switched online", "ok");
      if (fsmRef.current.phase === "cloud_active" && !fsmRef.current.appBackgrounded) {
        await reconcileFromCloud(activeSandboxId);
      }
    }
  };

  const handleToggleBackground = async () => {
    if (!fsmRef.current.appBackgrounded) {
      if (fsmRef.current.phase === "local_unkernel" && fsmRef.current.activeJob) {
        if (applyFsm({ type: "enter_background_with_job", reqFence: fsmRef.current.localFence })) {
          startKeepAliveCountdown();
          appendTrace(
            "KEEPALIVE",
            "Locked with active job -> acquired iOS BGContinuedProcessingTask / Android ForegroundService (stays local first)",
            "warn",
          );
        }
      } else if (fsmRef.current.phase === "local_dormant") {
        applyFsm({ type: "enter_background_idle" });
        appendTrace("BG_IDLE", "Locked while idle -> 0 keep-alive handles, 0 cloud cost", "ok");
      }
      return;
    }

    if (fsmRef.current.phase === "local_bg_alive") {
      clearTimers();
      applyFsm({ type: "return_foreground_from_bg_alive" });
      appendTrace(
        "FG_RETURN",
        "Unlocked before expiry -> released keep-alive handle immediately (0 cloud calls)",
        "ok",
      );
    } else if (fsmRef.current.phase === "offline_suspended") {
      applyFsm({ type: "resume_from_offline_suspended" });
      appendTrace(
        "RESUME",
        "Unlocked -> resumed LocalDormant with offline OPFS edits intact",
        "ok",
      );
    } else if (fsmRef.current.phase === "cloud_active") {
      await reconcileFromCloud(activeSandboxId);
    } else if (fsmRef.current.phase === "local_dormant") {
      applyFsm({ type: "return_foreground_idle" });
      appendTrace("FG_RETURN", "Unlocked -> LocalDormant", "ok");
    }
  };

  const handleTriggerWatermark = async () => {
    if (fsmRef.current.phase === "local_dormant") {
      applyFsm({ type: "start_local_unkernel_job" });
    }
    if (
      (fsmRef.current.phase === "local_unkernel" || fsmRef.current.phase === "local_bg_alive") &&
      !fsmRef.current.watermarkExceeded
    ) {
      applyFsm({ type: "hit_local_watermark" });
    }
    if (!fsmRef.current.networkOnline) {
      appendTrace("WATERMARK", "70% watermark hit while offline -> staying local", "warn");
      return;
    }
    await escalateToCloud("watermark_70pct_memory_breach", activeCommandRef.current ?? cmdText);
  };

  const activeSandboxSummary = sandboxes.find((s) => s.id === activeSandboxId) ?? null;

  return (
    <SidebarInset className="flex h-dvh min-h-0 flex-col overflow-hidden">
      <WorkspacePageHeader electron={isElectron}>
        <div className="flex min-w-0 flex-1 items-center justify-between gap-3">
          <WorkspaceBreadcrumb ariaLabel={gt`Mabox Sandboxes`}>
            <WorkspaceBreadcrumbText>
              <span className="inline-flex items-center gap-1.5">
                <BoxIcon className="size-3.5" />
                <T>Mabox Sandboxes</T>
              </span>
            </WorkspaceBreadcrumbText>
          </WorkspaceBreadcrumb>
          <div className="flex flex-wrap items-center gap-1.5">
            {capabilities ? (
              <>
                <Badge variant={extensionState.connected ? "success" : "outline"} size="sm">
                  <PlugIcon className="size-3" />
                  {extensionState.connected ? (
                    <T>Mabox Extension · Brain + OPFS Hand</T>
                  ) : (
                    <T>Local Static · OPFS</T>
                  )}
                </Badge>
                {!extensionState.connected ? (
                  <Button
                    type="button"
                    size="xs"
                    variant="outline"
                    disabled={connectingExtension}
                    onClick={() => void connectToMaboxExtension(false)}
                  >
                    <RefreshCwIcon
                      className={connectingExtension ? "size-3 animate-spin" : "size-3"}
                    />
                    <T>Connect extension</T>
                  </Button>
                ) : null}
                <Badge variant="outline" size="sm">
                  <ZapIcon className="size-3 text-success" />
                  <span className="font-mono">
                    <T>
                      Rust Wasm <Var>{Math.round(capabilities.wasmSizeBytes / 1024)}</Var> KiB ·{" "}
                      <Var>{capabilities.bootMs}</Var> ms
                    </T>
                  </span>
                </Badge>
                <Badge variant={capabilities.jspiSupported ? "success" : "outline"} size="sm">
                  <T>
                    JSPI: <Var>{capabilities.jspiSupported ? gt`On` : gt`Off`}</Var>
                  </T>
                </Badge>
                <Badge variant={capabilities.opfsSupported ? "success" : "outline"} size="sm">
                  <T>
                    OPFS: <Var>{capabilities.opfsSupported ? gt`Mounted` : gt`Memory`}</Var>
                  </T>
                </Badge>
              </>
            ) : booting ? (
              <Badge variant="outline" size="sm">
                <Spinner className="size-3" />
                <T>Connecting Mabox runtime…</T>
              </Badge>
            ) : null}
          </div>
        </div>
      </WorkspacePageHeader>

      <div className="flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto px-4 pb-4 pt-2">
        {bootError ? (
          <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs text-destructive">
            {bootError}
          </div>
        ) : null}

        {/* Local-first FSM status & hardware/network simulation bar */}
        <section className="rounded-lg border border-border/70 bg-card/60 p-3.5">
          <div className="flex flex-wrap items-center justify-between gap-2">
            <div className="flex flex-wrap items-center gap-1.5">
              <Badge variant={phaseBadgeVariant(fsm.phase)} size="sm">
                <ShieldCheckIcon className="size-3" />
                <span className="font-mono">{fsm.phase}</span>
              </Badge>
              <Badge variant={fsm.networkOnline ? "success" : "error"} size="sm">
                {fsm.networkOnline ? (
                  <WifiIcon className="size-3" />
                ) : (
                  <WifiOffIcon className="size-3" />
                )}
                {fsm.networkOnline ? <T>Online</T> : <T>Offline</T>}
              </Badge>
              <Badge variant={fsm.bgKeepAlive === "none" ? "outline" : "warning"} size="sm">
                <TimerIcon className="size-3" />
                <T>
                  KeepAlive: <Var>{fsm.bgKeepAlive}</Var>
                </T>
              </Badge>
              <Badge variant="outline" size="sm">
                <span className="font-mono">
                  <T>
                    fence <Var>{fsm.localFence}</Var>/<Var>{fsm.activeFence}</Var>
                  </T>
                </span>
              </Badge>
              <Badge variant={fsm.localDirty ? "warning" : "outline"} size="sm">
                {fsm.localDirty ? <T>OPFS dirty</T> : <T>Clean</T>}
              </Badge>
            </div>
            <div className="flex flex-wrap items-center gap-2">
              <Input
                value={controlUrl}
                onChange={(event) => setControlUrl(event.target.value)}
                placeholder={gt`Optional mabox-control URL (blank = local preview)`}
                className="h-7 w-64"
              />
            </div>
          </div>

          <div className="mt-3 flex flex-wrap items-center gap-1.5 border-t border-border/60 pt-3">
            <Button
              type="button"
              size="xs"
              variant="outline"
              onClick={() => void handleToggleNetwork()}
            >
              {fsm.networkOnline ? (
                <WifiOffIcon className="size-3" />
              ) : (
                <WifiIcon className="size-3" />
              )}
              {fsm.networkOnline ? <T>Go offline</T> : <T>Go online</T>}
            </Button>
            <Button
              type="button"
              size="xs"
              variant="outline"
              onClick={() => void handleToggleBackground()}
            >
              {fsm.appBackgrounded ? (
                <UnlockIcon className="size-3" />
              ) : (
                <LockIcon className="size-3" />
              )}
              {fsm.appBackgrounded ? <T>Unlock foreground</T> : <T>Simulate lock</T>}
            </Button>
            <Button
              type="button"
              size="xs"
              variant="outline"
              disabled={fsm.phase !== "local_bg_alive"}
              onClick={() => void handleKeepAliveExpiring()}
            >
              <TimerIcon className="size-3" />
              <T>Trigger OS expiry</T>
            </Button>
            <Button
              type="button"
              size="xs"
              variant="outline"
              onClick={() => setUnkernelEnabled((prev) => !prev)}
            >
              <CpuIcon className="size-3" />
              {unkernelEnabled ? <T>Local Unkernel: On</T> : <T>Local Unkernel: Off</T>}
            </Button>
            <Button
              type="button"
              size="xs"
              variant="outline"
              onClick={() => void handleTriggerWatermark()}
            >
              <CloudUploadIcon className="size-3" />
              <T>Trigger 70% watermark</T>
            </Button>
            <Button type="button" size="xs" onClick={() => void handleForkSandbox()}>
              <GitForkIcon className="size-3" />
              <T>O(1) CoW Fork</T>
            </Button>
          </div>

          {fsm.phase === "local_bg_alive" ? (
            <div className="mt-3 rounded-md border border-warning/40 bg-warning/10 p-2.5 text-xs">
              <div className="flex items-center justify-between gap-2 font-medium text-warning">
                <T>
                  OS Keep-Alive active (iOS BGContinuedProcessingTask / Android ForegroundService)
                </T>
                <span className="font-mono">
                  <Var>{keepAliveRemaining}</Var>s
                </span>
              </div>
              <div className="mt-1.5 h-1.5 w-full overflow-hidden rounded-full bg-muted">
                <div
                  className="h-full bg-warning transition-all duration-300"
                  style={{
                    width: `${((KEEPALIVE_WINDOW_SEC - keepAliveRemaining) / KEEPALIVE_WINDOW_SEC) * 100}%`,
                  }}
                />
              </div>
            </div>
          ) : null}
        </section>

        {/* Main 2-column workspace */}
        <div className="grid min-h-0 flex-1 gap-3 lg:grid-cols-[270px_minmax(0,1fr)]">
          {/* Left column: Fork tree + EROFS/OPFS file explorer + Host MicroVMs */}
          <div className="flex min-h-0 flex-col gap-3">
            <section className="rounded-lg border border-border/70 bg-card/60 p-3">
              <div className="mb-2 flex items-center justify-between">
                <span className="text-2xs font-semibold uppercase tracking-wide text-muted-foreground">
                  <T>Browser Sandbox Tree</T>
                </span>
                <span className="font-mono text-2xs text-muted-foreground">
                  <T>
                    <Var>{activeSandboxSummary ? activeSandboxSummary.opfsBytes : 0}</Var> B tar
                  </T>
                </span>
              </div>
              <div className="space-y-1">
                {sandboxes.map((sb) => (
                  <button
                    key={sb.id}
                    type="button"
                    onClick={() => {
                      setActiveSandboxId(sb.id);
                      void refreshSandboxViews(sb.id);
                    }}
                    className={cn(
                      "flex w-full items-center justify-between gap-2 rounded-md border px-2.5 py-1.5 text-left text-xs transition-colors",
                      sb.id === activeSandboxId
                        ? "border-primary/50 bg-primary/10 text-foreground"
                        : "border-transparent hover:bg-muted/50 text-muted-foreground",
                    )}
                  >
                    <span className="truncate font-mono">{sb.parentId ? `↳ ${sb.id}` : sb.id}</span>
                    <Badge variant={sb.modifiedCount > 0 ? "warning" : "outline"} size="sm">
                      {sb.modifiedCount > 0 ? (
                        <T>
                          <Var>{sb.modifiedCount}</Var> edited
                        </T>
                      ) : (
                        <T>base</T>
                      )}
                    </Badge>
                  </button>
                ))}
              </div>
            </section>

            <section className="flex min-h-0 flex-1 flex-col rounded-lg border border-border/70 bg-card/60 p-3">
              <div className="mb-2 flex items-center justify-between">
                <span className="text-2xs font-semibold uppercase tracking-wide text-muted-foreground">
                  <T>Zero-FUSE Tree (EROFS + OPFS)</T>
                </span>
                <Button
                  type="button"
                  size="xs"
                  variant="ghost"
                  onClick={() => void handleCreateFile()}
                >
                  <FilePlus2Icon className="size-3" />
                  <T>New</T>
                </Button>
              </div>
              <ScrollArea className="max-h-48">
                <div className="space-y-0.5 pr-1">
                  {files.map((node) => (
                    <button
                      key={node.path}
                      type="button"
                      onClick={() => void handleSelectFile(node.path)}
                      className={cn(
                        "flex w-full items-center justify-between gap-2 rounded-md px-2 py-1 text-left text-xs transition-colors",
                        node.path === activeFilePath
                          ? "bg-accent text-accent-foreground"
                          : "text-muted-foreground hover:bg-muted/50 hover:text-foreground",
                      )}
                    >
                      <span className="inline-flex min-w-0 items-center gap-1.5 font-mono">
                        <FileCode2Icon className="size-3 shrink-0" />
                        <span className="truncate">{node.path}</span>
                      </span>
                      <Badge
                        variant={node.layer === "opfs-upper" ? "warning" : "outline"}
                        size="sm"
                      >
                        {node.layer === "opfs-upper" ? "OPFS" : "EROFS"}
                      </Badge>
                    </button>
                  ))}
                </div>
              </ScrollArea>

              <div className="mt-3 border-t border-border/60 pt-3">
                <div className="flex items-center gap-1.5">
                  <Input
                    value={grepQuery}
                    onChange={(event) => setGrepQuery(event.target.value)}
                    onKeyDown={(event) => {
                      if (event.key === "Enter") void handleGrep();
                    }}
                    placeholder={gt`0-VM Rust Wasm grep…`}
                    className="h-7"
                  />
                  <Button
                    type="button"
                    size="xs"
                    variant="outline"
                    onClick={() => void handleGrep()}
                  >
                    <SearchIcon className="size-3" />
                  </Button>
                </div>
                {grepHits.length > 0 ? (
                  <div className="mt-2 max-h-28 space-y-1 overflow-y-auto font-mono text-2xs">
                    {grepHits.slice(0, 8).map((hit) => (
                      <button
                        key={`${hit.path}:${hit.lineNumber}:${hit.line}`}
                        type="button"
                        onClick={() => void handleSelectFile(hit.path)}
                        className="block w-full truncate rounded bg-muted/50 px-2 py-1 text-left text-foreground hover:bg-muted"
                      >
                        {hit.path}:{hit.lineNumber} {hit.line.trim()}
                      </button>
                    ))}
                  </div>
                ) : null}
              </div>

              {primaryEnv ? (
                <div className="mt-3 border-t border-border/60 pt-3">
                  <div className="mb-1.5 flex items-center justify-between">
                    <span className="inline-flex items-center gap-1 text-2xs font-semibold uppercase tracking-wide text-muted-foreground">
                      <HardDriveIcon className="size-3" />
                      <T>Host MicroVMs</T>
                    </span>
                    <Button
                      type="button"
                      size="xs"
                      variant="ghost"
                      disabled={hostLoading}
                      onClick={() => void refreshHostWorktrees()}
                    >
                      <RefreshCwIcon className={hostLoading ? "size-3 animate-spin" : "size-3"} />
                    </Button>
                  </div>
                  {hostWorktrees.length === 0 ? (
                    <p className="text-2xs text-muted-foreground">
                      <T>No active host microVMs.</T>
                    </p>
                  ) : (
                    <div className="space-y-1">
                      {hostWorktrees.map((wt) => (
                        <div
                          key={`${wt.repoRoot}:${wt.name}`}
                          className="flex items-center justify-between rounded bg-muted/40 px-2 py-1 text-2xs"
                        >
                          <span className="truncate font-mono text-foreground">{wt.name}</span>
                          <Badge variant="outline" size="sm">
                            {wt.state}
                          </Badge>
                        </div>
                      ))}
                    </div>
                  )}
                </div>
              ) : null}
            </section>
          </div>

          {/* Right column: Live Dormant editor + local-first command runner + audit trace */}
          <div className="flex min-h-0 flex-col gap-3">
            <section className="rounded-lg border border-border/70 bg-card/60 p-3.5">
              <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
                <div className="flex items-center gap-2">
                  <span className="font-mono text-xs font-medium text-foreground">
                    {activeFilePath || "/"}
                  </span>
                  <Badge
                    variant={activeFileLayer === "opfs-upper" ? "warning" : "outline"}
                    size="sm"
                  >
                    {activeFileLayer}
                  </Badge>
                </div>
                <Button type="button" size="xs" onClick={() => void handleSaveFile()}>
                  <SaveIcon className="size-3" />
                  <T>Save to OPFS (Dormant)</T>
                </Button>
              </div>
              <textarea
                value={editorText}
                onChange={(event) => setEditorText(event.target.value)}
                spellCheck={false}
                className="min-h-36 w-full resize-y rounded-md border border-border/70 bg-background/80 p-2.5 font-mono text-xs text-foreground outline-none focus:border-ring"
              />
            </section>

            <section className="rounded-lg border border-border/70 bg-card/60 p-3.5">
              <div className="mb-2 flex flex-wrap items-center justify-between gap-2">
                <span className="text-2xs font-semibold uppercase tracking-wide text-muted-foreground">
                  <T>Local-First Command Execution</T>
                </span>
                <label className="inline-flex items-center gap-2 text-xs text-muted-foreground">
                  <Switch
                    checked={forceCloudCompute}
                    onCheckedChange={(checked) => setForceCloudCompute(Boolean(checked))}
                    aria-label={gt`Require native cloud compute`}
                  />
                  <T>Require native cloud compute</T>
                </label>
              </div>
              <div className="flex flex-wrap items-center gap-2">
                <Input
                  value={cmdText}
                  onChange={(event) => setCmdText(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key === "Enter") void handleRunCommand(cmdText, 240);
                  }}
                  className="h-8 flex-1"
                />
                <Button type="button" size="xs" onClick={() => void handleRunCommand(cmdText, 240)}>
                  <PlayIcon className="size-3" />
                  <T>Run</T>
                </Button>
                <Button
                  type="button"
                  size="xs"
                  variant="outline"
                  onClick={() => {
                    const slowCmd = "pytest tests/ --workers=2";
                    setCmdText(slowCmd);
                    void handleRunCommand(slowCmd, 8_000);
                  }}
                >
                  <TimerIcon className="size-3" />
                  <T>Run 8s job</T>
                </Button>
              </div>
              <pre className="mt-2.5 max-h-40 overflow-auto rounded-md border border-border/60 bg-background/70 p-2.5 font-mono text-2xs whitespace-pre-wrap text-foreground">
                {execOutput}
              </pre>
            </section>

            <section className="rounded-lg border border-border/70 bg-card/60 p-3.5">
              <div className="mb-2 flex items-center justify-between">
                <span className="text-2xs font-semibold uppercase tracking-wide text-muted-foreground">
                  <T>ILVM-Verified FSM &amp; Tar Audit Log</T>
                </span>
                <span className="font-mono text-2xs text-muted-foreground">
                  sha256: {activeSandboxSummary?.lastSha256.slice(0, 16) ?? "-"}
                </span>
              </div>
              <div className="max-h-36 space-y-1 overflow-y-auto font-mono text-2xs">
                {traces.map((entry) => (
                  <div
                    key={entry.id}
                    className="flex gap-2 rounded bg-background/60 px-2 py-1 text-foreground"
                  >
                    <span className="shrink-0 text-muted-foreground">{entry.time}</span>
                    <span
                      className={cn(
                        "shrink-0 font-semibold",
                        entry.tone === "ok" && "text-success",
                        entry.tone === "warn" && "text-warning",
                        entry.tone === "err" && "text-destructive",
                        entry.tone === "info" && "text-info",
                      )}
                    >
                      [{entry.tag}]
                    </span>
                    <span className="min-w-0 break-all">{entry.detail}</span>
                  </div>
                ))}
              </div>
            </section>
          </div>
        </div>
      </div>
    </SidebarInset>
  );
}
