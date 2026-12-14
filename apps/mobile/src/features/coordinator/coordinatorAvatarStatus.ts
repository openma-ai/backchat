import {
  threadRuntimeIsActive,
  type EnvironmentThreadShell,
} from "@t3tools/client-runtime/state/shell";
import { isListedThreadLineage, type ScopedProjectRef } from "@t3tools/contracts";

export interface ProjectCoordinatorLiveStatus {
  readonly waitingCount: number;
  readonly runningCount: number;
}

export interface ProjectCoordinatorStatusTarget {
  readonly projectKey: string;
  readonly memberProjectRefs: readonly ScopedProjectRef[];
}

export function computeMobileProjectCoordinatorLiveStatus(
  projects: readonly ProjectCoordinatorStatusTarget[],
  threads: readonly EnvironmentThreadShell[],
  coordinatorThreadKeys: ReadonlySet<string>,
): ReadonlyMap<string, ProjectCoordinatorLiveStatus> {
  const projectKeyByMemberKey = new Map<string, string>();
  const statusByProjectKey = new Map<string, { waitingCount: number; runningCount: number }>();

  for (const project of projects) {
    statusByProjectKey.set(project.projectKey, { waitingCount: 0, runningCount: 0 });
    for (const ref of project.memberProjectRefs) {
      projectKeyByMemberKey.set(`${ref.environmentId}:${ref.projectId}`, project.projectKey);
    }
  }

  for (const thread of threads) {
    if (
      thread.deletedAt !== null ||
      thread.archivedAt !== null ||
      thread.settledOverride === "settled"
    ) {
      continue;
    }
    if (coordinatorThreadKeys.has(`${thread.environmentId}:${thread.id}`)) {
      continue;
    }

    const projectKey = projectKeyByMemberKey.get(`${thread.environmentId}:${thread.projectId}`);
    if (projectKey === undefined) continue;
    const counts = statusByProjectKey.get(projectKey);
    if (counts === undefined) continue;

    const pendingSourceRequest = thread.source.pendingRuntimeRequest;
    const hasInteractiveSourceRequest =
      pendingSourceRequest !== null && pendingSourceRequest.kind !== "auth_refresh";

    if (!isListedThreadLineage(thread.lineage)) {
      // Child requests under listed parents already roll up into parent.pendingSubagentRequest;
      // only count non-listed threads waiting directly under an excluded Coordinator thread.
      const underBoundCoordinator =
        coordinatorThreadKeys.has(`${thread.environmentId}:${thread.lineage.rootThreadId}`) ||
        (thread.lineage.parentThreadId !== null &&
          coordinatorThreadKeys.has(`${thread.environmentId}:${thread.lineage.parentThreadId}`));
      const childWaiting =
        thread.hasPendingApprovals || thread.hasPendingUserInput || hasInteractiveSourceRequest;
      if (underBoundCoordinator && childWaiting) {
        counts.waitingCount += 1;
      }
      continue;
    }

    const isWaiting =
      thread.hasPendingApprovals ||
      thread.hasPendingUserInput ||
      thread.pendingSubagentRequest != null ||
      hasInteractiveSourceRequest ||
      (thread.runtime?.status === "failed" && (thread.issues?.length ?? 0) > 0);
    if (isWaiting) {
      counts.waitingCount += 1;
      continue;
    }

    if (threadRuntimeIsActive(thread.runtime) || thread.remoteWorking === true) {
      counts.runningCount += 1;
    }
  }

  return statusByProjectKey;
}
