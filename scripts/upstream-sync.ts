#!/usr/bin/env node
// oxlint-disable effecttsgo/node-builtin-import, effecttsgo/global-console, effecttsgo/global-date -- Standalone upstream sync workflow CLI using synchronous Node APIs.
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

interface UpstreamMetadata {
  readonly remote: string;
  readonly branch: string;
  readonly upstreamCommit: string;
  readonly mergeCommit?: string;
  readonly updatedAt?: string;
}

const ROOT = NodePath.resolve(import.meta.dirname, "..");
const METADATA_PATH = NodePath.join(ROOT, ".backchat/upstream.json");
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

function readMetadata(): UpstreamMetadata {
  if (!NodeFS.existsSync(METADATA_PATH)) {
    throw new Error(`Missing ${METADATA_PATH}.`);
  }
  return JSON.parse(NodeFS.readFileSync(METADATA_PATH, "utf8")) as UpstreamMetadata;
}

function writeMetadata(next: UpstreamMetadata): void {
  NodeFS.mkdirSync(NodePath.dirname(METADATA_PATH), { recursive: true });
  NodeFS.writeFileSync(METADATA_PATH, `${JSON.stringify(next, null, 2)}\n`, "utf8");
}

const args = process.argv.slice(2);
const doMerge = args.includes("--merge");
const skipFetch = args.includes("--no-fetch");
const meta = readMetadata();
const upstreamRef = `${meta.remote}/${meta.branch}`;

if (!skipFetch) {
  console.log(`Fetching ${meta.remote} ${meta.branch}...`);
  runGit(["fetch", meta.remote, meta.branch]);
}

const latestUpstream = runGit(["rev-parse", "--verify", upstreamRef]).stdout.trim();
const mergeBaseResult = runGit(["merge-base", "HEAD", latestUpstream], true);
const gitMergeBase = mergeBaseResult.status === 0 ? mergeBaseResult.stdout.trim() : null;
const baselineCommit =
  gitMergeBase ?? runGit(["rev-parse", "--verify", meta.upstreamCommit]).stdout.trim();

const incomingCount = Number.parseInt(
  runGit(["rev-list", "--count", `${baselineCommit}..${latestUpstream}`]).stdout.trim(),
  10,
);

console.log(`Recorded baseline : ${meta.upstreamCommit.slice(0, 10)}`);
console.log(
  `Git merge-base    : ${gitMergeBase ? gitMergeBase.slice(0, 10) : "none (using recorded baseline)"}`,
);
console.log(`Latest ${upstreamRef} : ${latestUpstream.slice(0, 10)}`);
console.log(`Incoming commits  : ${incomingCount}`);

if (incomingCount === 0) {
  console.log("Already up to date with upstream.");
  process.exit(0);
}

const forkTouched = new Set(
  runGit(["diff", "--name-only", `${baselineCommit}..HEAD`])
    .stdout.split("\n")
    .filter(Boolean),
);
const upstreamTouched = runGit(["diff", "--name-only", `${baselineCommit}..${latestUpstream}`])
  .stdout.split("\n")
  .filter(Boolean);

const overlap = upstreamTouched.filter((filePath) => forkTouched.has(filePath));
const overlapI18n = overlap.filter((filePath) => I18N_CATALOG_RE.test(filePath));
const overlapCode = overlap.filter((filePath) => !I18N_CATALOG_RE.test(filePath));

console.log(`\nConflict forecast:`);
console.log(`  Overlapping code/config files : ${overlapCode.length}`);
console.log(`  Overlapping i18n catalogs     : ${overlapI18n.length} (auto-mergeable)`);
for (const filePath of overlapCode.slice(0, 30)) {
  console.log(`    - ${filePath}`);
}
if (overlapCode.length > 30) {
  console.log(`    ... and ${overlapCode.length - 30} more`);
}

if (!doMerge) {
  console.log(
    `\nRun \`node scripts/upstream-sync.ts --merge\` on a clean tree to start the merge.`,
  );
  process.exit(0);
}

const dirty = runGit(["status", "--porcelain"]).stdout.trim();
if (dirty) {
  console.error(
    "Working tree has uncommitted changes. Commit or stash them before running --merge.",
  );
  process.exit(1);
}

if (gitMergeBase) {
  console.log(`\nStarting merge of ${upstreamRef} (${latestUpstream.slice(0, 10)})...`);
  const mergeResult = runGit(["merge", "--no-commit", "--no-ff", latestUpstream], true);
  if (mergeResult.stdout.trim()) console.log(mergeResult.stdout.trim());
  if (mergeResult.stderr.trim()) console.error(mergeResult.stderr.trim());
} else {
  console.log(
    `\nNo shared git merge-base; applying 3-way delta ${baselineCommit.slice(0, 10)}..${latestUpstream.slice(0, 10)}...`,
  );
  const diffRes = runGit(["diff", "--binary", baselineCommit, latestUpstream]);
  const applyRes = NodeChildProcess.spawnSync("git", ["apply", "--3way", "--index"], {
    cwd: ROOT,
    input: diffRes.stdout,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
  if (applyRes.stdout.trim()) console.log(applyRes.stdout.trim());
  if (applyRes.stderr.trim()) console.error(applyRes.stderr.trim());
}

const mergeI18n = NodeChildProcess.spawnSync(
  process.execPath,
  [NodePath.join(ROOT, "scripts/upstream-merge-i18n.ts"), "--stage"],
  { cwd: ROOT, stdio: "inherit" },
);
if (mergeI18n.status !== 0) {
  process.exitCode = mergeI18n.status ?? 1;
}

const remainingConflicts = runGit(["diff", "--name-only", "--diff-filter=U"])
  .stdout.split("\n")
  .filter(Boolean);

writeMetadata({
  ...meta,
  upstreamCommit: latestUpstream,
  updatedAt: new Date().toISOString().slice(0, 10),
});
runGit(["add", ".backchat/upstream.json"]);

if (remainingConflicts.length > 0) {
  console.log(`\nRemaining conflicts (${remainingConflicts.length}):`);
  for (const filePath of remainingConflicts) {
    console.log(`  - ${filePath}`);
  }
  console.log("\nResolve these files, then run:");
} else {
  console.log("\nSync staged cleanly with zero remaining conflicts. Verify with:");
}
console.log("  vp i");
console.log("  vp run i18n:check");
console.log("  pnpm exec effect-tsgo tsrs --noEmit");
console.log("  git commit");
