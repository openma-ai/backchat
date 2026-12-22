import type {
  EnvironmentId,
  MaboxGuestAgentKindSchema,
  MaboxStatusResult,
  MaboxWorktreeInfo,
} from "@t3tools/contracts";
import { thrownErrorMessage } from "@t3tools/client-runtime/errors";
import { squashAtomCommandFailure } from "@t3tools/client-runtime/state/runtime";
import { useNavigate } from "@tanstack/react-router";
import { msg, T, useGT, useMessages, Var } from "gt-react";
import {
  BoxIcon,
  CheckCircle2Icon,
  DownloadIcon,
  RefreshCwIcon,
  Trash2Icon,
  TriangleAlertIcon,
} from "lucide-react";
import { useEffect, useState } from "react";

import { maboxEnvironment } from "../../state/mabox";
import { usePrimaryEnvironment } from "../../state/environments";
import { useAtomCommand } from "../../state/use-atom-command";
import { Badge } from "../ui/badge";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Spinner } from "../ui/spinner";
import { Switch } from "../ui/switch";
import { stackedThreadToast, toastManager } from "../ui/toast";
import { SettingsRow, SettingsSection } from "./settingsLayout";
import { useSettingsScope } from "./SettingsScopeContext";
import { useScopedSettings, useUpdateScopedSettings } from "./useScopedSettings";

const AGENT_LABELS: Readonly<Record<MaboxGuestAgentKindSchema, string>> = {
  antigravity: "Antigravity",
  pi: "Pi",
  droid: "Factory Droid",
  claude: "Claude Code",
  codex: "Codex",
};

function driverKindToMaboxAgentKind(
  driverKind: string | null | undefined,
): MaboxGuestAgentKindSchema | null {
  switch (driverKind) {
    case "antigravity":
      return "antigravity";
    case "pi":
      return "pi";
    case "acpRegistry":
      return "droid";
    case "claudeAgent":
    case "claude":
      return "claude";
    case "codex":
      return "codex";
    default:
      return null;
  }
}

export function MaboxHarnessRuntimeRow({
  environmentId,
  driverKind,
  readOnly = false,
}: {
  readonly environmentId: EnvironmentId;
  readonly driverKind: string;
  readonly readOnly?: boolean;
}) {
  const gt = useGT();
  const m = useMessages();
  const agentKind = driverKindToMaboxAgentKind(driverKind);
  const [installed, setInstalled] = useState<boolean | null>(null);
  const [hostPath, setHostPath] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const runStatus = useAtomCommand(maboxEnvironment.status, { reportFailure: false });
  const runProvision = useAtomCommand(maboxEnvironment.provisionAgent, { reportFailure: false });

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- loads Mabox guest runtime installation status for the open provider editor
  useEffect(() => {
    if (!agentKind) return;
    let cancelled = false;
    void runStatus({ environmentId, input: {} }).then((result) => {
      if (cancelled || result._tag !== "Success") return;
      const entry = result.value.guestAgents?.find((item) => item.kind === agentKind);
      if (entry) {
        setInstalled(entry.installed);
        setHostPath(entry.hostPath);
      }
    });
    return () => {
      cancelled = true;
    };
  }, [agentKind, environmentId, runStatus]);

  if (!agentKind) return null;

  const handleProvision = async (force: boolean) => {
    if (busy || readOnly) return;
    setBusy(true);
    const result = await runProvision({
      environmentId,
      input: { kind: agentKind, force },
    });
    if (result._tag === "Success") {
      setInstalled(result.value.installed);
      setHostPath(result.value.hostPath);
      toastManager.add(
        stackedThreadToast({
          type: "success",
          title: gt`MicroVM runtime installed`,
          description: gt`${{ agent: AGENT_LABELS[agentKind] }} is ready to run inside Mabox microVMs.`,
        }),
      );
    } else if (result._tag === "Failure") {
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: gt`Failed to install MicroVM runtime`,
          description:
            thrownErrorMessage(squashAtomCommandFailure(result), m) ?? m(msg("An error occurred.")),
        }),
      );
    }
    setBusy(false);
  };

  return (
    <SettingsRow
      title={gt`Mabox MicroVM runtime`}
      description={
        installed === true
          ? hostPath
            ? gt`Linux arm64 runtime staged for in-VM isolation (${{ path: hostPath }}).`
            : gt`Linux arm64 runtime staged for in-VM isolation.`
          : gt`Install the Linux arm64 runtime so this harness runs isolated inside Mabox microVMs.`
      }
      control={
        <div className="flex items-center gap-2">
          {installed === true ? (
            <Badge variant="success" size="sm">
              <CheckCircle2Icon className="size-3" />
              <T>In-VM ready</T>
            </Badge>
          ) : null}
          {!readOnly ? (
            <Button
              type="button"
              size="xs"
              variant={installed ? "outline" : "default"}
              disabled={busy}
              onClick={() => void handleProvision(installed === true)}
            >
              {busy ? <Spinner className="size-3" /> : <DownloadIcon className="size-3" />}
              {installed ? <T>Reinstall</T> : <T>Install in MicroVM</T>}
            </Button>
          ) : null}
        </div>
      }
    />
  );
}

export function MaboxSandboxSection() {
  const gt = useGT();
  const m = useMessages();
  const navigate = useNavigate();
  const { scope } = useSettingsScope();
  const primaryEnvironment = usePrimaryEnvironment();
  const settings = useScopedSettings();
  const updateSettings = useUpdateScopedSettings();

  const environmentId =
    scope.kind === "environment"
      ? scope.environmentId
      : (primaryEnvironment?.environmentId ?? null);

  const [status, setStatus] = useState<MaboxStatusResult | null>(null);
  const [worktrees, setWorktrees] = useState<ReadonlyArray<MaboxWorktreeInfo>>([]);
  const [loading, setLoading] = useState(false);
  const [artifactsUrl, setArtifactsUrl] = useState("");
  const [initBusy, setInitBusy] = useState(false);
  const [provisioningAgent, setProvisioningAgent] = useState<MaboxGuestAgentKindSchema | null>(
    null,
  );
  const [removingKey, setRemovingKey] = useState<string | null>(null);

  const runStatus = useAtomCommand(maboxEnvironment.status, { reportFailure: false });
  const runInit = useAtomCommand(maboxEnvironment.init, { reportFailure: false });
  const runList = useAtomCommand(maboxEnvironment.list, { reportFailure: false });
  const runRemove = useAtomCommand(maboxEnvironment.remove, { reportFailure: false });
  const runProvision = useAtomCommand(maboxEnvironment.provisionAgent, { reportFailure: false });

  const refreshAll = async (targetEnvId: EnvironmentId) => {
    setLoading(true);
    const [statusRes, listRes] = await Promise.all([
      runStatus({ environmentId: targetEnvId, input: {} }),
      runList({ environmentId: targetEnvId, input: {} }),
    ]);
    if (statusRes._tag === "Success") {
      setStatus(statusRes.value);
    }
    if (listRes._tag === "Success") {
      setWorktrees(listRes.value.worktrees);
    }
    setLoading(false);
  };

  const isInitRunning = status?.initState === "running";

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- fetches Mabox doctor status and active microVM list when the Sandbox settings section mounts
  useEffect(() => {
    if (!environmentId) return;
    let cancelled = false;
    void Promise.all([
      runStatus({ environmentId, input: {} }),
      runList({ environmentId, input: {} }),
    ]).then(([statusRes, listRes]) => {
      if (cancelled) return;
      if (statusRes._tag === "Success") {
        setStatus(statusRes.value);
      }
      if (listRes._tag === "Success") {
        setWorktrees(listRes.value.worktrees);
      }
    });
    return () => {
      cancelled = true;
    };
  }, [environmentId, runList, runStatus]);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- refreshes Mabox readiness while background VM artifact initialization is running
  useEffect(() => {
    if (!environmentId || !isInitRunning) return;
    let cancelled = false;
    const timer = setInterval(() => {
      void runStatus({ environmentId, input: {} }).then((result) => {
        if (!cancelled && result._tag === "Success") {
          setStatus(result.value);
        }
      });
    }, 2_000);
    return () => {
      cancelled = true;
      clearInterval(timer);
    };
  }, [environmentId, isInitRunning, runStatus]);

  if (!environmentId) return null;

  const handleInit = async (force: boolean) => {
    if (initBusy) return;
    setInitBusy(true);
    const trimmedUrl = artifactsUrl.trim();
    const result = await runInit({
      environmentId,
      input: {
        ...(trimmedUrl ? { url: trimmedUrl } : {}),
        force,
      },
    });
    if (result._tag === "Success") {
      setStatus(result.value);
      toastManager.add(
        stackedThreadToast({
          type: "success",
          title: gt`Mabox microVM artifacts ready`,
        }),
      );
    } else if (result._tag === "Failure") {
      const refreshed = await runStatus({ environmentId, input: {} });
      if (refreshed._tag === "Success") {
        setStatus(refreshed.value);
      }
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: gt`Mabox initialization failed`,
          description:
            thrownErrorMessage(squashAtomCommandFailure(result), m) ?? m(msg("An error occurred.")),
        }),
      );
    }
    setInitBusy(false);
  };

  const handleProvisionAgent = async (kind: MaboxGuestAgentKindSchema, force: boolean) => {
    if (provisioningAgent !== null) return;
    setProvisioningAgent(kind);
    const result = await runProvision({
      environmentId,
      input: { kind, force },
    });
    if (result._tag === "Success") {
      toastManager.add(
        stackedThreadToast({
          type: "success",
          title: gt`MicroVM runtime ready`,
          description: gt`${{ agent: AGENT_LABELS[kind] }} staged inside Mabox.`,
        }),
      );
      await refreshAll(environmentId);
    } else if (result._tag === "Failure") {
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: gt`Failed to stage MicroVM runtime`,
          description:
            thrownErrorMessage(squashAtomCommandFailure(result), m) ?? m(msg("An error occurred.")),
        }),
      );
    }
    setProvisioningAgent(null);
  };

  const handleRemoveWorktree = async (wt: MaboxWorktreeInfo) => {
    const key = `${wt.repoRoot}:${wt.name}`;
    if (removingKey !== null) return;
    setRemovingKey(key);
    const result = await runRemove({
      environmentId,
      input: { repoRoot: wt.repoRoot, worktreeName: wt.name, force: true },
    });
    if (result._tag === "Success") {
      toastManager.add(
        stackedThreadToast({
          type: "success",
          title: gt`Removed Mabox microVM`,
          description: wt.name,
        }),
      );
      await refreshAll(environmentId);
    } else if (result._tag === "Failure") {
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: gt`Failed to remove microVM`,
          description:
            thrownErrorMessage(squashAtomCommandFailure(result), m) ?? m(msg("An error occurred.")),
        }),
      );
    }
    setRemovingKey(null);
  };

  const isMaboxDefault = settings.defaultThreadEnvMode === "mabox";

  return (
    <SettingsSection
      id="mabox-sandbox"
      title={gt`Mabox MicroVM Sandbox`}
      icon={<BoxIcon className="size-4" />}
      headerAction={
        <div className="flex items-center gap-1.5">
          <Button
            type="button"
            size="xs"
            variant="outline"
            onClick={() => void navigate({ to: "/sandboxes" })}
          >
            <BoxIcon className="size-3.5" />
            <T>Open workbench</T>
          </Button>
          <Button
            type="button"
            size="xs"
            variant="ghost"
            disabled={loading}
            onClick={() => void refreshAll(environmentId)}
          >
            <RefreshCwIcon className={loading ? "size-3.5 animate-spin" : "size-3.5"} />
            <T>Refresh</T>
          </Button>
        </div>
      }
    >
      <SettingsRow
        title={gt`Default new threads to Mabox VM`}
        description={gt`Start every new thread in its own hardware-isolated Linux microVM instead of a host worktree.`}
        control={
          <Switch
            checked={isMaboxDefault}
            onCheckedChange={(checked) =>
              void updateSettings({
                defaultThreadEnvMode: checked ? "mabox" : "worktree",
              })
            }
            aria-label={gt`Default new threads to Mabox VM`}
          />
        }
      />

      <SettingsRow
        title={gt`Runtime & VM artifacts`}
        description={
          status === null
            ? gt`Checking Mabox runtime diagnostics…`
            : status.artifactsReady
              ? gt`Backend: ${{ backend: status.runtimeBackend ?? "local" }} · Daemon: ${{ daemon: status.daemonHealthy ? "running" : "on-demand" }}`
              : (status.initDetail ??
                status.detail ??
                gt`Linux kernel and rootfs artifacts are not initialized yet.`)
        }
        control={
          <div className="flex items-center gap-2">
            {status?.artifactsReady ? (
              <Badge variant="success" size="sm">
                <CheckCircle2Icon className="size-3" />
                <T>Ready</T>
              </Badge>
            ) : status ? (
              <Badge variant="warning" size="sm">
                <TriangleAlertIcon className="size-3" />
                <T>Setup needed</T>
              </Badge>
            ) : null}
            <Button
              type="button"
              size="xs"
              variant={status?.artifactsReady ? "outline" : "default"}
              disabled={initBusy || status?.initState === "running"}
              onClick={() => void handleInit(status?.artifactsReady === true)}
            >
              {initBusy || status?.initState === "running" ? (
                <Spinner className="size-3" />
              ) : (
                <DownloadIcon className="size-3" />
              )}
              {status?.artifactsReady ? <T>Refresh VM</T> : <T>Initialize VM</T>}
            </Button>
          </div>
        }
      />

      {status && !status.artifactsReady ? (
        <div className="border-t border-border/60 bg-muted/20 px-4 py-3">
          <div className="flex flex-col gap-2 sm:flex-row sm:items-center">
            <Input
              value={artifactsUrl}
              onChange={(event) => setArtifactsUrl(event.target.value)}
              placeholder={gt`Optional prebuilt guest-artifacts .tar.gz URL`}
              className="flex-1"
            />
            <Button
              type="button"
              size="xs"
              disabled={initBusy}
              onClick={() => void handleInit(false)}
            >
              <DownloadIcon className="size-3" />
              <T>Download &amp; initialize</T>
            </Button>
          </div>
        </div>
      ) : null}

      <div className="border-t border-border/60 px-4 py-3 space-y-2.5">
        <div className="flex items-center justify-between">
          <p className="text-xs font-medium text-foreground">
            <T>In-VM agent runtimes</T>
          </p>
          <p className="text-2xs text-muted-foreground">
            <T>Pre-staged read-only at /opt/t3-agents</T>
          </p>
        </div>
        <div className="grid gap-1.5 sm:grid-cols-2">
          {(status?.guestAgents ?? []).map((agent) => (
            <div
              key={agent.kind}
              className="flex items-center justify-between gap-2 rounded-md border border-border/60 bg-background/60 px-2.5 py-2 text-xs"
            >
              <div className="flex items-center gap-2 min-w-0">
                <span
                  className={
                    agent.installed
                      ? "size-1.5 shrink-0 rounded-full bg-success"
                      : "size-1.5 shrink-0 rounded-full bg-muted-foreground/40"
                  }
                  aria-hidden
                />
                <span className="truncate font-medium text-foreground">
                  {AGENT_LABELS[agent.kind]}
                </span>
              </div>
              <Button
                type="button"
                size="xs"
                variant={agent.installed ? "ghost" : "outline"}
                disabled={provisioningAgent !== null}
                onClick={() => void handleProvisionAgent(agent.kind, agent.installed)}
              >
                {provisioningAgent === agent.kind ? <Spinner className="size-3" /> : null}
                {agent.installed ? <T>Reinstall</T> : <T>Install</T>}
              </Button>
            </div>
          ))}
        </div>
      </div>

      <div className="border-t border-border/60 px-4 py-3 space-y-2.5">
        <div className="flex items-center justify-between">
          <p className="text-xs font-medium text-foreground">
            <T>
              Active MicroVMs (<Var>{worktrees.length}</Var>)
            </T>
          </p>
          <p className="text-2xs text-muted-foreground">
            <T>Managed isolated worktree VMs on this machine</T>
          </p>
        </div>
        {worktrees.length === 0 ? (
          <p className="text-xs text-muted-foreground">
            <T>No active Mabox microVMs. Switch a thread to Mabox VM to launch one.</T>
          </p>
        ) : (
          <div className="divide-y divide-border/60 rounded-md border border-border/60">
            {worktrees.map((wt) => {
              const key = `${wt.repoRoot}:${wt.name}`;
              return (
                <div
                  key={key}
                  className="flex items-center justify-between gap-3 px-3 py-2 text-xs"
                >
                  <div className="min-w-0 space-y-0.5">
                    <div className="flex items-center gap-2">
                      <span className="truncate font-mono font-medium text-foreground">
                        {wt.name}
                      </span>
                      <Badge variant="outline" size="sm">
                        {wt.state}
                      </Badge>
                      {wt.stepCount > 0 ? (
                        <span className="text-2xs text-muted-foreground">
                          <T>
                            <Var>{wt.stepCount}</Var> savepoints
                          </T>
                        </span>
                      ) : null}
                    </div>
                    <p className="truncate text-2xs text-muted-foreground">{wt.repoRoot}</p>
                  </div>
                  <Button
                    type="button"
                    size="xs"
                    variant="ghost"
                    aria-label={gt`Remove microVM`}
                    disabled={removingKey !== null}
                    onClick={() => void handleRemoveWorktree(wt)}
                  >
                    {removingKey === key ? (
                      <Spinner className="size-3" />
                    ) : (
                      <Trash2Icon className="size-3 text-muted-foreground hover:text-destructive" />
                    )}
                  </Button>
                </div>
              );
            })}
          </div>
        )}
      </div>
    </SettingsSection>
  );
}
