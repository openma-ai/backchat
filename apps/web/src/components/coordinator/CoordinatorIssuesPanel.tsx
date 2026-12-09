import { T, useGT, Var } from "gt-react";
import {
  AlertTriangleIcon,
  BotIcon,
  CpuIcon,
  ExternalLinkIcon,
  GitBranchIcon,
  LayersIcon,
  PlusIcon,
  RefreshCwIcon,
} from "lucide-react";
import { useEffect, useState } from "react";

import { cn } from "~/lib/utils";
import { Badge } from "../ui/badge";
import { Button } from "../ui/button";
import { Input } from "../ui/input";
import {
  addCoordinatorBlockEdge,
  createCoordinatorIssue,
  fetchCoordinatorPulse,
  updateCoordinatorConfig,
  type CoordinatorFrontierItemDto,
  type CoordinatorPlannedIssueDto,
  type CoordinatorPulseDto,
} from "./coordinatorApi";

type IssueFilter = "all" | "ready" | "running" | "blocked" | "failed" | "done";

const LANE_DOT_CLASS: Record<CoordinatorPlannedIssueDto["lane"], string> = {
  ready: "bg-success",
  running: "bg-info",
  in_review: "bg-info",
  blocked: "bg-warning",
  failed: "bg-destructive",
  blocked_by_failure: "bg-destructive",
  done: "bg-muted-foreground/50",
};

interface CoordinatorIssuesPanelProps {
  readonly projectId: string;
  readonly projectName: string;
}

export function CoordinatorIssuesPanel({ projectId, projectName }: CoordinatorIssuesPanelProps) {
  const gt = useGT();
  const [pulse, setPulse] = useState<CoordinatorPulseDto | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [filter, setFilter] = useState<IssueFilter>("all");
  const [composerOpen, setComposerOpen] = useState(false);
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

  const backendLabel = (backend: CoordinatorPulseDto["backend"]) => {
    switch (backend) {
      case "github":
        return gt`GitHub`;
      case "gitlab":
        return gt`GitLab`;
      case "linear":
        return gt`Linear`;
      case "local":
        return gt`Local`;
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
      setComposerOpen(false);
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

  const frontierByKey = new Map<string, CoordinatorFrontierItemDto>();
  for (const item of pulse?.dispatchPlan.items ?? []) {
    frontierByKey.set(item.issue.node.key, item);
  }

  const allIssues = pulse?.plan.issues ?? [];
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

  const counts = pulse?.plan.counts;
  const filters: ReadonlyArray<{
    readonly id: IssueFilter;
    readonly label: string;
    readonly count: number;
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
    },
    { id: "done", label: gt`Done`, count: counts?.done ?? 0 },
  ];

  return (
    <div
      data-testid="coordinator-issues-panel"
      className="flex h-full min-h-0 flex-col bg-background text-foreground"
    >
      <div className="flex items-center justify-between gap-2 border-b border-border/70 px-3 py-2">
        <div className="flex min-w-0 items-center gap-2">
          <BotIcon className="size-3.5 shrink-0 text-success" />
          <span className="truncate text-xs font-semibold">{projectName || gt`Project`}</span>
          {pulse ? (
            <Badge size="sm" variant="secondary" className="max-w-[160px] overflow-hidden">
              <span className="truncate">
                {backendLabel(pulse.backend)}
                {pulse.remoteSlug ? ` · ${pulse.remoteSlug}` : ""}
              </span>
            </Badge>
          ) : null}
        </div>
        <div className="flex shrink-0 items-center gap-1">
          {pulse?.dispatchPlan.maboxAvailable ? (
            <Button
              size="xs"
              variant="ghost"
              onClick={() => void handleToggleMaboxPreferred()}
              disabled={submitting}
              aria-label={gt`Toggle default Mabox microVM isolation for parallel dispatches`}
            >
              <CpuIcon
                className={cn(
                  "size-3",
                  pulse.config.maboxPreferred ? "text-success" : "text-muted-foreground",
                )}
              />
              {pulse.config.maboxPreferred ? <T>Mabox</T> : <T>Worktree</T>}
            </Button>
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
        <div className="space-y-2.5 border-b border-border/70 bg-muted/20 px-3 py-2.5">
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

      <div className="flex items-center gap-1 overflow-x-auto border-b border-border/50 px-2.5 py-1.5">
        {filters.map((item) => (
          <button
            key={item.id}
            type="button"
            onClick={() => setFilter(item.id)}
            className={cn(
              "inline-flex shrink-0 items-center gap-1 rounded-md px-2 py-1 text-2xs font-medium transition-colors",
              filter === item.id
                ? "bg-accent text-accent-foreground"
                : "text-muted-foreground hover:bg-muted/60 hover:text-foreground",
            )}
          >
            <span>{item.label}</span>
            <span className="tabular-nums opacity-70">{item.count}</span>
          </button>
        ))}
      </div>

      {error ? (
        <div className="mx-3 mt-2 rounded-md border border-destructive/40 bg-destructive/10 px-2.5 py-1.5 text-xs text-destructive">
          {error}
        </div>
      ) : null}

      {pulse && pulse.conflicts.length > 0 ? (
        <div className="mx-3 mt-2 rounded-md border border-destructive/40 bg-destructive/10 px-2.5 py-2 text-2xs">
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

      {pulse && pulse.plan.criticalPath.length > 1 ? (
        <div className="flex items-center gap-1.5 overflow-x-auto border-b border-border/50 px-3 py-1.5 text-2xs text-muted-foreground">
          <LayersIcon className="size-3 shrink-0" />
          <span className="shrink-0 font-medium">
            <T>Critical</T>
          </span>
          {pulse.plan.criticalPath.map((key, index) => (
            <span key={key} className="inline-flex shrink-0 items-center gap-1 font-mono">
              {index > 0 ? <span>→</span> : null}
              <span className="text-foreground">{key}</span>
            </span>
          ))}
        </div>
      ) : null}

      <div className="min-h-0 flex-1 overflow-y-auto">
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
          <ul className="divide-y divide-border/50">
            {filteredIssues.map((item) => {
              const frontier = frontierByKey.get(item.node.key);
              return (
                <li
                  key={item.node.key}
                  className="group px-3 py-2.5 transition-colors hover:bg-muted/35"
                >
                  <div className="flex items-start justify-between gap-2">
                    <div className="flex min-w-0 items-start gap-2">
                      <span
                        className={cn(
                          "mt-1.5 size-1.5 shrink-0 rounded-full",
                          LANE_DOT_CLASS[item.lane],
                        )}
                      />
                      <div className="min-w-0">
                        <div className="flex flex-wrap items-center gap-1.5">
                          <span className="font-mono text-2xs font-medium text-muted-foreground">
                            {item.node.key}
                          </span>
                          {item.onCriticalPath ? (
                            <Badge size="sm" variant="default">
                              <T>Critical</T>
                            </Badge>
                          ) : null}
                          {frontier ? (
                            <Badge size="sm" variant="secondary">
                              {frontier.isolation === "mabox" ? <T>Mabox L3</T> : <T>Worktree</T>}
                            </Badge>
                          ) : null}
                        </div>
                        <p className="mt-0.5 text-xs leading-snug text-foreground">
                          {item.node.title}
                        </p>
                        {frontier ||
                        item.blockedBy.length > 0 ||
                        item.blocks.length > 0 ||
                        item.node.labels.length > 0 ? (
                          <div className="mt-1 flex flex-wrap items-center gap-x-2 gap-y-1 text-2xs text-muted-foreground">
                            {frontier ? (
                              <span className="font-mono">
                                {frontier.route.target.providerInstanceId}
                                {frontier.route.target.model
                                  ? `/${frontier.route.target.model}`
                                  : ""}
                              </span>
                            ) : null}
                            {frontier?.branchFromDep ? (
                              <span className="inline-flex items-center gap-0.5">
                                <GitBranchIcon className="size-2.5" />
                                <Var>{frontier.branchFromDep}</Var>
                              </span>
                            ) : null}
                            {item.blockedBy.length > 0 ? (
                              <span>
                                <T>
                                  blocked by <Var>{item.blockedBy.join(", ")}</Var>
                                </T>
                              </span>
                            ) : null}
                            {item.blocks.length > 0 ? (
                              <span>
                                <T>
                                  blocks <Var>{item.blocks.join(", ")}</Var>
                                </T>
                              </span>
                            ) : null}
                            {item.node.labels.slice(0, 3).map((label) => (
                              <span key={label} className="rounded bg-muted px-1 py-0.25 text-3xs">
                                {label}
                              </span>
                            ))}
                          </div>
                        ) : null}
                      </div>
                    </div>
                    {item.node.url ? (
                      <a
                        href={item.node.url}
                        target="_blank"
                        rel="noreferrer"
                        className="shrink-0 text-muted-foreground opacity-0 transition-opacity hover:text-foreground group-hover:opacity-100"
                        aria-label={gt`Open in tracker`}
                      >
                        <ExternalLinkIcon className="size-3" />
                      </a>
                    ) : null}
                  </div>
                </li>
              );
            })}
          </ul>
        )}
      </div>
    </div>
  );
}
