#!/usr/bin/env node
// oxlint-disable effecttsgo/node-builtin-import, effecttsgo/global-console -- Standalone repo audit script using synchronous Node APIs.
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

interface ModifiedFileStat {
  readonly path: string;
  readonly status: string;
  readonly insertions: number;
  readonly deletions: number;
  readonly total: number;
}

const ROOT = NodePath.resolve(import.meta.dirname, "..");
const METADATA_PATH = NodePath.join(ROOT, ".backchat/upstream.json");
const I18N_CATALOG_RE = /^apps\/[^/]+\/src\/i18n\/translations\/[^/]+\.json$/;

function runGit(args: readonly string[]): string {
  const result = NodeChildProcess.spawnSync("git", args, {
    cwd: ROOT,
    encoding: "utf8",
    maxBuffer: 32 * 1024 * 1024,
  });
  if (result.status !== 0) {
    throw new Error(
      `git ${args.join(" ")} failed: ${result.stderr.trim() || result.stdout.trim()}`,
    );
  }
  return result.stdout;
}

function readMetadata(): UpstreamMetadata | null {
  if (!NodeFS.existsSync(METADATA_PATH)) return null;
  return JSON.parse(NodeFS.readFileSync(METADATA_PATH, "utf8")) as UpstreamMetadata;
}

function parseArgs(argv: readonly string[]) {
  let base: string | null = null;
  let limit = 25;
  let json = false;
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--json") {
      json = true;
    } else if (arg === "--base" && argv[i + 1]) {
      base = argv[i + 1]!;
      i += 1;
    } else if (arg === "--top" && argv[i + 1]) {
      limit = Math.max(1, Number.parseInt(argv[i + 1]!, 10) || 25);
      i += 1;
    }
  }
  return { base, limit, json };
}

const { base: cliBase, limit, json } = parseArgs(process.argv.slice(2));
const metadata = readMetadata();
const baseRef =
  cliBase ??
  metadata?.upstreamCommit ??
  `${metadata?.remote ?? "upstream"}/${metadata?.branch ?? "main"}`;
const resolvedBase = runGit(["rev-parse", "--verify", baseRef]).trim();

const nameStatusLines = runGit(["diff", "--name-status", `${resolvedBase}..HEAD`])
  .split("\n")
  .filter(Boolean);
const numstatByPath = new Map<string, { insertions: number; deletions: number }>();

for (const line of runGit(["diff", "--numstat", `${resolvedBase}..HEAD`])
  .split("\n")
  .filter(Boolean)) {
  const parts = line.split("\t");
  if (parts.length < 3) continue;
  const ins = parts[0] === "-" ? 0 : Number.parseInt(parts[0]!, 10) || 0;
  const del = parts[1] === "-" ? 0 : Number.parseInt(parts[1]!, 10) || 0;
  const filePath = parts[parts.length - 1]!;
  numstatByPath.set(filePath, { insertions: ins, deletions: del });
}

const forkOnly: string[] = [];
const i18nCatalogs: ModifiedFileStat[] = [];
const upstreamModified: ModifiedFileStat[] = [];
const upstreamDeleted: string[] = [];

for (const line of nameStatusLines) {
  const parts = line.split("\t");
  const status = parts[0] ?? "";
  const filePath = parts[parts.length - 1] ?? "";
  if (!filePath) continue;

  const stat = numstatByPath.get(filePath) ?? { insertions: 0, deletions: 0 };
  const entry: ModifiedFileStat = {
    path: filePath,
    status,
    insertions: stat.insertions,
    deletions: stat.deletions,
    total: stat.insertions + stat.deletions,
  };

  if (I18N_CATALOG_RE.test(filePath)) {
    i18nCatalogs.push(entry);
  } else if (status === "A") {
    forkOnly.push(filePath);
  } else if (status === "D") {
    upstreamDeleted.push(filePath);
  } else {
    upstreamModified.push(entry);
  }
}

upstreamModified.sort((a, b) => b.total - a.total || a.path.localeCompare(b.path));

const summary = {
  baseRef,
  resolvedBase,
  counts: {
    forkOnlyAdditions: forkOnly.length,
    upstreamModified: upstreamModified.length,
    upstreamDeleted: upstreamDeleted.length,
    i18nCatalogs: i18nCatalogs.length,
  },
  topUpstreamHotspots: upstreamModified.slice(0, limit),
  upstreamDeleted,
};

if (json) {
  console.log(JSON.stringify(summary, null, 2));
} else {
  console.log(`Backchat divergence vs ${baseRef} (${resolvedBase.slice(0, 10)})`);
  console.log(`  Fork-only added files : ${forkOnly.length}`);
  console.log(`  Modified upstream     : ${upstreamModified.length}`);
  console.log(`  Deleted upstream      : ${upstreamDeleted.length}`);
  console.log(`  i18n catalogs         : ${i18nCatalogs.length}`);
  if (upstreamModified.length > 0) {
    console.log(
      `\nTop ${Math.min(limit, upstreamModified.length)} modified upstream files (conflict hotspots):`,
    );
    for (const item of upstreamModified.slice(0, limit)) {
      const delta = `+${item.insertions}/-${item.deletions}`.padStart(12);
      console.log(`  ${delta}  ${item.path}`);
    }
  }
}
