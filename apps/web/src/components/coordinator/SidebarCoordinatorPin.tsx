import { groupIconFallbacks } from "@t3tools/client-runtime/state/project-grouping";
import type { ProjectId, ScopedProjectRef } from "@t3tools/contracts";
import { T, useGT, Var } from "gt-react";
import { ChevronDownIcon, ChevronUpIcon } from "lucide-react";
import { useEffect, useRef, useState } from "react";

import { observeResize } from "~/lib/observeResize";
import { cn } from "~/lib/utils";
import { ProjectFavicon, type ProjectFaviconProject } from "../ProjectFavicon";
import { SharedTooltipTrigger } from "../ui/shared-tooltip";
import { fetchCoordinatorPulse, type CoordinatorPulseDto } from "./coordinatorApi";
import { recordCoordinatorThread, useCoordinatorThreadId } from "./coordinatorThreadRegistry";

export interface SidebarCoordinatorProjectMember extends ProjectFaviconProject {
  readonly id: ProjectId;
}

export interface SidebarCoordinatorProjectItem extends SidebarCoordinatorProjectMember {
  readonly projectKey: string;
  readonly displayName: string;
  readonly memberProjects: readonly SidebarCoordinatorProjectMember[];
  readonly memberProjectRefs: readonly ScopedProjectRef[];
}

interface SidebarCoordinatorPinProps {
  readonly projects: readonly SidebarCoordinatorProjectItem[];
  readonly activeThreadId?: string | null | undefined;
  readonly onOpenCoordinatorThread: (projectRef: ScopedProjectRef) => void | Promise<void>;
}

const EXPANDED_STORAGE_KEY = "backchat:sidebar-coordinator-strip-expanded";
const pulseCache = new Map<string, CoordinatorPulseDto>();

function readPersistedExpanded(): boolean {
  try {
    return (
      typeof window !== "undefined" && window.localStorage.getItem(EXPANDED_STORAGE_KEY) === "1"
    );
  } catch {
    return false;
  }
}

function writePersistedExpanded(expanded: boolean): void {
  try {
    if (typeof window === "undefined") return;
    if (expanded) {
      window.localStorage.setItem(EXPANDED_STORAGE_KEY, "1");
    } else {
      window.localStorage.removeItem(EXPANDED_STORAGE_KEY);
    }
  } catch {
    // Ignore storage quota or private-mode failures.
  }
}

function CoordinatorAvatarButton({
  project,
  projectRef,
  activeThreadId,
  onOpenCoordinatorThread,
}: {
  readonly project: SidebarCoordinatorProjectItem;
  readonly projectRef: ScopedProjectRef;
  readonly activeThreadId?: string | null | undefined;
  readonly onOpenCoordinatorThread: (projectRef: ScopedProjectRef) => void | Promise<void>;
}) {
  const gt = useGT();
  const registeredThreadId = useCoordinatorThreadId(projectRef.projectId);
  const [pulse, setPulse] = useState<CoordinatorPulseDto | null>(
    () => pulseCache.get(projectRef.projectId) ?? null,
  );
  const [opening, setOpening] = useState(false);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- loads live server coordinator pulse for this project avatar while mounted
  useEffect(() => {
    let cancelled = false;
    void fetchCoordinatorPulse(projectRef.projectId)
      .then((data) => {
        if (!data || typeof data !== "object" || !data.config) return;
        pulseCache.set(projectRef.projectId, data);
        if ("coordinatorThreadId" in data.config) {
          recordCoordinatorThread(projectRef.projectId, data.config.coordinatorThreadId);
        }
        if (!cancelled) setPulse(data);
      })
      .catch(() => {
        // Best-effort while offline or before server readiness.
      });
    return () => {
      cancelled = true;
    };
  }, [projectRef.projectId]);

  const readyCount = pulse?.plan?.counts?.ready ?? 0;
  const runningCount = pulse?.plan?.counts?.running ?? 0;
  const needsYouCount = pulse?.needsYou?.length ?? 0;
  const unreadCount = pulse?.unreadEvents?.length ?? 0;
  const boundThreadId = registeredThreadId ?? pulse?.config?.coordinatorThreadId ?? null;
  const isActive = Boolean(activeThreadId) && activeThreadId === boundThreadId;

  const handleClick = async () => {
    setOpening(true);
    const opened = await Promise.resolve()
      .then(() => onOpenCoordinatorThread(projectRef))
      .then(() => true)
      .catch(() => false);
    if (opened) {
      const refreshed = await fetchCoordinatorPulse(projectRef.projectId).catch(() => null);
      if (refreshed?.config) {
        pulseCache.set(projectRef.projectId, refreshed);
        if ("coordinatorThreadId" in refreshed.config) {
          recordCoordinatorThread(projectRef.projectId, refreshed.config.coordinatorThreadId);
        }
        setPulse(refreshed);
      }
    }
    setOpening(false);
  };

  const tooltipLabel = (
    <div className="flex flex-col gap-0.5">
      <span className="font-medium">
        <T>
          <Var>{project.displayName}</Var> Coordinator
        </T>
      </span>
      {needsYouCount > 0 ? (
        <span className="text-warning-foreground tabular-nums">
          <T>
            <Var>{needsYouCount}</Var> waiting
          </T>
        </span>
      ) : runningCount > 0 ? (
        <span className="text-info-foreground tabular-nums">
          <T>
            <Var>{runningCount}</Var> running
          </T>
        </span>
      ) : readyCount > 0 ? (
        <span className="text-muted-foreground tabular-nums">
          <T>
            <Var>{readyCount}</Var> ready
          </T>
        </span>
      ) : null}
    </div>
  );

  const ringClassName = isActive
    ? "ring-2 ring-foreground/80"
    : needsYouCount > 0 || unreadCount > 0
      ? "ring-2 ring-warning/75 group-hover:ring-warning"
      : runningCount > 0
        ? "ring-2 ring-info/70 group-hover:ring-info"
        : "ring-1 ring-sidebar-border/80 group-hover:ring-foreground/30";

  return (
    <SharedTooltipTrigger
      side="bottom"
      sideOffset={6}
      label={tooltipLabel}
      render={
        <button
          type="button"
          data-testid="sidebar-coordinator-pin"
          data-project-id={projectRef.projectId}
          aria-label={gt`${{ project: project.displayName }} Coordinator`}
          aria-current={isActive ? "page" : undefined}
          disabled={opening}
          onClick={() => void handleClick()}
          className="group relative flex w-11 shrink-0 cursor-pointer flex-col items-center gap-1 rounded-lg py-0.5 transition-opacity outline-none select-none focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset disabled:opacity-60"
        />
      }
    >
      <span
        className={cn(
          "relative flex size-9 items-center justify-center rounded-full p-0.5 transition-colors",
          ringClassName,
        )}
      >
        <span
          className={cn(
            "flex size-full items-center justify-center overflow-hidden rounded-full transition-colors",
            isActive
              ? "bg-sidebar-row-active shadow-xs"
              : "bg-sidebar-row-active/80 group-hover:bg-sidebar-row-active dark:bg-sidebar-control-surface/70 dark:group-hover:bg-sidebar-control-surface",
          )}
        >
          <ProjectFavicon
            project={project}
            fallbackProjects={groupIconFallbacks(project.memberProjects, project)}
            monogramTitle={project.displayName}
            className="size-4.5"
            defer
          />
        </span>
        {needsYouCount > 0 ? (
          <span
            data-testid="sidebar-coordinator-badge"
            className="pointer-events-none absolute -top-0.5 -right-0.5 flex h-4 min-w-4 items-center justify-center rounded-full bg-warning px-1 text-3xs leading-none font-semibold text-white tabular-nums ring-2 ring-sidebar"
          >
            {needsYouCount > 99 ? "99+" : needsYouCount}
          </span>
        ) : runningCount > 0 ? (
          <span
            data-testid="sidebar-coordinator-badge"
            className="pointer-events-none absolute -top-0.5 -right-0.5 flex h-4 min-w-4 items-center justify-center rounded-full bg-info px-1 text-3xs leading-none font-semibold text-white tabular-nums ring-2 ring-sidebar"
          >
            {runningCount > 99 ? "99+" : runningCount}
          </span>
        ) : unreadCount > 0 ? (
          <span
            data-testid="sidebar-coordinator-badge"
            aria-hidden="true"
            className="pointer-events-none absolute top-0 right-0 size-2 rounded-full bg-warning ring-2 ring-sidebar"
          />
        ) : readyCount > 0 ? (
          <span
            data-testid="sidebar-coordinator-badge"
            className="pointer-events-none absolute -top-0.5 -right-0.5 flex h-4 min-w-4 items-center justify-center rounded-full bg-sidebar-control-surface px-1 text-3xs leading-none font-medium text-sidebar-muted-foreground tabular-nums ring-2 ring-sidebar"
          >
            {readyCount > 99 ? "99+" : readyCount}
          </span>
        ) : null}
      </span>
      <span
        className={cn(
          "w-full truncate text-center text-3xs leading-tight transition-colors",
          isActive
            ? "font-medium text-sidebar-foreground"
            : "text-sidebar-muted-foreground group-hover:text-sidebar-foreground",
        )}
      >
        {project.displayName}
      </span>
    </SharedTooltipTrigger>
  );
}

/**
 * Strip of project Coordinator avatars pinned below the sidebar search bar.
 * Collapses to a single scrollable row and stays wrapped across rows once expanded.
 */
export function SidebarCoordinatorPin({
  projects,
  activeThreadId,
  onOpenCoordinatorThread,
}: SidebarCoordinatorPinProps) {
  const gt = useGT();
  const listRef = useRef<HTMLDivElement | null>(null);
  const [expanded, setExpanded] = useState(readPersistedExpanded);
  const [isOverflowing, setIsOverflowing] = useState(false);

  const visibleItems = projects.flatMap((project) => {
    const projectRef = project.memberProjectRefs[0];
    return projectRef ? [{ project, projectRef }] : [];
  });
  const itemCount = visibleItems.length;

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- tracks horizontal overflow of the collapsed avatar strip via ResizeObserver
  useEffect(() => {
    const node = listRef.current;
    if (!node || expanded || itemCount <= 1) {
      setIsOverflowing(false);
      return;
    }
    const measure = () => {
      setIsOverflowing(node.scrollWidth > node.clientWidth + 1);
    };
    measure();
    return observeResize(node, measure);
  }, [expanded, itemCount]);

  if (itemCount === 0) {
    return null;
  }

  const showToggle = itemCount > 1 && (expanded || isOverflowing);
  const toggleLabel = expanded ? gt`Collapse coordinators` : gt`Expand coordinators`;

  const handleToggleExpanded = () => {
    setExpanded((current) => {
      const next = !current;
      writePersistedExpanded(next);
      return next;
    });
  };

  return (
    <nav
      aria-label={gt`Coordinators`}
      data-testid="sidebar-coordinator-strip"
      data-expanded={expanded ? "true" : "false"}
      className="mt-1.5 flex flex-col"
    >
      <div className="relative min-w-0">
        <div
          ref={listRef}
          className={cn(
            "flex min-w-0 items-start gap-1.5 px-1 pt-1 pb-0.5 [-ms-overflow-style:none] [scrollbar-width:none] [&::-webkit-scrollbar]:hidden",
            expanded
              ? "max-h-72 flex-wrap gap-y-2 overflow-y-auto"
              : cn("flex-nowrap overflow-x-auto", showToggle && "pr-7"),
          )}
        >
          {visibleItems.map(({ project, projectRef }) => (
            <CoordinatorAvatarButton
              key={`${projectRef.environmentId}:${projectRef.projectId}`}
              project={project}
              projectRef={projectRef}
              activeThreadId={activeThreadId}
              onOpenCoordinatorThread={onOpenCoordinatorThread}
            />
          ))}
        </div>
        {!expanded && showToggle ? (
          <div className="pointer-events-none absolute inset-y-0 right-0 flex w-10 items-start justify-end bg-gradient-to-l from-sidebar via-sidebar/90 to-transparent pt-3 pr-0.5">
            <SharedTooltipTrigger
              side="bottom"
              sideOffset={6}
              label={toggleLabel}
              render={
                <button
                  type="button"
                  data-testid="sidebar-coordinator-toggle"
                  aria-label={toggleLabel}
                  aria-expanded={false}
                  onClick={handleToggleExpanded}
                  className="pointer-events-auto flex size-5 cursor-pointer items-center justify-center rounded-full text-sidebar-muted-foreground transition-colors outline-none select-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
                />
              }
            >
              <ChevronDownIcon className="size-3" aria-hidden="true" />
            </SharedTooltipTrigger>
          </div>
        ) : null}
      </div>
      {expanded && showToggle ? (
        <SharedTooltipTrigger
          side="bottom"
          sideOffset={4}
          label={toggleLabel}
          render={
            <button
              type="button"
              data-testid="sidebar-coordinator-toggle"
              aria-label={toggleLabel}
              aria-expanded={true}
              onClick={handleToggleExpanded}
              className="mt-0.5 flex h-3.5 w-full cursor-pointer items-center justify-center rounded text-sidebar-muted-foreground/80 transition-colors outline-none select-none hover:bg-sidebar-row-hover hover:text-sidebar-foreground focus-visible:ring-2 focus-visible:ring-ring focus-visible:ring-inset"
            />
          }
        >
          <ChevronUpIcon className="size-3" aria-hidden="true" />
        </SharedTooltipTrigger>
      ) : null}
    </nav>
  );
}
