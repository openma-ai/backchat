// oxlint-disable effecttsgo/node-builtin-import -- CLI reads default ~/.backchat state dir and runs T3 Code migration.
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import * as Config from "effect/Config";
import * as Console from "effect/Console";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import { Command, Flag } from "effect/cli";

import {
  applyPendingT3Import,
  inspectT3MigrationSync,
  stageT3Migration,
} from "../migration/T3CodeMigration.ts";
import { baseDirFlag } from "./config.ts";

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

const resolveBackchatStateDir = Effect.fn("migrate.resolveBackchatStateDir")(function* (
  explicitBaseDir: string | undefined,
) {
  const trimmedExplicit = explicitBaseDir?.trim();
  if (trimmedExplicit && trimmedExplicit.length > 0) {
    return NodePath.join(NodePath.resolve(trimmedExplicit), "userdata");
  }
  const envHome = yield* Config.String("T3CODE_HOME").pipe(Config.option);
  const envTrimmed = Option.getOrUndefined(envHome)?.trim();
  const baseDir =
    envTrimmed && envTrimmed.length > 0
      ? NodePath.resolve(envTrimmed)
      : NodePath.join(NodeOS.homedir(), ".backchat");
  return NodePath.join(baseDir, "userdata");
});

const sourceFlag = Flag.String("source").pipe(
  Flag.optional,
  Flag.withDescription("Path to T3 Code home (~/.t3) or userdata directory (~/.t3/userdata)"),
);

const dryRunFlag = Flag.Boolean("dry-run").pipe(
  Flag.withDefault(false),
  Flag.withDescription("Inspect what would be imported without modifying any files"),
);

const migrateT3Command = Command.make(
  "t3",
  {
    baseDir: baseDirFlag,
    source: sourceFlag,
    dryRun: dryRunFlag,
  },
  ({ baseDir, source, dryRun }) =>
    Effect.gen(function* () {
      const targetStateDir = yield* resolveBackchatStateDir(Option.getOrUndefined(baseDir));
      const sourceDir = Option.getOrUndefined(source);
      const status = inspectT3MigrationSync({
        targetStateDir,
        ...(sourceDir ? { sourceDir } : {}),
      });

      if (!status.available || status.counts === null) {
        yield* Console.error(
          `Cannot import from T3 Code (${status.sourceDir}): ${status.reason ?? "unavailable"}`,
        );
        return;
      }

      yield* Console.log(`Source:   ${status.sourceDir}`);
      yield* Console.log(`Target:   ${status.targetDir}`);
      yield* Console.log(
        `Database: ${formatBytes(status.dbSizeBytes)} (${status.counts.projects} projects, ${status.counts.threads} threads, ${status.counts.messages} messages, ${status.counts.scheduledTasks} scheduled tasks)`,
      );

      if (dryRun) {
        yield* Console.log("Dry run complete. No files were modified.");
        return;
      }

      yield* Console.log("Creating WAL-safe snapshot and preserving Backchat paired sessions...");
      const staged = yield* stageT3Migration({
        targetStateDir,
        ...(sourceDir ? { sourceDir } : {}),
      });

      const applied = yield* applyPendingT3Import(NodePath.join(targetStateDir, "statev2.sqlite"));
      yield* Console.log(`Imported items: ${staged.copiedItems.join(", ")}`);
      if (applied.applied && applied.backupDir) {
        yield* Console.log(`Backup saved:   ${applied.backupDir}`);
      }
      yield* Console.log(
        "Migration complete. Original ~/.t3 data was not modified. Restart Backchat if it is currently running.",
      );
    }),
).pipe(Command.withDescription("Import projects, threads, and settings from T3 Code (~/.t3)"));

export const migrateCommand = Command.make("migrate").pipe(
  Command.withDescription("Migrate data from another local installation into Backchat"),
  Command.withSubcommands([migrateT3Command]),
);
