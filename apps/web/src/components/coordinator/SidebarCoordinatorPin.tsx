import { T, useGT, Var } from "gt-react";
import { BotIcon } from "lucide-react";
import { useEffect, useState } from "react";

import { cn } from "~/lib/utils";
import { Badge } from "../ui/badge";
import { fetchCoordinatorPulse, type CoordinatorPulseDto } from "./coordinatorApi";

interface SidebarCoordinatorPinProps {
  readonly projectId: string;
  readonly projectName: string;
  readonly activeThreadId?: string | null;
  readonly onOpenCoordinatorThread: (pulse: CoordinatorPulseDto | null) => void | Promise<void>;
}

/** Pinned Project Coordinator thread row shown below the sidebar search bar when filtering a project. */
export function SidebarCoordinatorPin({
  projectId,
  projectName,
  activeThreadId,
  onOpenCoordinatorThread,
}: SidebarCoordinatorPinProps) {
  const gt = useGT();
  const [pulse, setPulse] = useState<CoordinatorPulseDto | null>(null);
  const [opening, setOpening] = useState(false);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- loads live server coordinator pulse for the scoped project while mounted
  useEffect(() => {
    let cancelled = false;
    void fetchCoordinatorPulse(projectId)
      .then((data) => {
        if (!cancelled) setPulse(data);
      })
      .catch(() => {
        // Best-effort while offline or before server readiness.
      });
    return () => {
      cancelled = true;
    };
  }, [projectId]);

  const readyCount = pulse?.plan.counts.ready ?? 0;
  const runningCount = pulse?.plan.counts.running ?? 0;
  const needsYouCount = pulse?.needsYou.length ?? 0;
  const unreadCount = pulse?.unreadEvents.length ?? 0;
  const isActive =
    Boolean(activeThreadId) &&
    Boolean(pulse?.config.coordinatorThreadId) &&
    activeThreadId === pulse?.config.coordinatorThreadId;

  const handleClick = async () => {
    setOpening(true);
    try {
      await onOpenCoordinatorThread(pulse);
    } finally {
      setOpening(false);
    }
  };

  return (
    <button
      type="button"
      data-testid="sidebar-coordinator-pin"
      aria-label={gt`${{ project: projectName }} Coordinator`}
      aria-current={isActive ? "page" : undefined}
      disabled={opening}
      onClick={() => void handleClick()}
      className={cn(
        "mx-2 mt-1 mb-0.5 flex w-[calc(100%-1rem)] items-center justify-between gap-2 rounded-lg border px-2.5 py-1.5 text-left transition-colors",
        isActive
          ? "border-primary/40 bg-accent text-accent-foreground"
          : "border-border/70 bg-muted/40 hover:bg-muted/80",
      )}
    >
      <span className="flex min-w-0 items-center gap-2">
        <span className="relative flex size-5 shrink-0 items-center justify-center rounded-md bg-success/15 text-success">
          <BotIcon className="size-3.5" />
          {needsYouCount > 0 || unreadCount > 0 ? (
            <span className="absolute -top-0.5 -right-0.5 size-1.5 rounded-full bg-warning" />
          ) : null}
        </span>
        <span className="truncate text-xs font-medium text-foreground">
          <T>
            <Var>{projectName}</Var> Coordinator
          </T>
        </span>
      </span>
      <span className="flex shrink-0 items-center gap-1">
        {needsYouCount > 0 ? (
          <Badge size="sm" variant="destructive">
            {needsYouCount}
          </Badge>
        ) : null}
        {readyCount > 0 ? (
          <Badge size="sm" variant="secondary">
            <T>
              <Var>{readyCount}</Var> ready
            </T>
          </Badge>
        ) : runningCount > 0 ? (
          <Badge size="sm" variant="secondary">
            <T>
              <Var>{runningCount}</Var> run
            </T>
          </Badge>
        ) : null}
      </span>
    </button>
  );
}
