// @effect-diagnostics nodeBuiltinImport:off - Uses node:fs, node:os, node:path, node:sqlite, and worker_threads for WAL-safe T3 Code database snapshots and atomic staging.
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeSqlite from "node:sqlite";
import * as NodeWorkerThreads from "node:worker_threads";

import {
  KeybindingRule,
  type T3MigrationCounts,
  type T3MigrationStatusResponse,
} from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Schema from "effect/Schema";

const decodeKeybindingRule = Schema.decodeUnknownOption(KeybindingRule);

const STAGING_DIR_NAME = ".t3-import-staging";
const READY_MANIFEST_NAME = "READY.json";
const APPLIED_MARKER_NAME = "t3-migration-applied.json";
const BACKUPS_DIR_NAME = "backups";
const DATABASE_FILE_NAME = "statev2.sqlite";
const CONFIG_FILES = [
  "settings.json",
  "keybindings.json",
  "client-settings.json",
  "desktop-settings.json",
] as const;
const AUTH_TABLES_TO_PRESERVE = [
  "auth_sessions",
  "auth_connect_devices",
  "auth_pairing_links",
] as const;

export class T3MigrationError extends Schema.TaggedError<T3MigrationError>()("T3MigrationError", {
  detail: Schema.String,
  cause: Schema.optional(Schema.Defect()),
}) {
  override get message(): string {
    return this.detail;
  }
}

interface StagingManifest {
  readonly version: 1;
  readonly stagedAt: string;
  readonly sourceDir: string;
  readonly counts: T3MigrationCounts;
  readonly copiedItems: readonly string[];
}

interface AppliedMarker {
  readonly appliedAt: string;
  readonly sourceDir: string;
  readonly backupDir: string;
  readonly counts: T3MigrationCounts;
}

export interface T3MigrationStageResult {
  readonly sourceDir: string;
  readonly targetDir: string;
  readonly counts: T3MigrationCounts;
  readonly copiedItems: readonly string[];
}

export interface T3MigrationApplyResult {
  readonly applied: boolean;
  readonly backupDir?: string;
  readonly sourceDir?: string;
  readonly counts?: T3MigrationCounts;
}

function realPathOrResolve(targetPath: string): string {
  const resolved = NodePath.resolve(targetPath);
  try {
    return NodeFS.realpathSync(resolved);
  } catch {
    return resolved;
  }
}

function resolveDefaultT3SourceDir(homeDir: string = NodeOS.homedir()): string {
  return NodePath.join(homeDir, ".t3", "userdata");
}

function resolveT3SourceDir(
  explicitSourceDir?: string,
  homeDir: string = NodeOS.homedir(),
): string {
  const candidate = explicitSourceDir?.trim();
  if (!candidate) {
    return resolveDefaultT3SourceDir(homeDir);
  }
  const resolved = NodePath.resolve(candidate);
  if (NodeFS.existsSync(NodePath.join(resolved, DATABASE_FILE_NAME))) {
    return resolved;
  }
  const nestedUserdata = NodePath.join(resolved, "userdata");
  if (NodeFS.existsSync(NodePath.join(nestedUserdata, DATABASE_FILE_NAME))) {
    return nestedUserdata;
  }
  return resolved;
}

function tableExists(db: NodeSqlite.DatabaseSync, tableName: string): boolean {
  const row = db
    .prepare("SELECT 1 AS ok FROM sqlite_master WHERE type = 'table' AND name = ?")
    .get(tableName) as { ok?: number } | undefined;
  return row?.ok === 1;
}

function countTableRows(db: NodeSqlite.DatabaseSync, tableName: string): number {
  if (!tableExists(db, tableName)) return 0;
  const row = db.prepare(`SELECT count(*) AS count FROM "${tableName}"`).get() as
    | { count?: number }
    | undefined;
  return typeof row?.count === "number" ? row.count : 0;
}

function readDatabaseCounts(dbPath: string): T3MigrationCounts {
  const db = new NodeSqlite.DatabaseSync(dbPath, { readOnly: true });
  try {
    const projects = countTableRows(db, "projection_projects");
    const threads = tableExists(db, "orchestration_v2_projection_threads")
      ? countTableRows(db, "orchestration_v2_projection_threads")
      : countTableRows(db, "projection_threads");
    const messages = tableExists(db, "orchestration_v2_projection_messages")
      ? countTableRows(db, "orchestration_v2_projection_messages")
      : countTableRows(db, "projection_thread_messages");
    const scheduledTasks = countTableRows(db, "scheduled_tasks");
    return { projects, threads, messages, scheduledTasks };
  } finally {
    db.close();
  }
}

function directoryHasEntries(dirPath: string): boolean {
  try {
    return NodeFS.readdirSync(dirPath).length > 0;
  } catch {
    return false;
  }
}

function readAppliedMarker(targetStateDir: string): AppliedMarker | null {
  try {
    const raw = NodeFS.readFileSync(NodePath.join(targetStateDir, APPLIED_MARKER_NAME), "utf8");
    const parsed = JSON.parse(raw) as Partial<AppliedMarker>;
    if (typeof parsed.appliedAt !== "string" || typeof parsed.sourceDir !== "string") {
      return null;
    }
    return {
      appliedAt: parsed.appliedAt,
      sourceDir: parsed.sourceDir,
      backupDir: typeof parsed.backupDir === "string" ? parsed.backupDir : "",
      counts: {
        projects: Number(parsed.counts?.projects ?? 0),
        threads: Number(parsed.counts?.threads ?? 0),
        messages: Number(parsed.counts?.messages ?? 0),
        scheduledTasks: Number(parsed.counts?.scheduledTasks ?? 0),
      },
    };
  } catch {
    return null;
  }
}

export function inspectT3MigrationSync(input: {
  readonly targetStateDir: string;
  readonly sourceDir?: string;
  readonly homeDir?: string;
}): T3MigrationStatusResponse {
  const sourceDir = resolveT3SourceDir(input.sourceDir, input.homeDir);
  const targetDir = NodePath.resolve(input.targetStateDir);
  const appliedMarker = readAppliedMarker(targetDir);
  const workflowsDir = NodePath.join(NodePath.dirname(sourceDir), "workflows");

  if (realPathOrResolve(sourceDir) === realPathOrResolve(targetDir)) {
    return {
      available: false,
      reason: "same_directory",
      sourceDir,
      targetDir,
      dbSizeBytes: 0,
      counts: null,
      hasSettings: false,
      hasKeybindings: false,
      hasThemes: false,
      hasAttachments: false,
      hasWorkflows: false,
      alreadyMigrated: appliedMarker !== null,
      lastMigratedAt: appliedMarker?.appliedAt ?? null,
    };
  }

  const dbPath = NodePath.join(sourceDir, DATABASE_FILE_NAME);
  if (!NodeFS.existsSync(dbPath)) {
    return {
      available: false,
      reason: "not_found",
      sourceDir,
      targetDir,
      dbSizeBytes: 0,
      counts: null,
      hasSettings: false,
      hasKeybindings: false,
      hasThemes: false,
      hasAttachments: false,
      hasWorkflows: false,
      alreadyMigrated: appliedMarker !== null,
      lastMigratedAt: appliedMarker?.appliedAt ?? null,
    };
  }

  let dbSizeBytes = 0;
  try {
    dbSizeBytes = NodeFS.statSync(dbPath).size;
  } catch {
    dbSizeBytes = 0;
  }

  let counts: T3MigrationCounts | null = null;
  let reason: string | null = null;
  try {
    counts = readDatabaseCounts(dbPath);
  } catch (error) {
    reason = error instanceof Error ? error.message : String(error);
  }

  return {
    available: counts !== null,
    reason,
    sourceDir,
    targetDir,
    dbSizeBytes,
    counts,
    hasSettings: NodeFS.existsSync(NodePath.join(sourceDir, "settings.json")),
    hasKeybindings: NodeFS.existsSync(NodePath.join(sourceDir, "keybindings.json")),
    hasThemes: directoryHasEntries(NodePath.join(sourceDir, "themes")),
    hasAttachments: directoryHasEntries(NodePath.join(sourceDir, "attachments")),
    hasWorkflows: directoryHasEntries(workflowsDir),
    alreadyMigrated: appliedMarker !== null,
    lastMigratedAt: appliedMarker?.appliedAt ?? null,
  };
}

// Runs WAL-safe VACUUM INTO off the main event loop and preserves Backchat's own paired device auth tables.
const snapshotAndPreserveAuthWorkerSource = `
const { workerData } = require("node:worker_threads");
const { DatabaseSync } = require("node:sqlite");
const fs = require("node:fs");

const { sourceDbPath, stagedDbPath, currentTargetDbPath, authTables } = workerData;

const sourceDb = new DatabaseSync(sourceDbPath, { readOnly: true });
try {
  sourceDb.exec("PRAGMA busy_timeout = 10000");
  sourceDb.prepare("VACUUM INTO ?").run(stagedDbPath);
} finally {
  sourceDb.close();
}

const tableExists = (db, tableName) => {
  const row = db
    .prepare("SELECT 1 AS ok FROM sqlite_master WHERE type = 'table' AND name = ?")
    .get(tableName);
  return row && row.ok === 1;
};

const getColumnNames = (db, tableName) => {
  const rows = db.prepare(\`PRAGMA table_info("\${tableName}")\`).all();
  return rows.map((row) => row.name);
};

const stagedDb = new DatabaseSync(stagedDbPath);
let targetDb = null;
try {
  stagedDb.exec("PRAGMA journal_mode = DELETE");
  stagedDb.exec("BEGIN IMMEDIATE");
  if (currentTargetDbPath && fs.existsSync(currentTargetDbPath)) {
    targetDb = new DatabaseSync(currentTargetDbPath, { readOnly: true });
    targetDb.exec("PRAGMA busy_timeout = 5000");
  }

  for (const tableName of authTables) {
    if (!tableExists(stagedDb, tableName)) continue;
    stagedDb.exec(\`DELETE FROM "\${tableName}"\`);
    if (!targetDb || !tableExists(targetDb, tableName)) continue;

    const stagedCols = getColumnNames(stagedDb, tableName);
    const targetCols = new Set(getColumnNames(targetDb, tableName));
    const sharedCols = stagedCols.filter((col) => targetCols.has(col));
    if (sharedCols.length === 0) continue;

    const colList = sharedCols.map((col) => \`"\${col}"\`).join(", ");
    const placeholders = sharedCols.map(() => "?").join(", ");
    const rows = targetDb.prepare(\`SELECT \${colList} FROM "\${tableName}"\`).all();
    const insertStmt = stagedDb.prepare(
      \`INSERT OR REPLACE INTO "\${tableName}" (\${colList}) VALUES (\${placeholders})\`,
    );
    for (const row of rows) {
      insertStmt.run(...sharedCols.map((col) => row[col]));
    }
  }
  stagedDb.exec("COMMIT");
} catch (err) {
  try {
    stagedDb.exec("ROLLBACK");
  } catch {}
  throw err;
} finally {
  if (targetDb) {
    try {
      targetDb.close();
    } catch {}
  }
  stagedDb.close();
}
`;

const runDatabaseSnapshotWorker = Effect.fn("t3Migration.runDatabaseSnapshotWorker")(
  function* (input: {
    readonly sourceDbPath: string;
    readonly stagedDbPath: string;
    readonly currentTargetDbPath: string;
  }) {
    yield* Effect.callback<void, T3MigrationError>((resume) => {
      const fail = (cause: unknown) =>
        resume(
          Effect.fail(
            new T3MigrationError({
              detail:
                cause instanceof Error
                  ? `Failed to snapshot T3 Code database: ${cause.message}`
                  : `Failed to snapshot T3 Code database: ${String(cause)}`,
              cause,
            }),
          ),
        );

      const worker = new NodeWorkerThreads.Worker(snapshotAndPreserveAuthWorkerSource, {
        eval: true,
        workerData: {
          sourceDbPath: input.sourceDbPath,
          stagedDbPath: input.stagedDbPath,
          currentTargetDbPath: input.currentTargetDbPath,
          authTables: [...AUTH_TABLES_TO_PRESERVE],
        },
      });
      worker.once("error", fail);
      worker.once("exit", (code) =>
        code === 0
          ? resume(Effect.void)
          : fail(new Error(`Snapshot worker exited with code ${code}`)),
      );
      return Effect.promise(() => worker.terminate().then(() => undefined));
    });
  },
);

function copyKeybindingsSanitized(srcFile: string, destFile: string): void {
  const raw = NodeFS.readFileSync(srcFile, "utf8");
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    NodeFS.copyFileSync(srcFile, destFile);
    return;
  }
  if (!Array.isArray(parsed)) {
    NodeFS.copyFileSync(srcFile, destFile);
    return;
  }
  const compatible = parsed.filter((entry) => decodeKeybindingRule(entry)._tag === "Some");
  NodeFS.writeFileSync(destFile, `${JSON.stringify(compatible, null, 2)}\n`, "utf8");
}

function copyDirectoryRecursive(srcDir: string, destDir: string): void {
  NodeFS.mkdirSync(destDir, { recursive: true });
  NodeFS.cpSync(srcDir, destDir, { recursive: true, force: true });
}

export const stageT3Migration = Effect.fn("t3Migration.stage")(function* (input: {
  readonly targetStateDir: string;
  readonly sourceDir?: string;
  readonly homeDir?: string;
}): Effect.fn.Return<T3MigrationStageResult, T3MigrationError> {
  const status = inspectT3MigrationSync(input);
  if (!status.available || status.counts === null) {
    return yield* new T3MigrationError({
      detail:
        status.reason === "same_directory"
          ? "Source T3 Code directory is the same as the Backchat state directory."
          : status.reason === "not_found"
            ? `No T3 Code database found at ${NodePath.join(status.sourceDir, DATABASE_FILE_NAME)}.`
            : `Could not read T3 Code database: ${status.reason ?? "unknown error"}`,
    });
  }

  const targetDir = status.targetDir;
  const sourceDir = status.sourceDir;
  const stagingDir = NodePath.join(targetDir, STAGING_DIR_NAME);
  const stagedDbPath = NodePath.join(stagingDir, DATABASE_FILE_NAME);
  const sourceDbPath = NodePath.join(sourceDir, DATABASE_FILE_NAME);
  const currentTargetDbPath = NodePath.join(targetDir, DATABASE_FILE_NAME);

  yield* Effect.try({
    try: () => {
      NodeFS.mkdirSync(targetDir, { recursive: true });
      NodeFS.rmSync(stagingDir, { recursive: true, force: true });
      NodeFS.mkdirSync(stagingDir, { recursive: true });
    },
    catch: (cause) =>
      new T3MigrationError({
        detail: `Could not prepare staging directory: ${cause instanceof Error ? cause.message : String(cause)}`,
        cause,
      }),
  });

  yield* runDatabaseSnapshotWorker({
    sourceDbPath,
    stagedDbPath,
    currentTargetDbPath,
  }).pipe(
    Effect.tapError(() =>
      Effect.sync(() => {
        try {
          NodeFS.rmSync(stagingDir, { recursive: true, force: true });
        } catch {
          // Best-effort cleanup of failed staging directory.
        }
      }),
    ),
  );

  const copiedItems = yield* Effect.try({
    try: () => {
      const items: string[] = [DATABASE_FILE_NAME];
      for (const fileName of CONFIG_FILES) {
        const srcFile = NodePath.join(sourceDir, fileName);
        if (NodeFS.existsSync(srcFile)) {
          const destFile = NodePath.join(stagingDir, fileName);
          if (fileName === "keybindings.json") {
            copyKeybindingsSanitized(srcFile, destFile);
          } else {
            NodeFS.copyFileSync(srcFile, destFile);
          }
          items.push(fileName);
        }
      }

      const srcThemes = NodePath.join(sourceDir, "themes");
      if (directoryHasEntries(srcThemes)) {
        copyDirectoryRecursive(srcThemes, NodePath.join(stagingDir, "themes"));
        items.push("themes");
      }

      const srcAttachments = NodePath.join(sourceDir, "attachments");
      if (directoryHasEntries(srcAttachments)) {
        copyDirectoryRecursive(srcAttachments, NodePath.join(stagingDir, "attachments"));
        items.push("attachments");
      }

      const srcWorkflows = NodePath.join(NodePath.dirname(sourceDir), "workflows");
      if (directoryHasEntries(srcWorkflows)) {
        copyDirectoryRecursive(srcWorkflows, NodePath.join(stagingDir, "workflows"));
        items.push("workflows");
      }

      const manifest: StagingManifest = {
        version: 1,
        stagedAt: new Date().toISOString(),
        sourceDir,
        counts: status.counts!,
        copiedItems: items,
      };
      const tmpManifest = NodePath.join(stagingDir, `${READY_MANIFEST_NAME}.tmp`);
      const finalManifest = NodePath.join(stagingDir, READY_MANIFEST_NAME);
      NodeFS.writeFileSync(tmpManifest, `${JSON.stringify(manifest, null, 2)}\n`, { mode: 0o600 });
      NodeFS.renameSync(tmpManifest, finalManifest);
      return items;
    },
    catch: (cause) =>
      new T3MigrationError({
        detail: `Failed to stage T3 Code files: ${cause instanceof Error ? cause.message : String(cause)}`,
        cause,
      }),
  });

  return {
    sourceDir,
    targetDir,
    counts: status.counts,
    copiedItems,
  };
});

function moveIfExists(srcPath: string, destPath: string): void {
  if (!NodeFS.existsSync(srcPath)) return;
  NodeFS.mkdirSync(NodePath.dirname(destPath), { recursive: true });
  NodeFS.renameSync(srcPath, destPath);
}

/**
 * Applies a completed staged T3 Code import before SQLite opens `statev2.sqlite`.
 * Existing Backchat files are moved into `<stateDir>/backups/pre-t3-import-<timestamp>/`.
 */
export const applyPendingT3Import = Effect.fn("t3Migration.applyPending")(function* (
  dbPath: string,
): Effect.fn.Return<T3MigrationApplyResult, T3MigrationError> {
  const targetStateDir = NodePath.dirname(NodePath.resolve(dbPath));
  const stagingDir = NodePath.join(targetStateDir, STAGING_DIR_NAME);
  const manifestPath = NodePath.join(stagingDir, READY_MANIFEST_NAME);
  const stagedDbPath = NodePath.join(stagingDir, DATABASE_FILE_NAME);

  if (!NodeFS.existsSync(manifestPath) || !NodeFS.existsSync(stagedDbPath)) {
    return { applied: false };
  }

  return yield* Effect.try({
    try: () => {
      const manifest = JSON.parse(NodeFS.readFileSync(manifestPath, "utf8")) as StagingManifest;
      const timestamp = new Date().toISOString().replaceAll(/[:.]/g, "-");
      const backupDir = NodePath.join(
        targetStateDir,
        BACKUPS_DIR_NAME,
        `pre-t3-import-${timestamp}`,
      );
      NodeFS.mkdirSync(backupDir, { recursive: true });

      // Back up existing database and WAL sidecars.
      for (const dbSidecar of [
        DATABASE_FILE_NAME,
        `${DATABASE_FILE_NAME}-wal`,
        `${DATABASE_FILE_NAME}-shm`,
      ]) {
        moveIfExists(NodePath.join(targetStateDir, dbSidecar), NodePath.join(backupDir, dbSidecar));
      }

      // Swap staged database into place.
      NodeFS.renameSync(stagedDbPath, NodePath.join(targetStateDir, DATABASE_FILE_NAME));

      // Swap config JSON files.
      for (const fileName of CONFIG_FILES) {
        const stagedFile = NodePath.join(stagingDir, fileName);
        if (!NodeFS.existsSync(stagedFile)) continue;
        moveIfExists(NodePath.join(targetStateDir, fileName), NodePath.join(backupDir, fileName));
        NodeFS.renameSync(stagedFile, NodePath.join(targetStateDir, fileName));
      }

      // Swap themes directory.
      const stagedThemes = NodePath.join(stagingDir, "themes");
      if (NodeFS.existsSync(stagedThemes)) {
        moveIfExists(NodePath.join(targetStateDir, "themes"), NodePath.join(backupDir, "themes"));
        NodeFS.renameSync(stagedThemes, NodePath.join(targetStateDir, "themes"));
      }

      // Merge attachments (preserves any Backchat-only attachments while adding all T3 attachments).
      const stagedAttachments = NodePath.join(stagingDir, "attachments");
      if (NodeFS.existsSync(stagedAttachments)) {
        copyDirectoryRecursive(stagedAttachments, NodePath.join(targetStateDir, "attachments"));
      }

      // Merge workflows into `<baseDir>/workflows`.
      const stagedWorkflows = NodePath.join(stagingDir, "workflows");
      if (NodeFS.existsSync(stagedWorkflows)) {
        const targetWorkflowsDir = NodePath.join(NodePath.dirname(targetStateDir), "workflows");
        copyDirectoryRecursive(stagedWorkflows, targetWorkflowsDir);
      }

      const appliedMarker: AppliedMarker = {
        appliedAt: new Date().toISOString(),
        sourceDir: manifest.sourceDir,
        backupDir,
        counts: manifest.counts,
      };
      const tmpMarker = NodePath.join(targetStateDir, `${APPLIED_MARKER_NAME}.tmp`);
      const finalMarker = NodePath.join(targetStateDir, APPLIED_MARKER_NAME);
      NodeFS.writeFileSync(tmpMarker, `${JSON.stringify(appliedMarker, null, 2)}\n`, {
        mode: 0o600,
      });
      NodeFS.renameSync(tmpMarker, finalMarker);

      NodeFS.rmSync(stagingDir, { recursive: true, force: true });

      return {
        applied: true,
        backupDir,
        sourceDir: manifest.sourceDir,
        counts: manifest.counts,
      };
    },
    catch: (cause) =>
      new T3MigrationError({
        detail: `Failed to apply staged T3 Code import: ${cause instanceof Error ? cause.message : String(cause)}`,
        cause,
      }),
  });
});
