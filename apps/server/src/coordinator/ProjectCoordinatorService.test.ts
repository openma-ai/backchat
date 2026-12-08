// @effect-diagnostics nodeBuiltinImport:off - Tests isolated scratchpad creation and proactive pulse evaluation on temp directories.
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
      assert.include(prompt, firstPulse.scratchpadDir);
      assert.include(prompt, "Mabox microVM");
    } finally {
      store.close();
      NodeFS.rmSync(tempDir, { recursive: true, force: true });
    }
  });
});
