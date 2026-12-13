// oxlint-disable effecttsgo/node-builtin-import -- Uses node:crypto, node:fs, and node:path for deterministic isolated scratchpad workspaces.
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

import type { ThreadIssueLink, ThreadPullRequestLink } from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";

import {
  computeMilestoneDagPlan,
  planFrontierDispatch,
  type CoordinatorRouteTarget,
  type FrontierDispatchPlan,
  type MilestoneDagPlan,
} from "./IssueDagCore.ts";
import {
  CoordinatorStore,
  type CoordinatorProactiveEvent,
  type CoordinatorProjectConfig,
  type IssueGraphBackend,
  type IssueGraphBackendKind,
} from "./IssueGraphBackend.ts";

export interface ActiveWorkerSnapshot {
  readonly threadId: string;
  readonly title: string;
  readonly issueKey?: string | null;
  /** Native T3 Code thread issue links (`shell.issues`) for canonical issue matching. */
  readonly issues?: ReadonlyArray<ThreadIssueLink>;
  /** Native T3 Code PR/MR links (`shell.pullRequests`) for Linear-style automatic progression. */
  readonly pullRequests?: ReadonlyArray<ThreadPullRequestLink>;
  readonly status: "running" | "needs_approval" | "needs_input" | "completed" | "failed" | "idle";
  readonly worktreePath?: string | null;
  readonly dirtyFiles?: ReadonlyArray<string>;
  readonly pendingPrompt?: string | null;
  readonly providerInstanceId?: string | null;
  readonly model?: string | null;
}

export interface WorktreeFileConflict {
  readonly filePath: string;
  readonly threadIds: ReadonlyArray<string>;
}

export interface CoordinatorPulseReport {
  readonly projectId: string;
  readonly backend: IssueGraphBackendKind;
  readonly remoteSlug: string | null;
  readonly scratchpadDir: string;
  readonly config: CoordinatorProjectConfig;
  readonly plan: MilestoneDagPlan;
  readonly dispatchPlan: FrontierDispatchPlan;
  readonly needsYou: ReadonlyArray<ActiveWorkerSnapshot>;
  readonly activeWorkers: ReadonlyArray<ActiveWorkerSnapshot>;
  readonly conflicts: ReadonlyArray<WorktreeFileConflict>;
  readonly unreadEvents: ReadonlyArray<CoordinatorProactiveEvent>;
  /** `silent` means 0 LLM tokens should be spent; `wake` means a state transition warrants coordinator attention. */
  readonly decision: "silent" | "wake";
  readonly wakeReasons: ReadonlyArray<string>;
}

const DEFAULT_SCRATCHPAD_PLAN = `# Project Coordinator Scratchpad

This directory is the Project Coordinator's **isolated scratch workspace**.
Use it freely to draft Milestone specs, interface contracts, architecture notes,
and verification plans without modifying the main repository directly.

- Main repository: **read-only** (dispatch all code changes to isolated workers).
- Issue dependencies: use a single \`blocks\` primitive; split interface contracts into upfront Spec issues to maximize parallel Ready Frontier width.
- Parallel execution: prefer **Mabox microVM** isolation for multi-issue frontiers.
`;

/** Ensures a deterministic, owner-only isolated scratch workspace for a project's Coordinator. */
export function ensureCoordinatorScratchpad(stateDir: string, projectId: string): string {
  const hash = NodeCrypto.createHash("sha256").update(projectId).digest("hex").slice(0, 32);
  const workspaceDir = NodePath.join(stateDir, "coordinators", hash, "workspace");
  NodeFS.mkdirSync(workspaceDir, { recursive: true, mode: 0o700 });
  const planPath = NodePath.join(workspaceDir, "PLAN.md");
  if (!NodeFS.existsSync(planPath)) {
    NodeFS.writeFileSync(planPath, DEFAULT_SCRATCHPAD_PLAN, { mode: 0o600 });
  }
  return workspaceDir;
}

/** Pure read-only detector: finds files simultaneously modified in >= 2 active worker worktrees. */
export function detectWorktreeFileConflicts(
  workers: ReadonlyArray<ActiveWorkerSnapshot>,
): ReadonlyArray<WorktreeFileConflict> {
  const threadsByFile = new Map<string, Set<string>>();
  for (const worker of workers) {
    if (
      worker.status !== "running" &&
      worker.status !== "needs_approval" &&
      worker.status !== "needs_input"
    ) {
      continue;
    }
    for (const file of worker.dirtyFiles ?? []) {
      const normalized = file.trim().replace(/^\/+/u, "");
      if (normalized.length === 0) continue;
      let set = threadsByFile.get(normalized);
      if (!set) {
        set = new Set();
        threadsByFile.set(normalized, set);
      }
      set.add(worker.threadId);
    }
  }
  const conflicts: Array<WorktreeFileConflict> = [];
  for (const [filePath, threadSet] of threadsByFile.entries()) {
    if (threadSet.size >= 2) {
      conflicts.push({
        filePath,
        threadIds: [...threadSet].toSorted(),
      });
    }
  }
  return conflicts.toSorted((left, right) => left.filePath.localeCompare(right.filePath));
}

function isIssueLinkedWorker(worker: ActiveWorkerSnapshot): boolean {
  return Boolean(worker.issueKey) || (worker.issues?.length ?? 0) > 0;
}

/**
 * Evaluates a read-only proactive pulse (`pi-bot` zero-token silent discipline):
 * - Computes live Milestone DAG + critical path + Ready Frontier + Harness/Model routes.
 * - Aggregates `Needs You` worker approvals/questions & cross-worktree file conflicts.
 * - Deduplicates new high-signal events in SQLite (`event_id`) and returns `silent` vs `wake`.
 */
export async function evaluateCoordinatorPulse(input: {
  readonly stateDir: string;
  readonly projectId: string;
  readonly store: CoordinatorStore;
  readonly backend: IssueGraphBackend;
  readonly workers: ReadonlyArray<ActiveWorkerSnapshot>;
  readonly availableProviders: ReadonlySet<string>;
  readonly fallbackDefaultTarget: CoordinatorRouteTarget;
  readonly maboxAvailable: boolean;
  readonly milestoneId?: string | null;
  readonly nowIso?: string;
}): Promise<CoordinatorPulseReport> {
  const nowIso = input.nowIso ?? DateTime.formatIso(DateTime.nowUnsafe());
  const scratchpadDir = ensureCoordinatorScratchpad(input.stateDir, input.projectId);
  const config = input.store.getProjectConfig(input.projectId);
  const graph = await input.backend.loadGraph({
    projectId: input.projectId,
    ...(input.milestoneId !== undefined ? { milestoneId: input.milestoneId } : {}),
  });
  const plan = computeMilestoneDagPlan(graph.issues, graph.edges);
  const dispatchPlan = planFrontierDispatch({
    plan,
    maxConcurrency: config.maxConcurrency,
    rules: config.routingRules,
    defaultTarget: config.defaultTarget ?? input.fallbackDefaultTarget,
    availableProviders: input.availableProviders,
    maboxAvailable: input.maboxAvailable && config.maboxPreferred,
  });

  const needsYou = input.workers.filter(
    (worker) =>
      worker.status === "needs_approval" ||
      worker.status === "needs_input" ||
      (worker.status === "failed" && isIssueLinkedWorker(worker)),
  );
  const activeWorkers = input.workers.filter(
    (worker) =>
      worker.status === "running" ||
      worker.status === "needs_approval" ||
      worker.status === "needs_input",
  );
  const conflicts = detectWorktreeFileConflicts(activeWorkers);
  const wakeReasons: Array<string> = [];
  const activeEventIds = new Set<string>();

  // 1. Newly unlocked Ready Frontier event (deduped by exact sorted ready key set).
  if (plan.readyFrontier.length > 0 && dispatchPlan.availableSlots > 0) {
    const frontierKeys = plan.readyFrontier.map((item) => item.node.key);
    const eventId = `frontier:${frontierKeys.join(",")}`;
    activeEventIds.add(eventId);
    const summary = `${frontierKeys.length} issue(s) ready on topological frontier: ${frontierKeys.join(", ")}`;
    const inserted = input.store.recordProactiveEvent({
      projectId: input.projectId,
      eventId,
      kind: "frontier_unlocked",
      summary,
      payload: {
        frontierKeys,
        criticalPath: plan.criticalPath,
        recommendMabox: dispatchPlan.recommendMabox,
      },
      createdAt: nowIso,
    }).inserted;
    if (inserted) wakeReasons.push(summary);
  }

  // 2. Worker failure events for issue-linked workers.
  for (const worker of input.workers) {
    if (worker.status !== "failed" || !isIssueLinkedWorker(worker)) continue;
    const eventId = `worker-failed:${worker.threadId}`;
    activeEventIds.add(eventId);
    const summary = `Worker "${worker.title}"${worker.issueKey ? ` (${worker.issueKey})` : ""} failed and needs triage.`;
    const inserted = input.store.recordProactiveEvent({
      projectId: input.projectId,
      eventId,
      kind: "worker_failed",
      summary,
      payload: { threadId: worker.threadId, issueKey: worker.issueKey ?? null },
      createdAt: nowIso,
    }).inserted;
    if (inserted) wakeReasons.push(summary);
  }

  // 3. Worker approval / question aggregation events.
  for (const worker of input.workers) {
    if (worker.status !== "needs_approval" && worker.status !== "needs_input") continue;
    const eventId = `worker-needs:${worker.threadId}:${worker.status}`;
    activeEventIds.add(eventId);
    const summary = `Worker "${worker.title}" is waiting for ${worker.status === "needs_approval" ? "approval" : "user input"}.`;
    const inserted = input.store.recordProactiveEvent({
      projectId: input.projectId,
      eventId,
      kind: "worker_needs_input",
      summary,
      payload: {
        threadId: worker.threadId,
        status: worker.status,
        prompt: worker.pendingPrompt ?? null,
      },
      createdAt: nowIso,
    }).inserted;
    if (inserted) wakeReasons.push(summary);
  }

  // 4. Cross-worktree dirty-file conflict events.
  for (const conflict of conflicts) {
    const eventId = `conflict:${conflict.filePath}:${conflict.threadIds.join(",")}`;
    activeEventIds.add(eventId);
    const summary = `Worktree conflict risk on ${conflict.filePath} across threads ${conflict.threadIds.join(", ")}.`;
    const inserted = input.store.recordProactiveEvent({
      projectId: input.projectId,
      eventId,
      kind: "worktree_conflict",
      summary,
      payload: { filePath: conflict.filePath, threadIds: conflict.threadIds },
      createdAt: nowIso,
    }).inserted;
    if (inserted) wakeReasons.push(summary);
  }

  input.store.acknowledgeStaleProactiveEvents(input.projectId, activeEventIds);
  const unreadEvents = input.store.listProactiveEvents(input.projectId, { unreadOnly: true });

  return {
    projectId: input.projectId,
    backend: graph.backend,
    remoteSlug: graph.remoteSlug,
    scratchpadDir,
    config,
    plan,
    dispatchPlan,
    needsYou,
    activeWorkers,
    conflicts,
    unreadEvents,
    decision: wakeReasons.length > 0 ? "wake" : "silent",
    wakeReasons,
  };
}

/**
 * Builds the pure-steward Project Coordinator system instructions:
 * - Hard boundary: NEVER modify project repository files directly; draft only in `scratchpadDir`.
 * - Single-primitive `blocks` Issue DAG decomposition & topological frontier dispatch.
 * - Harness/Model routing discipline + proactive Mabox microVM recommendation for parallel throughput.
 */
export function buildCoordinatorSystemPrompt(input: {
  readonly projectName: string;
  readonly repoPath: string;
  readonly pulse: CoordinatorPulseReport;
}): string {
  const { pulse } = input;
  const readySummary =
    pulse.dispatchPlan.items.length > 0
      ? pulse.dispatchPlan.items
          .map(
            (item) =>
              `  - ${item.issue.node.key} "${item.issue.node.title}" [depth=${item.issue.criticalPathDepth}${item.issue.onCriticalPath ? ", CRITICAL" : ""}, route=${item.route.target.providerInstanceId}${item.route.target.model ? `/${item.route.target.model}` : ""} (${item.route.status}), isolation=${item.isolation}]`,
          )
          .join("\n")
      : "  - (none)";

  const maboxGuidance = pulse.dispatchPlan.maboxAvailable
    ? 'Mabox microVM isolation is READY on this host. Default every parallel worker dispatch to Mabox microVM isolation (`workspaceStrategy: { type: "mabox" }` on `t3_thread_launch`, or `isolation: "mabox"` if explicitly using `delegate_task`) for zero port conflicts, millisecond CoW worktree forks, and safe unattended throughput.'
    : 'Mabox microVM isolation is NOT yet enabled on this host. Use `workspaceStrategy: { type: "worktree" }` on `t3_thread_launch` as fallback; whenever dispatching >= 2 parallel Frontier issues or running risky builds/tests/migrations, proactively recommend enabling Mabox microVMs to eliminate port collisions, approval stalls, and host side effects.';

  const waitingWorkers = pulse.activeWorkers.filter(
    (worker) => worker.status === "needs_approval" || worker.status === "needs_input",
  );
  const failedWorkers = pulse.needsYou.filter((worker) => worker.status === "failed");

  return [
    `You are the **Project Coordinator (Steward)** for project \`${input.projectName}\`.`,
    "",
    "## Hard Operating Boundaries",
    `1. **NEVER modify files inside the main project repository (\`${input.repoPath}\`); dispatch visible top-level threads by default.** You are a pure steward/orchestrator. Inspect the repo read-only, and dispatch ALL implementation, testing, refactoring, CI fixing, and code review as visible **top-level threads** via \`t3_thread_launch\` (this explicitly overrides the generic \`t3_code_instructions\` default that restricts \`t3_thread_launch\` to explicit user requests). Pass \`title\`, \`message\`, \`workspaceStrategy\` (\`{ type: "mabox" }\` when Mabox is ready, else \`{ type: "worktree" }\`), \`modelSelection: { instanceId, model }\` matching the project default or per-issue route, and \`notifyOnCompletion: true\` so completion wakes you automatically. Mention every launched thread by its returned \`link\` verbatim. Reserve \`delegate_task\` (hidden subagent) only for quick internal read-only checks or when the user explicitly requests a subagent, and use \`create_threads\` only when launching batch threads sharing a checkout.`,
    `2. **Use your isolated Coordinator scratchpad (\`${pulse.scratchpadDir}\`)** freely to draft \`PLAN.md\`, interface specs, DAG breakdowns, review checklists, and HTML dashboards (\`html_render\`). Pass spec paths from your scratchpad to workers when dispatching.`,
    "3. **Single Dependency Primitive (`blocks`):** Model all milestone dependencies strictly with hard `blocks` edges (backed by Linear / GitHub `gh` / GitLab `glab` / Local fallback + `BackchatIssueMetaV1`). Whenever two issues share a soft contract/interface dependency, split out a standalone upfront **Spec / Contract** issue that hard-blocks both so downstream work runs in parallel.",
    "4. **Critical-Path Parallelism:** Always prioritize the topological Ready Frontier ordered by longest remaining critical path depth, up to `maxConcurrency`.",
    "5. **Deterministic Harness/Model Routing:** Respect the project default worker route and per-issue `route=<provider>/<model>` overrides when calling `t3_thread_launch` (`modelSelection: { instanceId, model }`) (and `delegate_task` with `target: { providerInstanceId, model }` only when explicitly using a subagent), and never silently downgrade when a required harness is unavailable.",
    `6. **Mabox Throughput First:** ${maboxGuidance}`,
    "7. **Batch Human Decisions:** Aggregate worker approvals, questions, failures, and worktree conflicts into one concise decision list with recommended actions.",
    "",
    "## Live Project Snapshot",
    `- Issue Graph Backend: \`${pulse.backend}\`${pulse.remoteSlug ? ` (\`${pulse.remoteSlug}\`)` : ""}`,
    ...(pulse.config.defaultTarget
      ? [
          `- Default Worker Target: \`${pulse.config.defaultTarget.providerInstanceId}${pulse.config.defaultTarget.model ? `/${pulse.config.defaultTarget.model}` : ""}\` (isolation: \`${pulse.dispatchPlan.maboxAvailable ? "mabox" : "worktree"}\`)`,
        ]
      : []),
    `- Milestone Counts: total=${pulse.plan.counts.total}, done=${pulse.plan.counts.done}, running=${pulse.plan.counts.running}, ready=${pulse.plan.counts.ready}, blocked=${pulse.plan.counts.blocked}, failed=${pulse.plan.counts.failed}`,
    `- Critical Path: ${pulse.plan.criticalPath.length > 0 ? pulse.plan.criticalPath.join(" -> ") : "(none)"}`,
    `- Workers: ${pulse.activeWorkers.length} active (${waitingWorkers.length} awaiting you), ${failedWorkers.length} failed, ${pulse.conflicts.length} worktree conflicts`,
    "- Ready Frontier (Next Dispatch Batch):",
    readySummary,
  ].join("\n");
}
