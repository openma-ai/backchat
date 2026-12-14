import type { EnvironmentThreadShell } from "@t3tools/client-runtime/state/shell";
import {
  EnvironmentId,
  IssueTrackerKind,
  ProjectId,
  ProviderInstanceId,
  RuntimeRequestId,
  ThreadId,
} from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";
import { describe, expect, it } from "vite-plus/test";

import { makeThreadShellFixture } from "../../test-fixtures";
import { computeMobileProjectCoordinatorLiveStatus } from "./coordinatorAvatarStatus";

const ENV_A = EnvironmentId.make("env-a");
const ENV_B = EnvironmentId.make("env-b");
const PROJECT_A = ProjectId.make("proj-a");
const PROJECT_B = ProjectId.make("proj-b");

const PROJECTS = [
  {
    projectKey: "group-a",
    memberProjectRefs: [
      { environmentId: ENV_A, projectId: PROJECT_A },
      { environmentId: ENV_B, projectId: PROJECT_A },
    ],
  },
  {
    projectKey: "group-b",
    memberProjectRefs: [{ environmentId: ENV_A, projectId: PROJECT_B }],
  },
] as const;

function makeThread(
  input: Partial<EnvironmentThreadShell> &
    Pick<EnvironmentThreadShell, "environmentId" | "id" | "projectId">,
): EnvironmentThreadShell {
  return makeThreadShellFixture({
    title: String(input.id),
    modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5.4" },
    runtimeMode: "full-access",
    interactionMode: "default",
    branch: null,
    worktreePath: null,
    createdAt: "2026-12-12T00:00:00.000Z",
    updatedAt: "2026-12-12T00:00:00.000Z",
    archivedAt: null,
    latestUserMessageAt: null,
    hasPendingApprovals: false,
    hasPendingUserInput: false,
    hasActionableProposedPlan: false,
    ...input,
  });
}

describe("computeMobileProjectCoordinatorLiveStatus", () => {
  it("mirrors desktop worker filtering across environments and classifies waiting vs running threads", () => {
    const now = DateTime.makeUnsafe("2026-12-12T00:00:00.000Z");
    const coordinatorThreadId = ThreadId.make("coord-a");
    const listedParentId = ThreadId.make("listed-parent");

    const threads: EnvironmentThreadShell[] = [
      // Bound coordinator thread: excluded even while running or waiting.
      makeThread({
        environmentId: ENV_A,
        projectId: PROJECT_A,
        id: coordinatorThreadId,
        hasPendingApprovals: true,
        runtime: {
          status: "running",
          activeRunId: null,
          providerInstanceId: ProviderInstanceId.make("codex"),
          providerName: null,
          lastError: null,
          updatedAt: "2026-12-12T00:00:00.000Z",
        },
      }),
      // Same thread ID on another environment is NOT bound and counts normally as running.
      makeThread({
        environmentId: ENV_B,
        projectId: PROJECT_A,
        id: coordinatorThreadId,
        remoteWorking: true,
      }),
      // Deleted thread: excluded.
      makeThread({
        environmentId: ENV_A,
        projectId: PROJECT_A,
        id: ThreadId.make("deleted-waiting"),
        deletedAt: "2026-12-12T00:00:00.000Z",
        hasPendingApprovals: true,
      }),
      // Archived thread: excluded.
      makeThread({
        environmentId: ENV_A,
        projectId: PROJECT_A,
        id: ThreadId.make("archived-waiting"),
        archivedAt: "2026-12-12T00:00:00.000Z",
        hasPendingApprovals: true,
      }),
      // Settled thread: excluded.
      makeThread({
        environmentId: ENV_A,
        projectId: PROJECT_A,
        id: ThreadId.make("settled-waiting"),
        settledOverride: "settled",
        hasPendingUserInput: true,
      }),
      // Auth refresh only: ignored as waiting, counted as running if active.
      (() => {
        const base = makeThread({
          environmentId: ENV_A,
          projectId: PROJECT_A,
          id: ThreadId.make("auth-refresh-running"),
          runtime: {
            status: "running",
            activeRunId: null,
            providerInstanceId: ProviderInstanceId.make("codex"),
            providerName: null,
            lastError: null,
            updatedAt: "2026-12-12T00:00:00.000Z",
          },
        });
        return {
          ...base,
          source: {
            ...base.source,
            pendingRuntimeRequest: {
              id: RuntimeRequestId.make("req-auth"),
              kind: "auth_refresh" as const,
              createdAt: now,
            },
          },
        };
      })(),
      // Unlinked failed chat: excluded from waiting.
      makeThread({
        environmentId: ENV_A,
        projectId: PROJECT_A,
        id: ThreadId.make("failed-unlinked"),
        runtime: {
          status: "failed",
          activeRunId: null,
          providerInstanceId: ProviderInstanceId.make("codex"),
          providerName: null,
          lastError: "boom",
          updatedAt: "2026-12-12T00:00:00.000Z",
        },
      }),
      // Issue-linked failed worker: counted as waiting.
      makeThread({
        environmentId: ENV_A,
        projectId: PROJECT_A,
        id: ThreadId.make("failed-linked"),
        runtime: {
          status: "failed",
          activeRunId: null,
          providerInstanceId: ProviderInstanceId.make("codex"),
          providerName: null,
          lastError: "tests failed",
          updatedAt: "2026-12-12T00:00:00.000Z",
        },
        issues: [
          {
            tracker: IssueTrackerKind.make("linear"),
            host: "linear.app",
            scope: "ENG",
            key: "ENG-1",
            projectId: PROJECT_A,
            url: "https://linear.app/team/issue/ENG-1",
            source: "manual",
            linkedAt: "2026-12-12T00:00:00.000Z",
            displayKey: "ENG-1",
            title: "Fix bug",
          },
        ],
      }),
      // Listed parent rolling up a child subagent approval: counted once as waiting.
      makeThread({
        environmentId: ENV_A,
        projectId: PROJECT_A,
        id: listedParentId,
        pendingSubagentRequest: "approval",
      }),
      // Hidden subagent of listed parent: not double-counted.
      makeThread({
        environmentId: ENV_A,
        projectId: PROJECT_A,
        id: ThreadId.make("sub-of-listed"),
        lineage: {
          rootThreadId: listedParentId,
          parentThreadId: listedParentId,
          relationshipToParent: "subagent",
        },
        hasPendingApprovals: true,
      }),
      // Waiting subagent spawned directly by the excluded coordinator thread: counted once.
      makeThread({
        environmentId: ENV_A,
        projectId: PROJECT_A,
        id: ThreadId.make("sub-of-coord"),
        lineage: {
          rootThreadId: coordinatorThreadId,
          parentThreadId: coordinatorThreadId,
          relationshipToParent: "subagent",
        },
        hasPendingUserInput: true,
      }),
      // Running non-listed subagent of non-coordinator parent: ignored.
      makeThread({
        environmentId: ENV_A,
        projectId: PROJECT_B,
        id: ThreadId.make("running-sub"),
        lineage: {
          rootThreadId: ThreadId.make("other-parent"),
          parentThreadId: ThreadId.make("other-parent"),
          relationshipToParent: "subagent",
        },
        runtime: {
          status: "running",
          activeRunId: null,
          providerInstanceId: ProviderInstanceId.make("codex"),
          providerName: null,
          lastError: null,
          updatedAt: "2026-12-12T00:00:00.000Z",
        },
      }),
    ];

    const result = computeMobileProjectCoordinatorLiveStatus(
      PROJECTS,
      threads,
      new Set([`${ENV_A}:${coordinatorThreadId}`]),
    );

    expect(result.get("group-a")).toEqual({
      waitingCount: 3,
      runningCount: 2,
    });
    expect(result.get("group-b")).toEqual({
      waitingCount: 0,
      runningCount: 0,
    });
  });
});
