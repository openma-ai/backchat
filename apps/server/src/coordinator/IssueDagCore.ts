import * as Option from "effect/Option";
import * as Schema from "effect/Schema";

const BACKCHAT_META_MARKER_START = "<!-- backchat:meta:v1";
const BACKCHAT_META_MARKER_END = "-->";

export const CoordinatorIssuePhase = Schema.Literals([
  "spec",
  "implement",
  "review",
  "test",
  "fix-ci",
]);
export type CoordinatorIssuePhase = typeof CoordinatorIssuePhase.Type;

export const CoordinatorIsolationMode = Schema.Literals(["mabox", "worktree"]);
export type CoordinatorIsolationMode = typeof CoordinatorIsolationMode.Type;

export const CoordinatorRouteTarget = Schema.Struct({
  providerInstanceId: Schema.String,
  model: Schema.optionalKey(Schema.String),
  options: Schema.optionalKey(
    Schema.Record(Schema.String, Schema.Union([Schema.String, Schema.Boolean, Schema.Number])),
  ),
});
export type CoordinatorRouteTarget = typeof CoordinatorRouteTarget.Type;

/**
 * Portable structured metadata stored inside GitHub/GitLab issue bodies (`<!-- backchat:meta:v1 ... -->`),
 * Linear Attachment `metadata`, or Local SQLite fallback.
 */
export const BackchatIssueMetaV1 = Schema.Struct({
  version: Schema.Literal(1),
  phase: Schema.optionalKey(CoordinatorIssuePhase),
  route: Schema.optionalKey(CoordinatorRouteTarget),
  branchFromDep: Schema.optionalKey(Schema.String),
  isolation: Schema.optionalKey(CoordinatorIsolationMode),
  verifyCmd: Schema.optionalKey(Schema.String),
  blocks: Schema.optionalKey(Schema.Array(Schema.String)),
});
export type BackchatIssueMetaV1 = typeof BackchatIssueMetaV1.Type;

const decodeBackchatMetaJson = Schema.decodeUnknownOption(
  Schema.fromJsonString(BackchatIssueMetaV1),
);
const encodeBackchatMetaJson = Schema.encodeSync(Schema.fromJsonString(BackchatIssueMetaV1));

const BACKCHAT_META_BLOCK_RE = /<!--\s*backchat:meta:v1\s*\n?([\s\S]*?)\n?\s*-->/u;

export function parseBackchatIssueMeta(
  body: string | null | undefined,
): BackchatIssueMetaV1 | null {
  if (!body) return null;
  const match = BACKCHAT_META_BLOCK_RE.exec(body);
  if (!match?.[1]) return null;
  const decoded = decodeBackchatMetaJson(match[1].trim());
  return Option.isSome(decoded) ? decoded.value : null;
}

/** Losslessly inserts or replaces the hidden `<!-- backchat:meta:v1 ... -->` block in markdown body. */
export function upsertBackchatIssueMeta(
  body: string | null | undefined,
  meta: BackchatIssueMetaV1,
): string {
  const formattedJson = JSON.stringify(JSON.parse(encodeBackchatMetaJson(meta)), null, 2);
  const block = `${BACKCHAT_META_MARKER_START}\n${formattedJson}\n${BACKCHAT_META_MARKER_END}`;
  const current = body ?? "";
  if (BACKCHAT_META_BLOCK_RE.test(current)) {
    return current.replace(BACKCHAT_META_BLOCK_RE, block);
  }
  const trimmedEnd = current.trimEnd();
  return trimmedEnd.length === 0 ? `${block}\n` : `${trimmedEnd}\n\n${block}\n`;
}

export type CoordinatorIssueRawState = "open" | "in_progress" | "in_review" | "done" | "failed";

export interface CoordinatorNativeIssueRef {
  readonly tracker: string;
  readonly host: string;
  readonly scope: string;
  readonly key: string;
}

export interface CoordinatorLinkedThreadSummary {
  readonly threadId: string;
  readonly title: string;
  readonly status: "running" | "needs_approval" | "needs_input" | "completed" | "failed" | "idle";
}

export interface CoordinatorLinkedPullRequestSummary {
  readonly number: number;
  readonly repository: string;
  readonly host: string;
  readonly url: string;
  readonly state: "open" | "closed" | "merged" | null;
  readonly isDraft: boolean;
}

export interface CoordinatorIssueNode {
  readonly key: string;
  readonly title: string;
  readonly state: CoordinatorIssueRawState;
  readonly labels: ReadonlyArray<string>;
  readonly paths?: ReadonlyArray<string>;
  readonly priority?: number;
  readonly url?: string | null;
  readonly milestone?: string | null;
  readonly threadId?: string | null;
  readonly prNumber?: number | null;
  readonly meta?: BackchatIssueMetaV1 | null;
  /** Native T3 Code issue identity when backed by IssueService. */
  readonly issueRef?: CoordinatorNativeIssueRef | null;
  /** Native T3 Code threads linked to this issue via `shell.issues`. */
  readonly linkedThreads?: ReadonlyArray<CoordinatorLinkedThreadSummary>;
  /** Native T3 Code PRs/MRs attached to threads linked to this issue. */
  readonly linkedPullRequests?: ReadonlyArray<CoordinatorLinkedPullRequestSummary>;
}

/** Single dependency primitive: `fromKey` hard-blocks `toKey` (`toKey` cannot start until `fromKey` is `done`). */
export interface CoordinatorBlockEdge {
  readonly fromKey: string;
  readonly toKey: string;
}

export type CoordinatorEffectiveLane =
  | "done"
  | "in_review"
  | "running"
  | "ready"
  | "blocked"
  | "blocked_by_failure"
  | "failed";

export interface CoordinatorPlannedIssue {
  readonly node: CoordinatorIssueNode;
  readonly lane: CoordinatorEffectiveLane;
  readonly blockedBy: ReadonlyArray<string>;
  readonly blocks: ReadonlyArray<string>;
  readonly criticalPathDepth: number;
  readonly onCriticalPath: boolean;
}

export interface MilestoneDagPlan {
  readonly hasCycle: boolean;
  readonly cyclePath: ReadonlyArray<string>;
  readonly topologicalOrder: ReadonlyArray<string>;
  readonly criticalPath: ReadonlyArray<string>;
  readonly issues: ReadonlyArray<CoordinatorPlannedIssue>;
  readonly readyFrontier: ReadonlyArray<CoordinatorPlannedIssue>;
  readonly counts: {
    readonly total: number;
    readonly done: number;
    readonly inReview: number;
    readonly running: number;
    readonly ready: number;
    readonly blocked: number;
    readonly failed: number;
    readonly blockedByFailure: number;
  };
}

/** Returns a cycle path (e.g. `["#1", "#2", "#1"]`) if `edges` contain a directed cycle, else `null`. */
export function detectDependencyCycle(
  nodeKeys: ReadonlyArray<string>,
  edges: ReadonlyArray<CoordinatorBlockEdge>,
): ReadonlyArray<string> | null {
  const adj = new Map<string, Array<string>>();
  for (const key of nodeKeys) adj.set(key, []);
  for (const edge of edges) {
    if (!adj.has(edge.fromKey)) adj.set(edge.fromKey, []);
    if (!adj.has(edge.toKey)) adj.set(edge.toKey, []);
    adj.get(edge.fromKey)!.push(edge.toKey);
  }
  for (const list of adj.values()) list.sort();

  const color = new Map<string, 0 | 1 | 2>();
  const stack: Array<string> = [];

  const dfs = (u: string): ReadonlyArray<string> | null => {
    color.set(u, 1);
    stack.push(u);
    for (const v of adj.get(u) ?? []) {
      const state = color.get(v) ?? 0;
      if (state === 1) {
        const idx = stack.indexOf(v);
        return [...stack.slice(idx), v];
      }
      if (state === 0) {
        const found = dfs(v);
        if (found !== null) return found;
      }
    }
    stack.pop();
    color.set(u, 2);
    return null;
  };

  for (const key of [...adj.keys()].toSorted()) {
    if ((color.get(key) ?? 0) === 0) {
      const found = dfs(key);
      if (found !== null) return found;
    }
  }
  return null;
}

export function computeMilestoneDagPlan(
  nodes: ReadonlyArray<CoordinatorIssueNode>,
  rawEdges: ReadonlyArray<CoordinatorBlockEdge>,
): MilestoneDagPlan {
  const byKey = new Map<string, CoordinatorIssueNode>();
  for (const node of nodes) byKey.set(node.key, node);

  const uniqueEdges: Array<CoordinatorBlockEdge> = [];
  const seenEdge = new Set<string>();
  const addEdge = (fromKey: string, toKey: string) => {
    if (!byKey.has(fromKey) || !byKey.has(toKey)) return;
    const edgeId = `${fromKey}->${toKey}`;
    if (seenEdge.has(edgeId)) return;
    seenEdge.add(edgeId);
    uniqueEdges.push({ fromKey, toKey });
  };

  for (const edge of rawEdges) addEdge(edge.fromKey, edge.toKey);
  // Also absorb any mirrored `meta.blocks` declarations from issue metadata.
  for (const node of nodes) {
    for (const targetKey of node.meta?.blocks ?? []) {
      addEdge(node.key, targetKey);
    }
  }

  const keys = [...byKey.keys()].toSorted();
  const outgoing = new Map<string, Array<string>>();
  const incoming = new Map<string, Array<string>>();
  const inDegree = new Map<string, number>();
  for (const key of keys) {
    outgoing.set(key, []);
    incoming.set(key, []);
    inDegree.set(key, 0);
  }
  for (const edge of uniqueEdges) {
    outgoing.get(edge.fromKey)!.push(edge.toKey);
    incoming.get(edge.toKey)!.push(edge.fromKey);
    inDegree.set(edge.toKey, (inDegree.get(edge.toKey) ?? 0) + 1);
  }

  // Kahn's topological sort with deterministic ordering.
  const queue = keys.filter((key) => (inDegree.get(key) ?? 0) === 0);
  const topologicalOrder: Array<string> = [];
  while (queue.length > 0) {
    const current = queue.shift()!;
    topologicalOrder.push(current);
    for (const next of (outgoing.get(current) ?? []).toSorted()) {
      const nextDeg = (inDegree.get(next) ?? 1) - 1;
      inDegree.set(next, nextDeg);
      if (nextDeg === 0) {
        queue.push(next);
        queue.sort();
      }
    }
  }

  const hasCycle = topologicalOrder.length !== keys.length;
  const cyclePath = hasCycle ? (detectDependencyCycle(keys, uniqueEdges) ?? []) : [];

  // Longest remaining unfinished chain depth per node (reverse topological order).
  const depth = new Map<string, number>();
  const nextCritical = new Map<string, string | null>();
  for (let i = topologicalOrder.length - 1; i >= 0; i -= 1) {
    const key = topologicalOrder[i]!;
    const node = byKey.get(key)!;
    if (node.state === "done") {
      depth.set(key, 0);
      nextCritical.set(key, null);
      continue;
    }
    let bestChildDepth = 0;
    let bestChild: string | null = null;
    for (const child of outgoing.get(key) ?? []) {
      const d = depth.get(child) ?? 0;
      if (d > bestChildDepth || (d === bestChildDepth && bestChild !== null && child < bestChild)) {
        bestChildDepth = d;
        bestChild = child;
      }
    }
    depth.set(key, 1 + bestChildDepth);
    nextCritical.set(key, bestChild);
  }

  // Trace the global critical path across remaining unfinished nodes.
  let criticalStart: string | null = null;
  let maxDepth = 0;
  for (const key of topologicalOrder) {
    const d = depth.get(key) ?? 0;
    if (d > maxDepth) {
      maxDepth = d;
      criticalStart = key;
    }
  }
  const criticalPath: Array<string> = [];
  let cursor = criticalStart;
  while (cursor !== null && !criticalPath.includes(cursor)) {
    criticalPath.push(cursor);
    cursor = nextCritical.get(cursor) ?? null;
  }
  const criticalSet = new Set(criticalPath);

  // Propagate upstream failure transitively.
  const failedOrDownstream = new Set<string>();
  for (const key of topologicalOrder) {
    const node = byKey.get(key)!;
    if (
      node.state === "failed" ||
      (incoming.get(key) ?? []).some((dep) => failedOrDownstream.has(dep))
    ) {
      failedOrDownstream.add(key);
    }
  }

  const orderedKeys = hasCycle ? keys : topologicalOrder;
  const counts = {
    total: orderedKeys.length,
    done: 0,
    inReview: 0,
    running: 0,
    ready: 0,
    blocked: 0,
    failed: 0,
    blockedByFailure: 0,
  };

  const planned: Array<CoordinatorPlannedIssue> = [];
  for (const key of orderedKeys) {
    const node = byKey.get(key)!;
    const deps = incoming.get(key) ?? [];
    const unfinishedDeps = deps.filter((dep) => byKey.get(dep)?.state !== "done");
    let lane: CoordinatorEffectiveLane;
    if (node.state === "done") {
      lane = "done";
      counts.done += 1;
    } else if (node.state === "failed") {
      lane = "failed";
      counts.failed += 1;
    } else if (node.state === "in_review") {
      lane = "in_review";
      counts.inReview += 1;
    } else if (node.state === "in_progress") {
      lane = "running";
      counts.running += 1;
    } else if (deps.some((dep) => failedOrDownstream.has(dep))) {
      lane = "blocked_by_failure";
      counts.blockedByFailure += 1;
    } else if (unfinishedDeps.length > 0 || hasCycle) {
      lane = "blocked";
      counts.blocked += 1;
    } else {
      lane = "ready";
      counts.ready += 1;
    }

    planned.push({
      node,
      lane,
      blockedBy: deps,
      blocks: outgoing.get(key) ?? [],
      criticalPathDepth: depth.get(key) ?? 0,
      onCriticalPath: criticalSet.has(key),
    });
  }

  const readyFrontier = planned
    .filter((entry) => entry.lane === "ready")
    .toSorted(
      (left, right) =>
        right.criticalPathDepth - left.criticalPathDepth ||
        (left.node.priority ?? 999) - (right.node.priority ?? 999) ||
        left.node.key.localeCompare(right.node.key),
    );

  return {
    hasCycle,
    cyclePath,
    topologicalOrder,
    criticalPath,
    issues: planned,
    readyFrontier,
    counts,
  };
}

export const CoordinatorRoutingRule = Schema.Struct({
  id: Schema.String,
  name: Schema.optionalKey(Schema.String),
  match: Schema.Struct({
    labels: Schema.optionalKey(Schema.Array(Schema.String)),
    phase: Schema.optionalKey(CoordinatorIssuePhase),
    paths: Schema.optionalKey(Schema.Array(Schema.String)),
    criticalPathOnly: Schema.optionalKey(Schema.Boolean),
  }),
  target: CoordinatorRouteTarget,
  fallbackTarget: Schema.optionalKey(CoordinatorRouteTarget),
});
export type CoordinatorRoutingRule = typeof CoordinatorRoutingRule.Type;

export interface ResolvedIssueRoute {
  readonly status: "ready" | "fallback" | "unavailable";
  readonly target: CoordinatorRouteTarget;
  readonly source: "issue-meta" | "issue-label" | "rule" | "default";
  readonly ruleId?: string;
  readonly reason?: string;
}

function globPrefixMatches(pattern: string, candidatePath: string): boolean {
  const normalizedPattern = pattern.replace(/\/\*+$/u, "").replace(/^\/+/u, "");
  const normalizedPath = candidatePath.replace(/^\/+/u, "");
  if (normalizedPattern.length === 0) return true;
  return normalizedPath === normalizedPattern || normalizedPath.startsWith(`${normalizedPattern}/`);
}

function ruleMatchesIssue(rule: CoordinatorRoutingRule, issue: CoordinatorPlannedIssue): boolean {
  const { match } = rule;
  if (match.criticalPathOnly === true && !issue.onCriticalPath) return false;
  if (match.phase !== undefined && issue.node.meta?.phase !== match.phase) return false;
  if (match.labels !== undefined && match.labels.length > 0) {
    const issueLabels = new Set(issue.node.labels.map((label) => label.toLowerCase()));
    const anyLabelMatched = match.labels.some((label) => issueLabels.has(label.toLowerCase()));
    if (!anyLabelMatched) return false;
  }
  if (match.paths !== undefined && match.paths.length > 0) {
    const issuePaths = issue.node.paths ?? [];
    if (issuePaths.length === 0) return false;
    const anyPathMatched = match.paths.some((pattern) =>
      issuePaths.some((candidate) => globPrefixMatches(pattern, candidate)),
    );
    if (!anyPathMatched) return false;
  }
  return true;
}

/** Fail-closed route resolution: `issue.meta.route` > `route:` label > first matching rule > default. */
export function resolveIssueRoute(input: {
  readonly issue: CoordinatorPlannedIssue;
  readonly rules: ReadonlyArray<CoordinatorRoutingRule>;
  readonly defaultTarget: CoordinatorRouteTarget;
  readonly availableProviders: ReadonlySet<string>;
}): ResolvedIssueRoute {
  const verify = (
    target: CoordinatorRouteTarget,
    source: ResolvedIssueRoute["source"],
    ruleId?: string,
    fallbackTarget?: CoordinatorRouteTarget,
  ): ResolvedIssueRoute => {
    if (input.availableProviders.has(target.providerInstanceId)) {
      return {
        status: "ready",
        target,
        source,
        ...(ruleId !== undefined ? { ruleId } : {}),
      };
    }
    if (
      fallbackTarget !== undefined &&
      input.availableProviders.has(fallbackTarget.providerInstanceId)
    ) {
      return {
        status: "fallback",
        target: fallbackTarget,
        source,
        ...(ruleId !== undefined ? { ruleId } : {}),
        reason: `Primary provider '${target.providerInstanceId}' is unavailable; using configured fallback '${fallbackTarget.providerInstanceId}'.`,
      };
    }
    return {
      status: "unavailable",
      target,
      source,
      ...(ruleId !== undefined ? { ruleId } : {}),
      reason: `Matched provider '${target.providerInstanceId}' is not installed or authenticated.`,
    };
  };

  if (input.issue.node.meta?.route !== undefined) {
    return verify(input.issue.node.meta.route, "issue-meta");
  }

  const routeLabel = input.issue.node.labels.find((label) =>
    /^(?:bc::)?route[:/]/iu.test(label.trim()),
  );
  if (routeLabel !== undefined) {
    const providerInstanceId = routeLabel.trim().replace(/^(?:bc::)?route[:/]/iu, "");
    if (providerInstanceId.length > 0) {
      return verify({ providerInstanceId }, "issue-label");
    }
  }

  for (const rule of input.rules) {
    if (ruleMatchesIssue(rule, input.issue)) {
      return verify(rule.target, "rule", rule.id, rule.fallbackTarget);
    }
  }

  return verify(input.defaultTarget, "default");
}

export interface FrontierDispatchItem {
  readonly issue: CoordinatorPlannedIssue;
  readonly route: ResolvedIssueRoute;
  readonly isolation: CoordinatorIsolationMode;
  readonly branchFromDep: string | null;
}

export interface FrontierDispatchPlan {
  readonly items: ReadonlyArray<FrontierDispatchItem>;
  readonly availableSlots: number;
  readonly maboxAvailable: boolean;
  readonly recommendMabox: boolean;
  readonly maboxRecommendationReason: string | null;
}

/**
 * Selects the highest-throughput Ready Frontier batch up to `maxConcurrency` and defaults to
 * Mabox microVM isolation whenever available (or emits a clear recommendation nudge when parallel
 * throughput would benefit from Mabox).
 */
export function planFrontierDispatch(input: {
  readonly plan: MilestoneDagPlan;
  readonly maxConcurrency: number;
  readonly rules: ReadonlyArray<CoordinatorRoutingRule>;
  readonly defaultTarget: CoordinatorRouteTarget;
  readonly availableProviders: ReadonlySet<string>;
  readonly maboxAvailable: boolean;
}): FrontierDispatchPlan {
  const availableSlots = Math.max(0, input.maxConcurrency - input.plan.counts.running);
  const selected = input.plan.readyFrontier.slice(0, availableSlots);

  const items: Array<FrontierDispatchItem> = selected.map((issue) => {
    const route = resolveIssueRoute({
      issue,
      rules: input.rules,
      defaultTarget: input.defaultTarget,
      availableProviders: input.availableProviders,
    });
    const explicitIsolation = issue.node.meta?.isolation;
    const isolation: CoordinatorIsolationMode =
      explicitIsolation ?? (input.maboxAvailable ? "mabox" : "worktree");
    return {
      issue,
      route,
      isolation,
      branchFromDep: issue.node.meta?.branchFromDep ?? null,
    };
  });

  const parallelWorkCount = input.plan.counts.running + input.plan.readyFrontier.length;
  const recommendMabox = !input.maboxAvailable && parallelWorkCount >= 2;
  const maboxRecommendationReason = recommendMabox
    ? `${parallelWorkCount} issues can run in parallel. Enable Mabox microVMs for zero port collisions, instant CoW forks, and safe unattended throughput.`
    : null;

  return {
    items,
    availableSlots,
    maboxAvailable: input.maboxAvailable,
    recommendMabox,
    maboxRecommendationReason,
  };
}
