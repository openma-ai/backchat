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

import { makeThreadFixture } from "../../test-fixtures";
import { computeProjectCoordinatorLiveStatus } from "./coordinatorAvatarStatus";

const ENV_ID = EnvironmentId.make("local");
const PROJECT_A = ProjectId.make("proj-a");
const PROJECT_B = ProjectId.make("proj-b");

const PROJECTS = [
  {
    projectKey: `${ENV_ID}:${PROJECT_A}`,
    memberProjectRefs: [{ environmentId: ENV_ID, projectId: PROJECT_A }],
  },
  {
    projectKey: `${ENV_ID}:${PROJECT_B}`,
    memberProjectRefs: [{ environmentId: ENV_ID, projectId: PROJECT_B }],
  },
] as const;

describe("computeProjectCoordinatorLiveStatus", () => {
  it("mirrors server worker filtering and classifies waiting vs running threads", () => {
    const now = DateTime.makeUnsafe("2026-12-12T00:00:00.000Z");
    const coordinatorThreadId = ThreadId.make("coord-a");
    const listedParentId = ThreadId.make("listed-parent");

    const threads = [
      // Bound coordinator thread: excluded even while running or waiting.
      makeThreadFixture({
        environmentId: ENV_ID,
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
      // Archived thread: excluded.
      makeThreadFixture({
        environmentId: ENV_ID,
        projectId: PROJECT_A,
        id: ThreadId.make("archived-waiting"),
        archivedAt: "2026-12-12T00:00:00.000Z",
        hasPendingApprovals: true,
      }),
      // Settled thread: excluded.
      makeThreadFixture({
        environmentId: ENV_ID,
        projectId: PROJECT_A,
        id: ThreadId.make("settled-waiting"),
        settledOverride: "settled",
        hasPendingUserInput: true,
      }),
      // Auth refresh only: ignored as waiting, counted as running if active.
      (() => {
        const base = makeThreadFixture({
          environmentId: ENV_ID,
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
      makeThreadFixture({
        environmentId: ENV_ID,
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
      makeThreadFixture({
        environmentId: ENV_ID,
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
      makeThreadFixture({
        environmentId: ENV_ID,
        projectId: PROJECT_A,
        id: listedParentId,
        pendingSubagentRequest: "approval",
      }),
      // Hidden subagent of listed parent: not double-counted.
      makeThreadFixture({
        environmentId: ENV_ID,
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
      makeThreadFixture({
        environmentId: ENV_ID,
        projectId: PROJECT_A,
        id: ThreadId.make("sub-of-coord"),
        lineage: {
          rootThreadId: coordinatorThreadId,
          parentThreadId: coordinatorThreadId,
          relationshipToParent: "subagent",
        },
        hasPendingUserInput: true,
      }),
      // Idle subagent of coordinator: ignored.
      makeThreadFixture({
        environmentId: ENV_ID,
        projectId: PROJECT_B,
        id: ThreadId.make("idle-sub"),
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

    const result = computeProjectCoordinatorLiveStatus(
      PROJECTS,
      threads,
      new Set([coordinatorThreadId]),
      ENV_ID,
    );

    expect(result.get(`${ENV_ID}:${PROJECT_A}`)).toEqual({
      waitingCount: 3,
      runningCount: 1,
    });
    expect(result.get(`${ENV_ID}:${PROJECT_B}`)).toEqual({
      waitingCount: 0,
      runningCount: 0,
    });
  });
});
