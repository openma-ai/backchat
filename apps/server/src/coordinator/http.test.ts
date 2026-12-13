// oxlint-disable effecttsgo/node-builtin-import -- Creates isolated temporary directories for HTTP router tests.
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import * as NodeServices from "@effect/platform-node/NodeServices";
import { it as effectIt } from "@effect/vitest";
import {
  AuthOrchestrationOperateScope,
  AuthOrchestrationReadScope,
  IssueTrackerKind,
  type OrchestrationV2ServerCommand,
  type OrchestrationV2ThreadShell,
  ProjectId,
  ProviderInstanceId,
  ThreadId,
} from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { HttpRouter } from "effect/http";
import { afterEach, describe, expect, it } from "vite-plus/test";

import * as EnvironmentAuth from "../auth/EnvironmentAuth.ts";
import * as ServerConfig from "../config.ts";
import * as ServerHttp from "../http.ts";
import * as IssueService from "../issue/IssueService.ts";
import * as ThreadManagementService from "../orchestration-v2/ThreadManagementService.ts";
import * as CoordinatorHttp from "./http.ts";

const tempDirs: Array<string> = [];

function makeTempDir(prefix: string): string {
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), prefix));
  tempDirs.push(dir);
  return dir;
}

type CoordinatorTestScope =
  | typeof AuthOrchestrationReadScope
  | typeof AuthOrchestrationOperateScope;

function makeFakeAuthLayer(tokens: Record<string, ReadonlyArray<CoordinatorTestScope>>) {
  return Layer.succeed(EnvironmentAuth.EnvironmentAuth, {
    authenticateHttpRequest: (request: {
      readonly headers: Record<string, string | undefined>;
    }) => {
      const authHeader = request.headers.authorization ?? "";
      const match = /^(?:Bearer|DPoP)\s+(.+)$/i.exec(authHeader.trim());
      const token = match?.[1]?.trim();
      const scopes = token ? tokens[token] : undefined;
      if (!scopes) {
        return Effect.fail("unauthorized");
      }
      return Effect.succeed({
        sessionId: `session-${token}`,
        subject: "test-user",
        scopes,
      });
    },
  } as unknown as EnvironmentAuth.EnvironmentAuth["Service"]);
}

function createCoordinatorTestHandler(
  tokens: Record<string, ReadonlyArray<CoordinatorTestScope>>,
  extraLayer: Layer.Layer<never> = Layer.empty,
) {
  const cwd = makeTempDir("coordinator-http-cwd-");
  const layerConfig = ServerConfig.layerTest(cwd, { prefix: "coordinator-http-state-" });
  const layerApp = Layer.merge(CoordinatorHttp.layer, ServerHttp.layerBrowserApiCors).pipe(
    Layer.provideMerge(extraLayer),
    Layer.provideMerge(makeFakeAuthLayer(tokens)),
    Layer.provideMerge(layerConfig),
    Layer.provideMerge(NodeServices.layer),
  );
  return HttpRouter.toWebHandler(layerApp, { disableLogger: true });
}

afterEach(() => {
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop();
    if (dir && NodeFS.existsSync(dir)) {
      NodeFS.rmSync(dir, { recursive: true, force: true });
    }
  }
});

describe("CoordinatorHttp end-to-end", () => {
  it("allows packaged desktop CORS preflight from backchat://app", async () => {
    const { handler, dispose } = createCoordinatorTestHandler({});
    try {
      const response = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/pulse?projectId=proj-1", {
          method: "OPTIONS",
          headers: {
            origin: "backchat://app",
            "access-control-request-method": "GET",
            "access-control-request-headers": "authorization, content-type, dpop",
          },
        }),
      );

      expect(response.status).toBe(204);
      expect(response.headers.get("access-control-allow-origin")).toBe("*");
      const allowedHeaders = new Set(
        (response.headers.get("access-control-allow-headers") ?? "")
          .split(",")
          .map((value) => value.trim().toLowerCase()),
      );
      expect(allowedHeaders.has("authorization")).toBe(true);
      expect(allowedHeaders.has("content-type")).toBe(true);
      expect(allowedHeaders.has("dpop")).toBe(true);
    } finally {
      await dispose();
    }
  });

  it("enforces authentication and orchestration scopes", async () => {
    const { handler, dispose } = createCoordinatorTestHandler({
      "read-only-token": [AuthOrchestrationReadScope],
    });
    try {
      const unauth = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/pulse?projectId=proj-auth"),
      );
      expect(unauth.status).toBe(401);

      const readOk = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/pulse?projectId=proj-auth", {
          headers: { authorization: "DPoP read-only-token" },
        }),
      );
      expect(readOk.status).toBe(200);

      const threadsUnauth = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/threads"),
      );
      expect(threadsUnauth.status).toBe(401);

      const threadsReadOk = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/threads", {
          headers: { authorization: "DPoP read-only-token" },
        }),
      );
      expect(threadsReadOk.status).toBe(200);
      expect(await threadsReadOk.json()).toEqual({ threads: [] });

      const writeDenied = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/issues", {
          method: "POST",
          headers: {
            authorization: "DPoP read-only-token",
            "content-type": "application/json",
          },
          body: JSON.stringify({ projectId: "proj-auth", title: "Should be forbidden" }),
        }),
      );
      expect(writeDenied.status).toBe(403);
    } finally {
      await dispose();
    }
  });

  it("serves pulse, issue DAG mutations, config updates, and Steward prompt end-to-end", async () => {
    const { handler, dispose } = createCoordinatorTestHandler({
      "desktop-token": [AuthOrchestrationReadScope, AuthOrchestrationOperateScope],
    });
    const authHeaders = {
      authorization: "Bearer desktop-token",
      "content-type": "application/json",
    };

    try {
      const create1 = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/issues", {
          method: "POST",
          headers: authHeaders,
          body: JSON.stringify({
            projectId: "proj-dag",
            title: "Spec API contract",
            labels: ["spec"],
          }),
        }),
      );
      expect(create1.status).toBe(200);
      const issue1 = (await create1.json()) as { ok: boolean; issue: { key: string } };
      expect(issue1.ok).toBe(true);

      const create2 = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/issues", {
          method: "POST",
          headers: authHeaders,
          body: JSON.stringify({
            projectId: "proj-dag",
            title: "Implement handler",
            labels: ["backend"],
          }),
        }),
      );
      expect(create2.status).toBe(200);
      const issue2 = (await create2.json()) as { ok: boolean; issue: { key: string } };

      const link = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/blocks", {
          method: "POST",
          headers: authHeaders,
          body: JSON.stringify({
            projectId: "proj-dag",
            fromKey: issue1.issue.key,
            toKey: issue2.issue.key,
          }),
        }),
      );
      expect(link.status).toBe(200);

      const updateConfig = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/config", {
          method: "POST",
          headers: authHeaders,
          body: JSON.stringify({
            projectId: "proj-dag",
            coordinatorThreadId: "thread-steward-1",
            maboxPreferred: false,
          }),
        }),
      );
      expect(updateConfig.status).toBe(200);

      const pulseRes = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/pulse?projectId=proj-dag", {
          headers: { authorization: "Bearer desktop-token" },
        }),
      );
      expect(pulseRes.status).toBe(200);
      const pulse = (await pulseRes.json()) as {
        backend: string;
        config: { coordinatorThreadId: string | null; maboxPreferred: boolean };
        plan: {
          criticalPath: ReadonlyArray<string>;
          counts: { total: number; ready: number; blocked: number };
        };
      };
      expect(pulse.backend).toBe("local");
      expect(pulse.config.coordinatorThreadId).toBe("thread-steward-1");
      expect(pulse.config.maboxPreferred).toBe(false);
      expect(pulse.plan.counts.total).toBe(2);
      expect(pulse.plan.counts.ready).toBe(1);
      expect(pulse.plan.counts.blocked).toBe(1);
      expect(pulse.plan.criticalPath).toEqual([issue1.issue.key, issue2.issue.key]);

      const promptRes = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/prompt?projectId=proj-dag", {
          headers: { authorization: "Bearer desktop-token" },
        }),
      );
      expect(promptRes.status).toBe(200);
      const prompt = (await promptRes.json()) as {
        projectId: string;
        scratchpadDir: string;
        systemPrompt: string;
      };
      expect(prompt.projectId).toBe("proj-dag");
      expect(NodeFS.existsSync(prompt.scratchpadDir)).toBe(true);
      expect(prompt.systemPrompt).toContain(issue1.issue.key);

      const unlink = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/blocks", {
          method: "DELETE",
          headers: authHeaders,
          body: JSON.stringify({
            projectId: "proj-dag",
            fromKey: issue1.issue.key,
            toKey: issue2.issue.key,
          }),
        }),
      );
      expect(unlink.status).toBe(200);
    } finally {
      await dispose();
    }
  });

  it("ensures a dedicated Coordinator thread idempotently even when archived, and uses native IssueService + shell.issues", async () => {
    const threads = new Map<string, OrchestrationV2ThreadShell>();
    const createdCommands: Array<OrchestrationV2ServerCommand> = [];
    const projId = ProjectId.make("proj-native");

    const workerThread = {
      id: ThreadId.make("thread-worker-eng-1"),
      projectId: projId,
      title: "Fix ENG-1",
      status: "running",
      deletedAt: null,
      archivedAt: null,
      settledOverride: null,
      lineage: {
        parentThreadId: null,
        relationshipToParent: null,
        rootThreadId: ThreadId.make("thread-worker-eng-1"),
      },
      worktreePath: null,
      pendingRuntimeRequest: null,
      lastError: null,
      providerInstanceId: ProviderInstanceId.make("codex"),
      modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5-codex" },
      issues: [
        {
          tracker: IssueTrackerKind.make("linear"),
          host: "linear.app",
          scope: "ENG",
          key: "ENG-1",
          projectId: projId,
          url: "https://linear.app/team/issue/ENG-1",
          source: "manual",
          linkedAt: "2026-12-12T00:00:00.000Z",
          displayKey: "ENG-1",
          title: "Implement schema",
        },
      ],
    } as unknown as OrchestrationV2ThreadShell;
    threads.set(workerThread.id, workerThread);

    const fakeThreadManagement = Layer.succeed(ThreadManagementService.ThreadManagementService, {
      getThreadShell: (threadId: ThreadId) => Effect.succeed(threads.get(threadId) ?? null),
      getShellSnapshot: () => Effect.succeed({ threads: [...threads.values()] }),
      dispatch: (command: OrchestrationV2ServerCommand) => {
        createdCommands.push(command);
        if (command.type === "thread.create") {
          threads.set(command.threadId, {
            id: command.threadId,
            projectId: command.projectId,
            title: command.title,
            status: "idle",
            deletedAt: null,
            archivedAt: null,
            settledOverride: null,
            lineage: {
              parentThreadId: null,
              relationshipToParent: null,
              rootThreadId: command.threadId,
            },
            worktreePath: null,
            pendingRuntimeRequest: null,
            lastError: null,
            providerInstanceId: command.modelSelection.instanceId,
            modelSelection: command.modelSelection,
            issues: [],
            pullRequests: [],
          } as unknown as OrchestrationV2ThreadShell);
        } else if (command.type === "thread.issue.link") {
          const existing = threads.get(command.threadId);
          if (existing) {
            threads.set(command.threadId, {
              ...existing,
              issues: [
                ...(existing.issues ?? []),
                {
                  tracker: command.tracker,
                  host: command.host,
                  scope: command.scope,
                  key: command.key,
                  projectId: command.projectId,
                  url: command.url,
                  source: command.source,
                  linkedAt: "2026-12-12T02:00:00.000Z",
                  displayKey: command.displayKey,
                  title: command.title,
                },
              ],
            } as unknown as OrchestrationV2ThreadShell);
          }
        }
        return Effect.succeed({ sequence: createdCommands.length });
      },
    } as unknown as ThreadManagementService.ThreadManagementService["Service"]);

    const fakeIssueService = Layer.succeed(IssueService.IssueService, {
      list: () =>
        Effect.succeed({
          viewers: {},
          trackers: [
            {
              tracker: IssueTrackerKind.make("linear"),
              host: "linear.app",
              projectCount: 1,
              capabilities: null,
              configured: true,
              detail: null,
            },
          ],
          scopes: [
            {
              projectId: projId,
              tracker: IssueTrackerKind.make("linear"),
              host: "linear.app",
              scope: "ENG",
            },
          ],
          entries: [
            {
              tracker: IssueTrackerKind.make("linear"),
              host: "linear.app",
              scope: "ENG",
              key: "ENG-1",
              displayKey: "ENG-1",
              title: "Implement schema",
              url: "https://linear.app/team/issue/ENG-1",
              author: null,
              state: { category: "open", name: "In Progress" },
              createdAt: "2026-12-12T00:00:00.000Z",
              updatedAt: "2026-12-12T00:00:00.000Z",
              closedAt: null,
              assignees: [],
              labels: [],
              commentCount: 0,
              projectId: projId,
              projectTitle: "Native Project",
            },
            {
              tracker: IssueTrackerKind.make("linear"),
              host: "linear.app",
              scope: "ENG",
              key: "ENG-2",
              displayKey: "ENG-2",
              title: "Wire UI",
              url: "https://linear.app/team/issue/ENG-2",
              author: null,
              state: { category: "open", name: "Todo" },
              createdAt: "2026-12-12T00:00:00.000Z",
              updatedAt: "2026-12-12T00:00:00.000Z",
              closedAt: null,
              assignees: [],
              labels: [],
              commentCount: 0,
              projectId: projId,
              projectTitle: "Native Project",
            },
          ],
          errors: [],
          nextCursors: {},
        }),
    } as unknown as IssueService.IssueService["Service"]);

    const { handler, dispose } = createCoordinatorTestHandler(
      { "desktop-token": [AuthOrchestrationReadScope, AuthOrchestrationOperateScope] },
      Layer.merge(fakeThreadManagement, fakeIssueService) as unknown as Layer.Layer<never>,
    );
    const authHeaders = {
      authorization: "Bearer desktop-token",
      "content-type": "application/json",
    };

    try {
      const firstEnsure = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/thread/ensure", {
          method: "POST",
          headers: authHeaders,
          body: JSON.stringify({ projectId: projId }),
        }),
      );
      expect(firstEnsure.status).toBe(200);
      const firstBody = (await firstEnsure.json()) as {
        ok: boolean;
        threadId: string;
        created: boolean;
      };
      expect(firstBody.ok).toBe(true);
      expect(firstBody.created).toBe(true);
      expect(createdCommands).toHaveLength(1);

      const listAfterEnsure = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/threads", {
          headers: { authorization: "Bearer desktop-token" },
        }),
      );
      expect(listAfterEnsure.status).toBe(200);
      expect(await listAfterEnsure.json()).toEqual({
        threads: [{ projectId: projId, threadId: firstBody.threadId }],
      });

      // Archive the bound coordinator thread — ensuring again must return the same thread, not overwrite it.
      const bound = threads.get(firstBody.threadId)!;
      threads.set(firstBody.threadId, {
        ...bound,
        archivedAt: DateTime.makeUnsafe("2026-12-12T01:00:00.000Z"),
      });

      const secondEnsure = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/thread/ensure", {
          method: "POST",
          headers: authHeaders,
          body: JSON.stringify({ projectId: projId }),
        }),
      );
      expect(secondEnsure.status).toBe(200);
      const secondBody = (await secondEnsure.json()) as {
        ok: boolean;
        threadId: string;
        created: boolean;
        archived: boolean;
      };
      expect(secondBody.threadId).toBe(firstBody.threadId);
      expect(secondBody.created).toBe(false);
      expect(secondBody.archived).toBe(true);
      expect(createdCommands).toHaveLength(1);

      // Add a local dependency edge between two native Linear issues.
      const addEdge = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/blocks", {
          method: "POST",
          headers: authHeaders,
          body: JSON.stringify({ projectId: projId, fromKey: "ENG-1", toKey: "ENG-2" }),
        }),
      );
      expect(addEdge.status).toBe(200);

      const pulseRes = await handler(
        new Request(`http://127.0.0.1:43210/api/coordinator/pulse?projectId=${projId}`, {
          headers: { authorization: "Bearer desktop-token" },
        }),
      );
      expect(pulseRes.status).toBe(200);
      const pulse = (await pulseRes.json()) as {
        backend: string;
        remoteSlug: string | null;
        plan: {
          issues: ReadonlyArray<{
            lane: string;
            blockedBy: ReadonlyArray<string>;
            node: {
              key: string;
              issueRef?: { tracker: string; scope: string; key: string } | null;
              linkedThreads?: ReadonlyArray<{ threadId: string; title: string }>;
            };
          }>;
        };
      };
      expect(pulse.backend).toBe("linear");
      expect(pulse.remoteSlug).toBe("ENG");
      const eng1 = pulse.plan.issues.find((item) => item.node.key === "ENG-1");
      const eng2 = pulse.plan.issues.find((item) => item.node.key === "ENG-2");
      expect(eng1?.lane).toBe("running");
      expect(eng1?.node.issueRef).toMatchObject({ tracker: "linear", scope: "ENG", key: "ENG-1" });
      expect(eng1?.node.linkedThreads).toEqual([
        { threadId: "thread-worker-eng-1", title: "Fix ENG-1", status: "running" },
      ]);
      expect(eng2?.lane).toBe("blocked");
      expect(eng2?.blockedBy).toEqual(["ENG-1"]);

      // Linear-aligned PR/MR auto-advancement: open non-draft PR -> in_review; merged PR -> done & unblocks ENG-2.
      threads.set(workerThread.id, {
        ...workerThread,
        status: "idle",
        pullRequests: [
          {
            host: "github.com",
            repository: "openma-ai/backchat",
            number: 42,
            url: "https://github.com/openma-ai/backchat/pull/42",
            source: "created",
            linkedAt: "2026-12-12T01:30:00.000Z",
            snapshot: {
              state: "open",
              title: "Implement schema",
              headBranch: "feat/eng-1",
              baseBranch: "main",
              isDraft: false,
              updatedAt: "2026-12-12T01:30:00.000Z",
              syncedAt: "2026-12-12T01:30:00.000Z",
            },
            stack: null,
          },
        ],
      } as unknown as OrchestrationV2ThreadShell);

      const reviewPulse = (await (
        await handler(
          new Request(`http://127.0.0.1:43210/api/coordinator/pulse?projectId=${projId}`, {
            headers: { authorization: "Bearer desktop-token" },
          }),
        )
      ).json()) as {
        plan: {
          issues: ReadonlyArray<{
            lane: string;
            node: {
              key: string;
              linkedPullRequests?: ReadonlyArray<{ number: number; state: string | null }>;
            };
          }>;
        };
      };
      const eng1Review = reviewPulse.plan.issues.find((item) => item.node.key === "ENG-1");
      expect(eng1Review?.lane).toBe("in_review");
      expect(eng1Review?.node.linkedPullRequests).toMatchObject([{ number: 42, state: "open" }]);

      threads.set(workerThread.id, {
        ...workerThread,
        status: "completed",
        pullRequests: [
          {
            host: "github.com",
            repository: "openma-ai/backchat",
            number: 42,
            url: "https://github.com/openma-ai/backchat/pull/42",
            source: "created",
            linkedAt: "2026-12-12T01:30:00.000Z",
            snapshot: {
              state: "merged",
              title: "Implement schema",
              headBranch: "feat/eng-1",
              baseBranch: "main",
              isDraft: false,
              updatedAt: "2026-12-12T02:00:00.000Z",
              syncedAt: "2026-12-12T02:00:00.000Z",
              mergedAt: "2026-12-12T02:00:00.000Z",
            },
            stack: null,
          },
        ],
      } as unknown as OrchestrationV2ThreadShell);

      const mergedPulse = (await (
        await handler(
          new Request(`http://127.0.0.1:43210/api/coordinator/pulse?projectId=${projId}`, {
            headers: { authorization: "Bearer desktop-token" },
          }),
        )
      ).json()) as {
        plan: {
          issues: ReadonlyArray<{ lane: string; node: { key: string } }>;
        };
      };
      expect(mergedPulse.plan.issues.find((item) => item.node.key === "ENG-1")?.lane).toBe("done");
      expect(mergedPulse.plan.issues.find((item) => item.node.key === "ENG-2")?.lane).toBe("ready");

      // Starting a thread for ENG-2 creates a server thread and links it natively via thread.issue.link.
      const startRes = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/issues/start-thread", {
          method: "POST",
          headers: authHeaders,
          body: JSON.stringify({
            projectId: projId,
            issueKey: "ENG-2",
            title: "Wire UI",
            url: "https://linear.app/team/issue/ENG-2",
            issueRef: { tracker: "linear", host: "linear.app", scope: "ENG", key: "ENG-2" },
          }),
        }),
      );
      expect(startRes.status).toBe(200);
      const started = (await startRes.json()) as { ok: boolean; threadId: string };
      expect(started.ok).toBe(true);
      expect(threads.get(started.threadId)?.issues?.[0]?.key).toBe("ENG-2");
    } finally {
      await dispose();
    }
  });

  it("lists bound coordinator threads and drops or updates them when config changes", async () => {
    const { handler, dispose } = createCoordinatorTestHandler({
      "desktop-token": [AuthOrchestrationReadScope, AuthOrchestrationOperateScope],
    });
    const readHeaders = { authorization: "Bearer desktop-token" };
    const writeHeaders = { ...readHeaders, "content-type": "application/json" };

    try {
      const initial = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/threads", { headers: readHeaders }),
      );
      expect(initial.status).toBe(200);
      expect(await initial.json()).toEqual({ threads: [] });

      await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/config", {
          method: "POST",
          headers: writeHeaders,
          body: JSON.stringify({ projectId: "proj-a", coordinatorThreadId: "thread-a-1" }),
        }),
      );
      await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/config", {
          method: "POST",
          headers: writeHeaders,
          body: JSON.stringify({ projectId: "proj-b", coordinatorThreadId: "thread-b-1" }),
        }),
      );

      const afterBind = (await (
        await handler(
          new Request("http://127.0.0.1:43210/api/coordinator/threads", { headers: readHeaders }),
        )
      ).json()) as { threads: ReadonlyArray<{ projectId: string; threadId: string }> };
      expect(afterBind.threads).toHaveLength(2);
      expect(afterBind.threads).toEqual(
        expect.arrayContaining([
          { projectId: "proj-a", threadId: "thread-a-1" },
          { projectId: "proj-b", threadId: "thread-b-1" },
        ]),
      );

      // Rebind proj-a to a new thread and clear proj-b.
      await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/config", {
          method: "POST",
          headers: writeHeaders,
          body: JSON.stringify({ projectId: "proj-a", coordinatorThreadId: "thread-a-2" }),
        }),
      );
      await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/config", {
          method: "POST",
          headers: writeHeaders,
          body: JSON.stringify({ projectId: "proj-b", coordinatorThreadId: null }),
        }),
      );

      const afterUpdate = await handler(
        new Request("http://127.0.0.1:43210/api/coordinator/threads", { headers: readHeaders }),
      );
      expect(afterUpdate.status).toBe(200);
      expect(await afterUpdate.json()).toEqual({
        threads: [{ projectId: "proj-a", threadId: "thread-a-2" }],
      });
    } finally {
      await dispose();
    }
  });

  effectIt.effect(
    "filters archived, settled, hidden idle subagents, and auth_refresh requests in resolveProjectWorkers",
    () => {
      const projId = ProjectId.make("proj-filter");
      const coordinatorThreadId = ThreadId.make("thread-coordinator");
      const now = DateTime.makeUnsafe("2026-12-12T00:00:00.000Z");

      const makeShell = (
        id: string,
        overrides: Record<string, unknown> = {},
      ): OrchestrationV2ThreadShell => {
        const threadId = ThreadId.make(id);
        return {
          id: threadId,
          projectId: projId,
          title: id,
          status: "idle",
          deletedAt: null,
          archivedAt: null,
          settledOverride: null,
          lineage: {
            parentThreadId: null,
            relationshipToParent: null,
            rootThreadId: threadId,
          },
          worktreePath: null,
          pendingRuntimeRequest: null,
          lastError: null,
          providerInstanceId: ProviderInstanceId.make("codex"),
          modelSelection: { instanceId: ProviderInstanceId.make("codex"), model: "gpt-5-codex" },
          issues: [],
          pullRequests: [],
          ...overrides,
        } as unknown as OrchestrationV2ThreadShell;
      };

      const shells: ReadonlyArray<OrchestrationV2ThreadShell> = [
        makeShell(coordinatorThreadId, { status: "running" }),
        makeShell("thread-archived", { archivedAt: now, status: "running" }),
        makeShell("thread-settled", { settledOverride: "settled", status: "failed" }),
        makeShell("thread-deleted", { deletedAt: now, status: "running" }),
        makeShell("thread-hidden-subagent-idle", {
          status: "running",
          lineage: {
            parentThreadId: coordinatorThreadId,
            relationshipToParent: "subagent",
            rootThreadId: coordinatorThreadId,
          },
        }),
        makeShell("thread-hidden-subagent-auth-refresh", {
          status: "running",
          lineage: {
            parentThreadId: coordinatorThreadId,
            relationshipToParent: "subagent",
            rootThreadId: coordinatorThreadId,
          },
          pendingRuntimeRequest: { id: "req-auth-sub", kind: "auth_refresh", createdAt: now },
        }),
        makeShell("thread-hidden-subagent-waiting", {
          status: "waiting",
          lineage: {
            parentThreadId: coordinatorThreadId,
            relationshipToParent: "subagent",
            rootThreadId: coordinatorThreadId,
          },
          pendingRuntimeRequest: { id: "req-sub-input", kind: "user_input", createdAt: now },
        }),
        makeShell("thread-listed-auth-refresh", {
          status: "running",
          pendingRuntimeRequest: { id: "req-auth", kind: "auth_refresh", createdAt: now },
        }),
        makeShell("thread-listed-approval", {
          status: "waiting",
          pendingRuntimeRequest: { id: "req-cmd", kind: "command", createdAt: now },
        }),
      ];

      const fakeThreadManagement = Layer.succeed(ThreadManagementService.ThreadManagementService, {
        getShellSnapshot: () => Effect.succeed({ threads: shells }),
      } as unknown as ThreadManagementService.ThreadManagementService["Service"]);

      return Effect.gen(function* () {
        const workers = yield* CoordinatorHttp.resolveProjectWorkers(projId, coordinatorThreadId);
        expect(
          workers.map((worker) => ({ threadId: worker.threadId, status: worker.status })),
        ).toEqual([
          { threadId: "thread-hidden-subagent-waiting", status: "needs_input" },
          { threadId: "thread-listed-auth-refresh", status: "running" },
          { threadId: "thread-listed-approval", status: "needs_approval" },
        ]);
      }).pipe(Effect.provide(fakeThreadManagement));
    },
  );
});
