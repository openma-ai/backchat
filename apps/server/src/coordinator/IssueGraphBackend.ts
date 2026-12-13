// oxlint-disable effecttsgo/node-builtin-import -- Uses node:child_process, node:fs, node:path, and node:sqlite for gh/glab CLI probes and local coordinator SQLite state.
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as NodeSqlite from "node:sqlite";

import * as DateTime from "effect/DateTime";
import * as Schema from "effect/Schema";

import {
  type BackchatIssueMetaV1,
  type CoordinatorBlockEdge,
  type CoordinatorIssueNode,
  type CoordinatorIssueRawState,
  type CoordinatorIsolationMode,
  type CoordinatorRouteTarget,
  type CoordinatorRoutingRule,
  detectDependencyCycle,
  parseBackchatIssueMeta,
  upsertBackchatIssueMeta,
} from "./IssueDagCore.ts";

export type IssueGraphBackendKind =
  | "linear"
  | "github"
  | "gitlab"
  | "jira"
  | "local"
  | (string & {});

export interface CoordinatorMilestoneRecord {
  readonly id: string;
  readonly projectId: string;
  readonly title: string;
  readonly description: string;
  readonly maxConcurrency: number;
  readonly autopilot: boolean;
  readonly updatedAt: string;
}

export interface CoordinatorIssueBinding {
  readonly projectId: string;
  readonly issueKey: string;
  readonly threadId: string | null;
  readonly worktreePath: string | null;
  readonly branchName: string | null;
  readonly prNumber: number | null;
  readonly idempotencyKey: string;
  readonly isolation: CoordinatorIsolationMode;
  readonly route: CoordinatorRouteTarget | null;
  readonly status: "dispatched" | "running" | "in_review" | "done" | "failed" | "uncertain";
  readonly updatedAt: string;
}

export interface CoordinatorProjectConfig {
  readonly projectId: string;
  readonly coordinatorThreadId: string | null;
  readonly routingRules: ReadonlyArray<CoordinatorRoutingRule>;
  readonly defaultTarget: CoordinatorRouteTarget | null;
  readonly maxConcurrency: number;
  readonly autopilot: boolean;
  readonly maboxPreferred: boolean;
  readonly updatedAt: string;
}

export interface CoordinatorProactiveEvent {
  readonly eventId: string;
  readonly projectId: string;
  readonly kind:
    | "frontier_unlocked"
    | "worker_failed"
    | "worker_needs_input"
    | "worktree_conflict"
    | "ci_failed";
  readonly summary: string;
  readonly payload: Record<string, unknown>;
  readonly status: "unread" | "acknowledged" | "acted";
  readonly createdAt: string;
}

export interface IssueGraphSnapshot {
  readonly backend: IssueGraphBackendKind;
  readonly remoteSlug: string | null;
  readonly milestones: ReadonlyArray<CoordinatorMilestoneRecord>;
  readonly issues: ReadonlyArray<CoordinatorIssueNode>;
  readonly edges: ReadonlyArray<CoordinatorBlockEdge>;
}

export interface CreateIssueInput {
  readonly projectId: string;
  readonly title: string;
  readonly body?: string;
  readonly labels?: ReadonlyArray<string>;
  readonly paths?: ReadonlyArray<string>;
  readonly milestoneId?: string | null;
  readonly priority?: number;
  readonly meta?: BackchatIssueMetaV1 | null;
}

export interface IssueGraphBackend {
  readonly kind: IssueGraphBackendKind;
  readonly loadGraph: (input: {
    readonly projectId: string;
    readonly milestoneId?: string | null;
  }) => Promise<IssueGraphSnapshot>;
  readonly createIssue: (input: CreateIssueInput) => Promise<CoordinatorIssueNode>;
  readonly addBlockEdge: (input: {
    readonly projectId: string;
    readonly fromKey: string;
    readonly toKey: string;
  }) => Promise<void>;
  readonly updateIssueMeta: (input: {
    readonly projectId: string;
    readonly issueKey: string;
    readonly meta: BackchatIssueMetaV1;
  }) => Promise<void>;
  readonly updateIssueState: (input: {
    readonly projectId: string;
    readonly issueKey: string;
    readonly state: CoordinatorIssueRawState;
  }) => Promise<void>;
}

const BACKCHAT_BODY_DEPENDENCY_RE =
  /(?:blocked\s+by|depends\s+on|requires)\s+(?:#(\d+)|([A-Z][A-Z0-9]+-\d+))/giu;

/** Extracts inline `Blocked by #12` / `Depends on ENG-4` references from issue markdown. */
export function parseInlineBlockDependencies(
  body: string | null | undefined,
  issueKey: string,
): ReadonlyArray<CoordinatorBlockEdge> {
  if (!body) return [];
  const edges: Array<CoordinatorBlockEdge> = [];
  const seen = new Set<string>();
  for (const match of body.matchAll(BACKCHAT_BODY_DEPENDENCY_RE)) {
    const depKey = match[1] ? `#${match[1]}` : match[2];
    if (!depKey || depKey === issueKey || seen.has(depKey)) continue;
    seen.add(depKey);
    edges.push({ fromKey: depKey, toKey: issueKey });
  }
  return edges;
}

export interface ParsedGitRemote {
  readonly kind: "github" | "gitlab";
  readonly host: string;
  readonly ownerRepo: string;
}

export function parseGitRemoteUrl(remoteUrl: string): ParsedGitRemote | null {
  const trimmed = remoteUrl.trim();
  const sshMatch = /^(?:ssh:\/\/)?git@([^:/]+)[:/](.+?)(?:\.git)?$/u.exec(trimmed);
  const httpsMatch = /^https?:\/\/([^/]+)\/(.+?)(?:\.git)?$/u.exec(trimmed);
  const match = sshMatch ?? httpsMatch;
  if (!match?.[1] || !match[2]) return null;
  const host = match[1].toLowerCase();
  const ownerRepo = match[2].replace(/^\/+|\/+$/gu, "");
  if (host === "github.com" || host.includes("github")) {
    return { kind: "github", host, ownerRepo };
  }
  if (host === "gitlab.com" || host.includes("gitlab")) {
    return { kind: "gitlab", host, ownerRepo };
  }
  return null;
}

const decodeRoutingRulesJson = Schema.decodeUnknownOption(
  Schema.fromJsonString(Schema.Array(Schema.Unknown)),
);

/** Local SQLite store for execution bindings, coordinator config, proactive dedupe, and fallback DAG. */
export class CoordinatorStore {
  private readonly db: NodeSqlite.DatabaseSync;

  constructor(dbPath: string) {
    NodeFS.mkdirSync(NodePath.dirname(dbPath), { recursive: true, mode: 0o700 });
    this.db = new NodeSqlite.DatabaseSync(dbPath);
    this.db.exec(`
      PRAGMA journal_mode = WAL;
      PRAGMA foreign_keys = ON;
      CREATE TABLE IF NOT EXISTS coordinator_project_config (
        project_id TEXT PRIMARY KEY,
        coordinator_thread_id TEXT,
        routing_rules_json TEXT NOT NULL DEFAULT '[]',
        default_target_json TEXT,
        max_concurrency INTEGER NOT NULL DEFAULT 3,
        autopilot INTEGER NOT NULL DEFAULT 0,
        mabox_preferred INTEGER NOT NULL DEFAULT 1,
        updated_at TEXT NOT NULL
      );
      CREATE TABLE IF NOT EXISTS coordinator_milestones (
        project_id TEXT NOT NULL,
        id TEXT NOT NULL,
        title TEXT NOT NULL,
        description TEXT NOT NULL DEFAULT '',
        max_concurrency INTEGER NOT NULL DEFAULT 3,
        autopilot INTEGER NOT NULL DEFAULT 0,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (project_id, id)
      );
      CREATE TABLE IF NOT EXISTS coordinator_issues (
        project_id TEXT NOT NULL,
        issue_key TEXT NOT NULL,
        milestone_id TEXT,
        title TEXT NOT NULL,
        body TEXT NOT NULL DEFAULT '',
        state TEXT NOT NULL DEFAULT 'open',
        labels_json TEXT NOT NULL DEFAULT '[]',
        paths_json TEXT NOT NULL DEFAULT '[]',
        priority INTEGER NOT NULL DEFAULT 100,
        meta_json TEXT,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (project_id, issue_key)
      );
      CREATE TABLE IF NOT EXISTS coordinator_blocks (
        project_id TEXT NOT NULL,
        from_key TEXT NOT NULL,
        to_key TEXT NOT NULL,
        PRIMARY KEY (project_id, from_key, to_key)
      );
      CREATE TABLE IF NOT EXISTS coordinator_issue_meta (
        project_id TEXT NOT NULL,
        issue_key TEXT NOT NULL,
        meta_json TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (project_id, issue_key)
      );
      CREATE TABLE IF NOT EXISTS coordinator_issue_bindings (
        project_id TEXT NOT NULL,
        issue_key TEXT NOT NULL,
        thread_id TEXT,
        worktree_path TEXT,
        branch_name TEXT,
        pr_number INTEGER,
        idempotency_key TEXT NOT NULL,
        isolation TEXT NOT NULL DEFAULT 'worktree',
        route_json TEXT,
        status TEXT NOT NULL DEFAULT 'dispatched',
        updated_at TEXT NOT NULL,
        PRIMARY KEY (project_id, issue_key),
        UNIQUE (project_id, idempotency_key)
      );
      CREATE TABLE IF NOT EXISTS coordinator_proactive_events (
        project_id TEXT NOT NULL,
        event_id TEXT NOT NULL,
        kind TEXT NOT NULL,
        summary TEXT NOT NULL,
        payload_json TEXT NOT NULL DEFAULT '{}',
        status TEXT NOT NULL DEFAULT 'unread',
        created_at TEXT NOT NULL,
        PRIMARY KEY (project_id, event_id)
      );
    `);
  }

  close(): void {
    this.db.close();
  }

  getProjectConfig(projectId: string): CoordinatorProjectConfig {
    const row = this.db
      .prepare("SELECT * FROM coordinator_project_config WHERE project_id = ?")
      .get(projectId) as Record<string, unknown> | undefined;
    if (!row) {
      return {
        projectId,
        coordinatorThreadId: null,
        routingRules: [],
        defaultTarget: null,
        maxConcurrency: 3,
        autopilot: false,
        maboxPreferred: true,
        updatedAt: DateTime.formatIso(DateTime.makeUnsafe(0)),
      };
    }
    const parsedRules = decodeRoutingRulesJson(String(row.routing_rules_json ?? "[]"));
    const rules =
      parsedRules._tag === "Some"
        ? (parsedRules.value as ReadonlyArray<CoordinatorRoutingRule>)
        : [];
    let defaultTarget: CoordinatorRouteTarget | null = null;
    if (typeof row.default_target_json === "string" && row.default_target_json.length > 0) {
      try {
        defaultTarget = JSON.parse(row.default_target_json) as CoordinatorRouteTarget;
      } catch {
        defaultTarget = null;
      }
    }
    return {
      projectId,
      coordinatorThreadId:
        typeof row.coordinator_thread_id === "string" ? row.coordinator_thread_id : null,
      routingRules: rules,
      defaultTarget,
      maxConcurrency: Number(row.max_concurrency ?? 3),
      autopilot: Number(row.autopilot ?? 0) === 1,
      maboxPreferred: Number(row.mabox_preferred ?? 1) === 1,
      updatedAt: String(row.updated_at ?? ""),
    };
  }

  upsertProjectConfig(
    projectId: string,
    patch: Partial<Omit<CoordinatorProjectConfig, "projectId" | "updatedAt">>,
    nowIso: string,
  ): CoordinatorProjectConfig {
    const current = this.getProjectConfig(projectId);
    const next: CoordinatorProjectConfig = {
      ...current,
      ...patch,
      projectId,
      updatedAt: nowIso,
    };
    this.db
      .prepare(
        `INSERT OR REPLACE INTO coordinator_project_config
         (project_id, coordinator_thread_id, routing_rules_json, default_target_json, max_concurrency, autopilot, mabox_preferred, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?)`,
      )
      .run(
        projectId,
        next.coordinatorThreadId,
        JSON.stringify(next.routingRules),
        next.defaultTarget ? JSON.stringify(next.defaultTarget) : null,
        next.maxConcurrency,
        next.autopilot ? 1 : 0,
        next.maboxPreferred ? 1 : 0,
        nowIso,
      );
    return next;
  }

  listCoordinatorThreads(): ReadonlyArray<{
    readonly projectId: string;
    readonly threadId: string;
  }> {
    const rows = this.db
      .prepare(
        `SELECT project_id, coordinator_thread_id
         FROM coordinator_project_config
         WHERE coordinator_thread_id IS NOT NULL AND TRIM(coordinator_thread_id) <> ''
         ORDER BY updated_at DESC`,
      )
      .all() as Array<{ project_id: string; coordinator_thread_id: string }>;
    return rows.map((row) => ({
      projectId: String(row.project_id),
      threadId: String(row.coordinator_thread_id).trim(),
    }));
  }

  listBindings(projectId: string): ReadonlyArray<CoordinatorIssueBinding> {
    const rows = this.db
      .prepare("SELECT * FROM coordinator_issue_bindings WHERE project_id = ? ORDER BY issue_key")
      .all(projectId) as Array<Record<string, unknown>>;
    return rows.map((row) => ({
      projectId: String(row.project_id),
      issueKey: String(row.issue_key),
      threadId: typeof row.thread_id === "string" ? row.thread_id : null,
      worktreePath: typeof row.worktree_path === "string" ? row.worktree_path : null,
      branchName: typeof row.branch_name === "string" ? row.branch_name : null,
      prNumber: typeof row.pr_number === "number" ? row.pr_number : null,
      idempotencyKey: String(row.idempotency_key),
      isolation: row.isolation === "mabox" ? "mabox" : "worktree",
      route:
        typeof row.route_json === "string" && row.route_json.length > 0
          ? (JSON.parse(row.route_json) as CoordinatorRouteTarget)
          : null,
      status: String(row.status) as CoordinatorIssueBinding["status"],
      updatedAt: String(row.updated_at),
    }));
  }

  /** Idempotent binding upsert: re-dispatching the same `idempotencyKey` returns the existing binding. */
  upsertBinding(
    binding: Omit<CoordinatorIssueBinding, "updatedAt">,
    nowIso: string,
  ): { readonly created: boolean; readonly binding: CoordinatorIssueBinding } {
    const existing = this.db
      .prepare(
        "SELECT * FROM coordinator_issue_bindings WHERE project_id = ? AND idempotency_key = ?",
      )
      .get(binding.projectId, binding.idempotencyKey) as Record<string, unknown> | undefined;
    if (existing) {
      return {
        created: false,
        binding: this.listBindings(binding.projectId).find(
          (item) => item.idempotencyKey === binding.idempotencyKey,
        )!,
      };
    }
    this.db
      .prepare(
        `INSERT OR REPLACE INTO coordinator_issue_bindings
         (project_id, issue_key, thread_id, worktree_path, branch_name, pr_number, idempotency_key, isolation, route_json, status, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`,
      )
      .run(
        binding.projectId,
        binding.issueKey,
        binding.threadId,
        binding.worktreePath,
        binding.branchName,
        binding.prNumber,
        binding.idempotencyKey,
        binding.isolation,
        binding.route ? JSON.stringify(binding.route) : null,
        binding.status,
        nowIso,
      );
    return { created: true, binding: { ...binding, updatedAt: nowIso } };
  }

  /** Durable idempotent proactive event insertion (`INSERT OR IGNORE` by `(project_id, event_id)`). */
  recordProactiveEvent(event: Omit<CoordinatorProactiveEvent, "status">): {
    readonly inserted: boolean;
  } {
    const result = this.db
      .prepare(
        `INSERT OR IGNORE INTO coordinator_proactive_events
         (project_id, event_id, kind, summary, payload_json, status, created_at)
         VALUES (?, ?, ?, ?, ?, 'unread', ?)`,
      )
      .run(
        event.projectId,
        event.eventId,
        event.kind,
        event.summary,
        JSON.stringify(event.payload),
        event.createdAt,
      );
    return { inserted: Number(result.changes ?? 0) > 0 };
  }

  listProactiveEvents(
    projectId: string,
    options?: { readonly unreadOnly?: boolean; readonly limit?: number },
  ): ReadonlyArray<CoordinatorProactiveEvent> {
    const limit = Math.min(Math.max(options?.limit ?? 50, 1), 200);
    const rows = (
      options?.unreadOnly
        ? this.db
            .prepare(
              `SELECT * FROM coordinator_proactive_events
               WHERE project_id = ? AND status = 'unread'
               ORDER BY created_at DESC LIMIT ?`,
            )
            .all(projectId, limit)
        : this.db
            .prepare(
              `SELECT * FROM coordinator_proactive_events
               WHERE project_id = ?
               ORDER BY created_at DESC LIMIT ?`,
            )
            .all(projectId, limit)
    ) as Array<Record<string, unknown>>;
    return rows.map((row) => ({
      eventId: String(row.event_id),
      projectId: String(row.project_id),
      kind: String(row.kind) as CoordinatorProactiveEvent["kind"],
      summary: String(row.summary),
      payload: JSON.parse(String(row.payload_json ?? "{}")) as Record<string, unknown>,
      status: String(row.status) as CoordinatorProactiveEvent["status"],
      createdAt: String(row.created_at),
    }));
  }

  acknowledgeProactiveEvent(projectId: string, eventId: string): void {
    this.db
      .prepare(
        "UPDATE coordinator_proactive_events SET status = 'acknowledged' WHERE project_id = ? AND event_id = ?",
      )
      .run(projectId, eventId);
  }

  acknowledgeStaleProactiveEvents(projectId: string, activeEventIds: ReadonlySet<string>): number {
    if (activeEventIds.size === 0) {
      const result = this.db
        .prepare(
          "UPDATE coordinator_proactive_events SET status = 'acknowledged' WHERE project_id = ? AND status = 'unread'",
        )
        .run(projectId);
      return Number(result.changes ?? 0);
    }
    const unreadRows = this.db
      .prepare(
        "SELECT event_id FROM coordinator_proactive_events WHERE project_id = ? AND status = 'unread'",
      )
      .all(projectId) as Array<{ event_id: string }>;
    const staleIds = unreadRows
      .map((row) => String(row.event_id))
      .filter((eventId) => !activeEventIds.has(eventId));
    if (staleIds.length === 0) return 0;
    const update = this.db.prepare(
      "UPDATE coordinator_proactive_events SET status = 'acknowledged' WHERE project_id = ? AND event_id = ? AND status = 'unread'",
    );
    let acknowledged = 0;
    for (const eventId of staleIds) {
      const result = update.run(projectId, eventId);
      acknowledged += Number(result.changes ?? 0);
    }
    return acknowledged;
  }

  upsertLocalMilestone(milestone: CoordinatorMilestoneRecord): void {
    this.db
      .prepare(
        `INSERT OR REPLACE INTO coordinator_milestones
         (project_id, id, title, description, max_concurrency, autopilot, updated_at)
         VALUES (?, ?, ?, ?, ?, ?, ?)`,
      )
      .run(
        milestone.projectId,
        milestone.id,
        milestone.title,
        milestone.description,
        milestone.maxConcurrency,
        milestone.autopilot ? 1 : 0,
        milestone.updatedAt,
      );
  }

  listLocalMilestones(projectId: string): ReadonlyArray<CoordinatorMilestoneRecord> {
    const rows = this.db
      .prepare("SELECT * FROM coordinator_milestones WHERE project_id = ? ORDER BY id")
      .all(projectId) as Array<Record<string, unknown>>;
    return rows.map((row) => ({
      id: String(row.id),
      projectId: String(row.project_id),
      title: String(row.title),
      description: String(row.description ?? ""),
      maxConcurrency: Number(row.max_concurrency ?? 3),
      autopilot: Number(row.autopilot ?? 0) === 1,
      updatedAt: String(row.updated_at),
    }));
  }

  createLocalIssue(input: CreateIssueInput, nowIso: string): CoordinatorIssueNode {
    const countRow = this.db
      .prepare("SELECT count(*) AS cnt FROM coordinator_issues WHERE project_id = ?")
      .get(input.projectId) as { cnt?: number } | undefined;
    const nextNum = Number(countRow?.cnt ?? 0) + 1;
    const key = `LOCAL-${nextNum}`;
    const body = input.meta
      ? upsertBackchatIssueMeta(input.body ?? "", input.meta)
      : (input.body ?? "");
    this.db
      .prepare(
        `INSERT INTO coordinator_issues
         (project_id, issue_key, milestone_id, title, body, state, labels_json, paths_json, priority, meta_json, updated_at)
         VALUES (?, ?, ?, ?, ?, 'open', ?, ?, ?, ?, ?)`,
      )
      .run(
        input.projectId,
        key,
        input.milestoneId ?? null,
        input.title,
        body,
        JSON.stringify(input.labels ?? []),
        JSON.stringify(input.paths ?? []),
        input.priority ?? 100,
        input.meta ? JSON.stringify(input.meta) : null,
        nowIso,
      );
    return {
      key,
      title: input.title,
      state: "open",
      labels: input.labels ?? [],
      paths: input.paths ?? [],
      priority: input.priority ?? 100,
      milestone: input.milestoneId ?? null,
      meta: input.meta ?? null,
    };
  }

  loadLocalGraph(projectId: string, milestoneId?: string | null): IssueGraphSnapshot {
    const bindingsByKey = new Map(
      this.listBindings(projectId).map((binding) => [binding.issueKey, binding] as const),
    );
    const issueRows = (
      milestoneId
        ? this.db
            .prepare(
              "SELECT * FROM coordinator_issues WHERE project_id = ? AND milestone_id = ? ORDER BY priority, issue_key",
            )
            .all(projectId, milestoneId)
        : this.db
            .prepare(
              "SELECT * FROM coordinator_issues WHERE project_id = ? ORDER BY priority, issue_key",
            )
            .all(projectId)
    ) as Array<Record<string, unknown>>;

    const issues: Array<CoordinatorIssueNode> = issueRows.map((row) => {
      const key = String(row.issue_key);
      const binding = bindingsByKey.get(key);
      const meta =
        typeof row.meta_json === "string" && row.meta_json.length > 0
          ? (JSON.parse(row.meta_json) as BackchatIssueMetaV1)
          : parseBackchatIssueMeta(String(row.body ?? ""));
      const rawState = String(row.state) as CoordinatorIssueRawState;
      const effectiveState: CoordinatorIssueRawState =
        rawState === "done"
          ? "done"
          : binding?.status === "failed"
            ? "failed"
            : binding?.status === "in_review"
              ? "in_review"
              : binding?.status === "running" || binding?.status === "dispatched"
                ? "in_progress"
                : rawState;
      return {
        key,
        title: String(row.title),
        state: effectiveState,
        labels: JSON.parse(String(row.labels_json ?? "[]")) as ReadonlyArray<string>,
        paths: JSON.parse(String(row.paths_json ?? "[]")) as ReadonlyArray<string>,
        priority: Number(row.priority ?? 100),
        milestone: typeof row.milestone_id === "string" ? row.milestone_id : null,
        threadId: binding?.threadId ?? null,
        prNumber: binding?.prNumber ?? null,
        meta,
      };
    });

    const edgeRows = this.db
      .prepare("SELECT from_key, to_key FROM coordinator_blocks WHERE project_id = ?")
      .all(projectId) as Array<{ from_key: string; to_key: string }>;
    const edges: Array<CoordinatorBlockEdge> = edgeRows.map((row) => ({
      fromKey: row.from_key,
      toKey: row.to_key,
    }));

    return {
      backend: "local",
      remoteSlug: null,
      milestones: this.listLocalMilestones(projectId),
      issues,
      edges,
    };
  }

  listLocalBlockEdges(projectId: string): ReadonlyArray<CoordinatorBlockEdge> {
    const edgeRows = this.db
      .prepare("SELECT from_key, to_key FROM coordinator_blocks WHERE project_id = ?")
      .all(projectId) as Array<{ from_key: string; to_key: string }>;
    return edgeRows.map((row) => ({
      fromKey: row.from_key,
      toKey: row.to_key,
    }));
  }

  addBlockEdgeChecked(
    projectId: string,
    fromKey: string,
    toKey: string,
    knownNodeKeys: ReadonlyArray<string>,
  ): void {
    const existingEdges = this.listLocalBlockEdges(projectId);
    const candidateEdges = [...existingEdges, { fromKey, toKey }];
    const allKeys = [...new Set([...knownNodeKeys, fromKey, toKey])];
    const cycle = detectDependencyCycle(allKeys, candidateEdges);
    if (cycle !== null) {
      throw new Error(
        `Adding dependency ${fromKey} -> ${toKey} creates a cycle: ${cycle.join(" -> ")}`,
      );
    }
    this.db
      .prepare(
        "INSERT OR IGNORE INTO coordinator_blocks (project_id, from_key, to_key) VALUES (?, ?, ?)",
      )
      .run(projectId, fromKey, toKey);
  }

  removeLocalBlockEdge(projectId: string, fromKey: string, toKey: string): void {
    this.db
      .prepare(
        "DELETE FROM coordinator_blocks WHERE project_id = ? AND from_key = ? AND to_key = ?",
      )
      .run(projectId, fromKey, toKey);
  }

  getLocalIssueMetaMap(projectId: string): ReadonlyMap<string, BackchatIssueMetaV1> {
    const rows = this.db
      .prepare("SELECT issue_key, meta_json FROM coordinator_issue_meta WHERE project_id = ?")
      .all(projectId) as Array<{ issue_key: string; meta_json: string }>;
    const map = new Map<string, BackchatIssueMetaV1>();
    for (const row of rows) {
      try {
        map.set(row.issue_key, JSON.parse(row.meta_json) as BackchatIssueMetaV1);
      } catch {
        // Ignore corrupt local override rows.
      }
    }
    return map;
  }

  upsertLocalIssueMeta(
    projectId: string,
    issueKey: string,
    meta: BackchatIssueMetaV1,
    nowIso: string,
  ): void {
    this.db
      .prepare(
        `INSERT INTO coordinator_issue_meta (project_id, issue_key, meta_json, updated_at)
         VALUES (?, ?, ?, ?)
         ON CONFLICT(project_id, issue_key) DO UPDATE SET
           meta_json = excluded.meta_json,
           updated_at = excluded.updated_at`,
      )
      .run(projectId, issueKey, JSON.stringify(meta), nowIso);
  }

  addLocalBlockEdge(projectId: string, fromKey: string, toKey: string): void {
    const snapshot = this.loadLocalGraph(projectId);
    this.addBlockEdgeChecked(
      projectId,
      fromKey,
      toKey,
      snapshot.issues.map((issue) => issue.key),
    );
  }

  updateLocalIssueMeta(
    projectId: string,
    issueKey: string,
    meta: BackchatIssueMetaV1,
    nowIso: string,
  ): void {
    const row = this.db
      .prepare("SELECT body FROM coordinator_issues WHERE project_id = ? AND issue_key = ?")
      .get(projectId, issueKey) as { body?: string } | undefined;
    const nextBody = upsertBackchatIssueMeta(row?.body ?? "", meta);
    this.db
      .prepare(
        "UPDATE coordinator_issues SET body = ?, meta_json = ?, updated_at = ? WHERE project_id = ? AND issue_key = ?",
      )
      .run(nextBody, JSON.stringify(meta), nowIso, projectId, issueKey);
  }

  updateLocalIssueState(
    projectId: string,
    issueKey: string,
    state: CoordinatorIssueRawState,
    nowIso: string,
  ): void {
    this.db
      .prepare(
        "UPDATE coordinator_issues SET state = ?, updated_at = ? WHERE project_id = ? AND issue_key = ?",
      )
      .run(state, nowIso, projectId, issueKey);
  }
}

export function makeLocalSqliteIssueGraphBackend(
  store: CoordinatorStore,
  nowIso: () => string = () => DateTime.formatIso(DateTime.nowUnsafe()),
): IssueGraphBackend {
  return {
    kind: "local",
    loadGraph: async ({ projectId, milestoneId }) => store.loadLocalGraph(projectId, milestoneId),
    createIssue: async (input) => store.createLocalIssue(input, nowIso()),
    addBlockEdge: async ({ projectId, fromKey, toKey }) => {
      store.addLocalBlockEdge(projectId, fromKey, toKey);
    },
    updateIssueMeta: async ({ projectId, issueKey, meta }) => {
      store.updateLocalIssueMeta(projectId, issueKey, meta, nowIso());
    },
    updateIssueState: async ({ projectId, issueKey, state }) => {
      store.updateLocalIssueState(projectId, issueKey, state, nowIso());
    },
  };
}

export type CliRunner = (
  command: string,
  args: ReadonlyArray<string>,
  cwd: string,
) => Promise<string>;

async function mapWithConcurrency<T, R>(
  items: ReadonlyArray<T>,
  concurrency: number,
  fn: (item: T) => Promise<R>,
): Promise<Array<R>> {
  const results = new Array<R>(items.length);
  let nextIndex = 0;
  const worker = async () => {
    while (nextIndex < items.length) {
      const idx = nextIndex;
      nextIndex += 1;
      results[idx] = await fn(items[idx]!);
    }
  };
  await Promise.all(Array.from({ length: Math.min(concurrency, items.length) }, () => worker()));
  return results;
}

const REMOTE_GRAPH_CACHE_TTL_MS = 15_000;
const REMOTE_DEP_PROBE_CONCURRENCY = 8;
const REMOTE_DEP_PROBE_LIMIT = 25;

interface CachedGraphEntry {
  readonly expiresAt: number;
  readonly snapshot: IssueGraphSnapshot;
}

const remoteGraphCache = new Map<string, CachedGraphEntry>();
const remoteGraphInFlight = new Map<string, Promise<IssueGraphSnapshot>>();

function invalidateRemoteGraphCache(prefix: string): void {
  for (const key of remoteGraphCache.keys()) {
    if (key.startsWith(prefix)) {
      remoteGraphCache.delete(key);
    }
  }
}

async function cachedRemoteLoad(
  cacheKey: string,
  useCache: boolean,
  loader: () => Promise<IssueGraphSnapshot>,
): Promise<IssueGraphSnapshot> {
  if (!useCache) return loader();
  const cached = remoteGraphCache.get(cacheKey);
  if (cached && cached.expiresAt > DateTime.toEpochMillis(DateTime.nowUnsafe())) {
    return cached.snapshot;
  }
  const existing = remoteGraphInFlight.get(cacheKey);
  if (existing) return existing;
  const promise = loader()
    .then((snapshot) => {
      remoteGraphCache.set(cacheKey, {
        expiresAt: DateTime.toEpochMillis(DateTime.nowUnsafe()) + REMOTE_GRAPH_CACHE_TTL_MS,
        snapshot,
      });
      return snapshot;
    })
    .finally(() => {
      remoteGraphInFlight.delete(cacheKey);
    });
  remoteGraphInFlight.set(cacheKey, promise);
  return promise;
}

const defaultCliRunner: CliRunner = (command, args, cwd) =>
  new Promise((resolve, reject) => {
    NodeChildProcess.execFile(
      command,
      [...args],
      { cwd, maxBuffer: 8 * 1024 * 1024, timeout: 15_000 },
      (error, stdout, stderr) => {
        if (error) {
          reject(new Error(`${command} ${args.join(" ")} failed: ${stderr || error.message}`));
          return;
        }
        resolve(stdout);
      },
    );
  });

function overlayExecutionBindings(
  store: CoordinatorStore,
  projectId: string,
  issues: ReadonlyArray<CoordinatorIssueNode>,
): ReadonlyArray<CoordinatorIssueNode> {
  const bindings = new Map(
    store.listBindings(projectId).map((binding) => [binding.issueKey, binding] as const),
  );
  return issues.map((issue) => {
    const binding = bindings.get(issue.key);
    if (!binding) return issue;
    const state: CoordinatorIssueRawState =
      issue.state === "done"
        ? "done"
        : binding.status === "failed"
          ? "failed"
          : binding.status === "in_review"
            ? "in_review"
            : binding.status === "running" || binding.status === "dispatched"
              ? "in_progress"
              : issue.state;
    return {
      ...issue,
      state,
      threadId: binding.threadId,
      prNumber: binding.prNumber,
    };
  });
}

/**
 * GitHub (`gh`) Issue Graph backend:
 * - Reads native Milestones, Issues, and `dependencies/blocked_by` relationships (+ inline fallback).
 * - Writes native `blocked_by` dependencies and invisible `<!-- backchat:meta:v1 -->` metadata blocks.
 */
export function makeGitHubIssueGraphBackend(input: {
  readonly repoCwd: string;
  readonly ownerRepo: string;
  readonly store: CoordinatorStore;
  readonly runCli?: CliRunner;
}): IssueGraphBackend {
  const runCli = input.runCli ?? defaultCliRunner;
  const useCache = input.runCli === undefined;
  const cachePrefix = `github:${input.ownerRepo}:`;
  const parseIssueNumber = (key: string): number => {
    const num = Number(key.replace(/^#/u, ""));
    if (!Number.isInteger(num) || num <= 0) {
      throw new Error(`Invalid GitHub issue key '${key}'`);
    }
    return num;
  };

  return {
    kind: "github",
    loadGraph: async ({ projectId, milestoneId }) => {
      const cacheKey = `${cachePrefix}${projectId}:${milestoneId ?? ""}`;
      const snapshot = await cachedRemoteLoad(cacheKey, useCache, async () => {
        const [milestonesRaw, issuesRaw] = await Promise.all([
          runCli(
            "gh",
            ["api", `repos/${input.ownerRepo}/milestones?state=open&per_page=50`],
            input.repoCwd,
          ).catch(() => "[]"),
          runCli(
            "gh",
            [
              "api",
              `repos/${input.ownerRepo}/issues?state=all&per_page=100${milestoneId ? `&milestone=${encodeURIComponent(milestoneId)}` : ""}`,
            ],
            input.repoCwd,
          ),
        ]);
        const rawMilestones = JSON.parse(milestonesRaw) as Array<Record<string, unknown>>;
        const rawIssues = (JSON.parse(issuesRaw) as Array<Record<string, unknown>>).filter(
          (item) => item.pull_request === undefined,
        );

        const milestones: Array<CoordinatorMilestoneRecord> = rawMilestones.map((m) => ({
          id: String(m.number ?? m.id),
          projectId,
          title: String(m.title ?? ""),
          description: String(m.description ?? ""),
          maxConcurrency: 3,
          autopilot: false,
          updatedAt: String(m.updated_at ?? ""),
        }));

        const edges: Array<CoordinatorBlockEdge> = [];
        const issues: Array<CoordinatorIssueNode> = [];
        const openItemsToProbe: Array<{ readonly num: number; readonly key: string }> = [];

        for (const item of rawIssues) {
          const num = Number(item.number);
          const key = `#${num}`;
          const body = typeof item.body === "string" ? item.body : "";
          const meta = parseBackchatIssueMeta(body);
          const labels = Array.isArray(item.labels)
            ? item.labels
                .map((label) =>
                  typeof label === "object" && label !== null
                    ? String((label as { name?: unknown }).name ?? "")
                    : String(label),
                )
                .filter((label) => label.length > 0)
            : [];
          const milestone =
            typeof item.milestone === "object" && item.milestone !== null
              ? String(
                  (item.milestone as { title?: unknown; number?: unknown }).title ??
                    (item.milestone as { number?: unknown }).number ??
                    "",
                )
              : null;
          issues.push({
            key,
            title: String(item.title ?? ""),
            state: item.state === "closed" ? "done" : "open",
            labels,
            url: typeof item.html_url === "string" ? item.html_url : null,
            milestone,
            meta,
          });
          edges.push(...parseInlineBlockDependencies(body, key));
          if (item.state !== "closed" && openItemsToProbe.length < REMOTE_DEP_PROBE_LIMIT) {
            openItemsToProbe.push({ num, key });
          }
        }

        const depEdgeGroups = await mapWithConcurrency(
          openItemsToProbe,
          REMOTE_DEP_PROBE_CONCURRENCY,
          async ({ num, key }) => {
            const blockedByRaw = await runCli(
              "gh",
              ["api", `repos/${input.ownerRepo}/issues/${num}/dependencies/blocked_by`],
              input.repoCwd,
            ).catch(() => "[]");
            const found: Array<CoordinatorBlockEdge> = [];
            try {
              const blockedBy = JSON.parse(blockedByRaw) as Array<{ number?: number }>;
              for (const dep of blockedBy) {
                if (typeof dep.number === "number") {
                  found.push({ fromKey: `#${dep.number}`, toKey: key });
                }
              }
            } catch {
              // Legacy enterprise GitHub instances without issue dependencies API fall back gracefully.
            }
            return found;
          },
        );
        for (const group of depEdgeGroups) {
          edges.push(...group);
        }

        return {
          backend: "github",
          remoteSlug: input.ownerRepo,
          milestones,
          issues,
          edges,
        };
      });

      return {
        ...snapshot,
        issues: overlayExecutionBindings(input.store, projectId, snapshot.issues),
      };
    },
    createIssue: async (createInput) => {
      invalidateRemoteGraphCache(cachePrefix);
      const body = createInput.meta
        ? upsertBackchatIssueMeta(createInput.body ?? "", createInput.meta)
        : (createInput.body ?? "");
      const payload: Record<string, unknown> = {
        title: createInput.title,
        body,
        ...(createInput.labels && createInput.labels.length > 0
          ? { labels: [...createInput.labels] }
          : {}),
        ...(createInput.milestoneId && /^\d+$/u.test(createInput.milestoneId)
          ? { milestone: Number(createInput.milestoneId) }
          : {}),
      };
      const out = await runCli(
        "gh",
        ["api", "-X", "POST", `repos/${input.ownerRepo}/issues`, "--input", "-"],
        input.repoCwd,
      ).catch(() =>
        runCli(
          "gh",
          [
            "issue",
            "create",
            "--repo",
            input.ownerRepo,
            "--title",
            String(payload.title),
            "--body",
            String(payload.body),
            "--json",
            "number,title,url",
          ],
          input.repoCwd,
        ),
      );
      const created = JSON.parse(out) as { number?: number; html_url?: string; url?: string };
      return {
        key: `#${created.number ?? 0}`,
        title: createInput.title,
        state: "open",
        labels: createInput.labels ?? [],
        url: created.html_url ?? created.url ?? null,
        milestone: createInput.milestoneId ?? null,
        meta: createInput.meta ?? null,
      };
    },
    addBlockEdge: async ({ fromKey, toKey }) => {
      invalidateRemoteGraphCache(cachePrefix);
      const fromNum = parseIssueNumber(fromKey);
      const toNum = parseIssueNumber(toKey);
      // Look up numeric database ID for GitHub's native blocked_by endpoint; fall back to body metadata mirror.
      const fromIssueRaw = await runCli(
        "gh",
        ["api", `repos/${input.ownerRepo}/issues/${fromNum}`],
        input.repoCwd,
      );
      const fromIssue = JSON.parse(fromIssueRaw) as { id?: number; body?: string };
      let nativeOk = false;
      if (typeof fromIssue.id === "number") {
        try {
          await runCli(
            "gh",
            [
              "api",
              "-X",
              "POST",
              `repos/${input.ownerRepo}/issues/${toNum}/dependencies/blocked_by`,
              "-F",
              `issue_id=${fromIssue.id}`,
            ],
            input.repoCwd,
          );
          nativeOk = true;
        } catch {
          nativeOk = false;
        }
      }
      if (!nativeOk) {
        const existingMeta = parseBackchatIssueMeta(fromIssue.body ?? "") ?? {
          version: 1 as const,
        };
        const nextBlocks = Array.from(new Set([...(existingMeta.blocks ?? []), toKey]));
        const nextBody = upsertBackchatIssueMeta(fromIssue.body ?? "", {
          ...existingMeta,
          blocks: nextBlocks,
        });
        await runCli(
          "gh",
          [
            "api",
            "-X",
            "PATCH",
            `repos/${input.ownerRepo}/issues/${fromNum}`,
            "-f",
            `body=${nextBody}`,
          ],
          input.repoCwd,
        );
      }
    },
    updateIssueMeta: async ({ issueKey, meta }) => {
      invalidateRemoteGraphCache(cachePrefix);
      const num = parseIssueNumber(issueKey);
      const raw = await runCli(
        "gh",
        ["api", `repos/${input.ownerRepo}/issues/${num}`],
        input.repoCwd,
      );
      const current = JSON.parse(raw) as { body?: string };
      const nextBody = upsertBackchatIssueMeta(current.body ?? "", meta);
      await runCli(
        "gh",
        ["api", "-X", "PATCH", `repos/${input.ownerRepo}/issues/${num}`, "-f", `body=${nextBody}`],
        input.repoCwd,
      );
    },
    updateIssueState: async ({ issueKey, state }) => {
      const num = parseIssueNumber(issueKey);
      const ghState = state === "done" ? "closed" : "open";
      await runCli(
        "gh",
        ["api", "-X", "PATCH", `repos/${input.ownerRepo}/issues/${num}`, "-f", `state=${ghState}`],
        input.repoCwd,
      );
    },
  };
}

/**
 * GitLab (`glab`) Issue Graph backend:
 * - Reads native Milestones, Issues, and `/issues/:iid/links` (`blocks` / `is_blocked_by`).
 * - Writes native GitLab issue links, invisible `<!-- backchat:meta:v1 -->` blocks, and scoped labels.
 */
export function makeGitLabIssueGraphBackend(input: {
  readonly repoCwd: string;
  readonly ownerRepo: string;
  readonly store: CoordinatorStore;
  readonly runCli?: CliRunner;
}): IssueGraphBackend {
  const runCli = input.runCli ?? defaultCliRunner;
  const useCache = input.runCli === undefined;
  const cachePrefix = `gitlab:${input.ownerRepo}:`;
  const encodedProject = encodeURIComponent(input.ownerRepo);
  const parseIid = (key: string): number => {
    const num = Number(key.replace(/^#/u, ""));
    if (!Number.isInteger(num) || num <= 0) {
      throw new Error(`Invalid GitLab issue key '${key}'`);
    }
    return num;
  };

  return {
    kind: "gitlab",
    loadGraph: async ({ projectId, milestoneId }) => {
      const cacheKey = `${cachePrefix}${projectId}:${milestoneId ?? ""}`;
      const snapshot = await cachedRemoteLoad(cacheKey, useCache, async () => {
        const [milestonesRaw, issuesRaw] = await Promise.all([
          runCli(
            "glab",
            ["api", `projects/${encodedProject}/milestones?state=active`],
            input.repoCwd,
          ).catch(() => "[]"),
          runCli(
            "glab",
            [
              "api",
              `projects/${encodedProject}/issues?per_page=100${milestoneId ? `&milestone=${encodeURIComponent(milestoneId)}` : ""}`,
            ],
            input.repoCwd,
          ),
        ]);
        const rawMilestones = JSON.parse(milestonesRaw) as Array<Record<string, unknown>>;
        const rawIssues = JSON.parse(issuesRaw) as Array<Record<string, unknown>>;

        const milestones: Array<CoordinatorMilestoneRecord> = rawMilestones.map((m) => ({
          id: String(m.id ?? m.iid ?? ""),
          projectId,
          title: String(m.title ?? ""),
          description: String(m.description ?? ""),
          maxConcurrency: 3,
          autopilot: false,
          updatedAt: String(m.updated_at ?? ""),
        }));

        const edges: Array<CoordinatorBlockEdge> = [];
        const issues: Array<CoordinatorIssueNode> = [];
        const openItemsToProbe: Array<{ readonly iid: number; readonly key: string }> = [];

        for (const item of rawIssues) {
          const iid = Number(item.iid);
          const key = `#${iid}`;
          const description = typeof item.description === "string" ? item.description : "";
          const meta = parseBackchatIssueMeta(description);
          const labels = Array.isArray(item.labels) ? item.labels.map(String) : [];
          const milestone =
            typeof item.milestone === "object" && item.milestone !== null
              ? String((item.milestone as { title?: unknown }).title ?? "")
              : null;
          issues.push({
            key,
            title: String(item.title ?? ""),
            state: item.state === "closed" ? "done" : "open",
            labels,
            url: typeof item.web_url === "string" ? item.web_url : null,
            milestone,
            meta,
          });
          edges.push(...parseInlineBlockDependencies(description, key));
          if (item.state !== "closed" && openItemsToProbe.length < REMOTE_DEP_PROBE_LIMIT) {
            openItemsToProbe.push({ iid, key });
          }
        }

        const depEdgeGroups = await mapWithConcurrency(
          openItemsToProbe,
          REMOTE_DEP_PROBE_CONCURRENCY,
          async ({ iid, key }) => {
            const linksRaw = await runCli(
              "glab",
              ["api", `projects/${encodedProject}/issues/${iid}/links`],
              input.repoCwd,
            ).catch(() => "[]");
            const found: Array<CoordinatorBlockEdge> = [];
            try {
              const links = JSON.parse(linksRaw) as Array<{ iid?: number; link_type?: string }>;
              for (const link of links) {
                if (typeof link.iid !== "number") continue;
                if (link.link_type === "is_blocked_by") {
                  found.push({ fromKey: `#${link.iid}`, toKey: key });
                } else if (link.link_type === "blocks") {
                  found.push({ fromKey: key, toKey: `#${link.iid}` });
                }
              }
            } catch {
              // Ignore malformed link response.
            }
            return found;
          },
        );
        for (const group of depEdgeGroups) {
          edges.push(...group);
        }

        return {
          backend: "gitlab",
          remoteSlug: input.ownerRepo,
          milestones,
          issues,
          edges,
        };
      });

      return {
        ...snapshot,
        issues: overlayExecutionBindings(input.store, projectId, snapshot.issues),
      };
    },
    createIssue: async (createInput) => {
      invalidateRemoteGraphCache(cachePrefix);
      const description = createInput.meta
        ? upsertBackchatIssueMeta(createInput.body ?? "", createInput.meta)
        : (createInput.body ?? "");
      const labels = [
        ...(createInput.labels ?? []),
        ...(createInput.meta?.isolation ? [`bc::isolation::${createInput.meta.isolation}`] : []),
        ...(createInput.meta?.route
          ? [`bc::route::${createInput.meta.route.providerInstanceId}`]
          : []),
      ];
      const args = [
        "api",
        "-X",
        "POST",
        `projects/${encodedProject}/issues`,
        "-f",
        `title=${createInput.title}`,
        "-f",
        `description=${description}`,
        ...(labels.length > 0 ? ["-f", `labels=${labels.join(",")}`] : []),
      ];
      const out = await runCli("glab", args, input.repoCwd);
      const created = JSON.parse(out) as { iid?: number; web_url?: string };
      return {
        key: `#${created.iid ?? 0}`,
        title: createInput.title,
        state: "open",
        labels,
        url: created.web_url ?? null,
        milestone: createInput.milestoneId ?? null,
        meta: createInput.meta ?? null,
      };
    },
    addBlockEdge: async ({ fromKey, toKey }) => {
      invalidateRemoteGraphCache(cachePrefix);
      const fromIid = parseIid(fromKey);
      const toIid = parseIid(toKey);
      await runCli(
        "glab",
        [
          "api",
          "-X",
          "POST",
          `projects/${encodedProject}/issues/${fromIid}/links`,
          "-f",
          `target_project_id=${input.ownerRepo}`,
          "-f",
          `target_issue_iid=${toIid}`,
          "-f",
          "link_type=blocks",
        ],
        input.repoCwd,
      );
    },
    updateIssueMeta: async ({ issueKey, meta }) => {
      invalidateRemoteGraphCache(cachePrefix);
      const iid = parseIid(issueKey);
      const raw = await runCli(
        "glab",
        ["api", `projects/${encodedProject}/issues/${iid}`],
        input.repoCwd,
      );
      const current = JSON.parse(raw) as { description?: string };
      const nextDescription = upsertBackchatIssueMeta(current.description ?? "", meta);
      await runCli(
        "glab",
        [
          "api",
          "-X",
          "PUT",
          `projects/${encodedProject}/issues/${iid}`,
          "-f",
          `description=${nextDescription}`,
        ],
        input.repoCwd,
      );
    },
    updateIssueState: async ({ issueKey, state }) => {
      const iid = parseIid(issueKey);
      const stateEvent = state === "done" ? "close" : "reopen";
      await runCli(
        "glab",
        [
          "api",
          "-X",
          "PUT",
          `projects/${encodedProject}/issues/${iid}`,
          "-f",
          `state_event=${stateEvent}`,
        ],
        input.repoCwd,
      );
    },
  };
}

export type LinearGraphqlFetch = (
  query: string,
  variables: Record<string, unknown>,
) => Promise<Record<string, unknown>>;

/**
 * Linear Issue Graph backend:
 * - Reads Project Milestones, Issues, native `IssueRelation(type: "blocks")`, and Attachment `metadata`.
 * - Writes native `issueRelationCreate` + `attachmentCreate` (`metadata: BackchatIssueMetaV1`).
 */
export function makeLinearIssueGraphBackend(input: {
  readonly teamKey: string;
  readonly linearProjectId?: string | null;
  readonly store: CoordinatorStore;
  readonly graphql: LinearGraphqlFetch;
}): IssueGraphBackend {
  const BACKCHAT_ATTACHMENT_TITLE = "Backchat Coordinator Metadata";
  const attachmentUrlFor = (identifier: string) =>
    `https://backchat.openma.ai/meta/v1/${encodeURIComponent(identifier)}`;

  return {
    kind: "linear",
    loadGraph: async ({ projectId }) => {
      const data = await input.graphql(
        `query BackchatCoordinatorGraph($teamKey: String!) {
          issues(filter: { team: { key: { eq: $teamKey } } }, first: 100) {
            nodes {
              id
              identifier
              title
              description
              priority
              url
              state { type }
              labels { nodes { name } }
              projectMilestone { id name }
              relations { nodes { type relatedIssue { identifier } } }
              attachments { nodes { title metadata } }
            }
          }
        }`,
        { teamKey: input.teamKey },
      );

      const rawNodes =
        (data.issues as { nodes?: Array<Record<string, unknown>> } | undefined)?.nodes ?? [];
      const edges: Array<CoordinatorBlockEdge> = [];
      const issues: Array<CoordinatorIssueNode> = [];
      const milestonesById = new Map<string, CoordinatorMilestoneRecord>();

      for (const node of rawNodes) {
        const key = String(node.identifier ?? "");
        if (!key) continue;
        const stateType = String((node.state as { type?: unknown } | undefined)?.type ?? "");
        const state: CoordinatorIssueRawState =
          stateType === "completed" || stateType === "canceled"
            ? "done"
            : stateType === "started"
              ? "in_progress"
              : "open";
        const labels = (
          (node.labels as { nodes?: Array<{ name?: string }> } | undefined)?.nodes ?? []
        )
          .map((label) => label.name ?? "")
          .filter((name) => name.length > 0);
        const milestoneObj = node.projectMilestone as
          | { id?: string; name?: string }
          | null
          | undefined;
        if (milestoneObj?.id && milestoneObj.name && !milestonesById.has(milestoneObj.id)) {
          milestonesById.set(milestoneObj.id, {
            id: milestoneObj.id,
            projectId,
            title: milestoneObj.name,
            description: "",
            maxConcurrency: 3,
            autopilot: false,
            updatedAt: "",
          });
        }

        // Prefer Linear's first-class structured Attachment `metadata`, falling back to description block.
        const attachments =
          (
            node.attachments as
              | { nodes?: Array<{ title?: string; metadata?: unknown }> }
              | undefined
          )?.nodes ?? [];
        const metaAttachment = attachments.find(
          (att) => att.title === BACKCHAT_ATTACHMENT_TITLE && att.metadata !== undefined,
        );
        const description = typeof node.description === "string" ? node.description : "";
        let meta: BackchatIssueMetaV1 | null = null;
        if (metaAttachment?.metadata && typeof metaAttachment.metadata === "object") {
          meta = parseBackchatIssueMeta(
            `<!-- backchat:meta:v1\n${JSON.stringify(metaAttachment.metadata)}\n-->`,
          );
        }
        if (meta === null) {
          meta = parseBackchatIssueMeta(description);
        }

        issues.push({
          key,
          title: String(node.title ?? ""),
          state,
          labels,
          priority: typeof node.priority === "number" ? node.priority : 100,
          url: typeof node.url === "string" ? node.url : null,
          milestone: milestoneObj?.name ?? null,
          meta,
        });

        const relations =
          (
            node.relations as
              | { nodes?: Array<{ type?: string; relatedIssue?: { identifier?: string } }> }
              | undefined
          )?.nodes ?? [];
        for (const rel of relations) {
          if (rel.type === "blocks" && rel.relatedIssue?.identifier) {
            edges.push({ fromKey: key, toKey: rel.relatedIssue.identifier });
          }
        }
        edges.push(...parseInlineBlockDependencies(description, key));
      }

      return {
        backend: "linear",
        remoteSlug: input.teamKey,
        milestones: [...milestonesById.values()],
        issues: overlayExecutionBindings(input.store, projectId, issues),
        edges,
      };
    },
    createIssue: async (createInput) => {
      const created = await input.graphql(
        `mutation BackchatCreateIssue($teamKey: String!, $title: String!, $description: String) {
          issueCreate(input: { teamId: $teamKey, title: $title, description: $description }) {
            issue { id identifier title url }
          }
        }`,
        {
          teamKey: input.teamKey,
          title: createInput.title,
          description: createInput.body ?? "",
        },
      );
      const issue = (
        created.issueCreate as { issue?: { id?: string; identifier?: string; url?: string } }
      )?.issue;
      const key = issue?.identifier ?? `${input.teamKey}-0`;
      if (issue?.id && createInput.meta) {
        await input.graphql(
          `mutation BackchatAttachMeta($issueId: String!, $title: String!, $url: String!, $metadata: JSONObject!) {
            attachmentCreate(input: { issueId: $issueId, title: $title, url: $url, metadata: $metadata }) {
              success
            }
          }`,
          {
            issueId: issue.id,
            title: BACKCHAT_ATTACHMENT_TITLE,
            url: attachmentUrlFor(key),
            metadata: createInput.meta,
          },
        );
      }
      return {
        key,
        title: createInput.title,
        state: "open",
        labels: createInput.labels ?? [],
        url: issue?.url ?? null,
        milestone: createInput.milestoneId ?? null,
        meta: createInput.meta ?? null,
      };
    },
    addBlockEdge: async ({ fromKey, toKey }) => {
      await input.graphql(
        `mutation BackchatCreateBlockRelation($issueId: String!, $relatedIssueId: String!) {
          issueRelationCreate(input: { issueId: $issueId, relatedIssueId: $relatedIssueId, type: blocks }) {
            success
          }
        }`,
        { issueId: fromKey, relatedIssueId: toKey },
      );
    },
    updateIssueMeta: async ({ issueKey, meta }) => {
      await input.graphql(
        `mutation BackchatUpsertMetaAttachment($issueId: String!, $title: String!, $url: String!, $metadata: JSONObject!) {
          attachmentCreate(input: { issueId: $issueId, title: $title, url: $url, metadata: $metadata }) {
            success
          }
        }`,
        {
          issueId: issueKey,
          title: BACKCHAT_ATTACHMENT_TITLE,
          url: attachmentUrlFor(issueKey),
          metadata: meta,
        },
      );
    },
    updateIssueState: async ({ issueKey, state }) => {
      await input.graphql(
        `mutation BackchatUpdateIssueState($id: String!, $stateId: String!) {
          issueUpdate(id: $id, input: { stateId: $stateId }) {
            success
          }
        }`,
        { id: issueKey, stateId: state },
      );
    },
  };
}

const BACKEND_DETECTION_CACHE_TTL_MS = 60_000;
const backendDetectionCache = new Map<
  string,
  { readonly expiresAt: number; readonly parsed: ParsedGitRemote | null; readonly authed: boolean }
>();

/** Auto-detects the authoritative IssueGraphBackend in priority order: Linear -> GitHub (gh) -> GitLab (glab) -> Local SQLite. */
export async function resolveProjectIssueGraphBackend(input: {
  readonly repoCwd: string;
  readonly store: CoordinatorStore;
  readonly linear?: { readonly teamKey: string; readonly graphql: LinearGraphqlFetch } | null;
  readonly runCli?: CliRunner;
}): Promise<IssueGraphBackend> {
  if (input.linear) {
    return makeLinearIssueGraphBackend({
      teamKey: input.linear.teamKey,
      store: input.store,
      graphql: input.linear.graphql,
    });
  }

  const runCli = input.runCli ?? defaultCliRunner;
  const useCache = input.runCli === undefined;
  const cached = useCache ? backendDetectionCache.get(input.repoCwd) : undefined;
  let parsed: ParsedGitRemote | null;
  let authed = false;

  if (cached && cached.expiresAt > DateTime.toEpochMillis(DateTime.nowUnsafe())) {
    parsed = cached.parsed;
    authed = cached.authed;
  } else {
    const remoteUrl =
      input.repoCwd.length > 0 && NodeFS.existsSync(input.repoCwd)
        ? await runCli("git", ["remote", "get-url", "origin"], input.repoCwd).catch(() => "")
        : "";
    parsed = parseGitRemoteUrl(remoteUrl);
    if (parsed?.kind === "github") {
      authed = await runCli("gh", ["auth", "status"], input.repoCwd)
        .then(() => true)
        .catch(() => false);
    } else if (parsed?.kind === "gitlab") {
      authed = await runCli("glab", ["auth", "status"], input.repoCwd)
        .then(() => true)
        .catch(() => false);
    }
    if (useCache) {
      backendDetectionCache.set(input.repoCwd, {
        expiresAt: DateTime.toEpochMillis(DateTime.nowUnsafe()) + BACKEND_DETECTION_CACHE_TTL_MS,
        parsed,
        authed,
      });
    }
  }

  if (parsed?.kind === "github" && authed) {
    return makeGitHubIssueGraphBackend({
      repoCwd: input.repoCwd,
      ownerRepo: parsed.ownerRepo,
      store: input.store,
      runCli,
    });
  }
  if (parsed?.kind === "gitlab" && authed) {
    return makeGitLabIssueGraphBackend({
      repoCwd: input.repoCwd,
      ownerRepo: parsed.ownerRepo,
      store: input.store,
      runCli,
    });
  }

  return makeLocalSqliteIssueGraphBackend(input.store);
}

const sharedCoordinatorStores = new Map<string, CoordinatorStore>();

export function getSharedCoordinatorStore(stateDir: string): CoordinatorStore {
  const dbPath = NodePath.join(stateDir, "coordinator-dag.sqlite");
  let existing = sharedCoordinatorStores.get(dbPath);
  if (!existing) {
    existing = new CoordinatorStore(dbPath);
    sharedCoordinatorStores.set(dbPath, existing);
  }
  return existing;
}
