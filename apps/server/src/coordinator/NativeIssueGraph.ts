import {
  type IssueListEntry,
  type IssueListResult,
  type ProjectId,
  threadIssueKeysEqual,
} from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";

import * as IssueService from "../issue/IssueService.ts";
import type {
  CoordinatorBlockEdge,
  CoordinatorIssueNode,
  CoordinatorIssueRawState,
  CoordinatorLinkedPullRequestSummary,
  CoordinatorLinkedThreadSummary,
  CoordinatorNativeIssueRef,
} from "./IssueDagCore.ts";
import {
  type CoordinatorStore,
  type CreateIssueInput,
  type IssueGraphBackend,
  type IssueGraphBackendKind,
  type IssueGraphSnapshot,
  makeLocalSqliteIssueGraphBackend,
} from "./IssueGraphBackend.ts";
import type { ActiveWorkerSnapshot } from "./ProjectCoordinatorService.ts";

function canonicalizeEdgeKey(
  rawKey: string,
  nodeKeys: ReadonlySet<string>,
  displayKeyByNativeKey: ReadonlyMap<string, string>,
): string {
  const trimmed = rawKey.trim();
  if (nodeKeys.has(trimmed)) return trimmed;
  const fromNative = displayKeyByNativeKey.get(trimmed.toLowerCase());
  if (fromNative) return fromNative;
  if (/^\d+$/u.test(trimmed) && nodeKeys.has(`#${trimmed}`)) {
    return `#${trimmed}`;
  }
  return trimmed;
}

function matchLinkedWorkers(
  issueRef: CoordinatorNativeIssueRef,
  workers: ReadonlyArray<ActiveWorkerSnapshot>,
): ReadonlyArray<ActiveWorkerSnapshot> {
  return workers.filter((worker) =>
    (worker.issues ?? []).some((link) =>
      threadIssueKeysEqual(link, {
        tracker: issueRef.tracker as typeof link.tracker,
        host: issueRef.host,
        scope: issueRef.scope,
        key: issueRef.key,
      }),
    ),
  );
}

function collectLinkedPullRequests(
  linkedWorkers: ReadonlyArray<ActiveWorkerSnapshot>,
): ReadonlyArray<CoordinatorLinkedPullRequestSummary> {
  const byKey = new Map<string, CoordinatorLinkedPullRequestSummary>();
  for (const worker of linkedWorkers) {
    for (const pr of worker.pullRequests ?? []) {
      const dedupeKey = `${pr.host.toLowerCase()}:${pr.repository.toLowerCase()}#${pr.number}`;
      const state = pr.snapshot?.mergedAt ? "merged" : (pr.snapshot?.state ?? null);
      const isDraft = pr.snapshot?.isDraft ?? false;
      const existing = byKey.get(dedupeKey);
      // Prefer richer snapshot states (`merged` > `open` > `closed` > `null`).
      if (!existing || (existing.state !== "merged" && state !== null)) {
        byKey.set(dedupeKey, {
          number: pr.number,
          repository: pr.repository,
          host: pr.host,
          url: pr.url,
          state,
          isDraft,
        });
      }
    }
  }
  return [...byKey.values()];
}

// Linear-style progression from native tracker, thread, and PR/MR state:
// merged PR/MR or closed issue -> done; open non-draft PR/MR -> in_review; draft PR/MR or active thread -> in_progress.
function deriveNativeIssueState(
  entry: IssueListEntry,
  linkedWorkers: ReadonlyArray<ActiveWorkerSnapshot>,
  linkedPullRequests: ReadonlyArray<CoordinatorLinkedPullRequestSummary>,
): CoordinatorIssueRawState {
  if (entry.state.category === "closed") {
    return "done";
  }
  if (linkedPullRequests.some((pr) => pr.state === "merged")) {
    return "done";
  }
  if (linkedPullRequests.some((pr) => pr.state === "open" && !pr.isDraft)) {
    return "in_review";
  }
  if (
    linkedPullRequests.some((pr) => pr.state === "open" && pr.isDraft) ||
    linkedWorkers.some(
      (worker) =>
        worker.status === "running" ||
        worker.status === "needs_approval" ||
        worker.status === "needs_input",
    )
  ) {
    return "in_progress";
  }
  if (linkedWorkers.some((worker) => worker.status === "failed")) {
    return "failed";
  }
  return "open";
}

function buildNativeSnapshot(input: {
  readonly projectId: string;
  readonly listResult: IssueListResult;
  readonly store: CoordinatorStore;
  readonly workers: ReadonlyArray<ActiveWorkerSnapshot>;
}): IssueGraphSnapshot {
  const localMetaByKey = input.store.getLocalIssueMetaMap(input.projectId);
  const displayKeyByNativeKey = new Map<string, string>();
  const issues: Array<CoordinatorIssueNode> = [];

  for (const entry of input.listResult.entries) {
    const issueRef: CoordinatorNativeIssueRef = {
      tracker: entry.tracker,
      host: entry.host,
      scope: entry.scope,
      key: entry.key,
    };
    const key = entry.displayKey;
    displayKeyByNativeKey.set(entry.key.toLowerCase(), key);
    displayKeyByNativeKey.set(key.toLowerCase(), key);

    const matchedWorkers = matchLinkedWorkers(issueRef, input.workers);
    const linkedThreads: ReadonlyArray<CoordinatorLinkedThreadSummary> = matchedWorkers.map(
      (worker) => ({
        threadId: worker.threadId,
        title: worker.title,
        status: worker.status,
      }),
    );
    const linkedPullRequests = collectLinkedPullRequests(matchedWorkers);

    const meta = localMetaByKey.get(key) ?? localMetaByKey.get(entry.key) ?? null;
    issues.push({
      key,
      title: entry.title,
      state: deriveNativeIssueState(entry, matchedWorkers, linkedPullRequests),
      labels: entry.labels.map((label) => label.name),
      url: entry.url,
      threadId: matchedWorkers[0]?.threadId ?? null,
      prNumber: linkedPullRequests[0]?.number ?? null,
      meta,
      issueRef,
      linkedThreads,
      linkedPullRequests,
    });
  }

  const nodeKeySet = new Set(issues.map((issue) => issue.key));
  const rawEdges = input.store.listLocalBlockEdges(input.projectId);
  const dedupedEdges = new Map<string, CoordinatorBlockEdge>();
  for (const edge of rawEdges) {
    const fromKey = canonicalizeEdgeKey(edge.fromKey, nodeKeySet, displayKeyByNativeKey);
    const toKey = canonicalizeEdgeKey(edge.toKey, nodeKeySet, displayKeyByNativeKey);
    if (fromKey === toKey) continue;
    dedupedEdges.set(`${fromKey}->${toKey}`, { fromKey, toKey });
  }

  const primaryTracker =
    input.listResult.entries[0]?.tracker ??
    input.listResult.scopes?.[0]?.tracker ??
    input.listResult.trackers[0]?.tracker ??
    "local";
  const remoteSlug =
    input.listResult.entries[0]?.scope ?? input.listResult.scopes?.[0]?.scope ?? null;

  return {
    backend: primaryTracker as IssueGraphBackendKind,
    remoteSlug,
    milestones: input.store.listLocalMilestones(input.projectId),
    issues,
    edges: [...dedupedEdges.values()],
  };
}

/**
 * Loads a project's issues through T3 Code's native `IssueService` (inheriting project tracker
 * bindings for GitHub / GitLab / Linear) and overlays only local Coordinator dependency edges
 * and per-issue routing overrides from SQLite. Falls back to the local SQLite issue graph when
 * no native tracker is bound or available.
 */
export const resolveNativeIssueGraphBackend = Effect.fn(
  "NativeIssueGraph.resolveNativeIssueGraphBackend",
)(function* (input: {
  readonly projectId: ProjectId;
  readonly store: CoordinatorStore;
  readonly workers: ReadonlyArray<ActiveWorkerSnapshot>;
}) {
  const issueServiceOpt = yield* Effect.serviceOption(IssueService.IssueService);
  if (Option.isNone(issueServiceOpt)) {
    return {
      snapshot: input.store.loadLocalGraph(input.projectId),
      backend: makeLocalSqliteIssueGraphBackend(input.store),
      isNative: false as const,
    };
  }

  const issueService = issueServiceOpt.value;
  const listResultOpt = yield* issueService
    .list({
      projectId: input.projectId,
      state: "all",
      limit: 100,
    })
    .pipe(Effect.option);

  const hasNativeTracker =
    Option.isSome(listResultOpt) &&
    (listResultOpt.value.entries.length > 0 ||
      listResultOpt.value.trackers.some((tracker) => tracker.configured) ||
      (listResultOpt.value.scopes?.length ?? 0) > 0);

  if (!Option.isSome(listResultOpt) || !hasNativeTracker) {
    return {
      snapshot: input.store.loadLocalGraph(input.projectId),
      backend: makeLocalSqliteIssueGraphBackend(input.store),
      isNative: false as const,
    };
  }

  const snapshot = buildNativeSnapshot({
    projectId: input.projectId,
    listResult: listResultOpt.value,
    store: input.store,
    workers: input.workers,
  });

  const backend: IssueGraphBackend = {
    kind: snapshot.backend,
    loadGraph: async () => snapshot,
    createIssue: async (createInput) =>
      input.store.createLocalIssue(createInput, DateTime.formatIso(DateTime.nowUnsafe())),
    addBlockEdge: async ({ projectId, fromKey, toKey }) => {
      const nodeKeySet = new Set(snapshot.issues.map((issue) => issue.key));
      const displayKeyByNativeKey = new Map<string, string>();
      for (const issue of snapshot.issues) {
        displayKeyByNativeKey.set(issue.key.toLowerCase(), issue.key);
        if (issue.issueRef?.key) {
          displayKeyByNativeKey.set(issue.issueRef.key.toLowerCase(), issue.key);
        }
      }
      const canonicalFrom = canonicalizeEdgeKey(fromKey, nodeKeySet, displayKeyByNativeKey);
      const canonicalTo = canonicalizeEdgeKey(toKey, nodeKeySet, displayKeyByNativeKey);
      input.store.addBlockEdgeChecked(
        projectId,
        canonicalFrom,
        canonicalTo,
        snapshot.issues.map((issue) => issue.key),
      );
    },
    updateIssueMeta: async ({ projectId, issueKey, meta }) => {
      input.store.upsertLocalIssueMeta(
        projectId,
        issueKey,
        meta,
        DateTime.formatIso(DateTime.nowUnsafe()),
      );
    },
    updateIssueState: async () => {
      // Issue state transitions belong to T3 Code's native IssueService.
    },
  };

  return {
    snapshot,
    backend,
    isNative: true as const,
  };
});

/**
 * Creates an issue via T3 Code's native `IssueService` when the project has a bound tracker
 * (keeping the external issue body clean without hidden metadata comments), and stores any
 * optional routing/isolation override locally in SQLite. Falls back to local SQLite issues.
 */
export const createNativeCoordinatorIssue = Effect.fn(
  "NativeIssueGraph.createNativeCoordinatorIssue",
)(function* (input: { readonly store: CoordinatorStore; readonly create: CreateIssueInput }) {
  const nowIso = DateTime.formatIso(yield* DateTime.now);
  const projectId = input.create.projectId as ProjectId;
  const issueServiceOpt = yield* Effect.serviceOption(IssueService.IssueService);

  if (Option.isSome(issueServiceOpt)) {
    const issueService = issueServiceOpt.value;
    const scopeOpt = yield* issueService.projectScope(projectId).pipe(Effect.option);
    if (Option.isSome(scopeOpt)) {
      const scope = scopeOpt.value;
      const created = yield* issueService.create({
        projectId,
        tracker: scope.tracker,
        host: scope.host,
        scope: scope.scope,
        title: input.create.title,
        body: input.create.body ?? "",
        labels: [...(input.create.labels ?? [])],
        assignees: [],
      });
      if (input.create.meta) {
        input.store.upsertLocalIssueMeta(projectId, created.displayKey, input.create.meta, nowIso);
      }
      const node: CoordinatorIssueNode = {
        key: created.displayKey,
        title: input.create.title,
        state: "open",
        labels: input.create.labels ?? [],
        url: created.url,
        meta: input.create.meta ?? null,
        issueRef: {
          tracker: scope.tracker,
          host: scope.host,
          scope: scope.scope,
          key: created.key,
        },
        linkedThreads: [],
      };
      return node;
    }
  }

  return input.store.createLocalIssue(input.create, nowIso);
});
