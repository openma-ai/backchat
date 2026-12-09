import { T, useGT, Var } from "gt-react";
import { BotIcon } from "lucide-react";
import { useEffect, useState } from "react";

import { cn } from "~/lib/utils";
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

  const readyCount = pulse?.plan?.counts?.ready ?? 0;
  const runningCount = pulse?.plan?.counts?.running ?? 0;
  const needsYouCount = pulse?.needsYou?.length ?? 0;
  const unreadCount = pulse?.unreadEvents?.length ?? 0;
  const isActive =
    Boolean(activeThreadId) &&
    Boolean(pulse?.config?.coordinatorThreadId) &&
    activeThreadId === pulse?.config?.coordinatorThreadId;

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
        "mx-2 mt-1 mb-0.5 flex h-9 w-[calc(100%-1rem)] cursor-pointer items-center justify-between gap-2 overflow-hidden rounded-md px-2.5 text-left transition-colors outline-none select-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset",
        isActive
          ? "bg-sidebar-row-active text-sidebar-foreground light:ring-1 light:ring-sidebar-border/70 light:ring-inset"
          : "bg-transparent text-sidebar-foreground hover:bg-sidebar-row-hover",
      )}
    >
      <span className="flex min-w-0 items-center gap-2">
        <span className="relative flex size-4 shrink-0 items-center justify-center">
          <BotIcon
            className={cn("size-4", isActive ? "text-sidebar-foreground" : "text-muted-foreground")}
          />
          {needsYouCount > 0 || unreadCount > 0 ? (
            <span className="absolute -top-0.5 -right-0.5 size-1.5 rounded-full bg-warning" />
          ) : null}
        </span>
        <span className="truncate text-xs font-medium">
          <T>
            <Var>{projectName}</Var> Coordinator
          </T>
        </span>
      </span>
      <span className="flex shrink-0 items-center gap-1.5 text-2xs tabular-nums">
        {needsYouCount > 0 ? (
          <span className="font-medium text-warning">
            <T>
              <Var>{needsYouCount}</Var> waiting
            </T>
          </span>
        ) : readyCount > 0 ? (
          <span className="text-muted-foreground">
            <T>
              <Var>{readyCount}</Var> ready
            </T>
          </span>
        ) : runningCount > 0 ? (
          <span className="text-muted-foreground">
            <T>
              <Var>{runningCount}</Var> running
            </T>
          </span>
        ) : null}
      </span>
    </button>
  );
}
