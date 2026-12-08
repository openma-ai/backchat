import { T, useGT, Var } from "gt-react";
import {
  AlertTriangleIcon,
  BotIcon,
  CpuIcon,
  GitBranchIcon,
  LayersIcon,
  PlusIcon,
  RefreshCwIcon,
  XIcon,
} from "lucide-react";
import { useEffect, useState } from "react";

import { Badge } from "../ui/badge";
import { Button } from "../ui/button";
import { Dialog, DialogPopup } from "../ui/dialog";
import { Input } from "../ui/input";
import {
  addCoordinatorBlockEdge,
  createCoordinatorIssue,
  fetchCoordinatorPulse,
  updateCoordinatorConfig,
  type CoordinatorPulseDto,
} from "./coordinatorApi";

interface ProjectCoordinatorDeckProps {
  readonly open: boolean;
  readonly projectId: string;
  readonly projectName: string;
  readonly onClose: () => void;
  readonly onStartCoordinatorThread?: (pulse: CoordinatorPulseDto | null) => void | Promise<void>;
}

export function ProjectCoordinatorDeck({
  open,
  projectId,
  projectName,
  onClose,
  onStartCoordinatorThread,
}: ProjectCoordinatorDeckProps) {
  const gt = useGT();
  const [pulse, setPulse] = useState<CoordinatorPulseDto | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [newTitle, setNewTitle] = useState("");
  const [newLabels, setNewLabels] = useState("");
  const [blockFrom, setBlockFrom] = useState("");
  const [blockTo, setBlockTo] = useState("");
  const [submitting, setSubmitting] = useState(false);

  const reload = async () => {
    setLoading(true);
    setError(null);
    try {
      const data = await fetchCoordinatorPulse(projectId);
      setPulse(data);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  };

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- fetches coordinator pulse from server HTTP endpoint when deck opens
  useEffect(() => {
    if (!open) return;
    let cancelled = false;
    void fetchCoordinatorPulse(projectId)
      .then((data) => {
        if (!cancelled) {
          setPulse(data);
          setError(null);
        }
      })
      .catch((err) => {
        if (!cancelled) {
          setError(err instanceof Error ? err.message : String(err));
        }
      });
    return () => {
      cancelled = true;
    };
  }, [open, projectId]);

  if (!open) return null;

  const backendLabel = (backend: CoordinatorPulseDto["backend"]) => {
    switch (backend) {
      case "github":
        return gt`GitHub (gh)`;
      case "gitlab":
        return gt`GitLab (glab)`;
      case "linear":
        return gt`Linear`;
      case "local":
        return gt`Local DAG`;
    }
  };

  const handleCreateIssue = async () => {
    const title = newTitle.trim();
    if (!title) return;
    setSubmitting(true);
    setError(null);
    try {
      const labels = newLabels
        .split(",")
        .map((label) => label.trim())
        .filter((label) => label.length > 0);
      await createCoordinatorIssue({
        projectId,
        title,
        labels,
        isolation: pulse?.dispatchPlan.maboxAvailable ? "mabox" : "worktree",
      });
      setNewTitle("");
      setNewLabels("");
      await reload();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSubmitting(false);
    }
  };

  const handleAddBlock = async () => {
    const fromKey = blockFrom.trim();
    const toKey = blockTo.trim();
    if (!fromKey || !toKey) return;
    setSubmitting(true);
    setError(null);
    try {
      await addCoordinatorBlockEdge({ projectId, fromKey, toKey });
      setBlockFrom("");
      setBlockTo("");
      await reload();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSubmitting(false);
    }
  };

  const handleToggleMaboxPreferred = async () => {
    if (!pulse) return;
    setSubmitting(true);
    try {
      await updateCoordinatorConfig({
        projectId,
        maboxPreferred: !pulse.config.maboxPreferred,
      });
      await reload();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSubmitting(false);
    }
  };

  const handleStartSteward = async () => {
    if (!onStartCoordinatorThread) return;
    setSubmitting(true);
    setError(null);
    try {
      await onStartCoordinatorThread(pulse);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(nextOpen) => {
        if (!nextOpen) onClose();
      }}
    >
      <DialogPopup
        aria-label={gt`${{ project: projectName }} Coordinator`}
        showCloseButton={false}
        className="max-h-[85vh] max-w-3xl overflow-hidden sm:max-w-3xl"
      >
        <div className="flex items-center justify-between gap-3 border-b border-border px-4 py-3">
          <div className="flex min-w-0 items-center gap-2.5">
            <span className="flex size-7 shrink-0 items-center justify-center rounded-lg bg-success/15 text-success">
              <BotIcon className="size-4" />
            </span>
            <div className="min-w-0">
              <div className="flex items-center gap-2">
                <h2 className="truncate text-sm font-semibold">
                  <T>
                    <Var>{projectName}</Var> Coordinator
                  </T>
                </h2>
                {pulse ? (
                  <Badge size="sm" variant="secondary">
                    {backendLabel(pulse.backend)}
                    {pulse.remoteSlug ? ` · ${pulse.remoteSlug}` : ""}
                  </Badge>
                ) : null}
              </div>
              <p className="truncate text-xs text-muted-foreground">
                <T>Pure Steward · Read-only repo · Isolated scratchpad · Topological Issue DAG</T>
              </p>
            </div>
          </div>
          <div className="flex items-center gap-1.5">
            {onStartCoordinatorThread ? (
              <Button
                size="sm"
                variant="default"
                onClick={() => void handleStartSteward()}
                disabled={submitting}
              >
                <BotIcon className="mr-1.5 size-3.5" />
                <T>Chat with Steward</T>
              </Button>
            ) : null}
            <Button
              size="icon-sm"
              variant="ghost"
              onClick={() => void reload()}
              disabled={loading}
              title={gt`Refresh DAG Pulse`}
            >
              <RefreshCwIcon className={loading ? "size-3.5 animate-spin" : "size-3.5"} />
            </Button>
            <Button size="icon-sm" variant="ghost" onClick={onClose} title={gt`Close`}>
              <XIcon className="size-4" />
            </Button>
          </div>
        </div>

        <div className="flex-1 space-y-4 overflow-y-auto p-4">
          {error ? (
            <div className="rounded-lg border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive">
              {error}
            </div>
          ) : !pulse ? (
            <div className="py-6 text-center text-xs text-muted-foreground">
              <T>Loading coordinator pulse…</T>
            </div>
          ) : null}

          {pulse?.dispatchPlan.recommendMabox ? (
            <div className="flex items-start justify-between gap-3 rounded-lg border border-warning/40 bg-warning/10 px-3 py-2.5">
              <div className="flex items-start gap-2">
                <CpuIcon className="mt-0.5 size-4 shrink-0 text-warning" />
                <div className="text-xs">
                  <div className="font-medium text-foreground">
                    <T>Unlock Parallel Throughput with Mabox MicroVMs</T>
                  </div>
                  <p className="mt-0.5 text-muted-foreground">
                    {pulse.dispatchPlan.maboxRecommendationReason}
                  </p>
                </div>
              </div>
              <Badge size="sm" variant="secondary">
                <T>L3 Isolated</T>
              </Badge>
            </div>
          ) : pulse?.dispatchPlan.maboxAvailable ? (
            <div className="flex items-center justify-between rounded-lg border border-success/30 bg-success/10 px-3 py-2 text-xs">
              <span className="flex items-center gap-2 font-medium text-success">
                <CpuIcon className="size-3.5" />
                <T>Mabox L3 MicroVM isolation active for parallel Ready Frontier dispatches</T>
              </span>
              <Button
                size="xs"
                variant="ghost"
                onClick={() => void handleToggleMaboxPreferred()}
                disabled={submitting}
              >
                {pulse.config.maboxPreferred ? <T>Mabox Default: ON</T> : <T>Mabox Default: OFF</T>}
              </Button>
            </div>
          ) : null}

          {pulse ? (
            <>
              <div className="grid grid-cols-5 gap-2 text-center">
                <div className="rounded-lg border border-border bg-muted/30 px-2 py-2">
                  <div className="text-base font-semibold text-success">
                    {pulse.plan.counts.ready}
                  </div>
                  <div className="text-2xs text-muted-foreground">
                    <T>Ready Frontier</T>
                  </div>
                </div>
                <div className="rounded-lg border border-border bg-muted/30 px-2 py-2">
                  <div className="text-base font-semibold text-info">
                    {pulse.plan.counts.running}
                  </div>
                  <div className="text-2xs text-muted-foreground">
                    <T>Running</T>
                  </div>
                </div>
                <div className="rounded-lg border border-border bg-muted/30 px-2 py-2">
                  <div className="text-base font-semibold text-warning">
                    {pulse.plan.counts.blocked}
                  </div>
                  <div className="text-2xs text-muted-foreground">
                    <T>Blocked</T>
                  </div>
                </div>
                <div className="rounded-lg border border-border bg-muted/30 px-2 py-2">
                  <div className="text-base font-semibold text-destructive">
                    {pulse.plan.counts.failed + pulse.plan.counts.blockedByFailure}
                  </div>
                  <div className="text-2xs text-muted-foreground">
                    <T>Failed</T>
                  </div>
                </div>
                <div className="rounded-lg border border-border bg-muted/30 px-2 py-2">
                  <div className="text-base font-semibold text-foreground">
                    {pulse.plan.counts.done}
                  </div>
                  <div className="text-2xs text-muted-foreground">
                    <T>Done</T>
                  </div>
                </div>
              </div>

              {pulse.plan.criticalPath.length > 0 ? (
                <div className="flex flex-wrap items-center gap-1.5 rounded-lg border border-border px-3 py-2 text-xs">
                  <LayersIcon className="size-3.5 text-muted-foreground" />
                  <span className="font-medium text-muted-foreground">
                    <T>Critical Path:</T>
                  </span>
                  {pulse.plan.criticalPath.map((key, idx) => (
                    <span key={key} className="flex items-center gap-1">
                      {idx > 0 ? <span className="text-muted-foreground">→</span> : null}
                      <Badge size="sm" variant="secondary">
                        {key}
                      </Badge>
                    </span>
                  ))}
                </div>
              ) : null}

              {pulse.conflicts.length > 0 ? (
                <div className="rounded-lg border border-destructive/40 bg-destructive/10 p-3 text-xs">
                  <div className="flex items-center gap-1.5 font-medium text-destructive">
                    <AlertTriangleIcon className="size-3.5" />
                    <T>Cross-Worktree File Conflicts Detected</T>
                  </div>
                  <ul className="mt-1.5 space-y-1 text-muted-foreground">
                    {pulse.conflicts.map((conflict) => (
                      <li key={conflict.filePath}>
                        <code>{conflict.filePath}</code> ({conflict.threadIds.join(", ")})
                      </li>
                    ))}
                  </ul>
                </div>
              ) : null}

              <div>
                <div className="mb-2 flex items-center justify-between gap-2">
                  <h3 className="text-xs font-semibold uppercase tracking-wide text-muted-foreground">
                    <T>
                      Ready Frontier (<Var>{pulse.dispatchPlan.items.length}</Var> /{" "}
                      <Var>{pulse.dispatchPlan.availableSlots}</Var> free slots)
                    </T>
                  </h3>
                  <span className="truncate text-2xs text-muted-foreground">
                    {pulse.scratchpadDir}
                  </span>
                </div>
                {pulse.dispatchPlan.items.length === 0 ? (
                  <div className="rounded-lg border border-dashed border-border px-3 py-4 text-center text-xs text-muted-foreground">
                    <T>
                      No ready issues on the topological frontier yet. Create issues below or link
                      GitHub, GitLab, or Linear milestones.
                    </T>
                  </div>
                ) : (
                  <div className="space-y-2">
                    {pulse.dispatchPlan.items.map((item) => (
                      <div
                        key={item.issue.node.key}
                        className="flex items-center justify-between gap-3 rounded-lg border border-border bg-card px-3 py-2"
                      >
                        <div className="min-w-0">
                          <div className="flex items-center gap-1.5">
                            <span className="font-mono text-xs font-semibold">
                              {item.issue.node.key}
                            </span>
                            <span className="truncate text-xs font-medium">
                              {item.issue.node.title}
                            </span>
                            {item.issue.onCriticalPath ? (
                              <Badge size="sm" variant="default">
                                <T>Critical</T>
                              </Badge>
                            ) : null}
                          </div>
                          <div className="mt-1 flex flex-wrap items-center gap-1.5 text-2xs text-muted-foreground">
                            <Badge size="sm" variant="secondary">
                              {item.route.target.providerInstanceId}
                              {item.route.target.model ? ` · ${item.route.target.model}` : ""}
                            </Badge>
                            <Badge size="sm" variant="secondary">
                              {item.isolation === "mabox" ? <T>Mabox L3</T> : <T>Worktree</T>}
                            </Badge>
                            {item.branchFromDep ? (
                              <span className="inline-flex items-center gap-0.5">
                                <GitBranchIcon className="size-3" />
                                <T>
                                  from <Var>{item.branchFromDep}</Var>
                                </T>
                              </span>
                            ) : null}
                            {item.route.status === "unavailable" ? (
                              <span className="text-destructive">{item.route.reason}</span>
                            ) : null}
                          </div>
                        </div>
                      </div>
                    ))}
                  </div>
                )}
              </div>

              <div className="grid grid-cols-1 gap-3 border-t border-border pt-3 sm:grid-cols-2">
                <div className="space-y-2">
                  <div className="text-xs font-medium">
                    <T>Create Issue Node</T>
                  </div>
                  <Input
                    size="sm"
                    placeholder={gt`Issue title (e.g. Define API contract)`}
                    value={newTitle}
                    onChange={(event) => setNewTitle(event.target.value)}
                  />
                  <div className="flex gap-1.5">
                    <Input
                      size="sm"
                      placeholder={gt`Labels (comma-separated, e.g. spec, rust)`}
                      value={newLabels}
                      onChange={(event) => setNewLabels(event.target.value)}
                    />
                    <Button
                      size="sm"
                      onClick={() => void handleCreateIssue()}
                      disabled={submitting || newTitle.trim().length === 0}
                    >
                      <PlusIcon className="mr-1 size-3.5" />
                      <T>Add</T>
                    </Button>
                  </div>
                </div>

                <div className="space-y-2">
                  <div className="text-xs font-medium">
                    <T>Add blocks Dependency Edge</T>
                  </div>
                  <div className="flex items-center gap-1.5">
                    <Input
                      size="sm"
                      placeholder={gt`Upstream (e.g. #1)`}
                      value={blockFrom}
                      onChange={(event) => setBlockFrom(event.target.value)}
                    />
                    <span className="text-xs text-muted-foreground">→</span>
                    <Input
                      size="sm"
                      placeholder={gt`Blocked (e.g. #2)`}
                      value={blockTo}
                      onChange={(event) => setBlockTo(event.target.value)}
                    />
                    <Button
                      size="sm"
                      variant="secondary"
                      onClick={() => void handleAddBlock()}
                      disabled={submitting || !blockFrom.trim() || !blockTo.trim()}
                    >
                      <T>Link</T>
                    </Button>
                  </div>
                </div>
              </div>
            </>
          ) : null}
        </div>
      </DialogPopup>
    </Dialog>
  );
}
