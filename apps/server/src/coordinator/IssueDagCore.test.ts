import { assert, describe, it } from "@effect/vitest";

import {
  computeMilestoneDagPlan,
  detectDependencyCycle,
  parseBackchatIssueMeta,
  planFrontierDispatch,
  resolveIssueRoute,
  upsertBackchatIssueMeta,
  type CoordinatorBlockEdge,
  type CoordinatorIssueNode,
  type CoordinatorRoutingRule,
} from "./IssueDagCore.ts";

describe("IssueDagCore", () => {
  it("losslessly parses and upserts <!-- backchat:meta:v1 --> blocks in issue markdown", () => {
    const original = "## Context\nImplement OAuth flow.\n";
    const meta = {
      version: 1 as const,
      phase: "implement" as const,
      isolation: "mabox" as const,
      branchFromDep: "#10",
      route: { providerInstanceId: "codex", model: "gpt-5.4" },
      verifyCmd: "pnpm test",
    };

    const withMeta = upsertBackchatIssueMeta(original, meta);
    assert.include(withMeta, "## Context\nImplement OAuth flow.");
    assert.deepEqual(parseBackchatIssueMeta(withMeta), meta);

    // Updating metadata replaces the existing block without duplicating it.
    const updated = upsertBackchatIssueMeta(withMeta, { ...meta, isolation: "worktree" });
    assert.equal(updated.match(/backchat:meta:v1/gu)?.length, 1);
    assert.equal(parseBackchatIssueMeta(updated)?.isolation, "worktree");
  });

  it("computes topological order, critical path, ready frontier, and failure propagation", () => {
    const nodes: ReadonlyArray<CoordinatorIssueNode> = [
      { key: "#1", title: "Define API Spec", state: "done", labels: ["spec"] },
      { key: "#2", title: "Implement Backend", state: "open", labels: ["rust"] },
      { key: "#3", title: "Implement UI", state: "open", labels: ["frontend"] },
      { key: "#4", title: "E2E Integration", state: "open", labels: ["test"] },
      { key: "#5", title: "Docs Update", state: "open", labels: ["docs"] },
    ];
    const edges: ReadonlyArray<CoordinatorBlockEdge> = [
      { fromKey: "#1", toKey: "#2" },
      { fromKey: "#1", toKey: "#3" },
      { fromKey: "#2", toKey: "#4" },
      { fromKey: "#3", toKey: "#4" },
    ];

    const plan = computeMilestoneDagPlan(nodes, edges);
    assert.equal(plan.hasCycle, false);
    assert.deepEqual(plan.criticalPath, ["#2", "#4"]);
    // Ready frontier prioritizes critical-path issues (#2, #3 depth=2) ahead of standalone (#5 depth=1).
    assert.deepEqual(
      plan.readyFrontier.map((entry) => entry.node.key),
      ["#2", "#3", "#5"],
    );
    assert.equal(plan.counts.ready, 3);
    assert.equal(plan.counts.blocked, 1);
    assert.equal(plan.counts.done, 1);

    // Upstream failure propagates to downstream #4 as blocked_by_failure.
    const withFailure = computeMilestoneDagPlan(
      nodes.map((node) => (node.key === "#2" ? { ...node, state: "failed" as const } : node)),
      edges,
    );
    const e2e = withFailure.issues.find((entry) => entry.node.key === "#4");
    assert.equal(e2e?.lane, "blocked_by_failure");
  });

  it("detects dependency cycles cleanly", () => {
    const cycle = detectDependencyCycle(
      ["#1", "#2", "#3"],
      [
        { fromKey: "#1", toKey: "#2" },
        { fromKey: "#2", toKey: "#3" },
        { fromKey: "#3", toKey: "#1" },
      ],
    );
    assert.deepEqual(cycle, ["#1", "#2", "#3", "#1"]);
  });

  it("routes issues deterministically, fails closed when unavailable, and promotes Mabox for parallel frontiers", () => {
    const nodes: ReadonlyArray<CoordinatorIssueNode> = [
      { key: "#10", title: "Rust Engine", state: "open", labels: ["rust"], paths: ["crates/core"] },
      { key: "#11", title: "UI Panel", state: "open", labels: ["frontend"] },
      {
        key: "#12",
        title: "Docs",
        state: "open",
        labels: ["docs"],
        meta: { version: 1, route: { providerInstanceId: "dsh-acp" } },
      },
    ];
    const plan = computeMilestoneDagPlan(nodes, []);
    const rules: ReadonlyArray<CoordinatorRoutingRule> = [
      {
        id: "rust-codex",
        match: { labels: ["rust"] },
        target: { providerInstanceId: "codex", model: "gpt-5.4" },
      },
      {
        id: "ui-claude",
        match: { labels: ["frontend"] },
        target: { providerInstanceId: "claude", model: "claude-opus-4-6" },
        fallbackTarget: { providerInstanceId: "antigravity", model: "gemini-4-carbon" },
      },
    ];

    const availableProviders = new Set(["codex", "antigravity"]);

    const rustRoute = resolveIssueRoute({
      issue: plan.issues.find((e) => e.node.key === "#10")!,
      rules,
      defaultTarget: { providerInstanceId: "codex" },
      availableProviders,
    });
    assert.equal(rustRoute.status, "ready");
    assert.equal(rustRoute.target.providerInstanceId, "codex");

    // Claude unavailable -> uses explicit fallbackTarget (antigravity)
    const uiRoute = resolveIssueRoute({
      issue: plan.issues.find((e) => e.node.key === "#11")!,
      rules,
      defaultTarget: { providerInstanceId: "codex" },
      availableProviders,
    });
    assert.equal(uiRoute.status, "fallback");
    assert.equal(uiRoute.target.providerInstanceId, "antigravity");

    // dsh-acp unavailable with no fallback -> fails closed (unavailable)
    const docsRoute = resolveIssueRoute({
      issue: plan.issues.find((e) => e.node.key === "#12")!,
      rules,
      defaultTarget: { providerInstanceId: "codex" },
      availableProviders,
    });
    assert.equal(docsRoute.status, "unavailable");

    // When Mabox is available, parallel dispatch defaults to Mabox microVM isolation.
    const withMabox = planFrontierDispatch({
      plan,
      maxConcurrency: 2,
      rules,
      defaultTarget: { providerInstanceId: "codex" },
      availableProviders,
      maboxAvailable: true,
    });
    assert.equal(withMabox.items.length, 2);
    assert.equal(withMabox.items[0]?.isolation, "mabox");
    assert.equal(withMabox.recommendMabox, false);

    // When Mabox is absent and >= 2 parallel issues are ready, emit recommendation nudge.
    const withoutMabox = planFrontierDispatch({
      plan,
      maxConcurrency: 2,
      rules,
      defaultTarget: { providerInstanceId: "codex" },
      availableProviders,
      maboxAvailable: false,
    });
    assert.equal(withoutMabox.items[0]?.isolation, "worktree");
    assert.equal(withoutMabox.recommendMabox, true);
    assert.isNotNull(withoutMabox.maboxRecommendationReason);
  });
});
