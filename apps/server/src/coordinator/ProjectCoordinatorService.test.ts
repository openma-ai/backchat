// oxlint-disable effecttsgo/node-builtin-import -- Tests isolated scratchpad creation and proactive pulse evaluation on temp directories.
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import { assert, describe, it } from "@effect/vitest";

import { CoordinatorStore, makeLocalSqliteIssueGraphBackend } from "./IssueGraphBackend.ts";
import {
  buildCoordinatorSystemPrompt,
  detectWorktreeFileConflicts,
  ensureCoordinatorScratchpad,
  evaluateCoordinatorPulse,
} from "./ProjectCoordinatorService.ts";

describe("ProjectCoordinatorService", () => {
  it("creates an isolated scratchpad workspace with PLAN.md and detects cross-worktree conflicts", () => {
    const tempDir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "backchat-coord-svc-"));
    try {
      const workspace = ensureCoordinatorScratchpad(tempDir, "project:mabox");
      assert.equal(NodeFS.existsSync(NodePath.join(workspace, "PLAN.md")), true);

      const conflicts = detectWorktreeFileConflicts([
        {
          threadId: "t-1",
          title: "Backend",
          status: "running",
          dirtyFiles: ["src/core.ts", "src/a.ts"],
        },
        {
          threadId: "t-2",
          title: "Refactor",
          status: "running",
          dirtyFiles: ["src/core.ts", "src/b.ts"],
        },
        {
          threadId: "t-3",
          title: "Done",
          status: "completed",
          dirtyFiles: ["src/a.ts"],
        },
      ]);
      assert.deepEqual(conflicts, [{ filePath: "src/core.ts", threadIds: ["t-1", "t-2"] }]);
    } finally {
      NodeFS.rmSync(tempDir, { recursive: true, force: true });
    }
  });

  it("evaluates proactive pulse with zero-token silent deduplication and builds Mabox-first steward prompt", async () => {
    const tempDir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "backchat-coord-pulse-"));
    const store = new CoordinatorStore(NodePath.join(tempDir, "coordinator-dag.sqlite"));
    try {
      const backend = makeLocalSqliteIssueGraphBackend(store, () => "2026-12-08T05:10:00.000Z");
      const a = await backend.createIssue({ projectId: "p1", title: "Spec", labels: ["spec"] });
      const b = await backend.createIssue({ projectId: "p1", title: "Impl A", labels: ["rust"] });
      const c = await backend.createIssue({
        projectId: "p1",
        title: "Impl B",
        labels: ["frontend"],
      });
      await backend.addBlockEdge({ projectId: "p1", fromKey: a.key, toKey: b.key });
      await backend.addBlockEdge({ projectId: "p1", fromKey: a.key, toKey: c.key });
      await backend.updateIssueState({ projectId: "p1", issueKey: a.key, state: "done" });

      const firstPulse = await evaluateCoordinatorPulse({
        stateDir: tempDir,
        projectId: "p1",
        store,
        backend,
        workers: [
          {
            threadId: "w-1",
            title: "Worker 1",
            status: "needs_approval",
            pendingPrompt: "Allow pnpm test?",
          },
        ],
        availableProviders: new Set(["codex", "claude"]),
        fallbackDefaultTarget: { providerInstanceId: "codex" },
        maboxAvailable: false,
        nowIso: "2026-12-08T05:10:01.000Z",
      });

      assert.equal(firstPulse.decision, "wake");
      assert.equal(firstPulse.plan.readyFrontier.length, 2);
      assert.equal(firstPulse.dispatchPlan.recommendMabox, true);
      assert.equal(firstPulse.needsYou.length, 1);

      // Re-evaluating the exact same unchanged state returns `silent` (0 tokens spent!).
      const secondPulse = await evaluateCoordinatorPulse({
        stateDir: tempDir,
        projectId: "p1",
        store,
        backend,
        workers: [
          {
            threadId: "w-1",
            title: "Worker 1",
            status: "needs_approval",
            pendingPrompt: "Allow pnpm test?",
          },
        ],
        availableProviders: new Set(["codex", "claude"]),
        fallbackDefaultTarget: { providerInstanceId: "codex" },
        maboxAvailable: false,
        nowIso: "2026-12-08T05:10:05.000Z",
      });
      assert.equal(secondPulse.decision, "silent");
      assert.equal(secondPulse.wakeReasons.length, 0);

      const prompt = buildCoordinatorSystemPrompt({
        projectName: "mabox",
        repoPath: "/Volumes/Media/workspaces/mabox",
        pulse: firstPulse,
      });
      assert.include(prompt, "NEVER modify files inside the main project repository");
      assert.include(prompt, "t3_thread_launch");
      assert.include(prompt, "notifyOnCompletion: true");
      assert.include(prompt, 'workspaceStrategy: { type: "worktree" }');
      assert.include(prompt, "modelSelection: { instanceId, model }");
      assert.include(prompt, firstPulse.scratchpadDir);
      assert.include(prompt, "Mabox microVM");

      const maboxPrompt = buildCoordinatorSystemPrompt({
        projectName: "mabox",
        repoPath: "/Volumes/Media/workspaces/mabox",
        pulse: {
          ...firstPulse,
          dispatchPlan: { ...firstPulse.dispatchPlan, maboxAvailable: true },
        },
      });
      assert.include(maboxPrompt, 'workspaceStrategy: { type: "mabox" }');
    } finally {
      store.close();
      NodeFS.rmSync(tempDir, { recursive: true, force: true });
    }
  });

  it("excludes unlinked failed chat threads from needsYou and auto-acknowledges resolved proactive events", async () => {
    const tempDir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "backchat-coord-stale-"));
    const store = new CoordinatorStore(NodePath.join(tempDir, "coordinator-dag.sqlite"));
    try {
      const backend = makeLocalSqliteIssueGraphBackend(store, () => "2026-12-08T06:00:00.000Z");

      const firstPulse = await evaluateCoordinatorPulse({
        stateDir: tempDir,
        projectId: "p-stale",
        store,
        backend,
        workers: [
          {
            threadId: "chat-failed-unlinked",
            title: "Random broken chat",
            status: "failed",
          },
          {
            threadId: "worker-failed-linked",
            title: "ENG-42 fix",
            issueKey: "ENG-42",
            status: "failed",
          },
          {
            threadId: "worker-waiting",
            title: "Need permission",
            status: "needs_approval",
            pendingPrompt: "command request",
          },
        ],
        availableProviders: new Set(["codex"]),
        fallbackDefaultTarget: { providerInstanceId: "codex" },
        maboxAvailable: false,
        nowIso: "2026-12-08T06:00:01.000Z",
      });

      assert.deepEqual(
        firstPulse.needsYou.map((worker) => worker.threadId),
        ["worker-failed-linked", "worker-waiting"],
      );
      assert.deepEqual(firstPulse.unreadEvents.map((event) => event.eventId).toSorted(), [
        "worker-failed:worker-failed-linked",
        "worker-needs:worker-waiting:needs_approval",
      ]);

      // Once the approval resolves, only the still-failed linked worker remains unread.
      const secondPulse = await evaluateCoordinatorPulse({
        stateDir: tempDir,
        projectId: "p-stale",
        store,
        backend,
        workers: [
          {
            threadId: "worker-failed-linked",
            title: "ENG-42 fix",
            issueKey: "ENG-42",
            status: "failed",
          },
          {
            threadId: "worker-waiting",
            title: "Need permission",
            status: "running",
          },
        ],
        availableProviders: new Set(["codex"]),
        fallbackDefaultTarget: { providerInstanceId: "codex" },
        maboxAvailable: false,
        nowIso: "2026-12-08T06:00:05.000Z",
      });
      assert.deepEqual(
        secondPulse.unreadEvents.map((event) => event.eventId),
        ["worker-failed:worker-failed-linked"],
      );

      // Once all active events clear, unreadEvents auto-clears completely.
      const thirdPulse = await evaluateCoordinatorPulse({
        stateDir: tempDir,
        projectId: "p-stale",
        store,
        backend,
        workers: [],
        availableProviders: new Set(["codex"]),
        fallbackDefaultTarget: { providerInstanceId: "codex" },
        maboxAvailable: false,
        nowIso: "2026-12-08T06:00:10.000Z",
      });
      assert.equal(thirdPulse.needsYou.length, 0);
      assert.equal(thirdPulse.unreadEvents.length, 0);
    } finally {
      store.close();
      NodeFS.rmSync(tempDir, { recursive: true, force: true });
    }
  });
});
