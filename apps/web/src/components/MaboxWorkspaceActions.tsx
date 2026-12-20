import { useAtomValue } from "@effect/atom-react";
import type {
  EnvironmentId,
  MaboxDiffResult,
  MaboxPreviewResult,
  MaboxProjectWarmStateSchema,
  MaboxPublishMode,
  MaboxPublishResult,
  MaboxStatusResult,
  MaboxStepLogEntry,
  ThreadId,
} from "@t3tools/contracts";
import { thrownErrorMessage } from "@t3tools/client-runtime/errors";
import { squashAtomCommandFailure } from "@t3tools/client-runtime/state/runtime";
import { msg, T, useGT, useMessages, Var } from "gt-react";
import {
  BookmarkPlusIcon,
  BoxIcon,
  CheckIcon,
  CopyIcon,
  DownloadIcon,
  ExternalLinkIcon,
  FileDiffIcon,
  GitBranchPlusIcon,
  GitForkIcon,
  GlobeIcon,
  HistoryIcon,
  PlayIcon,
  RotateCcwIcon,
  ShieldCheckIcon,
  SquareIcon,
  TriangleAlertIcon,
} from "lucide-react";
import { memo, useEffect, useRef, useState } from "react";

import { maboxEnvironment } from "../state/mabox";
import { previewEnvironment } from "../state/preview";
import { useAtomCommand } from "../state/use-atom-command";
import { ComposerControl } from "./chat/ComposerControl";
import { useComposerMenuProps } from "./chat/composerEventScope";
import { ComposerContextLabel } from "./ComposerContextLabel";
import { Badge } from "./ui/badge";
import { Button } from "./ui/button";
import {
  Dialog,
  DialogClose,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "./ui/dialog";
import { Input } from "./ui/input";
import {
  Menu,
  MenuGroup,
  MenuGroupLabel,
  MenuItem,
  MenuPopup,
  MenuSeparator,
  MenuTrigger,
} from "./ui/menu";
import { ScrollArea } from "./ui/scroll-area";
import { SharedTooltipTrigger } from "./ui/shared-tooltip";
import { Spinner } from "./ui/spinner";
import { Switch } from "./ui/switch";
import { stackedThreadToast, toastManager } from "./ui/toast";

const IN_VM_DRIVER_KINDS = new Set([
  "antigravity",
  "pi",
  "acpRegistry",
  "claudeAgent",
  "claude",
  "codex",
]);

const COMMON_DEV_PORTS = [3000, 5173, 8000, 8080] as const;

function isDriverInVmMabox(driverKind: string | null | undefined): boolean {
  if (!driverKind) return true;
  return IN_VM_DRIVER_KINDS.has(driverKind);
}

function formatStepTimestamp(unixMs: number): string {
  if (!unixMs || !Number.isFinite(unixMs)) return "";
  try {
    return new Date(unixMs).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });
  } catch {
    return "";
  }
}

export interface MaboxForkedWorktreeInfo {
  readonly worktreeName: string;
  readonly worktreePath: string;
  readonly branch: string;
  readonly parentWorktree: string;
}

interface MaboxWorkspaceActionsProps {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly cwd: string;
  readonly activeDriverKind?: string | null | undefined;
  readonly onOpenDiff?: (() => void) | undefined;
  readonly onOpenPreviewPanel?: (() => void) | undefined;
  readonly onForkedWorktree?: ((forked: MaboxForkedWorktreeInfo) => void) | undefined;
}

export const MaboxWorkspaceActions = memo(function MaboxWorkspaceActions({
  environmentId,
  threadId,
  cwd,
  activeDriverKind = null,
  onOpenDiff,
  onOpenPreviewPanel,
  onForkedWorktree,
}: MaboxWorkspaceActionsProps) {
  const gt = useGT();
  const m = useMessages();
  const composerFloatingLayerProps = useComposerMenuProps();
  const [busyAction, setBusyAction] = useState<string | null>(null);

  // Publish dialog state
  const [publishOpen, setPublishOpen] = useState(false);
  const [publishDiff, setPublishDiff] = useState<MaboxDiffResult | null>(null);
  const [publishDiffLoading, setPublishDiffLoading] = useState(false);
  const [publishMode, setPublishMode] = useState<MaboxPublishMode>("branch");
  const [publishBranch, setPublishBranch] = useState("");
  const [publishMessage, setPublishMessage] = useState("");
  const [publishVerify, setPublishVerify] = useState(false);
  const [publishResult, setPublishResult] = useState<MaboxPublishResult | null>(null);

  // Savepoints timeline dialog state
  const [savepointsOpen, setSavepointsOpen] = useState(false);
  const [savepointsLoading, setSavepointsLoading] = useState(false);
  const [savepoints, setSavepoints] = useState<ReadonlyArray<MaboxStepLogEntry>>([]);
  const [newStepMessage, setNewStepMessage] = useState("");

  // Forwarded ports dialog state
  const [portsOpen, setPortsOpen] = useState(false);
  const [portsLoading, setPortsLoading] = useState(false);
  const [forwards, setForwards] = useState<ReadonlyArray<MaboxPreviewResult>>([]);
  const [guestPortInput, setGuestPortInput] = useState("3000");

  const runPublish = useAtomCommand(maboxEnvironment.publish);
  const runStep = useAtomCommand(maboxEnvironment.step);
  const runLog = useAtomCommand(maboxEnvironment.log);
  const runRollback = useAtomCommand(maboxEnvironment.rollback);
  const runDiff = useAtomCommand(maboxEnvironment.diff);
  const runForkFrom = useAtomCommand(maboxEnvironment.forkFrom);
  const runPreview = useAtomCommand(maboxEnvironment.preview);
  const runPreviewList = useAtomCommand(maboxEnvironment.previewList);
  const runPreviewStop = useAtomCommand(maboxEnvironment.previewStop);
  const runOpenPreviewTab = useAtomCommand(previewEnvironment.open, { reportFailure: false });

  const runsInVm = isDriverInVmMabox(activeDriverKind);

  const reportError = (title: string, error: unknown) => {
    toastManager.add(
      stackedThreadToast({
        type: "error",
        title,
        description: thrownErrorMessage(error, m) ?? m(msg("An error occurred.")),
      }),
    );
  };

  const handleOpenDiff = async () => {
    if (onOpenDiff) {
      onOpenDiff();
      return;
    }
    if (busyAction !== null) return;
    setBusyAction("diff");
    const result = await runDiff({ environmentId, input: { cwd } });
    if (result._tag === "Success") {
      const count = result.value.filesChanged;
      const changedFiles = [
        ...result.value.added,
        ...result.value.modified,
        ...result.value.deleted,
      ];
      toastManager.add(
        stackedThreadToast({
          type: "info",
          title:
            count === 0
              ? gt`Mabox microVM is clean`
              : gt`${{ count }} changed files in Mabox microVM`,
          description:
            changedFiles.slice(0, 8).join(", ") ||
            `+${result.value.insertions} / -${result.value.deletions}`,
        }),
      );
    } else if (result._tag === "Failure") {
      reportError(gt`Failed to inspect Mabox diff`, squashAtomCommandFailure(result));
    }
    setBusyAction(null);
  };

  const openPublishDialog = () => {
    setPublishResult(null);
    setPublishOpen(true);
    setPublishDiffLoading(true);
    void runDiff({ environmentId, input: { cwd } })
      .then((result) => {
        if (result._tag === "Success") {
          setPublishDiff(result.value);
          if (!publishBranch.trim() && result.value.worktreeName) {
            setPublishBranch(`mabox/${result.value.worktreeName}`);
          }
        }
      })
      .finally(() => setPublishDiffLoading(false));
  };

  const handleConfirmPublish = async () => {
    if (busyAction !== null) return;
    setBusyAction("publish");
    const trimmedBranch = publishBranch.trim();
    const trimmedMessage = publishMessage.trim();
    const result = await runPublish({
      environmentId,
      input: {
        cwd,
        mode: publishMode,
        ...(publishMode === "branch" && trimmedBranch ? { branch: trimmedBranch } : {}),
        ...(trimmedMessage ? { message: trimmedMessage } : {}),
        verify: publishVerify,
      },
    });
    if (result._tag === "Success") {
      setPublishResult(result.value);
      toastManager.add(
        stackedThreadToast({
          type: "success",
          title: gt`Published Mabox changes`,
          description: result.value.branch
            ? gt`Exported ${{ count: result.value.filesChanged }} files to branch ${{ branch: result.value.branch }}.`
            : gt`Exported ${{ count: result.value.filesChanged }} changed files.`,
        }),
      );
    } else if (result._tag === "Failure") {
      reportError(gt`Failed to publish Mabox changes`, squashAtomCommandFailure(result));
    }
    setBusyAction(null);
  };

  const loadSavepoints = async () => {
    setSavepointsLoading(true);
    const result = await runLog({ environmentId, input: { cwd, limit: 30 } });
    if (result._tag === "Success") {
      setSavepoints(result.value.steps);
    } else if (result._tag === "Failure") {
      reportError(gt`Failed to load savepoints`, squashAtomCommandFailure(result));
    }
    setSavepointsLoading(false);
  };

  const openSavepointsDialog = () => {
    setSavepointsOpen(true);
    void loadSavepoints();
  };

  const handleCreateSavepoint = async () => {
    if (busyAction !== null) return;
    setBusyAction("step");
    const message = newStepMessage.trim() || gt`Manual savepoint`;
    const result = await runStep({
      environmentId,
      input: { cwd, message },
    });
    if (result._tag === "Success") {
      setNewStepMessage("");
      toastManager.add(
        stackedThreadToast({
          type: "success",
          title: gt`Mabox savepoint created`,
          description: gt`Step #${{ step: result.value.stepIndex }} (${{ sha: result.value.commitSha.slice(0, 8) }})`,
        }),
      );
      await loadSavepoints();
    } else if (result._tag === "Failure") {
      reportError(gt`Failed to create savepoint`, squashAtomCommandFailure(result));
    }
    setBusyAction(null);
  };

  const handleRollbackToStep = async (step?: number) => {
    if (busyAction !== null) return;
    setBusyAction("rollback");
    const result = await runRollback({
      environmentId,
      input: step === undefined ? { cwd } : { cwd, step },
    });
    if (result._tag === "Success") {
      toastManager.add(
        stackedThreadToast({
          type: "success",
          title: gt`Rolled back Mabox microVM`,
          description: result.value.detail || result.value.worktreeName,
        }),
      );
      await loadSavepoints();
    } else if (result._tag === "Failure") {
      reportError(gt`Failed to roll back microVM`, squashAtomCommandFailure(result));
    }
    setBusyAction(null);
  };

  const handleForkIntoNewMicroVm = async () => {
    if (busyAction !== null) return;
    setBusyAction("fork");
    const result = await runForkFrom({
      environmentId,
      input: { cwd },
    });
    if (result._tag === "Success") {
      setSavepointsOpen(false);
      toastManager.add(
        stackedThreadToast({
          type: "success",
          title: gt`Forked into new MicroVM`,
          description: gt`Created copy-on-write microVM ${{ name: result.value.worktreeName }}.`,
        }),
      );
      onForkedWorktree?.(result.value);
    } else if (result._tag === "Failure") {
      reportError(gt`Failed to fork MicroVM`, squashAtomCommandFailure(result));
    }
    setBusyAction(null);
  };

  const loadForwards = async () => {
    setPortsLoading(true);
    const result = await runPreviewList({ environmentId, input: { cwd } });
    if (result._tag === "Success") {
      setForwards(result.value.forwards);
    }
    setPortsLoading(false);
  };

  const openPortsDialog = () => {
    setPortsOpen(true);
    void loadForwards();
  };

  const handleStartPortForward = async (portOverride?: number) => {
    if (busyAction !== null) return;
    const port = portOverride ?? Number(guestPortInput.trim());
    if (!Number.isInteger(port) || port < 1 || port > 65_535) {
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: gt`Invalid port number`,
          description: gt`Enter a port between 1 and 65535.`,
        }),
      );
      return;
    }
    setBusyAction("preview");
    const result = await runPreview({
      environmentId,
      input: { cwd, guestPort: port },
    });
    if (result._tag === "Success") {
      toastManager.add(
        stackedThreadToast({
          type: "success",
          title: gt`Port forwarded`,
          description: gt`${{ url: result.value.url }} → VM:${{ port: result.value.guestPort }}`,
        }),
      );
      await loadForwards();
    } else if (result._tag === "Failure") {
      reportError(gt`Failed to forward port`, squashAtomCommandFailure(result));
    }
    setBusyAction(null);
  };

  const handleStopPortForward = async (guestPort: number) => {
    if (busyAction !== null) return;
    setBusyAction("preview-stop");
    const result = await runPreviewStop({
      environmentId,
      input: { cwd, guestPort },
    });
    if (result._tag === "Success") {
      await loadForwards();
    } else if (result._tag === "Failure") {
      reportError(gt`Failed to stop port forward`, squashAtomCommandFailure(result));
    }
    setBusyAction(null);
  };

  const handleOpenInBuiltInPreview = async (url: string) => {
    const result = await runOpenPreviewTab({
      environmentId,
      input: { threadId, url, reveal: true },
    });
    if (result._tag === "Success") {
      onOpenPreviewPanel?.();
      setPortsOpen(false);
    } else if (result._tag === "Failure") {
      window.open(url, "_blank", "noopener,noreferrer");
    }
  };

  const isolationTooltip = runsInVm
    ? gt`Isolated inside Mabox Linux microVM (vsock 3-pipe). Click for diff, publish, savepoints, ports, or CoW fork.`
    : gt`Current model driver executes on the host instead of inside the microVM. Supported in-VM drivers: Antigravity, Pi, Factory Droid, Claude Code, Codex.`;

  const triggerLabel =
    busyAction === "publish"
      ? gt`Publishing…`
      : busyAction === "fork"
        ? gt`Forking…`
        : runsInVm
          ? gt`MicroVM`
          : gt`MicroVM · Host`;

  return (
    <>
      <Menu>
        <SharedTooltipTrigger
          render={
            <MenuTrigger
              render={<ComposerControl size="xs" />}
              disabled={busyAction !== null}
              aria-label={gt`Mabox microVM actions`}
              data-composer-context-control
            >
              <span
                className={
                  runsInVm
                    ? "size-1.5 shrink-0 rounded-full bg-success"
                    : "size-1.5 shrink-0 rounded-full bg-warning"
                }
                aria-hidden
              />
              <BoxIcon className="size-3 shrink-0" />
              <ComposerContextLabel>{triggerLabel}</ComposerContextLabel>
            </MenuTrigger>
          }
          label={isolationTooltip}
        />
        <MenuPopup align="end" side="top" {...composerFloatingLayerProps}>
          <MenuGroup>
            <MenuGroupLabel>
              <span className="inline-flex items-center gap-1.5">
                {runsInVm ? (
                  <ShieldCheckIcon className="size-3 text-success" />
                ) : (
                  <TriangleAlertIcon className="size-3 text-warning" />
                )}
                {runsInVm ? <T>Mabox MicroVM (In-VM)</T> : <T>Mabox MicroVM (Host agent)</T>}
              </span>
            </MenuGroupLabel>
            <MenuItem onClick={() => void handleOpenDiff()}>
              <FileDiffIcon className="size-3.5" />
              <T>View full diff</T>
            </MenuItem>
            <MenuItem onClick={openPublishDialog}>
              <GitBranchPlusIcon className="size-3.5" />
              <T>Publish changes…</T>
            </MenuItem>
            <MenuItem onClick={openSavepointsDialog}>
              <HistoryIcon className="size-3.5" />
              <T>Savepoints &amp; rollback…</T>
            </MenuItem>
            <MenuItem onClick={openPortsDialog}>
              <GlobeIcon className="size-3.5" />
              <T>Forwarded ports…</T>
            </MenuItem>
            <MenuSeparator />
            <MenuItem onClick={() => void handleForkIntoNewMicroVm()}>
              <GitForkIcon className="size-3.5" />
              <T>Fork into new MicroVM</T>
            </MenuItem>
          </MenuGroup>
        </MenuPopup>
      </Menu>

      {/* Publish changes dialog */}
      <Dialog open={publishOpen} onOpenChange={setPublishOpen}>
        <DialogPopup className="max-w-lg">
          <DialogHeader>
            <DialogTitle>
              <T>Publish Mabox MicroVM changes</T>
            </DialogTitle>
            <DialogDescription>
              <T>
                Export validated changes from this isolated Linux microVM back to your host
                repository.
              </T>
            </DialogDescription>
          </DialogHeader>
          <DialogPanel>
            <div className="space-y-4">
              <div className="rounded-lg border border-border/70 bg-muted/30 p-3 text-xs">
                {publishDiffLoading ? (
                  <div className="flex items-center gap-2 text-muted-foreground">
                    <Spinner className="size-3.5" />
                    <T>Inspecting microVM diff…</T>
                  </div>
                ) : publishDiff ? (
                  <div className="space-y-2">
                    <div className="flex items-center justify-between gap-2">
                      <span className="font-medium text-foreground">
                        <T>
                          <Var>{publishDiff.filesChanged}</Var> files changed
                        </T>
                      </span>
                      <span className="font-mono text-muted-foreground">
                        <span className="text-success">+{publishDiff.insertions}</span>
                        {" / "}
                        <span className="text-destructive">-{publishDiff.deletions}</span>
                      </span>
                    </div>
                    {publishDiff.filesChanged > 0 ? (
                      <div className="max-h-24 overflow-y-auto font-mono text-2xs text-muted-foreground">
                        {[...publishDiff.added, ...publishDiff.modified, ...publishDiff.deleted]
                          .slice(0, 15)
                          .map((file) => (
                            <div key={file} className="truncate">
                              {file}
                            </div>
                          ))}
                      </div>
                    ) : (
                      <p className="text-muted-foreground">
                        <T>Working tree inside microVM is clean.</T>
                      </p>
                    )}
                  </div>
                ) : (
                  <p className="text-muted-foreground">
                    <T>Could not preview diff summary.</T>
                  </p>
                )}
              </div>

              <div className="space-y-1.5">
                <p className="text-xs font-medium text-foreground">
                  <T>Export mode</T>
                </p>
                <div className="grid grid-cols-3 gap-1.5">
                  {(
                    [
                      { id: "branch", label: gt`Host branch` },
                      { id: "working-tree", label: gt`Working tree` },
                      { id: "patch", label: gt`Patch only` },
                    ] as const
                  ).map((option) => (
                    <Button
                      key={option.id}
                      type="button"
                      size="sm"
                      variant={publishMode === option.id ? "default" : "outline"}
                      onClick={() => setPublishMode(option.id)}
                    >
                      {option.label}
                    </Button>
                  ))}
                </div>
              </div>

              {publishMode === "branch" ? (
                <div className="space-y-1.5">
                  <label
                    htmlFor="mabox-publish-branch"
                    className="text-xs font-medium text-foreground"
                  >
                    <T>Target host branch</T>
                  </label>
                  <Input
                    id="mabox-publish-branch"
                    value={publishBranch}
                    onChange={(event) => setPublishBranch(event.target.value)}
                    placeholder="mabox/feature-branch"
                  />
                </div>
              ) : null}

              <div className="space-y-1.5">
                <label
                  htmlFor="mabox-publish-message"
                  className="text-xs font-medium text-foreground"
                >
                  <T>Commit message (optional)</T>
                </label>
                <Input
                  id="mabox-publish-message"
                  value={publishMessage}
                  onChange={(event) => setPublishMessage(event.target.value)}
                  placeholder={gt`Describe the exported changes`}
                />
              </div>

              <div className="flex items-center justify-between gap-3 rounded-lg border border-border/60 px-3 py-2">
                <div className="space-y-0.5">
                  <p className="text-xs font-medium text-foreground">
                    <T>Verify inside microVM before publishing</T>
                  </p>
                  <p className="text-2xs text-muted-foreground">
                    <T>Runs the workspace verification command before exporting changes.</T>
                  </p>
                </div>
                <Switch
                  checked={publishVerify}
                  onCheckedChange={(checked) => setPublishVerify(Boolean(checked))}
                  aria-label={gt`Verify inside microVM before publishing`}
                />
              </div>

              {publishResult ? (
                <div className="space-y-2 rounded-lg border border-success/40 bg-success/10 p-3 text-xs">
                  <div className="flex items-center justify-between gap-2 font-medium text-success-foreground">
                    <span className="inline-flex items-center gap-1.5">
                      <CheckIcon className="size-3.5" />
                      <T>Export succeeded</T>
                    </span>
                    {publishResult.branch ? (
                      <Badge variant="outline" size="sm">
                        <code className="font-mono">{publishResult.branch}</code>
                      </Badge>
                    ) : null}
                  </div>
                  {publishResult.patch ? (
                    <Button
                      type="button"
                      size="xs"
                      variant="outline"
                      onClick={() => {
                        void navigator.clipboard.writeText(publishResult.patch ?? "");
                        toastManager.add(
                          stackedThreadToast({
                            type: "success",
                            title: gt`Patch copied to clipboard`,
                          }),
                        );
                      }}
                    >
                      <CopyIcon className="size-3" />
                      <T>Copy patch</T>
                    </Button>
                  ) : null}
                </div>
              ) : null}
            </div>
          </DialogPanel>
          <DialogFooter>
            <DialogClose render={<Button type="button" variant="outline" size="sm" />}>
              <T>Close</T>
            </DialogClose>
            <Button
              type="button"
              size="sm"
              disabled={busyAction !== null}
              onClick={() => void handleConfirmPublish()}
            >
              {busyAction === "publish" ? <Spinner className="size-3.5" /> : null}
              <T>Publish</T>
            </Button>
          </DialogFooter>
        </DialogPopup>
      </Dialog>

      {/* Savepoints & rollback timeline dialog */}
      <Dialog open={savepointsOpen} onOpenChange={setSavepointsOpen}>
        <DialogPopup className="max-w-lg">
          <DialogHeader>
            <DialogTitle>
              <T>Mabox savepoints &amp; rollback</T>
            </DialogTitle>
            <DialogDescription>
              <T>
                Create lightweight checkpoints inside the microVM, roll back to any step, or fork a
                parallel microVM from the current state.
              </T>
            </DialogDescription>
          </DialogHeader>
          <DialogPanel>
            <div className="space-y-4">
              <div className="flex items-center gap-2">
                <Input
                  value={newStepMessage}
                  onChange={(event) => setNewStepMessage(event.target.value)}
                  placeholder={gt`Savepoint label (optional)`}
                  onKeyDown={(event) => {
                    if (event.key === "Enter") {
                      event.preventDefault();
                      void handleCreateSavepoint();
                    }
                  }}
                />
                <Button
                  type="button"
                  size="sm"
                  disabled={busyAction !== null}
                  onClick={() => void handleCreateSavepoint()}
                >
                  <BookmarkPlusIcon className="size-3.5" />
                  <T>Savepoint</T>
                </Button>
              </div>

              <div className="rounded-lg border border-border/70">
                <ScrollArea className="max-h-64">
                  {savepointsLoading ? (
                    <div className="flex items-center gap-2 p-4 text-xs text-muted-foreground">
                      <Spinner className="size-3.5" />
                      <T>Loading savepoints…</T>
                    </div>
                  ) : savepoints.length === 0 ? (
                    <p className="p-4 text-xs text-muted-foreground">
                      <T>No savepoints recorded yet. Create one above before risky edits.</T>
                    </p>
                  ) : (
                    <div className="divide-y divide-border/60">
                      {savepoints.map((entry) => (
                        <div
                          key={`${entry.stepIndex}-${entry.commitSha}`}
                          className="flex items-center justify-between gap-3 px-3 py-2.5 text-xs"
                        >
                          <div className="min-w-0 space-y-0.5">
                            <div className="flex items-center gap-2">
                              <Badge variant="outline" size="sm">
                                <code className="font-mono">#{entry.stepIndex}</code>
                              </Badge>
                              <span className="truncate font-medium text-foreground">
                                {entry.message || gt`Savepoint`}
                              </span>
                            </div>
                            <div className="flex items-center gap-2 font-mono text-2xs text-muted-foreground">
                              <span>{entry.commitSha.slice(0, 8)}</span>
                              {entry.createdAtUnixMs ? (
                                <span>· {formatStepTimestamp(entry.createdAtUnixMs)}</span>
                              ) : null}
                            </div>
                          </div>
                          <Button
                            type="button"
                            size="xs"
                            variant="outline"
                            disabled={busyAction !== null}
                            onClick={() => void handleRollbackToStep(entry.stepIndex)}
                          >
                            <RotateCcwIcon className="size-3" />
                            <T>Rollback</T>
                          </Button>
                        </div>
                      ))}
                    </div>
                  )}
                </ScrollArea>
              </div>
            </div>
          </DialogPanel>
          <DialogFooter className="flex items-center justify-between sm:justify-between">
            <Button
              type="button"
              size="sm"
              variant="outline"
              disabled={busyAction !== null}
              onClick={() => void handleForkIntoNewMicroVm()}
            >
              <GitForkIcon className="size-3.5" />
              <T>Fork into new MicroVM</T>
            </Button>
            <DialogClose render={<Button type="button" variant="outline" size="sm" />}>
              <T>Close</T>
            </DialogClose>
          </DialogFooter>
        </DialogPopup>
      </Dialog>

      {/* Forwarded ports / VM preview dialog */}
      <Dialog open={portsOpen} onOpenChange={setPortsOpen}>
        <DialogPopup className="max-w-lg">
          <DialogHeader>
            <DialogTitle>
              <T>MicroVM forwarded ports</T>
            </DialogTitle>
            <DialogDescription>
              <T>
                Forward a dev server listening inside this microVM to localhost and open it in the
                built-in Preview browser.
              </T>
            </DialogDescription>
          </DialogHeader>
          <DialogPanel>
            <div className="space-y-4">
              <div className="flex items-center gap-2">
                <Input
                  value={guestPortInput}
                  onChange={(event) => setGuestPortInput(event.target.value)}
                  placeholder="3000"
                  inputMode="numeric"
                  aria-label={gt`Guest port`}
                  onKeyDown={(event) => {
                    if (event.key === "Enter") {
                      event.preventDefault();
                      void handleStartPortForward();
                    }
                  }}
                />
                <Button
                  type="button"
                  size="sm"
                  disabled={busyAction !== null}
                  onClick={() => void handleStartPortForward()}
                >
                  <PlayIcon className="size-3.5" />
                  <T>Forward port</T>
                </Button>
              </div>

              <div className="flex flex-wrap items-center gap-1.5">
                <span className="text-2xs text-muted-foreground">
                  <T>Quick ports:</T>
                </span>
                {COMMON_DEV_PORTS.map((port) => (
                  <Button
                    key={port}
                    type="button"
                    size="xs"
                    variant="outline"
                    disabled={busyAction !== null}
                    onClick={() => {
                      setGuestPortInput(String(port));
                      void handleStartPortForward(port);
                    }}
                  >
                    :{port}
                  </Button>
                ))}
              </div>

              <div className="rounded-lg border border-border/70">
                <ScrollArea className="max-h-56">
                  {portsLoading ? (
                    <div className="flex items-center gap-2 p-4 text-xs text-muted-foreground">
                      <Spinner className="size-3.5" />
                      <T>Loading active port forwards…</T>
                    </div>
                  ) : forwards.length === 0 ? (
                    <p className="p-4 text-xs text-muted-foreground">
                      <T>No forwarded ports active for this microVM yet.</T>
                    </p>
                  ) : (
                    <div className="divide-y divide-border/60">
                      {forwards.map((forward) => (
                        <div
                          key={forward.guestPort}
                          className="flex items-center justify-between gap-2 px-3 py-2.5 text-xs"
                        >
                          <div className="min-w-0">
                            <p className="truncate font-mono font-medium text-foreground">
                              {forward.url}
                            </p>
                            <p className="text-2xs text-muted-foreground">
                              <T>
                                VM port <Var>{forward.guestPort}</Var>
                              </T>
                            </p>
                          </div>
                          <div className="flex items-center gap-1.5">
                            <Button
                              type="button"
                              size="xs"
                              variant="default"
                              onClick={() => void handleOpenInBuiltInPreview(forward.url)}
                            >
                              <ExternalLinkIcon className="size-3" />
                              <T>Preview</T>
                            </Button>
                            <Button
                              type="button"
                              size="xs"
                              variant="outline"
                              aria-label={gt`Copy URL`}
                              onClick={() => {
                                void navigator.clipboard.writeText(forward.url);
                                toastManager.add(
                                  stackedThreadToast({
                                    type: "success",
                                    title: gt`Copied preview URL`,
                                  }),
                                );
                              }}
                            >
                              <CopyIcon className="size-3" />
                            </Button>
                            <Button
                              type="button"
                              size="xs"
                              variant="outline"
                              aria-label={gt`Stop forwarding`}
                              disabled={busyAction !== null}
                              onClick={() => void handleStopPortForward(forward.guestPort)}
                            >
                              <SquareIcon className="size-3" />
                            </Button>
                          </div>
                        </div>
                      ))}
                    </div>
                  )}
                </ScrollArea>
              </div>
            </div>
          </DialogPanel>
          <DialogFooter>
            <DialogClose render={<Button type="button" variant="outline" size="sm" />}>
              <T>Close</T>
            </DialogClose>
          </DialogFooter>
        </DialogPopup>
      </Dialog>
    </>
  );
});

interface MaboxDraftStatusControlProps {
  readonly environmentId: EnvironmentId;
  readonly activeDriverKind?: string | null | undefined;
  readonly repoRoot?: string | null | undefined;
  readonly baseRef?: string | null | undefined;
}

export const MaboxDraftStatusControl = memo(function MaboxDraftStatusControl({
  environmentId,
  activeDriverKind = null,
  repoRoot = null,
  baseRef = null,
}: MaboxDraftStatusControlProps) {
  const gt = useGT();
  const m = useMessages();
  const [status, setStatus] = useState<MaboxStatusResult | null>(null);
  const [initializing, setInitializing] = useState(false);
  const [warmState, setWarmState] = useState<MaboxProjectWarmStateSchema>("idle");
  const lastWarmedKeyRef = useRef<string | null>(null);
  const canWarmProject = useAtomValue(maboxEnvironment.warmProject.permissionAtom(environmentId));
  const runStatus = useAtomCommand(maboxEnvironment.status, { reportFailure: false });
  const runInit = useAtomCommand(maboxEnvironment.init, { reportFailure: false });
  const runWarmProject = useAtomCommand(maboxEnvironment.warmProject, { reportFailure: false });
  const runsInVm = isDriverInVmMabox(activeDriverKind);

  const isInitRunning = status?.initState === "running";
  const canTriggerProjectWarm =
    canWarmProject &&
    Boolean(repoRoot) &&
    status?.available === true &&
    status.artifactsReady !== false;

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- queries Mabox readiness once when Mabox VM workspace mode is selected on a draft thread
  useEffect(() => {
    let cancelled = false;
    void runStatus({ environmentId, input: {} }).then((result) => {
      if (!cancelled && result._tag === "Success") {
        setStatus(result.value);
      }
    });
    return () => {
      cancelled = true;
    };
  }, [environmentId, runStatus]);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- refreshes Mabox readiness while background VM artifact initialization is running
  useEffect(() => {
    if (!isInitRunning) return;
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

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- pre-warms the repo base.ext4 disk image in the background while the user composes a Mabox thread
  useEffect(() => {
    if (!canTriggerProjectWarm || !repoRoot) return;
    const warmKey = `${environmentId}\0${repoRoot}\0${baseRef ?? ""}`;
    if (lastWarmedKeyRef.current === warmKey) return;
    lastWarmedKeyRef.current = warmKey;
    let cancelled = false;
    setWarmState("warming");
    void runWarmProject({
      environmentId,
      input: {
        cwd: repoRoot,
        ...(baseRef ? { baseRef } : {}),
      },
    }).then((result) => {
      if (cancelled) return;
      if (result._tag === "Success") {
        setWarmState(result.value.state);
      } else {
        setWarmState("failed");
      }
    });
    return () => {
      cancelled = true;
    };
  }, [baseRef, canTriggerProjectWarm, environmentId, repoRoot, runWarmProject]);

  const handleInitNow = async () => {
    if (initializing) return;
    setInitializing(true);
    const result = await runInit({ environmentId, input: {} });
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
            thrownErrorMessage(squashAtomCommandFailure(result), m) ??
            gt`Configure artifacts in Settings → Worktrees.`,
        }),
      );
    }
    setInitializing(false);
  };

  if (status && status.artifactsReady === false) {
    return (
      <SharedTooltipTrigger
        render={
          <ComposerControl
            size="xs"
            disabled={initializing || status.initState === "running"}
            onClick={() => void handleInitNow()}
            data-composer-context-control
          >
            {initializing || status.initState === "running" ? (
              <Spinner className="size-3 shrink-0" />
            ) : (
              <DownloadIcon className="size-3 shrink-0 text-warning" />
            )}
            <ComposerContextLabel>
              {initializing || status.initState === "running" ? (
                <T>Initializing VM…</T>
              ) : (
                <T>Setup MicroVM</T>
              )}
            </ComposerContextLabel>
          </ComposerControl>
        }
        label={
          status.initDetail ??
          gt`Linux kernel/rootfs artifacts are not initialized yet. Click to initialize Mabox now.`
        }
      />
    );
  }

  if (warmState === "warming") {
    return (
      <SharedTooltipTrigger
        render={
          <span
            className="inline-flex h-6 shrink-0 items-center gap-1 rounded-md border border-border/60 bg-muted/30 px-1.5 text-2xs text-muted-foreground"
            data-composer-context-control
          >
            <Spinner className="size-3 shrink-0" />
            <T>Warming VM…</T>
          </span>
        }
        label={gt`Pre-warming this repository's Mabox base image in the background so your microVM boots quickly.`}
      />
    );
  }

  return (
    <SharedTooltipTrigger
      render={
        <span
          className="inline-flex h-6 shrink-0 items-center gap-1 rounded-md border border-border/60 bg-muted/30 px-1.5 text-2xs text-muted-foreground"
          data-composer-context-control
        >
          <span
            className={
              runsInVm ? "size-1.5 rounded-full bg-success" : "size-1.5 rounded-full bg-warning"
            }
            aria-hidden
          />
          {runsInVm ? <T>In-VM</T> : <T>Host</T>}
        </span>
      }
      label={
        runsInVm
          ? warmState === "ready"
            ? gt`Mabox base image is warm. This thread will boot an isolated Linux microVM and run the coding agent inside it.`
            : gt`This thread will boot an isolated Linux microVM and run the coding agent inside it.`
          : gt`This provider runs on the host machine. Switch to Antigravity, Pi, Factory Droid, Claude Code, or Codex for full in-VM isolation.`
      }
    />
  );
});
