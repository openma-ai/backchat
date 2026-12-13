import {
  EnvironmentId,
  PRIMARY_LOCAL_ENVIRONMENT_ID,
  ProviderInstanceId,
  ThreadId,
  type IssueTrackerKind,
  type ProjectId,
  type ScopedThreadRef,
  type ServerProvider,
} from "@t3tools/contracts";
import { T, useGT, Var } from "gt-react";
import {
  AlertTriangleIcon,
  CircleAlertIcon,
  CircleCheckIcon,
  CircleDashedIcon,
  CircleDotDashedIcon,
  CircleDotIcon,
  CpuIcon,
  ExternalLinkIcon,
  GitBranchIcon,
  MessageSquareIcon,
  MessageSquarePlusIcon,
  PanelRightOpenIcon,
  PlusIcon,
  RefreshCwIcon,
  XIcon,
  ZapIcon,
} from "lucide-react";
import { useEffect, useState } from "react";

import { useEnvironmentSettings } from "~/hooks/useSettings";
import { cn } from "~/lib/utils";
import { getCustomModelOptionsByInstance } from "~/modelSelection";
import {
  isProviderInstancePickerReady,
  providerInstanceEntriesFor,
  type ProviderInstanceEntry,
} from "~/providerInstances";
import { useRightPanelStore } from "~/rightPanelStore";
import { useEnvironmentProviders } from "~/state/environments";
import { EMPTY_SERVER_PROVIDERS } from "~/state/server";
import { ProviderModelPicker } from "../chat/ProviderModelPicker";
import { issueTrackerPresentation } from "../issue/issuePresentation";
import { PULL_REQUEST_STATE_PRESENTATION } from "../pullRequest/pullRequestIcons";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import { SharedTooltipTrigger } from "../ui/shared-tooltip";
import {
  addCoordinatorBlockEdge,
  createCoordinatorIssue,
  fetchCoordinatorPulse,
  removeCoordinatorBlockEdge,
  startCoordinatorIssueThread,
  updateCoordinatorConfig,
  updateCoordinatorIssueMeta,
  type CoordinatorFrontierItemDto,
  type CoordinatorIssueMetaDto,
  type CoordinatorLinkedPullRequestDto,
  type CoordinatorPlannedIssueDto,
  type CoordinatorPulseDto,
  type CoordinatorRouteTargetDto,
} from "./coordinatorApi";

type IssueFilter = "all" | "ready" | "running" | "blocked" | "failed" | "done";

const LANE_PRESENTATION: Record<
  CoordinatorPlannedIssueDto["lane"],
  {
    readonly Icon: typeof CircleDotIcon;
    readonly toneClassName: string;
  }
> = {
  ready: {
    Icon: CircleDotIcon,
    toneClassName: "text-success",
  },
  running: {
    Icon: CircleDotDashedIcon,
    toneClassName: "text-info",
  },
  in_review: {
    Icon: CircleDotDashedIcon,
    toneClassName: "text-info",
  },
  blocked: {
    Icon: CircleDashedIcon,
    toneClassName: "text-warning",
  },
  failed: {
    Icon: CircleAlertIcon,
    toneClassName: "text-destructive",
  },
  blocked_by_failure: {
    Icon: CircleAlertIcon,
    toneClassName: "text-destructive",
  },
  done: {
    Icon: CircleCheckIcon,
    toneClassName: "text-muted-foreground",
  },
};

function resolveEntryDefaultModel(entry: ProviderInstanceEntry | undefined): string {
  if (!entry) return "";
  return entry.models.find((candidate) => candidate.isDefault)?.slug ?? entry.models[0]?.slug ?? "";
}

function resolveRouteDisplayTarget(
  target: CoordinatorRouteTargetDto | null | undefined,
  entries: ReadonlyArray<ProviderInstanceEntry>,
): { readonly instanceId: ProviderInstanceId; readonly model: string } | null {
  if (entries.length === 0) return null;
  const preferredId = target?.providerInstanceId;
  const matchedEntry =
    (preferredId
      ? entries.find((entry) => (entry.instanceId as string) === preferredId)
      : undefined) ??
    entries.find(isProviderInstancePickerReady) ??
    entries[0];
  if (!matchedEntry) return null;
  const model = target?.model?.trim() || resolveEntryDefaultModel(matchedEntry);
  return {
    instanceId: matchedEntry.instanceId,
    model,
  };
}

function buildUpdatedMeta(
  existing: CoordinatorIssueMetaDto | null | undefined,
  patch: {
    readonly route?: CoordinatorRouteTargetDto | null;
    readonly isolation?: "mabox" | "worktree" | null;
  },
): CoordinatorIssueMetaDto {
  const nextRoute = patch.route === undefined ? existing?.route : (patch.route ?? undefined);
  const nextIsolation =
    patch.isolation === undefined ? existing?.isolation : (patch.isolation ?? undefined);
  return {
    version: 1,
    ...(existing?.phase !== undefined ? { phase: existing.phase } : {}),
    ...(nextRoute !== undefined ? { route: nextRoute } : {}),
    ...(existing?.branchFromDep !== undefined ? { branchFromDep: existing.branchFromDep } : {}),
    ...(nextIsolation !== undefined ? { isolation: nextIsolation } : {}),
    ...(existing?.verifyCmd !== undefined ? { verifyCmd: existing.verifyCmd } : {}),
    ...(existing?.blocks !== undefined ? { blocks: existing.blocks } : {}),
  };
}

export interface CoordinatorIssuesPanelProps {
  readonly environmentId?: EnvironmentId;
  readonly projectId: string;
  readonly projectName: string;
  readonly threadRef?: ScopedThreadRef | null;
  readonly onNavigateToThread?: ((threadId: ThreadId) => void) | undefined;
  /** Optional provider snapshot override used in isolated browser tests. */
  readonly providersOverride?: ReadonlyArray<ServerProvider>;
}

export function CoordinatorIssuesPanel({
  environmentId = EnvironmentId.make(PRIMARY_LOCAL_ENVIRONMENT_ID),
  projectId,
  threadRef = null,
  onNavigateToThread,
  providersOverride,
}: CoordinatorIssuesPanelProps) {
  const gt = useGT();
  const providersByEnvironment = useEnvironmentProviders();
  const settings = useEnvironmentSettings(environmentId);
  const providers =
    providersOverride ?? providersByEnvironment.get(environmentId) ?? EMPTY_SERVER_PROVIDERS;

  const [pulse, setPulse] = useState<CoordinatorPulseDto | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [filter, setFilter] = useState<IssueFilter>("all");
  const [composerOpen, setComposerOpen] = useState(false);
  const [newTitle, setNewTitle] = useState("");
  const [newLabels, setNewLabels] = useState("");
  const [newRouteOverride, setNewRouteOverride] = useState<CoordinatorRouteTargetDto | null>(null);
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
    }
    setLoading(false);
  };

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- fetches coordinator issue graph when the right panel opens for a project
  useEffect(() => {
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
  }, [projectId]);

  const instanceEntries = providerInstanceEntriesFor(providers, settings, projectId as ProjectId);

  const frontierByKey = new Map<string, CoordinatorFrontierItemDto>();
  for (const item of pulse?.dispatchPlan?.items ?? []) {
    frontierByKey.set(item.issue.node.key, item);
  }

  const rawDefaultTarget: CoordinatorRouteTargetDto | null =
    pulse?.config?.defaultTarget ?? pulse?.dispatchPlan?.items?.[0]?.route.target ?? null;
  const resolvedDefaultPicker = resolveRouteDisplayTarget(rawDefaultTarget, instanceEntries);
  const modelOptionsByInstance = getCustomModelOptionsByInstance(
    settings,
    providers,
    resolvedDefaultPicker?.instanceId ?? null,
    resolvedDefaultPicker?.model ?? null,
  );
  const composerPicker = resolveRouteDisplayTarget(
    newRouteOverride ?? rawDefaultTarget,
    instanceEntries,
  );

  const handleDefaultTargetChange = async (instanceId: ProviderInstanceId, model: string) => {
    setSubmitting(true);
    setError(null);
    try {
      await updateCoordinatorConfig({
        projectId,
        defaultTarget: {
          providerInstanceId: instanceId as string,
          ...(model.trim().length > 0 ? { model } : {}),
        },
      });
      await reload();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
    setSubmitting(false);
  };

  const handleIssueRouteChange = async (
    item: CoordinatorPlannedIssueDto,
    route: CoordinatorRouteTargetDto | null,
  ) => {
    setSubmitting(true);
    setError(null);
    try {
      const nextMeta = buildUpdatedMeta(item.node.meta, { route });
      await updateCoordinatorIssueMeta({
        projectId,
        issueKey: item.node.key,
        meta: nextMeta,
      });
      await reload();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
    setSubmitting(false);
  };

  const handleIssueIsolationToggle = async (
    item: CoordinatorPlannedIssueDto,
    currentIsolation: "mabox" | "worktree",
  ) => {
    setSubmitting(true);
    setError(null);
    try {
      const nextIsolation = currentIsolation === "mabox" ? "worktree" : "mabox";
      const nextMeta = buildUpdatedMeta(item.node.meta, { isolation: nextIsolation });
      await updateCoordinatorIssueMeta({
        projectId,
        issueKey: item.node.key,
        meta: nextMeta,
      });
      await reload();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
    setSubmitting(false);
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
        isolation: pulse?.dispatchPlan?.maboxAvailable ? "mabox" : "worktree",
        ...(newRouteOverride?.providerInstanceId
          ? {
              providerInstanceId: newRouteOverride.providerInstanceId,
              ...(newRouteOverride.model ? { model: newRouteOverride.model } : {}),
            }
          : {}),
      });
      setNewTitle("");
      setNewLabels("");
      setNewRouteOverride(null);
      setComposerOpen(false);
      await reload();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
    setSubmitting(false);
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
    }
    setSubmitting(false);
  };

  const handleRemoveBlock = async (fromKey: string, toKey: string) => {
    setSubmitting(true);
    setError(null);
    try {
      await removeCoordinatorBlockEdge({ projectId, fromKey, toKey });
      await reload();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
    setSubmitting(false);
  };

  const handleOpenNativeIssue = (item: CoordinatorPlannedIssueDto) => {
    const ref = item.node.issueRef;
    if (!ref || !threadRef) return;
    useRightPanelStore.getState().openIssue(threadRef, {
      environmentId,
      projectId: projectId as ProjectId,
      tracker: ref.tracker as IssueTrackerKind,
      host: ref.host,
      scope: ref.scope,
      key: ref.key,
    });
  };

  const handleOpenLinkedThreadInMain = (linkedThreadId: string) => {
    const targetId = ThreadId.make(linkedThreadId);
    if (onNavigateToThread) {
      onNavigateToThread(targetId);
      return;
    }
    if (threadRef) {
      useRightPanelStore.getState().openThread(threadRef, targetId);
    }
  };

  const handleOpenLinkedThreadInSidePane = (linkedThreadId: string) => {
    if (!threadRef) return;
    useRightPanelStore.getState().openThread(threadRef, ThreadId.make(linkedThreadId));
  };

  const handleOpenLinkedPullRequest = (pr: CoordinatorLinkedPullRequestDto) => {
    if (!threadRef) return;
    useRightPanelStore.getState().openPullRequest(threadRef, {
      environmentId,
      projectId: projectId as ProjectId,
      repository: pr.repository,
      number: pr.number,
      ...(pr.host ? { host: pr.host } : {}),
    });
  };

  const handleStartIssueThread = async (
    item: CoordinatorPlannedIssueDto,
    rowPicker: { readonly instanceId: ProviderInstanceId; readonly model: string } | null,
  ) => {
    setSubmitting(true);
    setError(null);
    try {
      const started = await startCoordinatorIssueThread({
        projectId,
        issueKey: item.node.key,
        title: item.node.title,
        ...(item.node.url ? { url: item.node.url } : {}),
        ...(item.node.issueRef ? { issueRef: item.node.issueRef } : {}),
        ...(rowPicker
          ? {
              modelSelection: {
                instanceId: rowPicker.instanceId as string,
                model: rowPicker.model,
              },
            }
          : {}),
      });
      await reload();
      handleOpenLinkedThreadInMain(started.threadId);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
    setSubmitting(false);
  };

  const handleToggleMaboxPreferred = async () => {
    if (!pulse) return;
    setSubmitting(true);
    setError(null);
    try {
      await updateCoordinatorConfig({
        projectId,
        maboxPreferred: !pulse.config.maboxPreferred,
      });
      await reload();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    }
    setSubmitting(false);
  };

  const laneLabel = (lane: CoordinatorPlannedIssueDto["lane"]) => {
    switch (lane) {
      case "ready":
        return gt`Ready`;
      case "running":
        return gt`Running`;
      case "in_review":
        return gt`In review`;
      case "blocked":
        return gt`Blocked`;
      case "failed":
        return gt`Failed`;
      case "blocked_by_failure":
        return gt`Blocked by failure`;
      case "done":
        return gt`Done`;
    }
  };

  const needsYouWorkers = pulse?.needsYou ?? [];
  const needsAttentionLabel = gt`Needs attention`;
  const allIssues = pulse?.plan?.issues ?? [];
  const filteredIssues = allIssues.filter((item) => {
    switch (filter) {
      case "all":
        return true;
      case "ready":
        return item.lane === "ready";
      case "running":
        return item.lane === "running" || item.lane === "in_review";
      case "blocked":
        return item.lane === "blocked";
      case "failed":
        return item.lane === "failed" || item.lane === "blocked_by_failure";
      case "done":
        return item.lane === "done";
    }
  });

  const counts = pulse?.plan?.counts;
  const allFilters: ReadonlyArray<{
    readonly id: IssueFilter;
    readonly label: string;
    readonly count: number;
    readonly hideWhenEmpty?: boolean;
  }> = [
    { id: "all", label: gt`All`, count: counts?.total ?? 0 },
    { id: "ready", label: gt`Ready`, count: counts?.ready ?? 0 },
    {
      id: "running",
      label: gt`Active`,
      count: (counts?.running ?? 0) + (counts?.inReview ?? 0),
    },
    { id: "blocked", label: gt`Blocked`, count: counts?.blocked ?? 0 },
    {
      id: "failed",
      label: gt`Failed`,
      count: (counts?.failed ?? 0) + (counts?.blockedByFailure ?? 0),
      hideWhenEmpty: true,
    },
    {
      id: "done",
      label: gt`Done`,
      count: counts?.done ?? 0,
      hideWhenEmpty: true,
    },
  ];
  const visibleFilters = allFilters.filter(
    (entry) => !entry.hideWhenEmpty || entry.count > 0 || filter === entry.id,
  );

  const trackerPresentation = pulse ? issueTrackerPresentation(pulse.backend) : null;
  const criticalPath = pulse?.plan?.criticalPath ?? [];
  const defaultIsolation: "mabox" | "worktree" =
    pulse?.dispatchPlan?.maboxAvailable && pulse?.config?.maboxPreferred ? "mabox" : "worktree";

  return (
    <div
      data-testid="coordinator-issues-panel"
      className="flex h-full min-h-0 flex-col bg-background text-foreground"
    >
      <div className="flex items-center justify-between gap-2 border-b border-border/60 px-2.5 py-1.5">
        <div className="flex min-w-0 items-center gap-1.5">
          <span className="shrink-0 text-2xs text-muted-foreground">
            <T>Worker</T>
          </span>
          {resolvedDefaultPicker ? (
            <ProviderModelPicker
              environmentId={environmentId}
              activeInstanceId={resolvedDefaultPicker.instanceId}
              model={resolvedDefaultPicker.model}
              lockedProvider={null}
              instanceEntries={instanceEntries}
              modelOptionsByInstance={modelOptionsByInstance}
              size="xs"
              compact
              popupAlign="start"
              disabled={submitting}
              triggerAriaLabel={gt`Default worker harness and model`}
              triggerClassName="max-w-44"
              onInstanceModelChange={(instanceId, model) =>
                void handleDefaultTargetChange(instanceId, model)
              }
            />
          ) : rawDefaultTarget ? (
            <span className="truncate font-mono text-2xs text-muted-foreground">
              {rawDefaultTarget.providerInstanceId}
              {rawDefaultTarget.model ? ` / ${rawDefaultTarget.model}` : ""}
            </span>
          ) : (
            <span className="text-2xs text-muted-foreground">
              <T>Auto</T>
            </span>
          )}
        </div>
        <div className="flex shrink-0 items-center gap-0.5">
          {pulse?.dispatchPlan?.maboxAvailable ? (
            <SharedTooltipTrigger
              render={
                <Button
                  size="xs"
                  variant="ghost"
                  onClick={() => void handleToggleMaboxPreferred()}
                  disabled={submitting}
                  aria-label={gt`Toggle default Mabox microVM isolation`}
                />
              }
              label={
                pulse.config.maboxPreferred
                  ? gt`Default isolation: Mabox microVM (click to switch to Worktree)`
                  : gt`Default isolation: Git Worktree (click to switch to Mabox microVM)`
              }
            >
              <CpuIcon
                className={cn(
                  "size-3.5",
                  pulse.config.maboxPreferred ? "text-success" : "text-muted-foreground",
                )}
              />
              <span className="text-muted-foreground">
                {pulse.config.maboxPreferred ? <T>Mabox</T> : <T>Worktree</T>}
              </span>
            </SharedTooltipTrigger>
          ) : null}
          <Button
            size="icon-xs"
            variant={composerOpen ? "secondary" : "ghost"}
            onClick={() => setComposerOpen((open) => !open)}
            aria-label={gt`Add issue or dependency`}
          >
            <PlusIcon className="size-3.5" />
          </Button>
          <Button
            size="icon-xs"
            variant="ghost"
            onClick={() => void reload()}
            disabled={loading}
            aria-label={gt`Refresh issues`}
          >
            <RefreshCwIcon className={cn("size-3.5", loading && "animate-spin")} />
          </Button>
        </div>
      </div>

      {composerOpen ? (
        <div className="space-y-2 border-b border-border/60 bg-muted/20 px-3 py-2.5">
          <div className="space-y-1.5">
            <Input
              size="sm"
              placeholder={gt`New issue title`}
              value={newTitle}
              onChange={(event) => setNewTitle(event.target.value)}
              onKeyDown={(event) => {
                if (event.key === "Enter") void handleCreateIssue();
              }}
            />
            <div className="flex items-center gap-1.5">
              <Input
                size="sm"
                placeholder={gt`Labels (comma-separated)`}
                value={newLabels}
                onChange={(event) => setNewLabels(event.target.value)}
              />
              {composerPicker ? (
                <ProviderModelPicker
                  environmentId={environmentId}
                  activeInstanceId={composerPicker.instanceId}
                  model={composerPicker.model}
                  lockedProvider={null}
                  instanceEntries={instanceEntries}
                  modelOptionsByInstance={modelOptionsByInstance}
                  size="xs"
                  compact
                  popupAlign="end"
                  disabled={submitting}
                  triggerAriaLabel={gt`New issue harness and model`}
                  triggerClassName="max-w-36 border-border/60"
                  onInstanceModelChange={(instanceId, model) =>
                    setNewRouteOverride({
                      providerInstanceId: instanceId as string,
                      ...(model.trim().length > 0 ? { model } : {}),
                    })
                  }
                />
              ) : null}
              <Button
                size="sm"
                onClick={() => void handleCreateIssue()}
                disabled={submitting || newTitle.trim().length === 0}
              >
                <T>Add</T>
              </Button>
            </div>
          </div>
          <div className="flex items-center gap-1.5 border-t border-border/50 pt-2">
            <Input
              size="sm"
              placeholder={gt`Upstream (#1)`}
              value={blockFrom}
              onChange={(event) => setBlockFrom(event.target.value)}
            />
            <span className="text-2xs text-muted-foreground">→</span>
            <Input
              size="sm"
              placeholder={gt`Blocks (#2)`}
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
      ) : null}

      <div className="flex items-center gap-0.5 overflow-x-auto border-b border-border/40 px-2 py-1">
        {visibleFilters.map((item) => (
          <button
            key={item.id}
            type="button"
            onClick={() => setFilter(item.id)}
            className={cn(
              "inline-flex shrink-0 cursor-pointer items-center gap-1 rounded-md px-2 py-1 text-2xs font-medium transition-colors",
              filter === item.id
                ? "bg-accent text-foreground"
                : "text-muted-foreground hover:bg-accent/50 hover:text-foreground",
            )}
          >
            <span>{item.label}</span>
            <span className="tabular-nums opacity-65">{item.count}</span>
          </button>
        ))}
      </div>

      {error ? (
        <div className="mx-2.5 mt-2 rounded-md border border-destructive/40 bg-destructive/10 px-2.5 py-1.5 text-xs text-destructive">
          {error}
        </div>
      ) : null}

      {needsYouWorkers.length > 0 ? (
        <section
          data-testid="coordinator-needs-attention"
          aria-label={needsAttentionLabel}
          className="mx-2.5 mt-2 rounded-md border border-warning/40 bg-warning/10 px-2.5 py-2 text-2xs"
        >
          <div className="flex items-center justify-between gap-2 font-medium text-warning-foreground">
            <span className="flex items-center gap-1.5">
              <AlertTriangleIcon className="size-3 shrink-0 text-warning" aria-hidden="true" />
              <span>{needsAttentionLabel}</span>
            </span>
            <span className="tabular-nums opacity-80">{needsYouWorkers.length}</span>
          </div>
          <ul className="mt-1.5 max-h-40 space-y-1 overflow-y-auto">
            {needsYouWorkers.map((worker) => {
              const statusLabel =
                worker.status === "needs_approval"
                  ? gt`Approval`
                  : worker.status === "needs_input"
                    ? gt`Input needed`
                    : gt`Failed`;
              return (
                <li
                  key={worker.threadId}
                  data-testid={`coordinator-needs-attention-${worker.threadId}`}
                  className="flex items-center gap-1 rounded border border-border/50 bg-background/80 transition-colors hover:bg-accent/60"
                >
                  <button
                    type="button"
                    disabled={!onNavigateToThread && !threadRef}
                    onClick={() => handleOpenLinkedThreadInMain(worker.threadId)}
                    className="flex min-w-0 flex-1 cursor-pointer items-center justify-between gap-2 px-2 py-1 text-left disabled:cursor-default"
                  >
                    <span className="flex min-w-0 items-center gap-1.5">
                      <MessageSquareIcon
                        className="size-3 shrink-0 text-muted-foreground"
                        aria-hidden="true"
                      />
                      {worker.issueKey ? (
                        <span className="shrink-0 font-mono text-2xs text-muted-foreground tabular-nums">
                          {worker.issueKey}
                        </span>
                      ) : null}
                      <span className="truncate text-xs text-foreground">{worker.title}</span>
                    </span>
                    <span
                      className={cn(
                        "shrink-0 rounded px-1.5 py-0.5 text-3xs font-medium",
                        worker.status === "failed"
                          ? "bg-destructive/15 text-destructive"
                          : "bg-warning/15 text-warning-foreground",
                      )}
                    >
                      {statusLabel}
                    </span>
                  </button>
                  {threadRef && onNavigateToThread ? (
                    <SharedTooltipTrigger
                      label={gt`Open ${{ title: worker.title }} in side pane`}
                      render={
                        <button
                          type="button"
                          onClick={() => handleOpenLinkedThreadInSidePane(worker.threadId)}
                          aria-label={gt`Open ${{ title: worker.title }} in side pane`}
                          className="inline-flex shrink-0 cursor-pointer items-center self-stretch border-l border-border/50 px-1.5 text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                        />
                      }
                    >
                      <PanelRightOpenIcon className="size-3" aria-hidden="true" />
                    </SharedTooltipTrigger>
                  ) : null}
                </li>
              );
            })}
          </ul>
        </section>
      ) : null}

      {pulse && pulse.conflicts.length > 0 ? (
        <div className="mx-2.5 mt-2 rounded-md border border-destructive/40 bg-destructive/10 px-2.5 py-2 text-2xs">
          <div className="flex items-center gap-1.5 font-medium text-destructive">
            <AlertTriangleIcon className="size-3 shrink-0" />
            <T>Worktree File Conflicts</T>
          </div>
          <ul className="mt-1 space-y-0.5 text-muted-foreground">
            {pulse.conflicts.map((conflict) => (
              <li key={conflict.filePath} className="truncate font-mono">
                {conflict.filePath}
              </li>
            ))}
          </ul>
        </div>
      ) : null}

      <div className="min-h-0 flex-1 overflow-y-auto overscroll-contain p-1.5">
        {!pulse && !error ? (
          <div className="px-4 py-8 text-center text-xs text-muted-foreground">
            <T>Loading managed issues…</T>
          </div>
        ) : filteredIssues.length === 0 ? (
          <div className="px-4 py-8 text-center text-xs text-muted-foreground">
            {allIssues.length === 0 ? (
              <T>
                No managed issues yet. Ask the Steward in chat to break down a milestone, or click +
                above.
              </T>
            ) : (
              <T>No issues match this filter.</T>
            )}
          </div>
        ) : (
          <ul className="space-y-0.5">
            {filteredIssues.map((item) => {
              const frontier = frontierByKey.get(item.node.key);
              const lanePresentation = LANE_PRESENTATION[item.lane];
              const laneText = laneLabel(item.lane);
              const LaneIcon = lanePresentation.Icon;
              const explicitRoute = item.node.meta?.route ?? null;
              const effectiveRoute = explicitRoute ?? frontier?.route.target ?? rawDefaultTarget;
              const rowPicker = resolveRouteDisplayTarget(effectiveRoute, instanceEntries);
              const effectiveIsolation: "mabox" | "worktree" =
                item.node.meta?.isolation ?? frontier?.isolation ?? defaultIsolation;
              const hasExplicitIsolation = item.node.meta?.isolation !== undefined;

              return (
                <li
                  key={item.node.key}
                  data-testid={`coordinator-issue-${item.node.key}`}
                  className="group rounded-md px-2.5 py-2 transition-colors hover:bg-accent/50"
                >
                  <div className="flex items-start gap-2">
                    <SharedTooltipTrigger
                      render={<span className="mt-0.5 inline-flex shrink-0" />}
                      label={laneText}
                    >
                      <LaneIcon
                        role="img"
                        aria-label={laneText}
                        className={cn("size-3.5 shrink-0", lanePresentation.toneClassName)}
                      />
                    </SharedTooltipTrigger>

                    <div className="min-w-0 flex-1">
                      <div className="flex items-start justify-between gap-1.5">
                        <div className="min-w-0 flex-1">
                          {item.node.issueRef && threadRef ? (
                            <button
                              type="button"
                              onClick={() => handleOpenNativeIssue(item)}
                              className="cursor-pointer text-left hover:underline"
                            >
                              <span className="mr-1.5 font-mono text-xs text-muted-foreground tabular-nums">
                                {item.node.key}
                              </span>
                              <span className="text-xs leading-snug text-foreground">
                                {item.node.title}
                              </span>
                            </button>
                          ) : (
                            <>
                              <span className="mr-1.5 font-mono text-xs text-muted-foreground tabular-nums">
                                {item.node.key}
                              </span>
                              <span className="text-xs leading-snug text-foreground">
                                {item.node.title}
                              </span>
                            </>
                          )}
                        </div>
                        <div className="flex shrink-0 items-center gap-1 pt-0.5">
                          {item.onCriticalPath ? (
                            <SharedTooltipTrigger
                              render={<span className="inline-flex shrink-0" />}
                              label={gt`On critical path`}
                            >
                              <ZapIcon
                                aria-label={gt`Critical path`}
                                className="size-3 text-warning/80"
                              />
                            </SharedTooltipTrigger>
                          ) : null}
                          {item.node.url ? (
                            <a
                              href={item.node.url}
                              target="_blank"
                              rel="noreferrer"
                              className="shrink-0 text-muted-foreground opacity-0 transition-opacity group-hover:opacity-100 hover:text-foreground focus-visible:opacity-100"
                              aria-label={gt`Open in tracker`}
                            >
                              <ExternalLinkIcon className="size-3" />
                            </a>
                          ) : null}
                        </div>
                      </div>

                      <div className="mt-1 flex flex-wrap items-center gap-x-1.5 gap-y-1 text-2xs text-muted-foreground">
                        {rowPicker ? (
                          <span className="inline-flex items-center gap-0.5">
                            <ProviderModelPicker
                              environmentId={environmentId}
                              activeInstanceId={rowPicker.instanceId}
                              model={rowPicker.model}
                              lockedProvider={null}
                              instanceEntries={instanceEntries}
                              modelOptionsByInstance={modelOptionsByInstance}
                              size="xs"
                              compact
                              popupAlign="start"
                              disabled={submitting}
                              triggerAriaLabel={gt`Select harness and model for ${{ key: item.node.key }}`}
                              triggerClassName={cn(
                                "-ml-1 h-5 max-w-40 px-1 text-2xs",
                                explicitRoute
                                  ? "text-foreground/90 dark:text-foreground/85"
                                  : "text-muted-foreground",
                              )}
                              onInstanceModelChange={(instanceId, model) =>
                                void handleIssueRouteChange(item, {
                                  providerInstanceId: instanceId as string,
                                  ...(model.trim().length > 0 ? { model } : {}),
                                })
                              }
                            />
                            {explicitRoute ? (
                              <SharedTooltipTrigger
                                render={
                                  <button
                                    type="button"
                                    disabled={submitting}
                                    onClick={() => void handleIssueRouteChange(item, null)}
                                    aria-label={gt`Reset ${{ key: item.node.key }} to default worker`}
                                    className="hidden size-4 cursor-pointer items-center justify-center rounded text-muted-foreground/70 group-hover:inline-flex hover:bg-accent hover:text-foreground focus-visible:inline-flex"
                                  />
                                }
                                label={gt`Reset to project default`}
                              >
                                <XIcon className="size-2.5" />
                              </SharedTooltipTrigger>
                            ) : null}
                          </span>
                        ) : effectiveRoute ? (
                          <span className="font-mono text-2xs text-muted-foreground">
                            {effectiveRoute.providerInstanceId}
                            {effectiveRoute.model ? ` · ${effectiveRoute.model}` : ""}
                          </span>
                        ) : null}

                        {pulse?.dispatchPlan?.maboxAvailable || hasExplicitIsolation ? (
                          <>
                            <span className="opacity-40">·</span>
                            <SharedTooltipTrigger
                              render={
                                <button
                                  type="button"
                                  disabled={submitting}
                                  onClick={() =>
                                    void handleIssueIsolationToggle(item, effectiveIsolation)
                                  }
                                  aria-label={gt`Toggle isolation for ${{ key: item.node.key }}`}
                                  className={cn(
                                    "cursor-pointer rounded px-1 py-0.5 text-2xs transition-colors hover:bg-accent hover:text-foreground",
                                    hasExplicitIsolation
                                      ? "text-foreground/80"
                                      : "text-muted-foreground",
                                  )}
                                />
                              }
                              label={
                                effectiveIsolation === "mabox"
                                  ? gt`Mabox microVM isolation (click to switch to Worktree)`
                                  : gt`Git Worktree isolation (click to switch to Mabox microVM)`
                              }
                            >
                              {effectiveIsolation === "mabox" ? <T>Mabox</T> : <T>Worktree</T>}
                            </SharedTooltipTrigger>
                          </>
                        ) : null}

                        {frontier?.branchFromDep ? (
                          <>
                            <span className="opacity-40">·</span>
                            <span className="inline-flex items-center gap-0.5 font-mono">
                              <GitBranchIcon className="size-2.5" />
                              <Var>{frontier.branchFromDep}</Var>
                            </span>
                          </>
                        ) : null}

                        {item.blockedBy.length > 0 ? (
                          <>
                            <span className="opacity-40">·</span>
                            <span className="inline-flex flex-wrap items-center gap-1 font-mono">
                              {item.blockedBy.map((depKey) => (
                                <span
                                  key={depKey}
                                  className="inline-flex items-center gap-0.5 rounded bg-muted/60 px-1 py-px"
                                >
                                  <span>← {depKey}</span>
                                  <button
                                    type="button"
                                    disabled={submitting}
                                    onClick={() => void handleRemoveBlock(depKey, item.node.key)}
                                    aria-label={gt`Remove dependency ${{ from: depKey }} blocks ${{ to: item.node.key }}`}
                                    className="cursor-pointer text-muted-foreground/70 hover:text-foreground"
                                  >
                                    <XIcon className="size-2.5" />
                                  </button>
                                </span>
                              ))}
                            </span>
                          </>
                        ) : null}

                        {item.blocks.length > 0 ? (
                          <>
                            <span className="opacity-40">·</span>
                            <span className="font-mono">→ {item.blocks.join(", ")}</span>
                          </>
                        ) : null}

                        {(item.node.linkedThreads ?? []).length > 0 ? (
                          (item.node.linkedThreads ?? []).map((linked) => (
                            <span
                              key={linked.threadId}
                              className="inline-flex max-w-44 items-center overflow-hidden rounded border border-border/60 bg-accent/40 text-3xs text-foreground/85"
                            >
                              <SharedTooltipTrigger
                                label={gt`Open ${{ title: linked.title }} in main view`}
                                render={
                                  <button
                                    type="button"
                                    disabled={!onNavigateToThread && !threadRef}
                                    onClick={() => handleOpenLinkedThreadInMain(linked.threadId)}
                                    className="inline-flex min-w-0 flex-1 cursor-pointer items-center gap-1 px-1 py-px transition-colors hover:bg-accent disabled:cursor-default"
                                  />
                                }
                              >
                                <MessageSquareIcon className="size-2.5 shrink-0 text-muted-foreground" />
                                <span className="truncate">{linked.title}</span>
                              </SharedTooltipTrigger>
                              {threadRef && onNavigateToThread ? (
                                <SharedTooltipTrigger
                                  label={gt`Open ${{ title: linked.title }} in side pane`}
                                  render={
                                    <button
                                      type="button"
                                      onClick={() =>
                                        handleOpenLinkedThreadInSidePane(linked.threadId)
                                      }
                                      aria-label={gt`Open ${{ title: linked.title }} in side pane`}
                                      className="inline-flex shrink-0 cursor-pointer items-center border-l border-border/50 px-1 py-px text-muted-foreground transition-colors hover:bg-accent hover:text-foreground"
                                    />
                                  }
                                >
                                  <PanelRightOpenIcon className="size-2.5" />
                                </SharedTooltipTrigger>
                              ) : null}
                            </span>
                          ))
                        ) : (
                          <SharedTooltipTrigger
                            label={gt`Start thread for ${{ key: item.node.key }}`}
                            render={
                              <button
                                type="button"
                                disabled={submitting}
                                onClick={() => void handleStartIssueThread(item, rowPicker)}
                                className="inline-flex cursor-pointer items-center gap-1 rounded border border-border/50 px-1 py-px text-3xs text-muted-foreground transition-colors hover:border-border hover:bg-accent hover:text-foreground disabled:opacity-50"
                              />
                            }
                          >
                            <MessageSquarePlusIcon className="size-2.5 shrink-0" />
                            <span>
                              <T>Start thread</T>
                            </span>
                          </SharedTooltipTrigger>
                        )}

                        {(item.node.linkedPullRequests ?? []).map((pr) => {
                          const prPresentation =
                            pr.state === "merged"
                              ? PULL_REQUEST_STATE_PRESENTATION.merged
                              : pr.state === "closed"
                                ? PULL_REQUEST_STATE_PRESENTATION.closed
                                : pr.isDraft
                                  ? PULL_REQUEST_STATE_PRESENTATION.draft
                                  : PULL_REQUEST_STATE_PRESENTATION.open;
                          const PrIcon = prPresentation.Icon;
                          return (
                            <SharedTooltipTrigger
                              key={`${pr.host}:${pr.repository}#${pr.number}`}
                              label={
                                pr.state === "merged"
                                  ? gt`Merged PR #${{ number: pr.number }}`
                                  : pr.isDraft
                                    ? gt`Draft PR #${{ number: pr.number }}`
                                    : gt`Open PR #${{ number: pr.number }}`
                              }
                              render={
                                <button
                                  type="button"
                                  disabled={!threadRef}
                                  onClick={() => handleOpenLinkedPullRequest(pr)}
                                  className={cn(
                                    "inline-flex cursor-pointer items-center gap-0.5 rounded border border-border/60 px-1 py-px font-mono text-3xs transition-colors hover:bg-accent disabled:cursor-default",
                                    prPresentation.toneClassName,
                                  )}
                                />
                              }
                            >
                              <PrIcon className="size-2.5 shrink-0" />
                              <span>#{pr.number}</span>
                            </SharedTooltipTrigger>
                          );
                        })}

                        {item.node.labels.slice(0, 2).map((label) => (
                          <span
                            key={label}
                            className="rounded border border-border/50 px-1 text-3xs text-muted-foreground/80"
                          >
                            {label}
                          </span>
                        ))}
                      </div>
                    </div>
                  </div>
                </li>
              );
            })}
          </ul>
        )}
      </div>

      {pulse ? (
        <footer className="flex items-center justify-between gap-2 border-t border-border/60 px-3 py-1.5 text-2xs text-muted-foreground">
          <span className="flex min-w-0 items-center gap-1.5">
            {trackerPresentation ? (
              <trackerPresentation.Icon aria-hidden className="size-3 shrink-0" />
            ) : null}
            <span className="truncate">
              {pulse.remoteSlug ?? (pulse.backend === "local" ? gt`Local graph` : pulse.backend)}
            </span>
          </span>
          {criticalPath.length > 1 ? (
            <span className="shrink-0 font-mono text-muted-foreground/80">
              {criticalPath.join(" → ")}
            </span>
          ) : null}
        </footer>
      ) : null}
    </div>
  );
}
