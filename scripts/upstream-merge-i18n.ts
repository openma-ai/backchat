#!/usr/bin/env node
// oxlint-disable effecttsgo/node-builtin-import, effecttsgo/global-console -- Standalone merge helper using synchronous Node APIs.
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

type Catalog = Record<string, unknown>;

const ROOT = NodePath.resolve(import.meta.dirname, "..");
const I18N_CATALOG_RE = /^apps\/[^/]+\/src\/i18n\/translations\/[^/]+\.json$/;

function runGit(
  args: readonly string[],
  allowFailure = false,
): { status: number; stdout: string; stderr: string } {
  const result = NodeChildProcess.spawnSync("git", args, {
    cwd: ROOT,
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
  });
  const status = result.status ?? 1;
  if (status !== 0 && !allowFailure) {
    throw new Error(
      `git ${args.join(" ")} failed: ${result.stderr.trim() || result.stdout.trim()}`,
    );
  }
  return { status, stdout: result.stdout, stderr: result.stderr };
}

function readStageJson(stage: 1 | 2 | 3, relPath: string): Catalog | null {
  const res = runGit(["show", `:${stage}:${relPath}`], true);
  if (res.status !== 0 || !res.stdout.trim()) return null;
  return JSON.parse(res.stdout) as Catalog;
}

function deepEqual(a: unknown, b: unknown): boolean {
  return JSON.stringify(a) === JSON.stringify(b);
}

/**
 * 3-way merge of GT translation catalogs:
 * - Preserves upstream key ordering and upstream edits when Backchat did not edit a key.
 * - Preserves Backchat additions and Backchat-only edits.
 * - Drops keys deleted upstream unless Backchat explicitly edited them.
 */
function mergeCatalogs(base: Catalog, ours: Catalog, theirs: Catalog): Catalog {
  const merged: Catalog = {};
  const allKeys = new Set<string>([...Object.keys(theirs), ...Object.keys(ours)]);

  for (const key of allKeys) {
    const inBase = Object.hasOwn(base, key);
    const inOurs = Object.hasOwn(ours, key);
    const inTheirs = Object.hasOwn(theirs, key);

    if (inOurs && inTheirs) {
      if (deepEqual(ours[key], theirs[key])) {
        merged[key] = theirs[key];
      } else if (!inBase || deepEqual(ours[key], base[key])) {
        // Unchanged by Backchat (or identical base): take upstream update.
        merged[key] = theirs[key];
      } else if (deepEqual(theirs[key], base[key])) {
        // Unchanged upstream: preserve Backchat customization.
        merged[key] = ours[key];
      } else {
        // Both modified the same key: prefer Backchat customization for fork copy.
        merged[key] = ours[key];
      }
      continue;
    }

    if (inOurs && !inTheirs) {
      // Added by Backchat or deleted upstream while edited by Backchat.
      if (!inBase || !deepEqual(ours[key], base[key])) {
        merged[key] = ours[key];
      }
      continue;
    }

    if (!inOurs && inTheirs) {
      // Added upstream or deleted by Backchat while edited upstream.
      if (!inBase || !deepEqual(theirs[key], base[key])) {
        merged[key] = theirs[key];
      }
    }
  }

  return merged;
}

const args = process.argv.slice(2);
const stage = args.includes("--stage");
const dryRun = args.includes("--dry-run");
const explicitPaths = args.filter((arg) => !arg.startsWith("--"));

const targetPaths =
  explicitPaths.length > 0
    ? explicitPaths
    : runGit(["diff", "--name-only", "--diff-filter=U"])
        .stdout.split("\n")
        .filter((line) => I18N_CATALOG_RE.test(line));

if (targetPaths.length === 0) {
  console.log("No conflicted i18n catalog files found.");
  process.exit(0);
}

let resolvedCount = 0;
for (const relPath of targetPaths) {
  const base = readStageJson(1, relPath) ?? {};
  const ours = readStageJson(2, relPath);
  const theirs = readStageJson(3, relPath);

  if (!ours || !theirs) {
    console.warn(
      `Skipping ${relPath}: missing merge stages (ours=${Boolean(ours)}, theirs=${Boolean(theirs)}).`,
    );
    continue;
  }

  const merged = mergeCatalogs(base, ours, theirs);
  const absPath = NodePath.join(ROOT, relPath);
  if (!dryRun) {
    NodeFS.writeFileSync(absPath, `${JSON.stringify(merged, null, 2)}\n`, "utf8");
  }
  resolvedCount += 1;
  console.log(
    `${dryRun ? "[dry-run] " : ""}Merged ${relPath} (${Object.keys(merged).length} keys)`,
  );
}

if (!dryRun && resolvedCount > 0) {
  NodeChildProcess.spawnSync("vp", ["fmt", ...targetPaths], { cwd: ROOT, stdio: "inherit" });
  if (stage) {
    runGit(["add", ...targetPaths]);
  }
}

console.log(`Resolved ${resolvedCount}/${targetPaths.length} i18n catalog(s).`);
