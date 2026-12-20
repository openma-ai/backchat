// oxlint-disable effecttsgo/node-builtin-import -- Tests SQLite WAL snapshot, auth preservation, and atomic swap on temp directories.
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

      // Provider profiles (Antigravity isolated GEMINI_HOME + bulky dirs that must be skipped).
      const agyProfileDir = NodePath.join(
        t3Userdata,
        "providers",
        "antigravity",
        "ac0a3dfd6dddb20962cecff6ee5fe65e19d3923be20e52c5ab52ff877f7e4c32",
      );
      NodeFS.mkdirSync(NodePath.join(agyProfileDir, "antigravity-acp", "cache"), {
        recursive: true,
      });
      NodeFS.mkdirSync(NodePath.join(agyProfileDir, "antigravity-acp", "brain", "huge-session"), {
        recursive: true,
      });
      NodeFS.mkdirSync(NodePath.join(agyProfileDir, "antigravity-acp", "conversations"), {
        recursive: true,
      });
      NodeFS.mkdirSync(NodePath.join(agyProfileDir, "config"), { recursive: true });
      NodeFS.writeFileSync(
        NodePath.join(agyProfileDir, "t3-runtime-modes.json"),
        '{"authMethod":"oauth-personal","modes":["auto"]}',
      );
      NodeFS.writeFileSync(
        NodePath.join(agyProfileDir, "antigravity-acp", "antigravity-oauth-token"),
        "oauth-token-fixture",
      );
      NodeFS.writeFileSync(
        NodePath.join(agyProfileDir, "antigravity-acp", "cache", "acp-auth-state.json"),
        '{"methodId":"oauth-personal"}',
      );
      NodeFS.writeFileSync(
        NodePath.join(agyProfileDir, "antigravity-acp", "brain", "huge-session", "dump.bin"),
        "skip-me",
      );
      NodeFS.writeFileSync(
        NodePath.join(agyProfileDir, "antigravity-acp", "conversations", "conv1.pb"),
        "skip-me",
      );
      NodeFS.writeFileSync(NodePath.join(agyProfileDir, "config", "config.json"), '{"ok":true}');

      // Provider OAuth secrets vs server identity secrets.
      NodeFS.mkdirSync(NodePath.join(t3Userdata, "secrets"), { recursive: true });
      NodeFS.writeFileSync(
        NodePath.join(t3Userdata, "secrets", "provider-auth-deadbeef.bin"),
        "codex-oauth-secret",
      );
      NodeFS.writeFileSync(
        NodePath.join(t3Userdata, "secrets", "server-signing-key.bin"),
        "t3-server-key",
      );
      NodeFS.mkdirSync(NodePath.join(backchatUserdata, "secrets"), { recursive: true });
      NodeFS.writeFileSync(
        NodePath.join(backchatUserdata, "secrets", "server-signing-key.bin"),
        "backchat-server-key",
      );

      // Model manifest + provider status caches + managed tools.
      NodeFS.writeFileSync(
        NodePath.join(t3Userdata, "model-manifest.json"),
        '{"fetchedAtMs":123,"manifest":{"version":1}}',
      );
      NodeFS.mkdirSync(NodePath.join(t3Base, "caches", "worktree-checkouts"), { recursive: true });
      NodeFS.writeFileSync(
        NodePath.join(t3Base, "caches", "antigravity.json"),
        '{"instanceId":"antigravity","models":[{"slug":"gemini-4-carbon"}]}',
      );
      NodeFS.writeFileSync(
        NodePath.join(t3Base, "caches", "worktree-checkouts", "ignore.txt"),
        "skip-subdir",
      );

      const agyToolVersionDir = NodePath.join(
        t3Base,
        "tools",
        "antigravity-acp",
        "darwin-arm64",
        "versions",
        "0c48778d",
      );
      NodeFS.mkdirSync(agyToolVersionDir, { recursive: true });
      NodeFS.writeFileSync(
        NodePath.join(t3Base, "tools", "antigravity-acp", "darwin-arm64", "active.json"),
        '{"releaseId":"0c48778d"}',
      );
      const agyBinPath = NodePath.join(agyToolVersionDir, "antigravity");
      NodeFS.writeFileSync(agyBinPath, "#!/bin/sh\necho ok\n");
      if (NodePath.sep === "/") {
        NodeFS.chmodSync(agyBinPath, 0o755);
      }
      NodeFS.mkdirSync(NodePath.join(t3Base, "tools", "chrome-headless-shell"), {
        recursive: true,
      });
      NodeFS.writeFileSync(
        NodePath.join(t3Base, "tools", "chrome-headless-shell", "chrome"),
        "skip-browser",
      );

      createT3FixtureDb(NodePath.join(t3Userdata, "statev2.sqlite"));
      createBackchatFixtureDb(NodePath.join(backchatUserdata, "statev2.sqlite"));

      NodeFS.writeFileSync(NodePath.join(t3Userdata, "settings.json"), '{"theme":"t3-dark"}');
      NodeFS.writeFileSync(
        NodePath.join(t3Userdata, "keybindings.json"),
        JSON.stringify([
          { key: "mod+k", command: "commandPalette.toggle" },
          { key: "mod+enter", command: "composer.unknownFutureCommand" },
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

      // 5b. Verify Antigravity profile auth/config, model manifest, caches, provider secrets, and managed runtime migrated safely.
      const migratedAgyProfile = NodePath.join(
        backchatUserdata,
        "providers",
        "antigravity",
        "ac0a3dfd6dddb20962cecff6ee5fe65e19d3923be20e52c5ab52ff877f7e4c32",
      );
      assert.equal(
        NodeFS.readFileSync(
          NodePath.join(migratedAgyProfile, "antigravity-acp", "antigravity-oauth-token"),
          "utf8",
        ),
        "oauth-token-fixture",
      );
      assert.equal(
        NodeFS.readFileSync(
          NodePath.join(migratedAgyProfile, "antigravity-acp", "cache", "acp-auth-state.json"),
          "utf8",
        ),
        '{"methodId":"oauth-personal"}',
      );
      assert.equal(
        NodeFS.existsSync(NodePath.join(migratedAgyProfile, "antigravity-acp", "brain")),
        false,
      );
      assert.equal(
        NodeFS.existsSync(NodePath.join(migratedAgyProfile, "antigravity-acp", "conversations")),
        false,
      );
      assert.equal(
        NodeFS.readFileSync(NodePath.join(backchatUserdata, "model-manifest.json"), "utf8"),
        '{"fetchedAtMs":123,"manifest":{"version":1}}',
      );
      assert.equal(
        NodeFS.readFileSync(NodePath.join(backchatBase, "caches", "antigravity.json"), "utf8"),
        '{"instanceId":"antigravity","models":[{"slug":"gemini-4-carbon"}]}',
      );
      assert.equal(
        NodeFS.existsSync(NodePath.join(backchatBase, "caches", "worktree-checkouts")),
        false,
      );
      assert.equal(
        NodeFS.readFileSync(
          NodePath.join(backchatUserdata, "secrets", "provider-auth-deadbeef.bin"),
          "utf8",
        ),
        "codex-oauth-secret",
      );
      assert.equal(
        NodeFS.readFileSync(
          NodePath.join(backchatUserdata, "secrets", "server-signing-key.bin"),
          "utf8",
        ),
        "backchat-server-key",
      );
      const migratedAgyBin = NodePath.join(
        backchatBase,
        "tools",
        "antigravity-acp",
        "darwin-arm64",
        "versions",
        "0c48778d",
        "antigravity",
      );
      assert.equal(NodeFS.existsSync(migratedAgyBin), true);
      if (NodePath.sep === "/") {
        assert.notEqual(NodeFS.statSync(migratedAgyBin).mode & 0o111, 0);
      }
      assert.equal(
        NodeFS.existsSync(NodePath.join(backchatBase, "tools", "chrome-headless-shell")),
        false,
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
