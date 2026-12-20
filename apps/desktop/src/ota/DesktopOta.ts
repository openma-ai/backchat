// oxlint-disable effecttsgo/node-builtin-import -- Desktop OTA verifies Ed25519 signatures and stages files directly on disk.
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as NodeZlib from "node:zlib";

const SHA256_HEX_RE = /^[a-f0-9]{64}$/;
const SAFE_SEGMENT_RE = /^[A-Za-z0-9._-]{1,64}$/;
const SERVER_DIST_PREFIX = "apps/server/dist/";
const CLIENT_ASSETS_OVERLAY_PREFIX = "apps/server/dist/client/assets/";
const BACKEND_ENTRY_REL_PATH = "apps/server/dist/bin.mjs";
const CLIENT_INDEX_REL_PATH = "apps/server/dist/client/index.html";
const MAX_UNCONFIRMED_BOOT_ATTEMPTS = 2;
const MAX_RETAINED_RELEASES = 2;

export const DEFAULT_DESKTOP_OTA_BASE_URL = "https://api.backchat.openma.ai";

const DEFAULT_DESKTOP_OTA_PUBLIC_KEY_PEM = [
  "-----BEGIN PUBLIC KEY-----",
  "MCowBQYDK2VwAyEAkYAMZaywp6DjSVSzXRYTZ/smxmaJQjrHA2/RgQkwj4w=",
  "-----END PUBLIC KEY-----",
].join("\n");

export interface DesktopOtaManifestFileEntry {
  readonly sha256: string;
  readonly size: number;
}

export interface DesktopOtaUnsignedManifest {
  readonly schemaVersion: 1;
  readonly id: string;
  readonly nativeVersion: string;
  readonly channel: string;
  readonly createdAt: string;
  readonly message?: string;
  readonly files: Readonly<Record<string, DesktopOtaManifestFileEntry>>;
}

export interface DesktopOtaSignedManifest extends DesktopOtaUnsignedManifest {
  readonly signature: string;
}

export interface ActiveDesktopOtaResolution {
  readonly releaseId: string;
  readonly releaseDir: string;
  readonly backendEntryPath: string;
  readonly clientAssetsDir: string;
}

export type DesktopOtaSyncResult =
  | { readonly status: "up-to-date"; readonly reason: string }
  | { readonly status: "rejected"; readonly reason: string }
  | {
      readonly status: "staged";
      readonly releaseId: string;
      readonly downloadedFiles: number;
      readonly downloadedBytes: number;
      readonly reusedFiles: number;
      readonly skippedBuiltInAssets: number;
    };

interface ActiveDesktopOtaPointer {
  readonly id: string;
  readonly nativeVersion: string;
  readonly channel: string;
  readonly bootAttempts: number;
  readonly confirmed: boolean;
}

interface FailedDesktopOtaRecord {
  readonly failedIds: ReadonlyArray<string>;
}

function sha256Hex(data: Uint8Array): string {
  return NodeCrypto.createHash("sha256").update(data).digest("hex");
}

function readJsonFileSync(filePath: string): unknown {
  try {
    return JSON.parse(NodeFS.readFileSync(filePath, "utf8")) as unknown;
  } catch {
    return null;
  }
}

function writeJsonAtomicSync(filePath: string, value: unknown): void {
  const dir = NodePath.dirname(filePath);
  NodeFS.mkdirSync(dir, { recursive: true });
  const tempPath = `${filePath}.${NodeCrypto.randomBytes(6).toString("hex")}.tmp`;
  NodeFS.writeFileSync(tempPath, `${JSON.stringify(value, null, 2)}\n`, "utf8");
  NodeFS.renameSync(tempPath, filePath);
}

function removePathQuietlySync(targetPath: string): void {
  try {
    NodeFS.rmSync(targetPath, { recursive: true, force: true });
  } catch {}
}

function resolveSafeSubpath(rootDir: string, relPath: string): string | null {
  if (
    relPath.length === 0 ||
    relPath.startsWith("/") ||
    relPath.includes("..") ||
    relPath.includes("\\") ||
    relPath.includes("\0")
  ) {
    return null;
  }
  const resolvedRoot = NodePath.resolve(rootDir);
  const resolvedTarget = NodePath.resolve(resolvedRoot, relPath);
  if (
    resolvedTarget !== resolvedRoot &&
    !resolvedTarget.startsWith(`${resolvedRoot}${NodePath.sep}`)
  ) {
    return null;
  }
  return resolvedTarget;
}

function isValidPointer(raw: unknown): raw is ActiveDesktopOtaPointer {
  if (!raw || typeof raw !== "object") return false;
  const obj = raw as Record<string, unknown>;
  return (
    typeof obj.id === "string" &&
    SAFE_SEGMENT_RE.test(obj.id) &&
    typeof obj.nativeVersion === "string" &&
    SAFE_SEGMENT_RE.test(obj.nativeVersion) &&
    typeof obj.channel === "string" &&
    SAFE_SEGMENT_RE.test(obj.channel) &&
    typeof obj.bootAttempts === "number" &&
    Number.isInteger(obj.bootAttempts) &&
    obj.bootAttempts >= 0 &&
    typeof obj.confirmed === "boolean"
  );
}

function readFailedReleaseIdsSync(otaDir: string): Set<string> {
  const raw = readJsonFileSync(NodePath.join(otaDir, "failed.json"));
  if (!raw || typeof raw !== "object") return new Set();
  const list = (raw as Partial<FailedDesktopOtaRecord>).failedIds;
  if (!Array.isArray(list)) return new Set();
  return new Set(list.filter((id): id is string => typeof id === "string"));
}

function recordFailedReleaseIdSync(otaDir: string, releaseId: string): void {
  const existing = readFailedReleaseIdsSync(otaDir);
  existing.add(releaseId);
  const failedIds = [...existing].slice(-20);
  try {
    writeJsonAtomicSync(NodePath.join(otaDir, "failed.json"), {
      failedIds,
    } satisfies FailedDesktopOtaRecord);
  } catch {}
}

export function canonicalizeDesktopOtaPayload(manifest: DesktopOtaUnsignedManifest): string {
  const sortedFiles: Record<string, DesktopOtaManifestFileEntry> = {};
  for (const key of Object.keys(manifest.files).toSorted()) {
    const entry = manifest.files[key]!;
    sortedFiles[key] = {
      sha256: entry.sha256.toLowerCase(),
      size: entry.size,
    };
  }
  const canonical: Record<string, unknown> = {
    schemaVersion: manifest.schemaVersion,
    id: manifest.id,
    nativeVersion: manifest.nativeVersion,
    channel: manifest.channel,
    createdAt: manifest.createdAt,
  };
  if (manifest.message !== undefined) {
    canonical.message = manifest.message;
  }
  canonical.files = sortedFiles;
  return JSON.stringify(canonical);
}

function isValidDesktopOtaManifest(raw: unknown): raw is DesktopOtaSignedManifest {
  if (!raw || typeof raw !== "object") return false;
  const obj = raw as Record<string, unknown>;
  if (obj.schemaVersion !== 1) return false;
  if (typeof obj.id !== "string" || !SAFE_SEGMENT_RE.test(obj.id)) return false;
  if (typeof obj.nativeVersion !== "string" || !SAFE_SEGMENT_RE.test(obj.nativeVersion)) {
    return false;
  }
  if (typeof obj.channel !== "string" || !SAFE_SEGMENT_RE.test(obj.channel)) return false;
  if (typeof obj.createdAt !== "string" || obj.createdAt.length === 0) return false;
  if (obj.message !== undefined && typeof obj.message !== "string") return false;
  if (typeof obj.signature !== "string" || obj.signature.length < 32) return false;
  if (!obj.files || typeof obj.files !== "object" || Array.isArray(obj.files)) return false;

  const files = obj.files as Record<string, unknown>;
  if (!(BACKEND_ENTRY_REL_PATH in files) || !(CLIENT_INDEX_REL_PATH in files)) {
    return false;
  }
  for (const [relPath, entry] of Object.entries(files)) {
    if (
      !relPath.startsWith(SERVER_DIST_PREFIX) ||
      relPath.includes("..") ||
      relPath.includes("\\") ||
      relPath.includes("\0")
    ) {
      return false;
    }
    if (!entry || typeof entry !== "object") return false;
    const file = entry as Record<string, unknown>;
    if (typeof file.sha256 !== "string" || !SHA256_HEX_RE.test(file.sha256)) return false;
    if (typeof file.size !== "number" || !Number.isInteger(file.size) || file.size < 0) {
      return false;
    }
  }
  return true;
}

export function signDesktopOtaManifest(
  payload: DesktopOtaUnsignedManifest,
  privateKeyPem: string,
): DesktopOtaSignedManifest {
  const canonical = canonicalizeDesktopOtaPayload(payload);
  const signature = NodeCrypto.sign(null, Buffer.from(canonical, "utf8"), privateKeyPem).toString(
    "base64",
  );
  return {
    ...payload,
    signature,
  };
}

export function verifyDesktopOtaManifestSignature(
  manifest: DesktopOtaSignedManifest,
  publicKeyPem: string = DEFAULT_DESKTOP_OTA_PUBLIC_KEY_PEM,
): boolean {
  try {
    const canonical = canonicalizeDesktopOtaPayload(manifest);
    const signatureBytes = Buffer.from(manifest.signature, "base64");
    if (signatureBytes.length !== 64) {
      return false;
    }
    return NodeCrypto.verify(null, Buffer.from(canonical, "utf8"), publicKeyPem, signatureBytes);
  } catch {
    return false;
  }
}

function verifyFileSha256Sync(filePath: string, expectedSha256: string): boolean {
  try {
    const bytes = NodeFS.readFileSync(filePath);
    return sha256Hex(bytes) === expectedSha256;
  } catch {
    return false;
  }
}

export function resolveActiveDesktopOtaSync(input: {
  readonly stateDir: string;
  readonly nativeVersion: string;
  readonly channel: string;
  readonly publicKeyPem?: string;
}): ActiveDesktopOtaResolution | null {
  try {
    const otaDir = NodePath.join(input.stateDir, "ota");
    const pointerPath = NodePath.join(otaDir, "active.json");
    const rawPointer = readJsonFileSync(pointerPath);
    if (!isValidPointer(rawPointer)) {
      return null;
    }

    if (rawPointer.nativeVersion !== input.nativeVersion || rawPointer.channel !== input.channel) {
      // Native app was upgraded or switched channels — drop stale OTA pointer cleanly.
      removePathQuietlySync(pointerPath);
      return null;
    }

    if (!rawPointer.confirmed && rawPointer.bootAttempts >= MAX_UNCONFIRMED_BOOT_ATTEMPTS) {
      // Unconfirmed OTA failed to become ready across consecutive launches: roll back to built-in app.asar.
      recordFailedReleaseIdSync(otaDir, rawPointer.id);
      removePathQuietlySync(pointerPath);
      return null;
    }

    const releaseDir = NodePath.join(otaDir, "releases", rawPointer.id);
    const rawManifest = readJsonFileSync(NodePath.join(releaseDir, "manifest.json"));
    if (
      !isValidDesktopOtaManifest(rawManifest) ||
      rawManifest.id !== rawPointer.id ||
      rawManifest.nativeVersion !== input.nativeVersion ||
      rawManifest.channel !== input.channel ||
      !verifyDesktopOtaManifestSignature(rawManifest, input.publicKeyPem)
    ) {
      recordFailedReleaseIdSync(otaDir, rawPointer.id);
      removePathQuietlySync(pointerPath);
      return null;
    }

    const backendEntryPath = resolveSafeSubpath(releaseDir, BACKEND_ENTRY_REL_PATH);
    const clientIndexPath = resolveSafeSubpath(releaseDir, CLIENT_INDEX_REL_PATH);
    const backendEntrySpec = rawManifest.files[BACKEND_ENTRY_REL_PATH];
    const clientIndexSpec = rawManifest.files[CLIENT_INDEX_REL_PATH];
    if (
      !backendEntryPath ||
      !clientIndexPath ||
      !backendEntrySpec ||
      !clientIndexSpec ||
      !verifyFileSha256Sync(backendEntryPath, backendEntrySpec.sha256) ||
      !verifyFileSha256Sync(clientIndexPath, clientIndexSpec.sha256)
    ) {
      recordFailedReleaseIdSync(otaDir, rawPointer.id);
      removePathQuietlySync(pointerPath);
      return null;
    }

    if (!rawPointer.confirmed) {
      writeJsonAtomicSync(pointerPath, {
        ...rawPointer,
        bootAttempts: rawPointer.bootAttempts + 1,
      } satisfies ActiveDesktopOtaPointer);
    }

    return {
      releaseId: rawPointer.id,
      releaseDir,
      backendEntryPath,
      clientAssetsDir: NodePath.join(releaseDir, "apps/server/dist/client"),
    };
  } catch {
    return null;
  }
}

export function confirmActiveDesktopOtaSync(input: {
  readonly stateDir: string;
  readonly releaseId: string;
}): boolean {
  try {
    const pointerPath = NodePath.join(input.stateDir, "ota", "active.json");
    const rawPointer = readJsonFileSync(pointerPath);
    if (!isValidPointer(rawPointer) || rawPointer.id !== input.releaseId) {
      return false;
    }
    if (rawPointer.confirmed && rawPointer.bootAttempts === 0) {
      return true;
    }
    writeJsonAtomicSync(pointerPath, {
      ...rawPointer,
      confirmed: true,
      bootAttempts: 0,
    } satisfies ActiveDesktopOtaPointer);
    return true;
  } catch {
    return false;
  }
}

function tryReadMatchingLocalFileSync(
  filePath: string,
  expectedSha256: string,
  expectedSize: number,
): Buffer | null {
  try {
    if (NodeFS.statSync(filePath).size !== expectedSize) {
      return null;
    }
    const bytes = NodeFS.readFileSync(filePath);
    if (bytes.byteLength === expectedSize && sha256Hex(bytes) === expectedSha256) {
      return bytes;
    }
    return null;
  } catch {
    return null;
  }
}

function decodeMaybeGzippedBlob(bytes: Uint8Array, encodingHeader: string | null): Buffer {
  const isGzip =
    encodingHeader?.toLowerCase() === "gzip" ||
    (bytes.length >= 2 && bytes[0] === 0x1f && bytes[1] === 0x8b);
  return isGzip ? NodeZlib.gunzipSync(bytes) : Buffer.from(bytes);
}

function pruneOldReleasesSync(otaDir: string, keepIds: ReadonlySet<string>): void {
  const releasesDir = NodePath.join(otaDir, "releases");
  try {
    const entries = NodeFS.readdirSync(releasesDir, { withFileTypes: true })
      .filter((entry) => entry.isDirectory())
      .map((entry) => {
        const fullPath = NodePath.join(releasesDir, entry.name);
        let mtimeMs = 0;
        try {
          mtimeMs = NodeFS.statSync(fullPath).mtimeMs;
        } catch {}
        return { id: entry.name, fullPath, mtimeMs };
      })
      .toSorted((a, b) => b.mtimeMs - a.mtimeMs);

    const retained = new Set<string>(keepIds);
    for (const entry of entries) {
      if (retained.size >= Math.max(MAX_RETAINED_RELEASES, keepIds.size)) {
        break;
      }
      retained.add(entry.id);
    }
    for (const entry of entries) {
      if (!retained.has(entry.id)) {
        removePathQuietlySync(entry.fullPath);
      }
    }
  } catch {}
  removePathQuietlySync(NodePath.join(otaDir, "staging"));
}

async function runPool<T>(
  items: ReadonlyArray<T>,
  concurrency: number,
  worker: (item: T) => Promise<void>,
): Promise<void> {
  let nextIndex = 0;
  const workerCount = Math.max(1, Math.min(concurrency, items.length));
  await Promise.all(
    Array.from({ length: workerCount }, async () => {
      while (nextIndex < items.length) {
        const index = nextIndex;
        nextIndex += 1;
        await worker(items[index]!);
      }
    }),
  );
}

export async function syncDesktopOtaUpdate(input: {
  readonly stateDir: string;
  readonly nativeVersion: string;
  readonly channel: string;
  readonly builtInServerRoot: string;
  readonly activeReleaseId: string | null;
  readonly baseUrl?: string;
  readonly publicKeyPem?: string;
  readonly fetchImpl?: typeof fetch;
  readonly concurrency?: number;
}): Promise<DesktopOtaSyncResult> {
  const fetchFn = input.fetchImpl ?? fetch;
  const baseUrl = (input.baseUrl ?? DEFAULT_DESKTOP_OTA_BASE_URL).replace(/\/+$/, "");
  const otaDir = NodePath.join(input.stateDir, "ota");
  const pointerPath = NodePath.join(otaDir, "active.json");

  const manifestUrl =
    `${baseUrl}/api/desktop-ota/manifest?nativeVersion=${encodeURIComponent(input.nativeVersion)}` +
    `&channel=${encodeURIComponent(input.channel)}`;
  const manifestResp = await fetchFn(manifestUrl, {
    headers: { accept: "application/json" },
  });
  if (manifestResp.status === 204 || manifestResp.status === 404) {
    return { status: "up-to-date", reason: "no_remote_manifest" };
  }
  if (!manifestResp.ok) {
    return { status: "rejected", reason: `manifest_http_${manifestResp.status}` };
  }

  let rawManifest: unknown;
  try {
    rawManifest = (await manifestResp.json()) as unknown;
  } catch {
    return { status: "rejected", reason: "invalid_manifest_json" };
  }

  if (!isValidDesktopOtaManifest(rawManifest)) {
    return { status: "rejected", reason: "invalid_manifest_schema" };
  }
  if (rawManifest.nativeVersion !== input.nativeVersion || rawManifest.channel !== input.channel) {
    return { status: "rejected", reason: "manifest_target_mismatch" };
  }
  if (!verifyDesktopOtaManifestSignature(rawManifest, input.publicKeyPem)) {
    return { status: "rejected", reason: "invalid_signature" };
  }

  const currentPointer = readJsonFileSync(pointerPath);
  const stagedId = isValidPointer(currentPointer) ? currentPointer.id : null;
  if (rawManifest.id === input.activeReleaseId || rawManifest.id === stagedId) {
    return { status: "up-to-date", reason: "already_current" };
  }
  if (readFailedReleaseIdsSync(otaDir).has(rawManifest.id)) {
    return { status: "rejected", reason: "previously_failed_release" };
  }

  const stagingDir = NodePath.join(
    otaDir,
    "staging",
    `${rawManifest.id}-${NodeCrypto.randomBytes(4).toString("hex")}`,
  );
  NodeFS.mkdirSync(stagingDir, { recursive: true });

  let downloadedFiles = 0;
  let downloadedBytes = 0;
  let reusedFiles = 0;
  let skippedBuiltInAssets = 0;

  try {
    const activeReleaseDir =
      input.activeReleaseId !== null
        ? NodePath.join(otaDir, "releases", input.activeReleaseId)
        : null;
    const toDownload: Array<{
      readonly relPath: string;
      readonly entry: DesktopOtaManifestFileEntry;
      readonly targetPath: string;
    }> = [];

    for (const [relPath, entry] of Object.entries(rawManifest.files)) {
      const targetPath = resolveSafeSubpath(stagingDir, relPath);
      if (!targetPath) {
        throw new Error(`Unsafe OTA file path: ${relPath}`);
      }

      const builtInPath = resolveSafeSubpath(input.builtInServerRoot, relPath);
      const builtInBytes = builtInPath
        ? tryReadMatchingLocalFileSync(builtInPath, entry.sha256, entry.size)
        : null;
      if (builtInBytes !== null) {
        if (relPath.startsWith(CLIENT_ASSETS_OVERLAY_PREFIX)) {
          // Served directly from Apple-notarized built-in app.asar via fallbackAssetDirectory.
          skippedBuiltInAssets += 1;
          continue;
        }
        NodeFS.mkdirSync(NodePath.dirname(targetPath), { recursive: true });
        NodeFS.writeFileSync(targetPath, builtInBytes);
        reusedFiles += 1;
        continue;
      }

      const activePath = activeReleaseDir ? resolveSafeSubpath(activeReleaseDir, relPath) : null;
      const activeBytes = activePath
        ? tryReadMatchingLocalFileSync(activePath, entry.sha256, entry.size)
        : null;
      if (activeBytes !== null) {
        NodeFS.mkdirSync(NodePath.dirname(targetPath), { recursive: true });
        NodeFS.writeFileSync(targetPath, activeBytes);
        reusedFiles += 1;
        continue;
      }

      toDownload.push({ relPath, entry, targetPath });
    }

    // Deduplicate blob fetches when multiple files share identical content hash.
    const uniqueHashes = [...new Set(toDownload.map((item) => item.entry.sha256))];
    const blobCache = new Map<string, Buffer>();
    await runPool(uniqueHashes, input.concurrency ?? 6, async (sha256) => {
      const resp = await fetchFn(`${baseUrl}/api/desktop-ota/blobs/${sha256}`);
      if (!resp.ok) {
        throw new Error(`Failed to fetch OTA blob ${sha256}: HTTP ${resp.status}`);
      }
      const compressed = new Uint8Array(await resp.arrayBuffer());
      downloadedBytes += compressed.byteLength;
      const raw = decodeMaybeGzippedBlob(compressed, resp.headers.get("x-backchat-blob-encoding"));
      if (sha256Hex(raw) !== sha256) {
        throw new Error(`SHA-256 mismatch for OTA blob ${sha256}`);
      }
      blobCache.set(sha256, raw);
    });

    for (const item of toDownload) {
      const raw = blobCache.get(item.entry.sha256);
      if (!raw || raw.byteLength !== item.entry.size) {
        throw new Error(`Size mismatch for OTA file ${item.relPath}`);
      }
      NodeFS.mkdirSync(NodePath.dirname(item.targetPath), { recursive: true });
      NodeFS.writeFileSync(item.targetPath, raw);
      downloadedFiles += 1;
    }

    writeJsonAtomicSync(NodePath.join(stagingDir, "manifest.json"), rawManifest);

    const finalReleaseDir = NodePath.join(otaDir, "releases", rawManifest.id);
    NodeFS.mkdirSync(NodePath.dirname(finalReleaseDir), { recursive: true });
    removePathQuietlySync(finalReleaseDir);
    NodeFS.renameSync(stagingDir, finalReleaseDir);

    writeJsonAtomicSync(pointerPath, {
      id: rawManifest.id,
      nativeVersion: rawManifest.nativeVersion,
      channel: rawManifest.channel,
      bootAttempts: 0,
      confirmed: false,
    } satisfies ActiveDesktopOtaPointer);

    const keepIds = new Set<string>([rawManifest.id]);
    if (input.activeReleaseId) {
      keepIds.add(input.activeReleaseId);
    }
    pruneOldReleasesSync(otaDir, keepIds);

    return {
      status: "staged",
      releaseId: rawManifest.id,
      downloadedFiles,
      downloadedBytes,
      reusedFiles,
      skippedBuiltInAssets,
    };
  } catch (error) {
    removePathQuietlySync(stagingDir);
    return {
      status: "rejected",
      reason: error instanceof Error ? error.message : String(error),
    };
  }
}
