import type { HomeProjectScope } from "@t3tools/client-runtime/state/home-project-scopes";
import {
  groupIconFallbacks,
  pickableProjectGroups,
} from "@t3tools/client-runtime/state/project-grouping";
import type {
  EnvironmentProject,
  EnvironmentThreadShell,
} from "@t3tools/client-runtime/state/shell";
import type { ScopedProjectRef } from "@t3tools/contracts";
import { part, plural, useGT, useMessages } from "gt-react-native";
import { useRef, useState } from "react";
import { Pressable, ScrollView, View } from "react-native";

import { ProjectFavicon } from "../../components/ProjectFavicon";
import { AppText as Text } from "../../components/ui/AppText";
import * as Dialog from "../../components/ui/Dialog";
import { cn } from "../../lib/cn";
import type { SavedRemoteConnection } from "../../lib/connection";
import type { ProjectCoordinatorLiveStatus } from "./coordinatorAvatarStatus";
import { ensureMobileCoordinatorThread, formatCoordinatorOpenError } from "./coordinatorMobileApi";
import {
  getMobileCoordinatorThreadId,
  recordMobileCoordinatorThread,
  useMobileCoordinatorThreadId,
} from "./coordinatorThreadRegistry";

export interface MobileCoordinatorProjectItem {
  readonly projectKey: string;
  readonly displayName: string;
  readonly primaryProject: EnvironmentProject;
  readonly memberProjects: readonly EnvironmentProject[];
  readonly memberProjectRefs: readonly ScopedProjectRef[];
}

export function buildMobileCoordinatorProjects(
  scopes: ReadonlyArray<HomeProjectScope>,
): readonly MobileCoordinatorProjectItem[] {
  return pickableProjectGroups(scopes)
    .filter((scope) => !scope.representative.isScratch && scope.projectRefs.length > 0)
    .map((scope) => ({
      projectKey: scope.key,
      displayName: scope.title,
      primaryProject: scope.representative,
      memberProjects: scope.projects,
      memberProjectRefs: scope.projectRefs,
    }));
}

export function useOpenMobileCoordinatorThread(options: {
  readonly rawThreads: ReadonlyArray<EnvironmentThreadShell>;
  readonly savedConnectionsById: Readonly<Record<string, SavedRemoteConnection>>;
  readonly openThread: (params: {
    readonly environmentId: string;
    readonly threadId: string;
  }) => void;
}): (projectRef: ScopedProjectRef) => Promise<void> {
  const gt = useGT();
  const m = useMessages();

  return async (projectRef: ScopedProjectRef) => {
    const environmentId = String(projectRef.environmentId);
    const projectId = String(projectRef.projectId);
    const knownThreadId = getMobileCoordinatorThreadId(environmentId, projectId);
    if (knownThreadId !== null) {
      const liveThread = options.rawThreads.find(
        (thread) =>
          String(thread.environmentId) === environmentId &&
          String(thread.id) === knownThreadId &&
          thread.archivedAt === null &&
          thread.deletedAt === null,
      );
      if (liveThread !== undefined) {
        options.openThread({ environmentId, threadId: knownThreadId });
        return;
      }
    }

    const connection = options.savedConnectionsById[environmentId];
    if (!connection) {
      Dialog.alert(
        gt`Unable to open Coordinator`,
        formatCoordinatorOpenError(new Error("environment_offline"), m),
      );
      return;
    }

    try {
      const ensured = await ensureMobileCoordinatorThread(connection, { projectId });
      recordMobileCoordinatorThread(environmentId, projectId, ensured.threadId);
      options.openThread({ environmentId, threadId: ensured.threadId });
    } catch (error) {
      Dialog.alert(gt`Unable to open Coordinator`, formatCoordinatorOpenError(error, m));
    }
  };
}

interface CoordinatorAvatarItemProps {
  readonly project: MobileCoordinatorProjectItem;
  readonly projectRef: ScopedProjectRef;
  readonly activeThreadKey?: string | null | undefined;
  readonly liveStatus?: ProjectCoordinatorLiveStatus | undefined;
  readonly surface: "screen" | "drawer";
  readonly opening: boolean;
  readonly disabled: boolean;
  readonly onPress: () => void;
}

function CoordinatorAvatarItem({
  project,
  projectRef,
  activeThreadKey,
  liveStatus,
  surface,
  opening,
  disabled,
  onPress,
}: CoordinatorAvatarItemProps) {
  const gt = useGT();
  const boundThreadId = useMobileCoordinatorThreadId(
    String(projectRef.environmentId),
    String(projectRef.projectId),
  );
  const boundThreadKey =
    boundThreadId !== null ? `${projectRef.environmentId}:${boundThreadId}` : null;
  const isActive = Boolean(activeThreadKey && boundThreadKey && activeThreadKey === boundThreadKey);

  const waitingCount = liveStatus?.waitingCount ?? 0;
  const runningCount = liveStatus?.runningCount ?? 0;
  const statusDot: "waiting" | "running" | null =
    waitingCount > 0 ? "waiting" : runningCount > 0 ? "running" : null;

  const accessibilityHint =
    waitingCount > 0
      ? gt`${plural(
          { count: waitingCount },
          {
            one: part`${{ count: waitingCount }} task waiting for you`,
            other: part`${{ count: waitingCount }} tasks waiting for you`,
          },
        )}`
      : runningCount > 0
        ? gt`${plural(
            { count: runningCount },
            {
              one: part`${{ count: runningCount }} task running`,
              other: part`${{ count: runningCount }} tasks running`,
            },
          )}`
        : undefined;

  const ringClassName = isActive
    ? "border-2 border-foreground/80"
    : statusDot === "waiting"
      ? "border-2 border-warning-foreground"
      : statusDot === "running"
        ? "border-2 border-adaptive-sky-600-400"
        : "border border-border-subtle";

  return (
    <Pressable
      testID="mobile-coordinator-pin"
      accessibilityRole="button"
      accessibilityLabel={gt`${{ project: project.displayName }} Coordinator`}
      accessibilityHint={accessibilityHint}
      accessibilityState={{ selected: isActive, disabled }}
      disabled={disabled}
      onPress={onPress}
      className={cn("w-14 items-center gap-1 py-0.5", opening && "opacity-60")}
      style={({ pressed }) => ({
        opacity: opening ? 0.6 : pressed ? 0.7 : 1,
      })}
    >
      <View
        className={cn(
          "relative size-10 items-center justify-center rounded-full p-0.5",
          ringClassName,
        )}
      >
        <View
          className={cn(
            "size-full items-center justify-center overflow-hidden rounded-full",
            isActive ? "bg-grouped-card" : "bg-grouped-card/80",
          )}
        >
          <ProjectFavicon
            environmentId={project.primaryProject.environmentId}
            faviconPath={project.primaryProject.faviconPath}
            projectIcon={project.primaryProject.projectIcon}
            size={20}
            projectTitle={project.displayName}
            workspaceRoot={project.primaryProject.workspaceRoot}
            fallbackProjects={groupIconFallbacks(project.memberProjects, project.primaryProject)}
          />
        </View>
        {statusDot ? (
          <View
            testID="mobile-coordinator-status-dot"
            accessibilityElementsHidden
            importantForAccessibility="no"
            className={cn(
              "absolute -top-0.5 -right-0.5 size-2.5 rounded-full border-2",
              surface === "drawer" ? "border-drawer" : "border-screen",
              statusDot === "waiting" ? "bg-warning-foreground" : "bg-adaptive-sky-600-400",
            )}
          />
        ) : null}
      </View>
      <Text
        numberOfLines={1}
        className={cn(
          "max-w-14 text-center text-3xs",
          isActive
            ? surface === "drawer"
              ? "font-t3-medium text-drawer-foreground"
              : "font-t3-medium text-foreground"
            : surface === "drawer"
              ? "text-drawer-foreground-muted"
              : "text-foreground-muted",
        )}
      >
        {project.displayName}
      </Text>
    </Pressable>
  );
}

export interface MobileCoordinatorStripProps {
  readonly projects: readonly MobileCoordinatorProjectItem[];
  readonly activeThreadKey?: string | null | undefined;
  readonly liveStatusByProjectKey?: ReadonlyMap<string, ProjectCoordinatorLiveStatus> | undefined;
  readonly onOpenCoordinatorThread: (projectRef: ScopedProjectRef) => void | Promise<void>;
  readonly surface?: "screen" | "drawer";
  /** Horizontal list padding the scroller bleeds through so items align with thread rows. */
  readonly gutter?: number;
  readonly contentPaddingHorizontal?: number;
}

export function MobileCoordinatorStrip({
  projects,
  activeThreadKey,
  liveStatusByProjectKey,
  onOpenCoordinatorThread,
  surface = "screen",
  gutter = 0,
  contentPaddingHorizontal,
}: MobileCoordinatorStripProps) {
  const gt = useGT();
  const openingKeyRef = useRef<string | null>(null);
  const [openingProjectKey, setOpeningProjectKey] = useState<string | null>(null);

  const visibleItems = projects.flatMap((project) => {
    const projectRef = project.memberProjectRefs[0];
    return projectRef ? [{ project, projectRef }] : [];
  });

  if (visibleItems.length === 0) {
    return null;
  }

  const resolvedPaddingHorizontal = contentPaddingHorizontal ?? (surface === "drawer" ? 8 : 20);

  const handleOpen = (itemKey: string, projectRef: ScopedProjectRef) => {
    if (openingKeyRef.current !== null) return;
    openingKeyRef.current = itemKey;
    setOpeningProjectKey(itemKey);
    void Promise.resolve()
      .then(() => onOpenCoordinatorThread(projectRef))
      .finally(() => {
        if (openingKeyRef.current === itemKey) {
          openingKeyRef.current = null;
          setOpeningProjectKey(null);
        }
      });
  };

  return (
    <View testID="mobile-coordinator-strip" accessibilityLabel={gt`Coordinators`}>
      <ScrollView
        horizontal
        showsHorizontalScrollIndicator={false}
        style={gutter > 0 ? { marginHorizontal: -gutter } : undefined}
        contentContainerStyle={{
          paddingHorizontal: resolvedPaddingHorizontal,
          paddingTop: 4,
          paddingBottom: 10,
          gap: 10,
        }}
      >
        {visibleItems.map(({ project, projectRef }) => {
          const itemKey = `${projectRef.environmentId}:${projectRef.projectId}`;
          return (
            <CoordinatorAvatarItem
              key={itemKey}
              project={project}
              projectRef={projectRef}
              activeThreadKey={activeThreadKey}
              liveStatus={liveStatusByProjectKey?.get(project.projectKey)}
              surface={surface}
              opening={openingProjectKey === itemKey}
              disabled={openingProjectKey !== null}
              onPress={() => handleOpen(itemKey, projectRef)}
            />
          );
        })}
      </ScrollView>
    </View>
  );
}
