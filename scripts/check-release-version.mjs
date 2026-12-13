#!/usr/bin/env node
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

const DEFAULT_FEED_URL = "https://api.backchat.openma.ai/api/desktop-updates/latest-mac.yml";

const RELEASE_PACKAGE_FILES = [
  "apps/server/package.json",
  "apps/desktop/package.json",
  "apps/web/package.json",
  "packages/contracts/package.json",
];

const SEMVER_RE =
  /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/;

function parseSemver(raw) {
  const match = SEMVER_RE.exec(raw.trim());
  if (!match) {
    return null;
  }
  return {
    major: Number(match[1]),
    minor: Number(match[2]),
    patch: Number(match[3]),
    prerelease: match[4] ? match[4].split(".") : [],
  };
}

export function compareSemver(leftRaw, rightRaw) {
  const left = parseSemver(leftRaw);
  const right = parseSemver(rightRaw);
  if (!left || !right) {
    throw new Error(`Invalid semver comparison: '${leftRaw}' vs '${rightRaw}'`);
  }
  if (left.major !== right.major) return left.major - right.major;
  if (left.minor !== right.minor) return left.minor - right.minor;
  if (left.patch !== right.patch) return left.patch - right.patch;

  const leftPre = left.prerelease;
  const rightPre = right.prerelease;
  if (leftPre.length === 0 && rightPre.length === 0) return 0;
  if (leftPre.length === 0) return 1;
  if (rightPre.length === 0) return -1;

  const len = Math.max(leftPre.length, rightPre.length);
  for (let i = 0; i < len; i += 1) {
    const a = leftPre[i];
    const b = rightPre[i];
    if (a === undefined) return -1;
    if (b === undefined) return 1;
    const aNum = /^\d+$/.test(a);
    const bNum = /^\d+$/.test(b);
    if (aNum && bNum) {
      const diff = Number(a) - Number(b);
      if (diff !== 0) return diff;
    } else if (aNum !== bNum) {
      return aNum ? -1 : 1;
    } else if (a !== b) {
      return a < b ? -1 : 1;
    }
  }
  return 0;
}

function parseYamlVersion(yamlText) {
  const match = /^version:\s*['"]?([^\s'"]+)['"]?\s*$/m.exec(yamlText);
  return match?.[1] ?? null;
}

function parseArgs(argv) {
  const options = {
    rootDir: NodePath.resolve(import.meta.dirname, ".."),
    checkLive: false,
    allowOverwrite: false,
    feedUrl: DEFAULT_FEED_URL,
    builtManifest: null,
  };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--check-live") {
      options.checkLive = true;
    } else if (arg === "--allow-overwrite") {
      options.allowOverwrite = true;
    } else if (arg === "--feed-url") {
      options.feedUrl = argv[++i] ?? "";
    } else if (arg === "--built-manifest") {
      options.builtManifest = argv[++i] ?? "";
    } else if (arg === "--root") {
      options.rootDir = NodePath.resolve(argv[++i] ?? ".");
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }
  return options;
}

function readManifestVersions(rootDir) {
  const entries = [];
  for (const relPath of RELEASE_PACKAGE_FILES) {
    const absPath = NodePath.join(rootDir, relPath);
    const pkg = JSON.parse(NodeFS.readFileSync(absPath, "utf8"));
    const version = typeof pkg.version === "string" ? pkg.version.trim() : "";
    if (!parseSemver(version)) {
      throw new Error(`Invalid semver version '${version}' in ${relPath}`);
    }
    entries.push({ relPath, version });
  }
  return entries;
}

async function fetchLiveVersion(feedUrl) {
  const res = await fetch(feedUrl, {
    headers: { "cache-control": "no-cache" },
  });
  if (res.status === 404) {
    return null;
  }
  if (!res.ok) {
    throw new Error(`Failed to fetch live update feed ${feedUrl}: HTTP ${res.status}`);
  }
  const text = await res.text();
  const version = parseYamlVersion(text);
  if (!version || !parseSemver(version)) {
    throw new Error(`Could not parse valid semver 'version:' from ${feedUrl}`);
  }
  return version;
}

async function main() {
  const options = parseArgs(process.argv.slice(2));
  const entries = readManifestVersions(options.rootDir);
  const uniqueVersions = new Set(entries.map((entry) => entry.version));

  if (uniqueVersions.size !== 1) {
    const table = entries.map((entry) => `  - ${entry.relPath}: ${entry.version}`).join("\n");
    const highest = [...uniqueVersions].toSorted(compareSemver).at(-1);
    console.error(
      [
        "Release package versions are out of sync:",
        table,
        "",
        "Desktop packaging reads apps/server/package.json, so all release manifests must match.",
        `Fix with: node scripts/update-release-package-versions.ts ${highest}`,
      ].join("\n"),
    );
    process.exit(1);
  }

  const repoVersion = entries[0].version;

  if (options.builtManifest) {
    const manifestPath = NodePath.resolve(options.rootDir, options.builtManifest);
    const yamlText = NodeFS.readFileSync(manifestPath, "utf8");
    const builtVersion = parseYamlVersion(yamlText);
    if (!builtVersion || builtVersion !== repoVersion) {
      console.error(
        `Built manifest ${options.builtManifest} has version '${builtVersion ?? "missing"}', expected '${repoVersion}'.`,
      );
      process.exit(1);
    }
  }

  if (options.checkLive && !options.allowOverwrite) {
    const liveVersion = await fetchLiveVersion(options.feedUrl);
    if (liveVersion !== null && compareSemver(repoVersion, liveVersion) <= 0) {
      const parsed = parseSemver(liveVersion);
      const suggestedNext = `${parsed.major}.${parsed.minor}.${parsed.patch + 1}`;
      console.error(
        [
          `Refusing to publish version ${repoVersion}: live feed ${options.feedUrl} is already at ${liveVersion}.`,
          "Reusing a version overwrites immutable CDN assets and prevents desktop clients from auto-updating.",
          `Bump all release manifests first: node scripts/update-release-package-versions.ts ${suggestedNext}`,
          "(Or pass allow_overwrite_version=true only if intentionally replacing assets for the same version.)",
        ].join("\n"),
      );
      process.exit(1);
    }
    console.log(
      `Release version OK: ${repoVersion} > live ${liveVersion ?? "(none)"} (all ${entries.length} manifests in sync).`,
    );
    return;
  }

  console.log(
    `Release version OK: ${repoVersion} (all ${entries.length} manifests in sync${options.allowOverwrite ? ", overwrite explicitly allowed" : ""}).`,
  );
}

const isMain =
  typeof process.argv[1] === "string" &&
  NodeURL.pathToFileURL(NodeFS.realpathSync(process.argv[1])).href === import.meta.url;

if (isMain) {
  await main();
}
