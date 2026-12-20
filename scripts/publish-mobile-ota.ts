#!/usr/bin/env node
// oxlint-disable effecttsgo/global-console, effecttsgo/global-date, effecttsgo/global-fetch, effecttsgo/node-builtin-import -- standalone CLI script for publishing Expo OTA updates.
/** Publish a self-hosted Expo Updates Protocol v1 OTA release to Backchat Relay (run with --help for flags). */

import * as NodeChildProcess from "node:child_process";
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";
import * as NodeUtil from "node:util";

type OtaPlatform = "ios" | "android";

interface ExportMetadataAsset {
  readonly path: string;
  readonly ext: string;
}

interface ExportPlatformMetadata {
  readonly bundle: string;
  readonly assets?: readonly ExportMetadataAsset[];
}

interface ExpoExportMetadata {
  readonly version: number;
  readonly bundler: string;
  readonly fileMetadata: Readonly<Partial<Record<OtaPlatform, ExportPlatformMetadata>>>;
}

interface OtaManifestAsset {
  readonly hash: string;
  readonly key: string;
  readonly contentType: string;
  readonly fileExtension: string;
  readonly url: string;
}

interface OtaPublishPayload {
  readonly id: string;
  readonly channel: string;
  readonly platform: OtaPlatform;
  readonly runtimeVersion: string;
  readonly createdAt: string;
  readonly message: string;
  readonly gitSha: string | null;
  readonly launchAsset: OtaManifestAsset;
  readonly assets: readonly OtaManifestAsset[];
  readonly metadata: Readonly<Record<string, unknown>>;
  readonly extra: Readonly<Record<string, unknown>>;
}

interface StagedFile {
  readonly sourcePath: string;
  readonly stagedFilename: string;
  readonly sizeBytes: number;
}

const SCRIPT_DIR = NodePath.dirname(NodeURL.fileURLToPath(import.meta.url));
const REPO_ROOT = NodePath.resolve(SCRIPT_DIR, "..");
const MOBILE_DIR = NodePath.join(REPO_ROOT, "apps", "mobile");
const IOS_CI_CONFIG_PATH = NodePath.join(MOBILE_DIR, "ios-ci.json");
const DEFAULT_RELAY_URL = "https://api.backchat.openma.ai";
const DEFAULT_GITHUB_REPO = "openma-ai/backchat";
const DEFAULT_SECRET_FILE = NodePath.join(NodeOS.homedir(), ".backchat", "tunnel-admin-secret");
const GH_UPLOAD_CHUNK_SIZE = 80;

const MIME_BY_EXTENSION: Readonly<Record<string, string>> = {
  ".hbc": "application/javascript",
  ".js": "application/javascript",
  ".mjs": "application/javascript",
  ".bundle": "application/javascript",
  ".json": "application/json",
  ".png": "image/png",
  ".jpg": "image/jpeg",
  ".jpeg": "image/jpeg",
  ".webp": "image/webp",
  ".gif": "image/gif",
  ".svg": "image/svg+xml",
  ".ico": "image/x-icon",
  ".bmp": "image/bmp",
  ".ttf": "font/ttf",
  ".otf": "font/otf",
  ".woff": "font/woff",
  ".woff2": "font/woff2",
  ".mp3": "audio/mpeg",
  ".wav": "audio/wav",
  ".m4a": "audio/mp4",
  ".ogg": "audio/ogg",
  ".mp4": "video/mp4",
  ".webm": "video/webm",
  ".css": "text/css",
  ".html": "text/html",
  ".txt": "text/plain",
  ".xml": "application/xml",
  ".pdf": "application/pdf",
  ".wasm": "application/wasm",
};

function printUsage(): void {
  console.log(`Usage: vp exec tsx scripts/publish-mobile-ota.ts [options]

Options:
  --platform <ios|android>     Target platform (default: ios)
  --channel <name>             OTA channel name (default: production)
  --runtime-version <version>  Override runtimeVersion (default: apps/mobile/ios-ci.json version)
  --message <text>             Release note / commit summary (default: latest git commit subject)
  --git-sha <sha>              Override git SHA (default: current HEAD)
  --relay-url <url>            Relay base URL (default: ${DEFAULT_RELAY_URL})
  --repo <owner/repo>          GitHub repo for immutable CDN asset releases (default: ${DEFAULT_GITHUB_REPO})
  --dry-run                    Export bundle and build manifest without uploading or publishing
  --keep-dir                   Keep temporary export/staging directory after exit
  -h, --help                   Show this help text
`);
}

function sha256Base64Url(data: Buffer): string {
  // Exact RFC 4648 section 5 unpadded base64url SHA-256 expected by expo-updates.
  return NodeCrypto.createHash("sha256").update(data).digest("base64url");
}

function md5Hex(data: Buffer): string {
  return NodeCrypto.createHash("md5").update(data).digest("hex");
}

function normalizeExtension(ext: string): string {
  const trimmed = ext.trim().toLowerCase();
  if (!trimmed) {
    return ".bin";
  }
  return trimmed.startsWith(".") ? trimmed : `.${trimmed}`;
}

function contentTypeForExtension(ext: string): string {
  return MIME_BY_EXTENSION[ext.toLowerCase()] ?? "application/octet-stream";
}

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KiB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MiB`;
}

function readDefaultRuntimeVersion(): string {
  if (!NodeFS.existsSync(IOS_CI_CONFIG_PATH)) {
    throw new Error(
      `Could not find ${IOS_CI_CONFIG_PATH}; pass --runtime-version <version> explicitly.`,
    );
  }
  const parsed = JSON.parse(NodeFS.readFileSync(IOS_CI_CONFIG_PATH, "utf8")) as {
    version?: unknown;
  };
  if (typeof parsed.version !== "string" || !parsed.version.trim()) {
    throw new Error(`Invalid or missing 'version' in ${IOS_CI_CONFIG_PATH}.`);
  }
  return parsed.version.trim();
}

function readGitOutput(args: readonly string[]): string | null {
  try {
    const out = NodeChildProcess.execFileSync("git", args, {
      cwd: REPO_ROOT,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
    }).trim();
    return out.length > 0 ? out : null;
  } catch {
    return null;
  }
}

function readRelayAdminSecret(): string {
  const fromEnv = process.env.BACKCHAT_RELAY_ADMIN_SECRET?.trim();
  if (fromEnv) {
    return fromEnv;
  }
  if (NodeFS.existsSync(DEFAULT_SECRET_FILE)) {
    const fromFile = NodeFS.readFileSync(DEFAULT_SECRET_FILE, "utf8").trim();
    if (fromFile) {
      return fromFile;
    }
  }
  throw new Error(
    `Missing relay admin secret. Set BACKCHAT_RELAY_ADMIN_SECRET or create ${DEFAULT_SECRET_FILE}.`,
  );
}

function resolveExpoClientConfig(
  runtimeVersion: string,
  expoEnv: NodeJS.ProcessEnv,
): Record<string, unknown> {
  try {
    const output = NodeChildProcess.execFileSync(
      "npx",
      ["expo", "config", "--json", "--type", "public"],
      {
        cwd: MOBILE_DIR,
        env: expoEnv,
        encoding: "utf8",
        stdio: ["ignore", "pipe", "pipe"],
      },
    );
    const parsed = JSON.parse(output) as unknown;
    if (typeof parsed === "object" && parsed !== null && !Array.isArray(parsed)) {
      return parsed as Record<string, unknown>;
    }
  } catch {
    // Fall back to minimal public expoClient metadata if expo config fails in a restricted shell.
  }
  return {
    name: "T3 Code",
    slug: "t3-code",
    version: runtimeVersion,
    runtimeVersion,
    platforms: ["ios", "android"],
  };
}

function uploadGitHubReleaseAssets(options: {
  readonly repo: string;
  readonly tag: string;
  readonly title: string;
  readonly notes: string;
  readonly stagedDir: string;
  readonly stagedFiles: readonly StagedFile[];
}): string {
  const allPaths = options.stagedFiles.map((file) =>
    NodePath.join(options.stagedDir, file.stagedFilename),
  );
  const firstBatch = allPaths.slice(0, GH_UPLOAD_CHUNK_SIZE);
  const createArgs = [
    "release",
    "create",
    options.tag,
    ...firstBatch,
    "--repo",
    options.repo,
    "--prerelease",
    "--title",
    options.title,
    "--notes",
    options.notes,
  ];

  console.log(
    `[ota] Creating GitHub Release ${options.tag} on ${options.repo} (${allPaths.length} file(s))...`,
  );
  NodeChildProcess.execFileSync("gh", createArgs, {
    cwd: REPO_ROOT,
    stdio: "inherit",
  });

  for (
    let offset = GH_UPLOAD_CHUNK_SIZE;
    offset < allPaths.length;
    offset += GH_UPLOAD_CHUNK_SIZE
  ) {
    const chunk = allPaths.slice(offset, offset + GH_UPLOAD_CHUNK_SIZE);
    console.log(
      `[ota] Uploading additional assets ${offset + 1}-${offset + chunk.length}/${allPaths.length}...`,
    );
    NodeChildProcess.execFileSync(
      "gh",
      ["release", "upload", options.tag, ...chunk, "--repo", options.repo, "--clobber"],
      {
        cwd: REPO_ROOT,
        stdio: "inherit",
      },
    );
  }

  return `https://github.com/${options.repo}/releases/tag/${options.tag}`;
}

async function publishManifestToRelay(
  relayUrl: string,
  adminSecret: string,
  payload: OtaPublishPayload,
): Promise<void> {
  const endpoint = `${relayUrl.replace(/\/+$/, "")}/api/admin/ota/releases`;
  console.log(`[ota] Publishing release ${payload.id} to ${endpoint}...`);
  const response = await fetch(endpoint, {
    method: "POST",
    headers: {
      authorization: `Bearer ${adminSecret}`,
      "content-type": "application/json",
    },
    body: JSON.stringify(payload),
  });
  if (!response.ok) {
    const responseText = await response.text().catch(() => "");
    throw new Error(
      `Relay rejected OTA release (HTTP ${response.status} ${response.statusText}): ${responseText}`,
    );
  }
}

async function main(): Promise<void> {
  const { values } = NodeUtil.parseArgs({
    options: {
      platform: { type: "string", default: "ios" },
      channel: { type: "string", default: "production" },
      "runtime-version": { type: "string" },
      message: { type: "string" },
      "git-sha": { type: "string" },
      "relay-url": { type: "string" },
      repo: { type: "string" },
      "dry-run": { type: "boolean", default: false },
      "keep-dir": { type: "boolean", default: false },
      help: { type: "boolean", short: "h", default: false },
    },
    strict: true,
    allowPositionals: false,
  });

  if (values.help) {
    printUsage();
    return;
  }

  const rawPlatform = values.platform.trim().toLowerCase();
  if (rawPlatform !== "ios" && rawPlatform !== "android") {
    throw new Error(`--platform must be 'ios' or 'android' (got '${values.platform}').`);
  }
  const platform: OtaPlatform = rawPlatform;

  const channel = values.channel.trim();
  if (!/^[a-zA-Z0-9._-]{1,64}$/.test(channel)) {
    throw new Error(`--channel must match [a-zA-Z0-9._-]{1,64} (got '${values.channel}').`);
  }

  const runtimeVersion = values["runtime-version"]?.trim() || readDefaultRuntimeVersion();
  const relayUrl = (
    values["relay-url"]?.trim() ||
    process.env.BACKCHAT_RELAY_URL?.trim() ||
    DEFAULT_RELAY_URL
  ).replace(/\/+$/, "");
  const repo = values.repo?.trim() || process.env.BACKCHAT_OTA_REPO?.trim() || DEFAULT_GITHUB_REPO;
  const dryRun = values["dry-run"];
  const keepDir = values["keep-dir"];

  const gitSha = values["git-sha"]?.trim() || readGitOutput(["rev-parse", "HEAD"]);
  const message =
    values.message?.trim() || readGitOutput(["log", "-1", "--pretty=%s"]) || "OTA update";

  const adminSecret = dryRun ? null : readRelayAdminSecret();

  const workDir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "backchat-mobile-ota-"));
  const exportDir = NodePath.join(workDir, "export");
  const stagedDir = NodePath.join(workDir, "staged");

  try {
    const expoEnv: NodeJS.ProcessEnv = {
      ...process.env,
      APP_VARIANT: process.env.APP_VARIANT?.trim() || "production",
      T3CODE_MOBILE_VERSION: runtimeVersion,
      T3CODE_MOBILE_OTA_CHANNEL: channel,
      T3CODE_MOBILE_UPDATES_URL: `${relayUrl}/api/ota/manifest`,
    };

    console.log(
      `[ota] Exporting Expo bundle (platform=${platform}, runtimeVersion=${runtimeVersion}, channel=${channel})...`,
    );
    NodeChildProcess.execFileSync(
      "npx",
      ["expo", "export", "--platform", platform, "--output-dir", exportDir, "--dump-assetmap"],
      {
        cwd: MOBILE_DIR,
        env: expoEnv,
        stdio: "inherit",
      },
    );

    const metadataPath = NodePath.join(exportDir, "metadata.json");
    if (!NodeFS.existsSync(metadataPath)) {
      throw new Error(`expo export did not generate ${metadataPath}.`);
    }
    const metadata = JSON.parse(NodeFS.readFileSync(metadataPath, "utf8")) as ExpoExportMetadata;
    const platformMeta = metadata.fileMetadata?.[platform];
    if (!platformMeta?.bundle) {
      throw new Error(`metadata.json is missing fileMetadata.${platform}.bundle.`);
    }

    const assetMapPath = NodePath.join(exportDir, "assetmap.json");
    const assetMapCount = NodeFS.existsSync(assetMapPath)
      ? Object.keys(
          JSON.parse(NodeFS.readFileSync(assetMapPath, "utf8")) as Record<string, unknown>,
        ).length
      : 0;

    const releaseId = NodeCrypto.randomUUID().toLowerCase();
    const shortId = releaseId.slice(0, 8);
    const createdAt = new Date().toISOString();
    const tag = `ota-${platform}-${runtimeVersion}-${shortId}`;
    const downloadBaseUrl = `https://github.com/${repo}/releases/download/${tag}`;

    const bundleSourcePath = NodePath.join(exportDir, platformMeta.bundle);
    const bundleBytes = NodeFS.readFileSync(bundleSourcePath);
    const bundleExt = normalizeExtension(NodePath.extname(platformMeta.bundle) || ".hbc");
    const bundleKey = md5Hex(bundleBytes);
    const bundleFilename = `${bundleKey}${bundleExt}`;

    const launchAsset: OtaManifestAsset = {
      hash: sha256Base64Url(bundleBytes),
      key: bundleKey,
      contentType: "application/javascript",
      fileExtension: bundleExt,
      url: `${downloadBaseUrl}/${bundleFilename}`,
    };

    const stagedByFilename = new Map<string, StagedFile>();
    stagedByFilename.set(bundleFilename, {
      sourcePath: bundleSourcePath,
      stagedFilename: bundleFilename,
      sizeBytes: bundleBytes.length,
    });

    const manifestAssets: OtaManifestAsset[] = [];
    const seenAssetKeys = new Set<string>();

    for (const entry of platformMeta.assets ?? []) {
      const assetSourcePath = NodePath.join(exportDir, entry.path);
      if (!NodeFS.existsSync(assetSourcePath)) {
        throw new Error(`Asset referenced by metadata.json does not exist: ${assetSourcePath}`);
      }
      const assetBytes = NodeFS.readFileSync(assetSourcePath);
      const ext = normalizeExtension(entry.ext);
      const key = md5Hex(assetBytes);
      const dedupeKey = `${key}${ext}`;
      if (seenAssetKeys.has(dedupeKey)) {
        continue;
      }
      seenAssetKeys.add(dedupeKey);

      const stagedFilename = dedupeKey;
      stagedByFilename.set(stagedFilename, {
        sourcePath: assetSourcePath,
        stagedFilename,
        sizeBytes: assetBytes.length,
      });

      manifestAssets.push({
        hash: sha256Base64Url(assetBytes),
        key,
        contentType: contentTypeForExtension(ext),
        fileExtension: ext,
        url: `${downloadBaseUrl}/${stagedFilename}`,
      });
    }

    const expoClient = resolveExpoClientConfig(runtimeVersion, expoEnv);

    const payload: OtaPublishPayload = {
      id: releaseId,
      channel,
      platform,
      runtimeVersion,
      createdAt,
      message,
      gitSha,
      launchAsset,
      assets: manifestAssets,
      metadata: {},
      extra: { expoClient },
    };

    const stagedFiles = Array.from(stagedByFilename.values());
    const totalBytes = stagedFiles.reduce((sum, file) => sum + file.sizeBytes, 0);

    let githubReleaseUrl: string | null = null;
    if (!dryRun) {
      NodeFS.mkdirSync(stagedDir, { recursive: true });
      for (const file of stagedFiles) {
        NodeFS.copyFileSync(file.sourcePath, NodePath.join(stagedDir, file.stagedFilename));
      }

      const releaseNotes = [
        `Backchat Mobile OTA release (${platform})`,
        "",
        `- Release ID: \`${releaseId}\``,
        `- Channel: \`${channel}\``,
        `- Runtime Version: \`${runtimeVersion}\``,
        `- Git SHA: \`${gitSha ?? "unknown"}\``,
        `- Message: ${message}`,
        `- Bundle Size: ${formatBytes(bundleBytes.length)}`,
        `- Assets: ${manifestAssets.length} (assetmap entries: ${assetMapCount})`,
      ].join("\n");

      githubReleaseUrl = uploadGitHubReleaseAssets({
        repo,
        tag,
        title: `OTA ${platform} ${runtimeVersion} (${channel}) [${shortId}]`,
        notes: releaseNotes,
        stagedDir,
        stagedFiles,
      });

      await publishManifestToRelay(relayUrl, adminSecret!, payload);
    }

    const manifestUrl = `${relayUrl}/api/ota/manifest`;
    console.log("");
    console.log(`=== Backchat Mobile OTA ${dryRun ? "(DRY RUN)" : "Published"} ===`);
    console.log(`Release ID:       ${releaseId}`);
    console.log(`Platform:         ${platform}`);
    console.log(`Channel:          ${channel}`);
    console.log(`Runtime Version:  ${runtimeVersion}`);
    console.log(`Git SHA:          ${gitSha ?? "unknown"}`);
    console.log(`Message:          ${message}`);
    console.log(`Bundle Size:      ${formatBytes(bundleBytes.length)} (${bundleFilename})`);
    console.log(
      `Assets:           ${manifestAssets.length} file(s) (${formatBytes(totalBytes)} total)`,
    );
    if (githubReleaseUrl) {
      console.log(`GitHub Release:   ${githubReleaseUrl}`);
    } else {
      console.log(`GitHub Tag:       ${tag} (not created — dry run)`);
    }
    console.log("");
    console.log("Verify manifest (JSON):");
    console.log(
      `  curl -sS -H "expo-platform: ${platform}" -H "expo-runtime-version: ${runtimeVersion}" -H "expo-channel-name: ${channel}" -H "accept: application/json" "${manifestUrl}" | jq .`,
    );
    console.log("Verify manifest (expo-updates multipart/mixed):");
    console.log(
      `  curl -i -sS -H "expo-platform: ${platform}" -H "expo-runtime-version: ${runtimeVersion}" -H "expo-channel-name: ${channel}" -H "expo-protocol-version: 1" -H "accept: multipart/mixed,application/expo+json,application/json" "${manifestUrl}"`,
    );
  } finally {
    if (keepDir) {
      console.log(`[ota] Kept temporary workspace at ${workDir}`);
    } else {
      NodeFS.rmSync(workDir, { recursive: true, force: true });
    }
  }
}

main().catch((error) => {
  console.error(`[ota] Error: ${error instanceof Error ? error.message : String(error)}`);
  process.exitCode = 1;
});
