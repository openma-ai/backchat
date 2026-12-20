#!/usr/bin/env node
// oxlint-disable effecttsgo/global-console, effecttsgo/global-date, effecttsgo/global-fetch, effecttsgo/node-builtin-import, effecttsgo/global-timers -- standalone CLI script for publishing Ed25519-signed Desktop JS/TS OTA updates.
/** Publish an Ed25519-signed Desktop JS/TS OTA release to api.backchat.openma.ai (run with --help for flags). */

import * as NodeChildProcess from "node:child_process";
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";
import * as NodeUtil from "node:util";
import * as NodeZlib from "node:zlib";

import {
  DEFAULT_DESKTOP_OTA_BASE_URL,
  signDesktopOtaManifest,
  verifyDesktopOtaManifestSignature,
  type DesktopOtaManifestFileEntry,
  type DesktopOtaUnsignedManifest,
} from "../apps/desktop/src/ota/DesktopOta.ts";

const SCRIPT_DIR = NodePath.dirname(NodeURL.fileURLToPath(import.meta.url));
const REPO_ROOT = NodePath.resolve(SCRIPT_DIR, "..");
const DESKTOP_PKG_PATH = NodePath.join(REPO_ROOT, "apps", "desktop", "package.json");
const SERVER_DIST_DIR = NodePath.join(REPO_ROOT, "apps", "server", "dist");
const WEB_DIST_DIR = NodePath.join(REPO_ROOT, "apps", "web", "dist");
const DEFAULT_SECRET_FILE = NodePath.join(NodeOS.homedir(), ".backchat", "tunnel-admin-secret");
const DEFAULT_KEY_FILE = NodePath.join(NodeOS.homedir(), ".backchat", "desktop-ota-ed25519.pem");
const CHECK_BATCH_SIZE = 200;
const UPLOAD_CONCURRENCY_R2 = 24;
const UPLOAD_CONCURRENCY_WORKER = 4;
const MAX_FETCH_ATTEMPTS = 5;
const DEFAULT_R2_BUCKET = "backchat-releases";

interface R2DirectConfig {
  readonly accountId: string;
  readonly bucket: string;
  readonly accessKeyId: string;
  readonly secretAccessKey: string;
}

function readR2DirectConfig(): R2DirectConfig | null {
  const accessKeyId = process.env.R2_ACCESS_KEY_ID?.trim();
  const secretAccessKey = process.env.R2_SECRET_ACCESS_KEY?.trim();
  const accountId = process.env.R2_ACCOUNT_ID?.trim() || process.env.CLOUDFLARE_ACCOUNT_ID?.trim();
  if (!accessKeyId || !secretAccessKey || !accountId) {
    return null;
  }
  return {
    accountId,
    bucket: process.env.R2_RELEASES_BUCKET?.trim() || DEFAULT_R2_BUCKET,
    accessKeyId,
    secretAccessKey,
  };
}

function hmacSha256(key: Buffer | string, data: string): Buffer {
  return NodeCrypto.createHmac("sha256", key).update(data, "utf8").digest();
}

function signR2PutHeaders(
  cfg: R2DirectConfig,
  objectKey: string,
  body: Buffer,
  sha256Original: string,
): { readonly url: string; readonly headers: Record<string, string> } {
  const host = `${cfg.accountId}.r2.cloudflarestorage.com`;
  const canonicalUri = `/${cfg.bucket}/${objectKey
    .split("/")
    .map((segment) => encodeURIComponent(segment))
    .join("/")}`;
  const now = new Date();
  const amzDate = now.toISOString().replace(/[:-]|\.\d{3}/g, "");
  const dateStamp = amzDate.slice(0, 8);
  const payloadHash = NodeCrypto.createHash("sha256").update(body).digest("hex");

  const canonicalHeadersList: Array<[string, string]> = [
    ["content-type", "application/octet-stream"],
    ["host", host],
    ["x-amz-content-sha256", payloadHash],
    ["x-amz-date", amzDate],
    ["x-amz-meta-encoding", "gzip"],
    ["x-amz-meta-sha256", sha256Original],
  ];
  const canonicalHeaders = canonicalHeadersList.map(([k, v]) => `${k}:${v}\n`).join("");
  const signedHeaders = canonicalHeadersList.map(([k]) => k).join(";");
  const canonicalRequest = [
    "PUT",
    canonicalUri,
    "",
    canonicalHeaders,
    signedHeaders,
    payloadHash,
  ].join("\n");

  const credentialScope = `${dateStamp}/auto/s3/aws4_request`;
  const stringToSign = [
    "AWS4-HMAC-SHA256",
    amzDate,
    credentialScope,
    NodeCrypto.createHash("sha256").update(canonicalRequest, "utf8").digest("hex"),
  ].join("\n");

  const kDate = hmacSha256(`AWS4${cfg.secretAccessKey}`, dateStamp);
  const kRegion = hmacSha256(kDate, "auto");
  const kService = hmacSha256(kRegion, "s3");
  const kSigning = hmacSha256(kService, "aws4_request");
  const signature = NodeCrypto.createHmac("sha256", kSigning)
    .update(stringToSign, "utf8")
    .digest("hex");

  return {
    url: `https://${host}${canonicalUri}`,
    headers: {
      "content-type": "application/octet-stream",
      "x-amz-content-sha256": payloadHash,
      "x-amz-date": amzDate,
      "x-amz-meta-encoding": "gzip",
      "x-amz-meta-sha256": sha256Original,
      authorization: `AWS4-HMAC-SHA256 Credential=${cfg.accessKeyId}/${credentialScope}, SignedHeaders=${signedHeaders}, Signature=${signature}`,
    },
  };
}

async function fetchWithRetry(url: string, init: RequestInit): Promise<Response> {
  let lastError: unknown;
  for (let attempt = 1; attempt <= MAX_FETCH_ATTEMPTS; attempt += 1) {
    try {
      const resp = await fetch(url, init);
      if ((resp.status >= 500 || resp.status === 429) && attempt < MAX_FETCH_ATTEMPTS) {
        await new Promise((resolve) => setTimeout(resolve, 600 * attempt));
        continue;
      }
      return resp;
    } catch (error) {
      lastError = error;
      if (attempt < MAX_FETCH_ATTEMPTS) {
        await new Promise((resolve) => setTimeout(resolve, 600 * attempt));
        continue;
      }
    }
  }
  const detail =
    lastError instanceof Error
      ? `${lastError.message}${lastError.cause ? ` (${String(lastError.cause)})` : ""}`
      : String(lastError);
  throw new Error(`Network request failed for ${url}: ${detail}`);
}

interface CollectedFile {
  readonly relPath: string;
  readonly fullPath: string;
  readonly sha256: string;
  readonly size: number;
}

function printUsage(): void {
  console.log(`Usage: vp run desktop:ota:publish -- [options]

Options:
  --native-version <version>  Target desktop native version (default: apps/desktop/package.json version)
  --channel <name>            OTA channel: production | nightly (default: production)
  --message <text>            Release note / commit summary (default: latest git commit subject)
  --id <releaseId>            Explicit release ID (default: ota-<timestamp>-<shortSha>)
  --relay-url <url>           Backchat API base URL (default: ${DEFAULT_DESKTOP_OTA_BASE_URL})
  --key-file <path>           Ed25519 private key PEM path (default: ${DEFAULT_KEY_FILE})
  --skip-build                Reuse existing apps/server/dist and apps/web/dist without rebuilding
  --dry-run                   Build, hash, and sign manifest locally without uploading
  -h, --help                  Show this help text
`);
}

function readDefaultNativeVersion(): string {
  const pkg = JSON.parse(NodeFS.readFileSync(DESKTOP_PKG_PATH, "utf8")) as { version?: string };
  if (!pkg.version) {
    throw new Error(`Missing version in ${DESKTOP_PKG_PATH}`);
  }
  return pkg.version;
}

function readGitShortSha(): string {
  try {
    return NodeChildProcess.execFileSync("git", ["rev-parse", "--short=8", "HEAD"], {
      cwd: REPO_ROOT,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
    }).trim();
  } catch {
    return NodeCrypto.randomBytes(4).toString("hex");
  }
}

function readGitCommitSubject(): string {
  try {
    return NodeChildProcess.execFileSync("git", ["log", "-1", "--pretty=%s"], {
      cwd: REPO_ROOT,
      encoding: "utf8",
      stdio: ["ignore", "pipe", "ignore"],
    }).trim();
  } catch {
    return "Desktop JS/TS OTA update";
  }
}

function readAdminSecret(): string {
  const envSecret =
    process.env.RELAY_ADMIN_SECRET?.trim() || process.env.BACKCHAT_RELAY_ADMIN_SECRET?.trim();
  if (envSecret) return envSecret;
  if (NodeFS.existsSync(DEFAULT_SECRET_FILE)) {
    const fileSecret = NodeFS.readFileSync(DEFAULT_SECRET_FILE, "utf8").trim();
    if (fileSecret) return fileSecret;
  }
  throw new Error(
    `Missing RELAY_ADMIN_SECRET (set env var or store token in ${DEFAULT_SECRET_FILE})`,
  );
}

function readPrivateKeyPem(keyFile: string): string {
  const envB64 = process.env.DESKTOP_OTA_SIGNING_KEY_B64?.trim();
  if (envB64) {
    return Buffer.from(envB64, "base64").toString("utf8");
  }
  const envPem = process.env.DESKTOP_OTA_SIGNING_KEY_PEM?.trim();
  if (envPem) {
    return envPem;
  }
  if (NodeFS.existsSync(keyFile)) {
    return NodeFS.readFileSync(keyFile, "utf8");
  }
  throw new Error(
    `Missing Ed25519 private key (set DESKTOP_OTA_SIGNING_KEY_B64 or place PEM at ${keyFile})`,
  );
}

function walkFiles(
  rootDir: string,
  relPrefix: string,
  options: { readonly excludeTopLevelDirs?: ReadonlySet<string> } = {},
): Array<CollectedFile> {
  const results: Array<CollectedFile> = [];
  const visit = (dir: string, relDir: string, depth: number): void => {
    const entries = NodeFS.readdirSync(dir, { withFileTypes: true });
    for (const entry of entries) {
      if (depth === 0 && entry.isDirectory() && options.excludeTopLevelDirs?.has(entry.name)) {
        continue;
      }
      const fullPath = NodePath.join(dir, entry.name);
      const childRel = relDir ? `${relDir}/${entry.name}` : entry.name;
      if (entry.isDirectory()) {
        visit(fullPath, childRel, depth + 1);
        continue;
      }
      if (!entry.isFile()) continue;
      if (entry.name.endsWith(".map") || entry.name === ".DS_Store") continue;
      const bytes = NodeFS.readFileSync(fullPath);
      const sha256 = NodeCrypto.createHash("sha256").update(bytes).digest("hex");
      results.push({
        relPath: `${relPrefix}/${childRel}`,
        fullPath,
        sha256,
        size: bytes.byteLength,
      });
    }
  };
  visit(rootDir, "", 0);
  return results;
}

async function runPool<T>(
  items: ReadonlyArray<T>,
  concurrency: number,
  worker: (item: T) => Promise<void>,
): Promise<void> {
  let index = 0;
  const count = Math.max(1, Math.min(concurrency, items.length));
  await Promise.all(
    Array.from({ length: count }, async () => {
      while (index < items.length) {
        const current = index;
        index += 1;
        await worker(items[current]!);
      }
    }),
  );
}

async function checkMissingBlobs(
  baseUrl: string,
  adminSecret: string,
  hashes: ReadonlyArray<string>,
): Promise<Set<string>> {
  const missing = new Set<string>();
  const batches: Array<Array<string>> = [];
  for (let i = 0; i < hashes.length; i += CHECK_BATCH_SIZE) {
    batches.push(hashes.slice(i, i + CHECK_BATCH_SIZE));
  }
  await runPool(batches, 4, async (batch) => {
    const resp = await fetchWithRetry(`${baseUrl}/api/admin/desktop-ota/blobs/check`, {
      method: "POST",
      headers: {
        authorization: `Bearer ${adminSecret}`,
        "content-type": "application/json",
      },
      body: JSON.stringify({ sha256s: batch }),
    });
    if (!resp.ok) {
      throw new Error(`blobs/check failed (HTTP ${resp.status}): ${await resp.text()}`);
    }
    const data = (await resp.json()) as { missing?: Array<string> };
    for (const hash of data.missing ?? []) {
      missing.add(hash);
    }
  });
  return missing;
}

async function main(): Promise<void> {
  const startedAt = Date.now();
  const { values } = NodeUtil.parseArgs({
    options: {
      "native-version": { type: "string" },
      channel: { type: "string", default: "production" },
      message: { type: "string" },
      id: { type: "string" },
      "relay-url": { type: "string", default: DEFAULT_DESKTOP_OTA_BASE_URL },
      "key-file": { type: "string", default: DEFAULT_KEY_FILE },
      "skip-build": { type: "boolean", default: false },
      "dry-run": { type: "boolean", default: false },
      help: { type: "boolean", short: "h", default: false },
    },
    strict: true,
  });

  if (values.help) {
    printUsage();
    return;
  }

  const nativeVersion = values["native-version"]?.trim() || readDefaultNativeVersion();
  const channel = values.channel?.trim() || "production";
  const relayUrl = (values["relay-url"] ?? DEFAULT_DESKTOP_OTA_BASE_URL).replace(/\/+$/, "");
  const message = values.message?.trim() || readGitCommitSubject();
  const shortSha = readGitShortSha();
  const timestamp = new Date()
    .toISOString()
    .replace(/[-:]/g, "")
    .replace(/\.\d+Z$/, "Z");
  const releaseId = values.id?.trim() || `ota-${timestamp}-${shortSha}`;
  const keyFile = values["key-file"] ?? DEFAULT_KEY_FILE;

  if (!values["skip-build"]) {
    console.log("[desktop-ota] Building @t3tools/web and t3 server bundles...");
    NodeChildProcess.execFileSync(
      "vp",
      ["run", "--filter", "@t3tools/web", "--filter", "t3", "build"],
      { cwd: REPO_ROOT, stdio: "inherit" },
    );
  }

  if (!NodeFS.existsSync(NodePath.join(SERVER_DIST_DIR, "bin.mjs"))) {
    throw new Error(`Missing ${SERVER_DIST_DIR}/bin.mjs (run build first)`);
  }
  const clientSourceDir = NodeFS.existsSync(NodePath.join(WEB_DIST_DIR, "index.html"))
    ? WEB_DIST_DIR
    : NodePath.join(SERVER_DIST_DIR, "client");
  if (!NodeFS.existsSync(NodePath.join(clientSourceDir, "index.html"))) {
    throw new Error(`Missing web index.html in ${clientSourceDir} (run build first)`);
  }

  const serverFiles = walkFiles(SERVER_DIST_DIR, "apps/server/dist", {
    excludeTopLevelDirs: new Set(["client"]),
  });
  const clientFiles = walkFiles(clientSourceDir, "apps/server/dist/client");
  const allFiles = [...serverFiles, ...clientFiles];

  const filesMap: Record<string, DesktopOtaManifestFileEntry> = {};
  const fileBySha = new Map<string, CollectedFile>();
  let totalRawBytes = 0;
  for (const file of allFiles) {
    filesMap[file.relPath] = { sha256: file.sha256, size: file.size };
    totalRawBytes += file.size;
    if (!fileBySha.has(file.sha256)) {
      fileBySha.set(file.sha256, file);
    }
  }

  const unsignedManifest: DesktopOtaUnsignedManifest = {
    schemaVersion: 1,
    id: releaseId,
    nativeVersion,
    channel,
    createdAt: new Date().toISOString(),
    message,
    files: filesMap,
  };

  const privateKeyPem = readPrivateKeyPem(keyFile);
  const signedManifest = signDesktopOtaManifest(unsignedManifest, privateKeyPem);
  if (!verifyDesktopOtaManifestSignature(signedManifest)) {
    throw new Error(
      "Signed manifest did not verify against DEFAULT_DESKTOP_OTA_PUBLIC_KEY_PEM — check private key!",
    );
  }

  console.log(
    `[desktop-ota] Prepared ${releaseId} (native=${nativeVersion}, channel=${channel}, files=${allFiles.length}, uniqueBlobs=${fileBySha.size}, raw=${(totalRawBytes / 1024 / 1024).toFixed(1)} MiB)`,
  );

  if (values["dry-run"]) {
    console.log("[desktop-ota] --dry-run complete (Ed25519 signature verified locally).");
    return;
  }

  const adminSecret = readAdminSecret();
  const uniqueHashes = [...fileBySha.keys()];
  const missingHashes = await checkMissingBlobs(relayUrl, adminSecret, uniqueHashes);
  const r2Direct = readR2DirectConfig();
  const uploadConcurrency = r2Direct ? UPLOAD_CONCURRENCY_R2 : UPLOAD_CONCURRENCY_WORKER;
  console.log(
    `[desktop-ota] Deduplication: ${uniqueHashes.length - missingHashes.size}/${uniqueHashes.length} blobs already in R2; uploading ${missingHashes.size} new blobs via ${r2Direct ? "direct R2 S3 API" : "Worker admin API"} (concurrency=${uploadConcurrency})...`,
  );

  let uploadedCount = 0;
  let uploadedCompressedBytes = 0;
  const missingList = [...missingHashes];
  await runPool(missingList, uploadConcurrency, async (sha256) => {
    const file = fileBySha.get(sha256)!;
    const raw = NodeFS.readFileSync(file.fullPath);
    const compressed = NodeZlib.gzipSync(raw, { level: 6 });
    const resp = r2Direct
      ? await (() => {
          const signed = signR2PutHeaders(
            r2Direct,
            `desktop-ota/blobs/${sha256}.gz`,
            compressed,
            sha256,
          );
          return fetchWithRetry(signed.url, {
            method: "PUT",
            headers: signed.headers,
            body: compressed,
          });
        })()
      : await fetchWithRetry(`${relayUrl}/api/admin/desktop-ota/blobs/${sha256}`, {
          method: "PUT",
          headers: {
            authorization: `Bearer ${adminSecret}`,
            "content-type": "application/octet-stream",
          },
          body: compressed,
        });
    if (!resp.ok) {
      throw new Error(`Upload blob ${sha256} (${file.relPath}) failed (HTTP ${resp.status})`);
    }
    uploadedCount += 1;
    uploadedCompressedBytes += compressed.byteLength;
    if (uploadedCount % 250 === 0 || uploadedCount === missingList.length) {
      console.log(
        `[desktop-ota] Uploaded ${uploadedCount}/${missingList.length} blobs (${(uploadedCompressedBytes / 1024 / 1024).toFixed(2)} MiB gzipped)...`,
      );
    }
  });

  const manifestResp = await fetchWithRetry(`${relayUrl}/api/admin/desktop-ota/manifest`, {
    method: "PUT",
    headers: {
      authorization: `Bearer ${adminSecret}`,
      "content-type": "application/json",
    },
    body: JSON.stringify(signedManifest),
  });
  if (!manifestResp.ok) {
    throw new Error(
      `Publish manifest failed (HTTP ${manifestResp.status}): ${await manifestResp.text()}`,
    );
  }

  const elapsedSec = ((Date.now() - startedAt) / 1000).toFixed(1);
  console.log(
    `[desktop-ota] Published ${releaseId} in ${elapsedSec}s (uploaded ${uploadedCount} blobs, ${(uploadedCompressedBytes / 1024 / 1024).toFixed(2)} MiB gzipped)`,
  );
  console.log(
    `[desktop-ota] Manifest URL: ${relayUrl}/api/desktop-ota/manifest?nativeVersion=${encodeURIComponent(nativeVersion)}&channel=${encodeURIComponent(channel)}`,
  );
}

main().catch((error) => {
  console.error(`[desktop-ota] ERROR: ${error instanceof Error ? error.message : String(error)}`);
  process.exit(1);
});
