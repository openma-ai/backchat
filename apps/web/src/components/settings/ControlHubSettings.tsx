import type {
  ControlHubAccessModeSchema,
  ControlHubEgressLevelSchema,
  ControlHubStateResult,
  EnvironmentId,
} from "@t3tools/contracts";
import { thrownErrorMessage } from "@t3tools/client-runtime/errors";
import { squashAtomCommandFailure } from "@t3tools/client-runtime/state/runtime";
import { msg, T, useGT, Var } from "gt-react";
import {
  CheckCircle2Icon,
  ChevronRightIcon,
  ExternalLinkIcon,
  KeyRoundIcon,
  RadioIcon,
  RefreshCwIcon,
  ShieldCheckIcon,
  Trash2Icon,
  TriangleAlertIcon,
  UnplugIcon,
} from "lucide-react";
import { useEffect, useState } from "react";

import { m } from "../../i18n/messages";
import { controlHubEnvironment } from "../../state/controlHub";
import { useAtomCommand } from "../../state/use-atom-command";
import { Badge } from "../ui/badge";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../ui/select";
import { Spinner } from "../ui/spinner";
import { Switch } from "../ui/switch";
import { stackedThreadToast, toastManager } from "../ui/toast";
import { SettingsRow, SettingsSection } from "./settingsLayout";

function formatAuditTime(timestampMs: number): string {
  try {
    return new Date(timestampMs).toLocaleTimeString([], {
      hour: "2-digit",
      minute: "2-digit",
      second: "2-digit",
    });
  } catch {
    return "";
  }
}

export function ControlHubSection({
  environmentId,
  canWrite,
}: {
  readonly environmentId: EnvironmentId;
  readonly canWrite: boolean;
}) {
  const gt = useGT();
  const [state, setState] = useState<ControlHubStateResult | null>(null);
  const [loading, setLoading] = useState(false);
  const [saving, setSaving] = useState(false);
  const [hubUrl, setHubUrl] = useState("");
  const [nodeLabel, setNodeLabel] = useState("");
  const [pairingCode, setPairingCode] = useState("");
  const [hubToken, setHubToken] = useState("");

  const runGetState = useAtomCommand(controlHubEnvironment.getState, { reportFailure: false });
  const runUpdateConfig = useAtomCommand(controlHubEnvironment.updateConfig, {
    reportFailure: false,
  });
  const runPair = useAtomCommand(controlHubEnvironment.pair, { reportFailure: false });
  const runDisconnect = useAtomCommand(controlHubEnvironment.disconnect, { reportFailure: false });
  const runClearAudit = useAtomCommand(controlHubEnvironment.clearAudit, { reportFailure: false });

  const applyServerState = (next: ControlHubStateResult, syncInputs: boolean) => {
    setState(next);
    if (syncInputs) {
      setHubUrl(next.config.hubUrl);
      setNodeLabel(next.config.nodeLabel);
    }
  };

  const refreshState = async (syncInputs = false) => {
    setLoading(true);
    try {
      const res = await runGetState({ environmentId, input: {} });
      if (res._tag === "Success") {
        applyServerState(res.value, syncInputs);
      }
    } finally {
      setLoading(false);
    }
  };

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- loads Control Hub connection status, saved endpoint config, and egress audit log when the settings section mounts or switches environment
  useEffect(() => {
    let cancelled = false;
    void runGetState({ environmentId, input: {} }).then((res) => {
      if (cancelled || res._tag !== "Success") return;
      setState(res.value);
      setHubUrl(res.value.config.hubUrl);
      setNodeLabel(res.value.config.nodeLabel);
      setHubToken("");
    });
    return () => {
      cancelled = true;
    };
  }, [environmentId, runGetState]);

  const submitUpdate = async (
    patch: {
      enabled?: boolean;
      hubUrl?: string;
      nodeLabel?: string;
      hubToken?: string;
      egressLevel?: ControlHubEgressLevelSchema;
      accessMode?: ControlHubAccessModeSchema;
      dlpEnabled?: boolean;
    },
    successTitle: string,
    clearTokenDraft = false,
  ) => {
    if (!canWrite || saving) return;
    setSaving(true);
    try {
      const res = await runUpdateConfig({ environmentId, input: patch });
      if (res._tag === "Success") {
        applyServerState(res.value, true);
        if (clearTokenDraft) {
          setHubToken("");
        }
        toastManager.add(
          stackedThreadToast({
            type: "success",
            title: successTitle,
          }),
        );
      } else if (res._tag === "Failure") {
        toastManager.add(
          stackedThreadToast({
            type: "error",
            title: gt`Control Hub update failed`,
            description:
              thrownErrorMessage(squashAtomCommandFailure(res), m) ?? m(msg("An error occurred.")),
          }),
        );
      }
    } finally {
      setSaving(false);
    }
  };

  const handlePair = async () => {
    if (!canWrite || saving) return;
    const trimmedUrl = hubUrl.trim();
    const trimmedCode = pairingCode.trim();
    if (!trimmedUrl || !trimmedCode) return;
    setSaving(true);
    try {
      const res = await runPair({
        environmentId,
        input: {
          hubUrl: trimmedUrl,
          pairingCode: trimmedCode,
          ...(nodeLabel.trim() ? { nodeLabel: nodeLabel.trim() } : {}),
        },
      });
      if (res._tag === "Success") {
        applyServerState(res.value, true);
        setPairingCode("");
        setHubToken("");
        toastManager.add(
          stackedThreadToast({
            type: "success",
            title: gt`Paired with Control Hub`,
            description: gt`A revocable per-node credential was saved locally (0600).`,
          }),
        );
      } else if (res._tag === "Failure") {
        toastManager.add(
          stackedThreadToast({
            type: "error",
            title: gt`Pairing failed`,
            description:
              thrownErrorMessage(squashAtomCommandFailure(res), m) ?? m(msg("An error occurred.")),
          }),
        );
      }
    } finally {
      setSaving(false);
    }
  };

  const handleSaveConnection = async () => {
    const trimmedUrl = hubUrl.trim();
    const trimmedLabel = nodeLabel.trim();
    const trimmedToken = hubToken.trim();
    await submitUpdate(
      {
        hubUrl: trimmedUrl,
        ...(trimmedLabel ? { nodeLabel: trimmedLabel } : {}),
        ...(trimmedToken ? { hubToken: trimmedToken } : {}),
      },
      gt`Control Hub settings saved`,
      true,
    );
  };

  const handleDisconnect = async () => {
    if (!canWrite || saving) return;
    setSaving(true);
    try {
      const res = await runDisconnect({ environmentId, input: {} });
      if (res._tag === "Success") {
        applyServerState(res.value, true);
        toastManager.add(
          stackedThreadToast({
            type: "info",
            title: gt`Disconnected from Control Hub`,
          }),
        );
      }
    } finally {
      setSaving(false);
    }
  };

  const handleClearAudit = async () => {
    if (!canWrite || saving) return;
    setSaving(true);
    try {
      const res = await runClearAudit({ environmentId, input: {} });
      if (res._tag === "Success") {
        setState(res.value);
      }
    } finally {
      setSaving(false);
    }
  };

  const egressLabel = (value: ControlHubEgressLevelSchema): string => {
    switch (value) {
      case "text-only":
        return gt`Text-Only (default)`;
      case "text-and-summary":
        return gt`Text + Tool Summary`;
      case "full-session":
        return gt`Full Session (redacted)`;
    }
  };

  const accessModeLabel = (value: ControlHubAccessModeSchema): string => {
    switch (value) {
      case "read-only":
        return gt`Read-Only`;
      case "chat-only":
        return gt`Chat-Only (no shell/files/preview)`;
    }
  };

  const statusBadge = () => {
    if (!state) return null;
    switch (state.status) {
      case "connected":
        return (
          <Badge variant="success" size="sm">
            <CheckCircle2Icon className="size-3" />
            <T>Connected</T>
          </Badge>
        );
      case "connecting":
        return (
          <Badge variant="warning" size="sm">
            <Spinner className="size-3" />
            <T>Connecting</T>
          </Badge>
        );
      case "error":
        return (
          <Badge variant="error" size="sm">
            <TriangleAlertIcon className="size-3" />
            <T>Error</T>
          </Badge>
        );
      case "disabled":
      default:
        return (
          <Badge variant="outline" size="sm">
            <T>Off</T>
          </Badge>
        );
    }
  };

  const recentAudit = state ? [...state.recentAudit].reverse() : [];

  return (
    <SettingsSection
      id="control-hub"
      title={gt`Control Hub & SuperAgent`}
      icon={<RadioIcon className="size-4" />}
      headerAction={
        <div className="flex items-center gap-2">
          {statusBadge()}
          <Button
            type="button"
            size="xs"
            variant="ghost"
            disabled={loading}
            onClick={() => void refreshState(false)}
          >
            <RefreshCwIcon className={loading ? "size-3.5 animate-spin" : "size-3.5"} />
            <T>Refresh</T>
          </Button>
        </div>
      }
    >
      <SettingsRow
        title={gt`Connect to Control Hub`}
        description={
          state?.status === "connected" && state.hubName
            ? gt`Connected outbound over WSS to ${{ hub: state.hubName }} as ${{ node: state.config.nodeLabel }}. No inbound ports opened.`
            : gt`Connect this Backchat node outbound over HTTPS/WSS to any compatible Control Hub (Cloudflare Worker, Docker, or self-hosted Node). Off by default.`
        }
        control={
          <div className="flex items-center gap-2">
            {state?.consoleUrl ? (
              <Button
                size="xs"
                variant="outline"
                render={
                  <a href={state.consoleUrl} target="_blank" rel="noopener noreferrer">
                    <ExternalLinkIcon className="size-3" />
                    <T>Open Console</T>
                  </a>
                }
              />
            ) : null}
            {state?.config.enabled ? (
              <Button
                type="button"
                size="xs"
                variant="outline"
                disabled={!canWrite || saving}
                onClick={() => void handleDisconnect()}
              >
                <UnplugIcon className="size-3" />
                <T>Disconnect</T>
              </Button>
            ) : null}
            <Switch
              checked={state?.config.enabled ?? false}
              disabled={!canWrite || saving || !state}
              aria-label={gt`Enable Control Hub connection`}
              onCheckedChange={(checked) =>
                void submitUpdate(
                  {
                    enabled: Boolean(checked),
                    ...(hubUrl.trim() ? { hubUrl: hubUrl.trim() } : {}),
                    ...(nodeLabel.trim() ? { nodeLabel: nodeLabel.trim() } : {}),
                    ...(hubToken.trim() ? { hubToken: hubToken.trim() } : {}),
                  },
                  checked ? gt`Control Hub enabled` : gt`Control Hub disabled`,
                  true,
                )
              }
            />
          </div>
        }
      />

      {state?.lastError ? (
        <div className="border-t border-border/60 px-4 py-2.5">
          <div className="flex items-start gap-2 rounded-md border border-destructive/30 bg-destructive/8 px-3 py-2 text-xs text-destructive-foreground">
            <TriangleAlertIcon className="mt-0.5 size-3.5 shrink-0" />
            <span className="break-all">{state.lastError}</span>
          </div>
        </div>
      ) : null}

      <div className="border-t border-border/60 bg-muted/20 px-4 py-3 space-y-2.5">
        <div className="grid gap-2.5 sm:grid-cols-2">
          <div className="space-y-1 sm:col-span-2">
            <p className="text-xs font-medium text-foreground">
              <T>Swappable Hub URL</T>
            </p>
            <Input
              value={hubUrl}
              disabled={!canWrite || saving}
              onChange={(event) => setHubUrl(event.target.value)}
              placeholder={gt`https://backchat-hub.your-subdomain.workers.dev or https://hub.local:8787`}
            />
          </div>
          <div className="space-y-1">
            <p className="text-xs font-medium text-foreground">
              <T>Single-use Pairing Code</T>
            </p>
            <Input
              value={pairingCode}
              disabled={!canWrite || saving}
              onChange={(event) => setPairingCode(event.target.value)}
              placeholder={gt`bcp_... (generated in Hub Console, 120s TTL)`}
            />
          </div>
          <div className="space-y-1">
            <p className="text-xs font-medium text-foreground">
              <T>Node Label</T>
            </p>
            <Input
              value={nodeLabel}
              disabled={!canWrite || saving}
              onChange={(event) => setNodeLabel(event.target.value)}
              placeholder={gt`MacBook Pro`}
            />
          </div>
        </div>
        <div className="flex flex-wrap items-center justify-between gap-2 pt-0.5">
          <p className="text-2xs text-muted-foreground">
            <T>
              Redeeming a pairing code issues a unique revocable credential for this machine. You
              can switch hubs anytime by updating the URL.
            </T>
          </p>
          <div className="flex items-center gap-2">
            <Button
              type="button"
              size="xs"
              variant="outline"
              disabled={!canWrite || saving || !state}
              onClick={() => void handleSaveConnection()}
            >
              <T>Save URL / Label</T>
            </Button>
            <Button
              type="button"
              size="xs"
              disabled={!canWrite || saving || !state || !hubUrl.trim() || !pairingCode.trim()}
              onClick={() => void handlePair()}
            >
              {saving ? <Spinner className="size-3" /> : <KeyRoundIcon className="size-3" />}
              <T>Pair &amp; Connect</T>
            </Button>
          </div>
        </div>
        <details className="pt-1">
          <summary className="cursor-pointer list-none text-2xs font-medium text-muted-foreground hover:text-foreground [&::-webkit-details-marker]:hidden">
            <T>Advanced: manual static node token</T>
          </summary>
          <div className="mt-2 flex flex-col gap-2 sm:flex-row sm:items-center">
            <Input
              type="password"
              value={hubToken}
              disabled={!canWrite || saving}
              onChange={(event) => setHubToken(event.target.value)}
              placeholder={
                state?.config.hasToken
                  ? gt`Saved locally. Enter a new token to replace.`
                  : gt`Optional static HUB_NODE_TOKEN`
              }
              className="flex-1"
            />
            <Button
              type="button"
              size="xs"
              variant="outline"
              disabled={!canWrite || saving || !state}
              onClick={() => void handleSaveConnection()}
            >
              <T>Save Token</T>
            </Button>
          </div>
        </details>
      </div>

      <SettingsRow
        title={gt`Outbound egress policy`}
        description={gt`Controls what leaves this host. Text-Only strips code diffs, tool outputs, file contents, and binary attachments before sending.`}
        control={
          <Select
            value={state?.config.egressLevel ?? "text-only"}
            disabled={!canWrite || saving || !state}
            onValueChange={(next) => {
              if (next === "text-only" || next === "text-and-summary" || next === "full-session") {
                void submitUpdate({ egressLevel: next }, gt`Egress policy updated`);
              }
            }}
          >
            <SelectTrigger className="w-48" aria-label={gt`Outbound egress policy`}>
              <SelectValue>
                {(value: ControlHubEgressLevelSchema) => egressLabel(value)}
              </SelectValue>
            </SelectTrigger>
            <SelectPopup alignItemWithTrigger={false}>
              <SelectItem value="text-only">{egressLabel("text-only")}</SelectItem>
              <SelectItem value="text-and-summary">{egressLabel("text-and-summary")}</SelectItem>
              <SelectItem value="full-session">{egressLabel("full-session")}</SelectItem>
            </SelectPopup>
          </Select>
        }
      />

      <SettingsRow
        title={gt`Host DLP secret & path redaction`}
        description={gt`Automatically redacts API keys, JWTs, Bearer tokens, private keys, database URLs, and host absolute paths before frames leave this machine.`}
        control={
          <div className="flex items-center gap-2">
            {state?.config.dlpEnabled ? (
              <Badge variant="success" size="sm">
                <ShieldCheckIcon className="size-3" />
                <T>Active</T>
              </Badge>
            ) : null}
            <Switch
              checked={state?.config.dlpEnabled ?? true}
              disabled={!canWrite || saving || !state}
              aria-label={gt`Enable host DLP redaction`}
              onCheckedChange={(checked) =>
                void submitUpdate({ dlpEnabled: Boolean(checked) }, gt`DLP redaction updated`)
              }
            />
          </div>
        }
      />

      <SettingsRow
        title={gt`Remote access ceiling`}
        description={gt`Hard server-side allowlist. Terminal PTY, arbitrary file reads/writes, binary attachments, and preview tunneling are always blocked.`}
        control={
          <Select
            value={state?.config.accessMode ?? "chat-only"}
            disabled={!canWrite || saving || !state}
            onValueChange={(next) => {
              if (next === "read-only" || next === "chat-only") {
                void submitUpdate({ accessMode: next }, gt`Remote access mode updated`);
              }
            }}
          >
            <SelectTrigger className="w-56" aria-label={gt`Remote access ceiling`}>
              <SelectValue>
                {(value: ControlHubAccessModeSchema) => accessModeLabel(value)}
              </SelectValue>
            </SelectTrigger>
            <SelectPopup alignItemWithTrigger={false}>
              <SelectItem value="chat-only">{accessModeLabel("chat-only")}</SelectItem>
              <SelectItem value="read-only">{accessModeLabel("read-only")}</SelectItem>
            </SelectPopup>
          </Select>
        }
      />

      <details className="group border-t border-border/60 px-4 py-2">
        <summary className="flex min-h-9 cursor-pointer list-none items-center justify-between gap-2 rounded-md text-xs font-medium text-foreground outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring [&::-webkit-details-marker]:hidden">
          <span className="flex items-center gap-1.5">
            <ChevronRightIcon
              aria-hidden
              className="size-3.5 text-muted-foreground transition-transform group-open:rotate-90"
            />
            <T>
              Local egress audit log (<Var>{recentAudit.length}</Var>)
            </T>
          </span>
          {recentAudit.length > 0 && canWrite ? (
            <Button
              type="button"
              size="xs"
              variant="ghost"
              disabled={saving}
              onClick={(event) => {
                event.preventDefault();
                event.stopPropagation();
                void handleClearAudit();
              }}
            >
              <Trash2Icon className="size-3" />
              <T>Clear</T>
            </Button>
          ) : null}
        </summary>
        <div className="mt-2 space-y-1.5 pb-1">
          {recentAudit.length === 0 ? (
            <p className="text-2xs text-muted-foreground">
              <T>No outbound Control Hub frames recorded yet.</T>
            </p>
          ) : (
            <div className="max-h-52 space-y-1 overflow-y-auto pr-1">
              {recentAudit.map((entry) => (
                <div
                  key={entry.id}
                  className="flex items-center justify-between gap-2 rounded-md border border-border/60 bg-background/60 px-2.5 py-1.5 text-2xs"
                >
                  <div className="flex min-w-0 items-center gap-1.5">
                    <span className="shrink-0 font-mono text-muted-foreground">
                      {formatAuditTime(entry.timestampMs)}
                    </span>
                    <span className="truncate font-mono text-foreground">{entry.method}</span>
                    {entry.blocked ? (
                      <Badge variant="error" size="sm">
                        <T>Blocked</T>
                      </Badge>
                    ) : null}
                    {entry.redactionCount > 0 ? (
                      <Badge variant="warning" size="sm">
                        <T>
                          <Var>{entry.redactionCount}</Var> redacted
                        </T>
                      </Badge>
                    ) : null}
                  </div>
                  <span className="shrink-0 font-mono text-muted-foreground">{entry.bytes} B</span>
                </div>
              ))}
            </div>
          )}
        </div>
      </details>
    </SettingsSection>
  );
}
