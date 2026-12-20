// oxlint-disable effecttsgo/node-builtin-import -- Tests SQLite and mocked gh/glab/Linear issue graph backends on temp directories.
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import { assert, describe, it } from "@effect/vitest";

import {
  CoordinatorStore,
  makeGitHubIssueGraphBackend,
  makeGitLabIssueGraphBackend,
  makeLinearIssueGraphBackend,
  makeLocalSqliteIssueGraphBackend,
  parseGitRemoteUrl,
  parseInlineBlockDependencies,
  resolveProjectIssueGraphBackend,
  type CliRunner,
} from "./IssueGraphBackend.ts";

describe("IssueGraphBackend", () => {
  it("parses GitHub and GitLab remote URLs and inline dependency references", () => {
    assert.deepEqual(parseGitRemoteUrl("git@github.com:openma-ai/backchat.git"), {
      kind: "github",
      host: "github.com",
      ownerRepo: "openma-ai/backchat",
    });
    assert.deepEqual(parseGitRemoteUrl("https://gitlab.example.com/team/core.git"), {
      kind: "gitlab",
      host: "gitlab.example.com",
      ownerRepo: "team/core",
    });
    assert.deepEqual(
      parseInlineBlockDependencies("Blocked by #12, depends on #15, requires ENG-9", "#20"),
      [
        { fromKey: "#12", toKey: "#20" },
        { fromKey: "#15", toKey: "#20" },
        { fromKey: "ENG-9", toKey: "#20" },
      ],
    );
  });

  it("supports Local SQLite fallback CRUD, cycle rejection, idempotent bindings, and proactive event dedupe", async () => {
    const tempDir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "backchat-coord-local-"));
    const store = new CoordinatorStore(NodePath.join(tempDir, "coordinator-dag.sqlite"));
    try {
      const backend = makeLocalSqliteIssueGraphBackend(store, () => "2026-12-08T05:00:00.000Z");
      const spec = await backend.createIssue({
        projectId: "proj-1",
        title: "Define Protocol Spec",
        labels: ["spec"],
        meta: { version: 1, phase: "spec", isolation: "mabox" },
      });
      const impl = await backend.createIssue({
        projectId: "proj-1",
        title: "Implement Engine",
        labels: ["rust"],
      });

      await backend.addBlockEdge({ projectId: "proj-1", fromKey: spec.key, toKey: impl.key });

      let threw = false;
      try {
        await backend.addBlockEdge({ projectId: "proj-1", fromKey: impl.key, toKey: spec.key });
      } catch (error) {
        threw = String(error).includes("cycle");
      }
      assert.equal(threw, true);

      // Idempotent binding deduplicates by idempotencyKey.
      const firstBind = store.upsertBinding(
        {
          projectId: "proj-1",
          issueKey: spec.key,
          threadId: "thread-1",
          worktreePath: "/tmp/wt1",
          branchName: "feat/spec",
          prNumber: null,
          idempotencyKey: "dispatch:proj-1:LOCAL-1:v1",
          isolation: "mabox",
          route: { providerInstanceId: "codex" },
          status: "running",
        },
        "2026-12-08T05:00:01.000Z",
      );
      const dupBind = store.upsertBinding(
        {
          projectId: "proj-1",
          issueKey: spec.key,
          threadId: "thread-2",
          worktreePath: "/tmp/wt2",
          branchName: "feat/spec-2",
          prNumber: null,
          idempotencyKey: "dispatch:proj-1:LOCAL-1:v1",
          isolation: "mabox",
          route: { providerInstanceId: "codex" },
          status: "running",
        },
        "2026-12-08T05:00:02.000Z",
      );
      assert.equal(firstBind.created, true);
      assert.equal(dupBind.created, false);
      assert.equal(dupBind.binding.threadId, "thread-1");

      const graph = await backend.loadGraph({ projectId: "proj-1" });
      assert.equal(graph.backend, "local");
      assert.equal(graph.issues.length, 2);
      assert.equal(graph.issues.find((i) => i.key === spec.key)?.state, "in_progress");
      assert.deepEqual(graph.edges, [{ fromKey: spec.key, toKey: impl.key }]);
    } finally {
      store.close();
      NodeFS.rmSync(tempDir, { recursive: true, force: true });
    }
  });

  it("reads and writes native GitHub blocked_by dependencies + BackchatIssueMetaV1 via gh", async () => {
    const tempDir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "backchat-coord-gh-"));
    const store = new CoordinatorStore(NodePath.join(tempDir, "coordinator-dag.sqlite"));
    const cliCalls: Array<ReadonlyArray<string>> = [];
    const runCli: CliRunner = async (command, args) => {
      cliCalls.push([command, ...args]);
      const joined = args.join(" ");
      if (joined.includes("milestones")) return JSON.stringify([{ number: 1, title: "v0.2" }]);
      if (joined.includes("dependencies/blocked_by") && !joined.includes("-X POST")) {
        return joined.includes("/issues/2/") ? JSON.stringify([{ number: 1 }]) : "[]";
      }
      if (joined.includes("/issues?state=all")) {
        return JSON.stringify([
          { number: 1, title: "Spec", state: "closed", body: "", labels: [{ name: "spec" }] },
          {
            number: 2,
            title: "Impl",
            state: "open",
            body: 'Work\n\n<!-- backchat:meta:v1\n{"version":1,"isolation":"mabox"}\n-->',
            labels: [{ name: "rust" }],
          },
        ]);
      }
      if (joined === "api repos/openma-ai/backchat/issues/1") {
        return JSON.stringify({ id: 9001, body: "Spec body" });
      }
      if (joined === "api repos/openma-ai/backchat/issues/2") {
        return JSON.stringify({ id: 9002, body: "Impl body" });
      }
      return "{}";
    };

    try {
      const backend = makeGitHubIssueGraphBackend({
        repoCwd: tempDir,
        ownerRepo: "openma-ai/backchat",
        store,
        runCli,
      });
      const graph = await backend.loadGraph({ projectId: "p-gh" });
      assert.equal(graph.backend, "github");
      assert.deepEqual(graph.edges, [{ fromKey: "#1", toKey: "#2" }]);
      assert.equal(graph.issues.find((i) => i.key === "#2")?.meta?.isolation, "mabox");

      await backend.addBlockEdge({ projectId: "p-gh", fromKey: "#1", toKey: "#2" });
      assert.isTrue(
        cliCalls.some(
          (call) =>
            call.includes("POST") &&
            call.includes("repos/openma-ai/backchat/issues/2/dependencies/blocked_by") &&
            call.includes("issue_id=9001"),
        ),
      );

      await backend.updateIssueMeta({
        projectId: "p-gh",
        issueKey: "#2",
        meta: { version: 1, route: { providerInstanceId: "codex" }, isolation: "mabox" },
      });
      assert.isTrue(
        cliCalls.some(
          (call) =>
            call.includes("PATCH") &&
            call.includes("repos/openma-ai/backchat/issues/2") &&
            call.some((arg) => arg.includes("backchat:meta:v1")),
        ),
      );
    } finally {
      store.close();
      NodeFS.rmSync(tempDir, { recursive: true, force: true });
    }
  });

  it("reads and writes native GitLab issue links + Linear attachment metadata and auto-detects priority", async () => {
    const tempDir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "backchat-coord-multi-"));
    const store = new CoordinatorStore(NodePath.join(tempDir, "coordinator-dag.sqlite"));
    const glabCalls: Array<ReadonlyArray<string>> = [];
    const runGlab: CliRunner = async (command, args) => {
      glabCalls.push([command, ...args]);
      const joined = args.join(" ");
      if (joined.includes("milestones")) return "[]";
      if (joined.includes("/issues/2/links")) {
        return JSON.stringify([{ iid: 1, link_type: "is_blocked_by" }]);
      }
      if (joined.includes("/issues?per_page=100")) {
        return JSON.stringify([
          { iid: 1, title: "Base", state: "opened", description: "", labels: [] },
          { iid: 2, title: "Child", state: "opened", description: "", labels: ["rust"] },
        ]);
      }
      return "{}";
    };

    try {
      const gitlab = makeGitLabIssueGraphBackend({
        repoCwd: tempDir,
        ownerRepo: "org/app",
        store,
        runCli: runGlab,
      });
      const glGraph = await gitlab.loadGraph({ projectId: "p-gl" });
      assert.equal(glGraph.backend, "gitlab");
      assert.deepEqual(glGraph.edges, [{ fromKey: "#1", toKey: "#2" }]);
      await gitlab.addBlockEdge({ projectId: "p-gl", fromKey: "#1", toKey: "#2" });
      assert.isTrue(glabCalls.some((c) => c.includes("link_type=blocks")));

      const linearMutations: Array<string> = [];
      const linear = makeLinearIssueGraphBackend({
        teamKey: "ENG",
        store,
        graphql: async (query) => {
          if (query.includes("mutation")) {
            linearMutations.push(query);
            return { attachmentCreate: { success: true }, issueRelationCreate: { success: true } };
          }
          return {
            issues: {
              nodes: [
                {
                  id: "lin-1",
                  identifier: "ENG-1",
                  title: "Contract",
                  description: "",
                  priority: 1,
                  url: "https://linear.app/team/issue/ENG-1",
                  state: { type: "completed" },
                  labels: { nodes: [{ name: "spec" }] },
                  projectMilestone: { id: "ms-1", name: "M1" },
                  relations: { nodes: [{ type: "blocks", relatedIssue: { identifier: "ENG-2" } }] },
                  attachments: { nodes: [] },
                },
                {
                  id: "lin-2",
                  identifier: "ENG-2",
                  title: "Worker",
                  description: "",
                  priority: 2,
                  url: "https://linear.app/team/issue/ENG-2",
                  state: { type: "unstarted" },
                  labels: { nodes: [{ name: "backend" }] },
                  projectMilestone: { id: "ms-1", name: "M1" },
                  relations: { nodes: [] },
                  attachments: {
                    nodes: [
                      {
                        title: "Backchat Coordinator Metadata",
                        metadata: {
                          version: 1,
                          isolation: "mabox",
                          route: { providerInstanceId: "codex" },
                        },
                      },
                    ],
                  },
                },
              ],
            },
          };
        },
      });
      const linGraph = await linear.loadGraph({ projectId: "p-lin" });
      assert.equal(linGraph.backend, "linear");
      assert.deepEqual(linGraph.edges, [{ fromKey: "ENG-1", toKey: "ENG-2" }]);
      assert.equal(linGraph.issues.find((i) => i.key === "ENG-2")?.meta?.isolation, "mabox");
      await linear.updateIssueMeta({
        projectId: "p-lin",
        issueKey: "ENG-2",
        meta: { version: 1, isolation: "mabox" },
      });
      assert.isTrue(linearMutations.some((m) => m.includes("attachmentCreate")));

      // Auto-detection falls back to Local SQLite when git remote / CLIs are unavailable.
      const fallback = await resolveProjectIssueGraphBackend({
        repoCwd: tempDir,
        store,
        runCli: async () => {
          throw new Error("not a git repo");
        },
      });
      assert.equal(fallback.kind, "local");
    } finally {
      store.close();
      NodeFS.rmSync(tempDir, { recursive: true, force: true });
    }
  });
});
