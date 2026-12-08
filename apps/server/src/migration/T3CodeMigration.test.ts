// @effect-diagnostics nodeBuiltinImport:off - Tests SQLite WAL snapshot, auth preservation, and atomic swap on temp directories.
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeSqlite from "node:sqlite";

import { assert, it } from "@effect/vitest";
import * as Effect from "effect/Effect";

import {
  applyPendingT3Import,
  inspectT3MigrationSync,
  stageT3Migration,
} from "./T3CodeMigration.ts";

function createT3FixtureDb(dbPath: string, opts?: { readonly withT3Session?: boolean }) {
  const db = new NodeSqlite.DatabaseSync(dbPath);
  try {
    db.exec(`
      PRAGMA journal_mode = WAL;
      CREATE TABLE projection_projects (id TEXT PRIMARY KEY, name TEXT NOT NULL);
      CREATE TABLE orchestration_v2_projection_threads (id TEXT PRIMARY KEY, title TEXT NOT NULL);
      CREATE TABLE orchestration_v2_projection_messages (id TEXT PRIMARY KEY, body TEXT NOT NULL);
      CREATE TABLE scheduled_tasks (id TEXT PRIMARY KEY, name TEXT NOT NULL);
      CREATE TABLE auth_sessions (session_id TEXT PRIMARY KEY, role TEXT NOT NULL);
      CREATE TABLE auth_connect_devices (device_id TEXT PRIMARY KEY, label TEXT NOT NULL);
      CREATE TABLE auth_pairing_links (id TEXT PRIMARY KEY, token TEXT NOT NULL);
      INSERT INTO projection_projects VALUES ('p1', 'mabox'), ('p2', 'backchat');
      INSERT INTO orchestration_v2_projection_threads VALUES ('t1', 'Thread 1'), ('t2', 'Thread 2'), ('t3', 'Thread 3');
      INSERT INTO orchestration_v2_projection_messages VALUES ('m1', 'hello'), ('m2', 'world');
      INSERT INTO scheduled_tasks VALUES ('s1', 'nightly');
    `);
    if (opts?.withT3Session !== false) {
      db.exec(`
        INSERT INTO auth_sessions VALUES ('t3-old-session', 'owner');
        INSERT INTO auth_connect_devices VALUES ('t3-old-device', 'Old Phone');
        INSERT INTO auth_pairing_links VALUES ('t3-old-link', 'secret-t3');
      `);
    }
  } finally {
    db.close();
  }
}

function createBackchatFixtureDb(dbPath: string) {
  const db = new NodeSqlite.DatabaseSync(dbPath);
  try {
    db.exec(`
      PRAGMA journal_mode = WAL;
      CREATE TABLE projection_projects (id TEXT PRIMARY KEY, name TEXT NOT NULL);
      CREATE TABLE auth_sessions (session_id TEXT PRIMARY KEY, role TEXT NOT NULL);
      CREATE TABLE auth_connect_devices (device_id TEXT PRIMARY KEY, label TEXT NOT NULL);
      CREATE TABLE auth_pairing_links (id TEXT PRIMARY KEY, token TEXT NOT NULL);
      INSERT INTO projection_projects VALUES ('bc-only', 'temp');
      INSERT INTO auth_sessions VALUES ('bc-iphone-session', 'owner');
      INSERT INTO auth_connect_devices VALUES ('bc-iphone-device', 'My iPhone');
      INSERT INTO auth_pairing_links VALUES ('bc-active-link', 'secret-bc');
    `);
  } finally {
    db.close();
  }
}

it.effect("inspects, stages, preserves Backchat auth, and atomically applies T3 Code import", () =>
  Effect.gen(function* () {
    const tempRoot = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "backchat-t3-migrate-"));
    try {
      const t3Base = NodePath.join(tempRoot, ".t3");
      const t3Userdata = NodePath.join(t3Base, "userdata");
      const backchatBase = NodePath.join(tempRoot, ".backchat");
      const backchatUserdata = NodePath.join(backchatBase, "userdata");
      NodeFS.mkdirSync(NodePath.join(t3Userdata, "themes"), { recursive: true });
      NodeFS.mkdirSync(NodePath.join(t3Userdata, "attachments"), { recursive: true });
      NodeFS.mkdirSync(NodePath.join(t3Base, "workflows"), { recursive: true });
      NodeFS.mkdirSync(backchatUserdata, { recursive: true });

      createT3FixtureDb(NodePath.join(t3Userdata, "statev2.sqlite"));
      createBackchatFixtureDb(NodePath.join(backchatUserdata, "statev2.sqlite"));

      NodeFS.writeFileSync(NodePath.join(t3Userdata, "settings.json"), '{"theme":"t3-dark"}');
      NodeFS.writeFileSync(
        NodePath.join(t3Userdata, "keybindings.json"),
        JSON.stringify([
          { key: "mod+k", command: "commandPalette.toggle" },
          { key: "mod+enter", command: "composer.sendAndNextThread" },
        ]),
      );
      NodeFS.writeFileSync(NodePath.join(t3Userdata, "themes", "nord.json"), '{"name":"Nord"}');
      NodeFS.writeFileSync(NodePath.join(t3Userdata, "attachments", "img.png"), "png-bytes");
      NodeFS.writeFileSync(NodePath.join(t3Base, "workflows", "ci.py"), "# workflow");
      NodeFS.writeFileSync(NodePath.join(t3Userdata, "environment-id"), "t3-env-id");
      NodeFS.writeFileSync(NodePath.join(backchatUserdata, "environment-id"), "backchat-env-id");
      NodeFS.writeFileSync(NodePath.join(backchatUserdata, "settings.json"), '{"theme":"old"}');

      // 1. Inspect detects counts and artifacts accurately.
      const status = inspectT3MigrationSync({
        targetStateDir: backchatUserdata,
        sourceDir: t3Base,
      });
      assert.equal(status.available, true);
      assert.equal(status.alreadyMigrated, false);
      assert.deepEqual(status.counts, {
        projects: 2,
        threads: 3,
        messages: 2,
        scheduledTasks: 1,
      });
      assert.equal(status.hasSettings, true);
      assert.equal(status.hasKeybindings, true);
      assert.equal(status.hasThemes, true);
      assert.equal(status.hasAttachments, true);
      assert.equal(status.hasWorkflows, true);

      // 2. Same-directory guard refuses self-migration.
      const sameDirStatus = inspectT3MigrationSync({
        targetStateDir: t3Userdata,
        sourceDir: t3Userdata,
      });
      assert.equal(sameDirStatus.available, false);
      assert.equal(sameDirStatus.reason, "same_directory");

      // 3. Stage & apply atomically.
      const staged = yield* stageT3Migration({
        targetStateDir: backchatUserdata,
        sourceDir: t3Base,
      });
      assert.equal(staged.counts.projects, 2);
      assert.equal(staged.counts.threads, 3);

      const applied = yield* applyPendingT3Import(
        NodePath.join(backchatUserdata, "statev2.sqlite"),
      );
      assert.equal(applied.applied, true);
      assert.isDefined(applied.backupDir);
      assert.equal(NodeFS.existsSync(NodePath.join(applied.backupDir!, "statev2.sqlite")), true);
      assert.equal(NodeFS.existsSync(NodePath.join(applied.backupDir!, "settings.json")), true);

      // 4. Verify migrated DB has T3 projects/threads AND Backchat's own auth sessions (not T3's).
      const migratedDb = new NodeSqlite.DatabaseSync(
        NodePath.join(backchatUserdata, "statev2.sqlite"),
        { readOnly: true },
      );
      try {
        const projects = migratedDb
          .prepare("SELECT id FROM projection_projects ORDER BY id")
          .all() as Array<{
          id: string;
        }>;
        assert.deepEqual(
          projects.map((p) => p.id),
          ["p1", "p2"],
        );
        const sessions = migratedDb
          .prepare("SELECT session_id FROM auth_sessions ORDER BY session_id")
          .all() as Array<{ session_id: string }>;
        assert.deepEqual(
          sessions.map((s) => s.session_id),
          ["bc-iphone-session"],
        );
        const devices = migratedDb
          .prepare("SELECT device_id FROM auth_connect_devices")
          .all() as Array<{ device_id: string }>;
        assert.deepEqual(
          devices.map((d) => d.device_id),
          ["bc-iphone-device"],
        );
      } finally {
        migratedDb.close();
      }

      // 5. Verify Backchat identity stayed untouched, configs/themes/attachments/workflows migrated, and T3 source untouched.
      assert.equal(
        NodeFS.readFileSync(NodePath.join(backchatUserdata, "environment-id"), "utf8"),
        "backchat-env-id",
      );
      assert.equal(
        NodeFS.readFileSync(NodePath.join(backchatUserdata, "settings.json"), "utf8"),
        '{"theme":"t3-dark"}',
      );
      assert.deepEqual(
        JSON.parse(
          NodeFS.readFileSync(NodePath.join(backchatUserdata, "keybindings.json"), "utf8"),
        ),
        [{ key: "mod+k", command: "commandPalette.toggle" }],
      );
      assert.equal(
        NodeFS.readFileSync(NodePath.join(backchatUserdata, "themes", "nord.json"), "utf8"),
        '{"name":"Nord"}',
      );
      assert.equal(
        NodeFS.readFileSync(NodePath.join(backchatUserdata, "attachments", "img.png"), "utf8"),
        "png-bytes",
      );
      assert.equal(
        NodeFS.readFileSync(NodePath.join(backchatBase, "workflows", "ci.py"), "utf8"),
        "# workflow",
      );
      assert.equal(
        NodeFS.readFileSync(NodePath.join(t3Userdata, "settings.json"), "utf8"),
        '{"theme":"t3-dark"}',
      );

      // 6. Inspect after apply reports alreadyMigrated = true.
      const postStatus = inspectT3MigrationSync({
        targetStateDir: backchatUserdata,
        sourceDir: t3Base,
      });
      assert.equal(postStatus.alreadyMigrated, true);
      assert.isNotNull(postStatus.lastMigratedAt);
    } finally {
      NodeFS.rmSync(tempRoot, { recursive: true, force: true });
    }
  }),
);
