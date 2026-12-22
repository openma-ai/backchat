// oxlint-disable effecttsgo/node-builtin-import, effecttsgo/global-timers, effecttsgo/global-fetch -- mabox CLI orchestration spawns subprocesses with kill timers, extracts bundled VM artifacts, inspects local anchor files, and falls back to GitHub releases when unbundled.
import * as NodeChildProcess from "node:child_process";
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodeHttp from "node:http";
import * as NodeHttps from "node:https";
import * as NodeNet from "node:net";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";

import {
  DEFAULT_MABOX_GUEST_MOUNT_PATH,
  findMaboxAnchorSync,
  invalidateMaboxAnchorCache,
  isGitMetadataRelativePath,
  resolveGuestCwd,
  resolveGuestPath,
  resolveMaboxAnchorDir,
  sanitizeMaboxWorktreeName,
  writeMaboxAnchorSync,
  type MaboxWorkspaceAnchor,
} from "./anchor.ts";
import {
  hasExplicitMaboxEndpoint,
  isLocalMaboxEndpoint,
  resolveBundledMaboxArtifactsPath,
  resolveMaboxBinaryPath,
  resolveMaboxEndpoint,
  resolveMaboxVzHelperPath,
} from "./binary.ts";
import {
  createMaboxColdStartCoordinator,
  type MaboxColdStartPhase,
  type MaboxProjectWarmStatus,
  type MaboxWarmProjectInput,
} from "./coldStart.ts";
import {
  buildDefaultMaboxGuestMounts,
  ensureMaboxGuestAgentInstalled,
  listMaboxGuestAgentStatuses,
  resolveMaboxGuestAgentsDir,
  type GuestAgentInvocation,
  type MaboxGuestAgentInstallStatus,
  type MaboxGuestAgentKind,
} from "./guestAgents.ts";

const DEFAULT_EXEC_TIMEOUT_MS = 60_000;
const DEFAULT_MAX_OUTPUT_BYTES = 4 * 1024 * 1024;
const PROJECT_READ_FILE_MAX_BYTES = 1024 * 1024;
const DAEMON_START_TIMEOUT_MS = 20_000;
const DAEMON_STOP_TIMEOUT_MS = 3_000;
const DAEMON_FORCE_KILL_TIMEOUT_MS = 1_000;
const DAEMON_RECYCLE_COOLDOWN_MS = 15_000;
const DAEMON_RUNTIME_FILENAME = "daemon-runtime.json";

export class MaboxCommandError extends Schema.TaggedError<MaboxCommandError>()(
  "MaboxCommandError",
  {
    operation: Schema.String,
    exitCode: Schema.optional(Schema.NullOr(Schema.Number)),
    detail: Schema.String,
    cause: Schema.optional(Schema.Defect()),
  },
) {
  override get message(): string {
    return `Mabox ${this.operation} failed: ${this.detail}`;
  }
}

export class MaboxWorkspaceNotFoundError extends Schema.TaggedError<MaboxWorkspaceNotFoundError>()(
  "MaboxWorkspaceNotFoundError",
  {
    cwd: Schema.String,
  },
) {
  override get message(): string {
    return `Path '${this.cwd}' is not a Mabox microVM workspace.`;
  }
}

export class MaboxPathEscapeError extends Schema.TaggedError<MaboxPathEscapeError>()(
  "MaboxPathEscapeError",
  {
    workspaceRoot: Schema.String,
    requestedPath: Schema.String,
  },
) {
  override get message(): string {
    return `Path '${this.requestedPath}' escapes or targets forbidden metadata inside Mabox workspace '${this.workspaceRoot}'.`;
  }
}

export const MaboxRuntimeError = Schema.Union([
  MaboxCommandError,
  MaboxWorkspaceNotFoundError,
  MaboxPathEscapeError,
]);
export type MaboxRuntimeError = typeof MaboxRuntimeError.Type;

export interface MaboxRuntimeOptions {
  readonly binaryPath?: string | undefined;
  readonly endpoint?: string | undefined;
  readonly baseDir?: string | undefined;
  readonly stateDir?: string | undefined;
  readonly resourcesPath?: string | undefined;
  readonly artifactsDir?: string | undefined;
  readonly artifactsUrl?: string | undefined;
  readonly bundledArtifactsPath?: string | undefined;
  readonly autoInit?: boolean | undefined;
}

export class MaboxRuntimeConfig extends Context.Reference<MaboxRuntimeOptions>(
  "t3/mabox/MaboxRuntimeConfig",
  { defaultValue: () => ({}) },
) {}

export type MaboxInitState = "idle" | "running" | "succeeded" | "failed";

export interface MaboxStatusResult {
  readonly available: boolean;
  readonly binaryPath: string;
  readonly endpoint: string;
  readonly daemonHealthy: boolean;
  readonly runtimeBackend: string | null;
  readonly detail: string | null;
  readonly artifactsReady: boolean;
  readonly helperReady: boolean;
  readonly kernelPath: string | null;
  readonly rootfsPath: string | null;
  readonly initState: MaboxInitState;
  readonly initDetail: string | null;
  readonly guestAgents: ReadonlyArray<MaboxGuestAgentInstallStatus>;
}

export interface MaboxWorktreeListEntry {
  readonly repoRoot: string;
  readonly name: string;
  readonly state: string;
  readonly mode: string;
  readonly sandboxId: string | null;
  readonly parentWorktree: string | null;
  readonly baseSpec: string;
  readonly baseCommit: string;
  readonly stepCount: number;
  readonly lastCheckpointId: string | null;
  readonly createdAtUnixMs: number;
}

export interface MaboxStepLogEntry {
  readonly stepIndex: number;
  readonly commitSha: string;
  readonly message: string;
  readonly createdAtUnixMs: number;
  readonly vmCheckpointId: string | null;
}

export interface MaboxForkFromResult {
  readonly anchor: MaboxWorkspaceAnchor;
  readonly worktreeName: string;
  readonly worktreePath: string;
  readonly branch: string;
  readonly parentWorktree: string;
}

export interface MaboxForkInput {
  readonly repoRoot: string;
  readonly baseRef: string;
  readonly branch?: string | undefined;
  readonly worktreeName?: string | undefined;
  readonly startFromOrigin?: boolean | undefined;
  readonly template?: string | undefined;
  readonly vcpu?: number | undefined;
  readonly memoryMib?: number | undefined;
  readonly eager?: boolean | undefined;
  readonly baseDir?: string | undefined;
}

export interface MaboxForkResult {
  readonly anchor: MaboxWorkspaceAnchor;
  readonly worktreePath: string;
  readonly branch: string;
  readonly worktreeName: string;
  readonly sandboxId: string | null;
  readonly state: string;
}

export interface MaboxExecInput {
  readonly command: string;
  readonly args: ReadonlyArray<string>;
  readonly cwd?: string | undefined;
  readonly env?: Readonly<Record<string, string | undefined>> | undefined;
  readonly stdin?: string | undefined;
  readonly timeoutMs?: number | undefined;
  readonly maxOutputBytes?: number | undefined;
  readonly onStdoutChunk?: ((chunk: Uint8Array) => void) | undefined;
}

export interface MaboxExecResult {
  readonly exitCode: number;
  readonly stdout: string;
  readonly stderr: string;
  readonly stdoutTruncated: boolean;
  readonly stderrTruncated: boolean;
}

export interface MaboxReadFileResult {
  readonly relativePath: string;
  readonly contents: string;
  readonly byteLength: number;
  readonly truncated: boolean;
  readonly exists: boolean;
  readonly isBinary: boolean;
}

export interface MaboxStatResult {
  readonly kind: "file" | "directory" | "other";
  readonly byteLength?: number | undefined;
}

export interface MaboxWorkspaceFileEntry {
  readonly path: string;
  readonly kind: "file" | "directory";
}

export interface MaboxDiffResult {
  readonly worktreeName: string;
  readonly filesChanged: number;
  readonly insertions: number;
  readonly deletions: number;
  readonly added: ReadonlyArray<string>;
  readonly modified: ReadonlyArray<string>;
  readonly deleted: ReadonlyArray<string>;
  readonly patch: string;
}

export interface MaboxStepResult {
  readonly worktreeName: string;
  readonly stepIndex: number;
  readonly commitSha: string;
  readonly message: string;
}

export interface MaboxPublishInput {
  readonly mode?: "branch" | "working-tree" | "patch" | undefined;
  readonly branch?: string | undefined;
  readonly message?: string | undefined;
  readonly verify?: boolean | undefined;
  readonly force?: boolean | undefined;
}

export interface MaboxPublishResult {
  readonly mode: "branch" | "working-tree" | "patch";
  readonly branch: string | null;
  readonly commitSha: string | null;
  readonly filesChanged: number;
  readonly insertions: number;
  readonly deletions: number;
  readonly patch: string | null;
}

export interface MaboxPreviewResult {
  readonly worktreeName: string;
  readonly guestPort: number;
  readonly hostPort: number;
  readonly url: string;
}

export interface MaboxShellSpawnSpec {
  readonly executable: string;
  readonly args: ReadonlyArray<string>;
  readonly cwd: string;
  readonly env: Readonly<Record<string, string>>;
}

interface RawSpawnOutput {
  readonly exitCode: number | null;
  readonly stdout: string;
  readonly stderr: string;
  readonly stdoutTruncated: boolean;
  readonly stderrTruncated: boolean;
  readonly timedOut: boolean;
}

function runSubprocess(input: {
  readonly command: string;
  readonly args: ReadonlyArray<string>;
  readonly cwd: string;
  readonly env?: NodeJS.ProcessEnv | undefined;
  readonly stdin?: string | undefined;
  readonly timeoutMs?: number | undefined;
  readonly maxOutputBytes?: number | undefined;
  readonly onStdoutChunk?: ((chunk: Uint8Array) => void) | undefined;
}): Promise<RawSpawnOutput> {
  return new Promise((resolve, reject) => {
    const maxBytes = input.maxOutputBytes ?? DEFAULT_MAX_OUTPUT_BYTES;
    const timeoutMs = input.timeoutMs ?? DEFAULT_EXEC_TIMEOUT_MS;
    const child = NodeChildProcess.spawn(input.command, [...input.args], {
      cwd: input.cwd,
      env: input.env ?? process.env,
      stdio: ["pipe", "pipe", "pipe"],
    });

    const stdoutChunks: Buffer[] = [];
    const stderrChunks: Buffer[] = [];
    let stdoutBytes = 0;
    let stderrBytes = 0;
    let stdoutTruncated = false;
    let stderrTruncated = false;
    let timedOut = false;
    let settled = false;

    const timer =
      timeoutMs > 0
        ? setTimeout(() => {
            timedOut = true;
            child.kill("SIGTERM");
            setTimeout(() => {
              if (!settled) child.kill("SIGKILL");
            }, 1500).unref();
          }, timeoutMs)
        : undefined;
    timer?.unref();

    child.stdout.on("data", (chunk: Buffer) => {
      if (input.onStdoutChunk) {
        input.onStdoutChunk(chunk);
      }
      if (stdoutBytes < maxBytes) {
        const remaining = maxBytes - stdoutBytes;
        const slice = chunk.byteLength > remaining ? chunk.subarray(0, remaining) : chunk;
        stdoutChunks.push(slice);
        stdoutBytes += slice.byteLength;
        if (chunk.byteLength > remaining) stdoutTruncated = true;
      } else {
        stdoutTruncated = true;
      }
    });

    child.stderr.on("data", (chunk: Buffer) => {
      if (stderrBytes < maxBytes) {
        const remaining = maxBytes - stderrBytes;
        const slice = chunk.byteLength > remaining ? chunk.subarray(0, remaining) : chunk;
        stderrChunks.push(slice);
        stderrBytes += slice.byteLength;
        if (chunk.byteLength > remaining) stderrTruncated = true;
      } else {
        stderrTruncated = true;
      }
    });

    child.on("error", (error) => {
      if (timer) clearTimeout(timer);
      if (settled) return;
      settled = true;
      reject(error);
    });

    child.on("close", (code) => {
      if (timer) clearTimeout(timer);
      if (settled) return;
      settled = true;
      resolve({
        exitCode: code,
        stdout: Buffer.concat(stdoutChunks).toString("utf8"),
        stderr: Buffer.concat(stderrChunks).toString("utf8"),
        stdoutTruncated,
        stderrTruncated,
        timedOut,
      });
    });

    if (input.stdin !== undefined) {
      child.stdin.write(input.stdin);
    }
    child.stdin.end();
  });
}

function checkEndpointHealth(endpoint: string): Promise<boolean> {
  return new Promise((resolve) => {
    let url: URL;
    try {
      url = new URL("/healthz", endpoint);
    } catch {
      resolve(false);
      return;
    }
    const client = url.protocol === "https:" ? NodeHttps : NodeHttp;
    const req = client.get(url, { timeout: 1500 }, (res) => {
      res.resume();
      resolve((res.statusCode ?? 500) >= 200 && (res.statusCode ?? 500) < 300);
    });
    req.on("timeout", () => {
      req.destroy();
      resolve(false);
    });
    req.on("error", () => resolve(false));
  });
}

function isTcpEndpointOccupied(endpoint: string): Promise<boolean> {
  return new Promise((resolve) => {
    let url: URL;
    try {
      url = new URL(endpoint);
    } catch {
      resolve(false);
      return;
    }
    const port = Number(url.port || (url.protocol === "https:" ? "443" : "80"));
    const host = url.hostname.replace(/^\[|\]$/g, "");
    const socket = NodeNet.connect({ host, port });
    let settled = false;
    const finish = (occupied: boolean) => {
      if (settled) return;
      settled = true;
      socket.destroy();
      resolve(occupied);
    };
    socket.setTimeout(300);
    socket.once("connect", () => finish(true));
    socket.once("timeout", () => finish(false));
    socket.once("error", () => finish(false));
  });
}

interface ManagedDaemonRecord {
  readonly pid: number;
  readonly endpoint: string;
  readonly binaryPath: string;
  readonly binaryMtimeMs: number | null;
  readonly binarySize: number | null;
  readonly securitySessionId: string | null;
}

export function resolveCurrentMacosSecuritySessionId(
  env: NodeJS.ProcessEnv = process.env,
  // oxlint-disable-next-line t3code/no-global-process-runtime -- Leaf @t3tools/mabox-runtime package has no HostProcess service dependency; detects macOS GUI login session boundary.
  platform: NodeJS.Platform = NodeOS.platform(),
): string | null {
  if (platform !== "darwin") {
    return null;
  }
  const sessionId = env.SECURITYSESSIONID?.trim();
  return sessionId && sessionId.length > 0 ? sessionId : null;
}

export function managedDaemonMatchesSession(
  record: { readonly securitySessionId: string | null },
  currentSessionId: string | null,
  // oxlint-disable-next-line t3code/no-global-process-runtime -- Leaf @t3tools/mabox-runtime package has no HostProcess service dependency; checks macOS GUI login session boundary.
  platform: NodeJS.Platform = NodeOS.platform(),
): boolean {
  if (platform !== "darwin") {
    return true;
  }
  return record.securitySessionId === currentSessionId;
}

export function isRecoverableAppleVzDaemonError(output: string): boolean {
  return (
    /apple-vz control error:.*mabox-vz-helper exited early/i.test(output) &&
    /Internal Virtualization error/i.test(output)
  );
}

function readEndpointArg(args: ReadonlyArray<string>): string | null {
  for (let i = 0; i < args.length; i += 1) {
    const arg = args[i]!;
    if (arg === "--") {
      return null;
    }
    if (arg === "--endpoint" && i + 1 < args.length) {
      return args[i + 1]!;
    }
    if (arg.startsWith("--endpoint=")) {
      return arg.slice("--endpoint=".length);
    }
  }
  return null;
}

function rewriteEndpointArg(
  args: ReadonlyArray<string>,
  oldEndpoint: string,
  newEndpoint: string,
): ReadonlyArray<string> {
  if (oldEndpoint === newEndpoint) {
    return args;
  }
  const rewritten: string[] = [];
  let afterSeparator = false;
  for (let i = 0; i < args.length; i += 1) {
    const arg = args[i]!;
    if (arg === "--") {
      afterSeparator = true;
      rewritten.push(arg);
      continue;
    }
    if (!afterSeparator) {
      if (arg === "--endpoint" && args[i + 1] === oldEndpoint) {
        rewritten.push(arg, newEndpoint);
        i += 1;
        continue;
      }
      if (arg === `--endpoint=${oldEndpoint}`) {
        rewritten.push(`--endpoint=${newEndpoint}`);
        continue;
      }
    }
    rewritten.push(arg);
  }
  return rewritten;
}

function fingerprintBinarySync(binaryPath: string): {
  readonly binaryPath: string;
  readonly binaryMtimeMs: number | null;
  readonly binarySize: number | null;
} {
  const resolved = NodePath.isAbsolute(binaryPath) ? NodePath.resolve(binaryPath) : binaryPath;
  try {
    const stat = NodeFS.statSync(resolved);
    if (stat.isFile()) {
      return {
        binaryPath: resolved,
        binaryMtimeMs: stat.mtimeMs,
        binarySize: stat.size,
      };
    }
  } catch {
    // Bare PATH executable names cannot be stat'd directly; fall back to path equality.
  }
  return {
    binaryPath: resolved,
    binaryMtimeMs: null,
    binarySize: null,
  };
}

function managedDaemonMatchesBinary(
  record: ManagedDaemonRecord,
  fp: ReturnType<typeof fingerprintBinarySync>,
): boolean {
  return (
    record.binaryPath === fp.binaryPath &&
    record.binaryMtimeMs === fp.binaryMtimeMs &&
    record.binarySize === fp.binarySize
  );
}

function readManagedDaemonRecordSync(filePath: string): ManagedDaemonRecord | null {
  try {
    const parsed = safeParseJson(NodeFS.readFileSync(filePath, "utf8"));
    if (
      parsed === null ||
      typeof parsed.pid !== "number" ||
      !Number.isInteger(parsed.pid) ||
      parsed.pid <= 0 ||
      typeof parsed.endpoint !== "string" ||
      parsed.endpoint.trim().length === 0 ||
      typeof parsed.binaryPath !== "string" ||
      parsed.binaryPath.trim().length === 0
    ) {
      return null;
    }
    const rawSessionId =
      typeof parsed.securitySessionId === "string" ? parsed.securitySessionId.trim() : "";
    return {
      pid: parsed.pid,
      endpoint: parsed.endpoint,
      binaryPath: parsed.binaryPath,
      binaryMtimeMs: typeof parsed.binaryMtimeMs === "number" ? parsed.binaryMtimeMs : null,
      binarySize: typeof parsed.binarySize === "number" ? parsed.binarySize : null,
      securitySessionId: rawSessionId.length > 0 ? rawSessionId : null,
    };
  } catch {
    return null;
  }
}

function writeManagedDaemonRecordSync(filePath: string, record: ManagedDaemonRecord): void {
  try {
    NodeFS.mkdirSync(NodePath.dirname(filePath), { recursive: true });
    const tmp = `${filePath}.${process.pid}.tmp`;
    NodeFS.writeFileSync(tmp, `${JSON.stringify(record, null, 2)}\n`, "utf8");
    NodeFS.renameSync(tmp, filePath);
  } catch {
    // Best-effort metadata persistence; daemon liveness does not depend on it.
  }
}

function removeManagedDaemonRecordIfPidSync(filePath: string, pid: number): void {
  const existing = readManagedDaemonRecordSync(filePath);
  if (existing !== null && existing.pid !== pid) {
    return;
  }
  try {
    NodeFS.rmSync(filePath, { force: true });
  } catch {}
}

function isProcessAlive(pid: number): boolean {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch (error) {
    return (error as NodeJS.ErrnoException)?.code === "EPERM";
  }
}

function sendSigterm(pid: number): boolean {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try {
    process.kill(pid, "SIGTERM");
    return true;
  } catch {
    return false;
  }
}

function sendSigkill(pid: number): boolean {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try {
    process.kill(pid, "SIGKILL");
    return true;
  } catch {
    return false;
  }
}

function readDaemonLogTail(logPath: string, maxChars = 1200): string {
  try {
    const trimmed = NodeFS.readFileSync(logPath, "utf8").trim();
    if (trimmed.length <= maxChars) return trimmed;
    return trimmed.slice(-maxChars).trim();
  } catch {
    return "";
  }
}

function allocateFreeLoopbackPort(): Promise<number> {
  return new Promise((resolve, reject) => {
    const server = NodeNet.createServer();
    server.unref();
    server.on("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      if (address === null || typeof address === "string") {
        server.close();
        reject(new Error("Failed to allocate loopback port."));
        return;
      }
      const { port } = address;
      server.close((error) => {
        if (error) reject(error);
        else resolve(port);
      });
    });
  });
}

function shellSingleQuote(value: string): string {
  return `'${value.replaceAll("'", "'\\''")}'`;
}

function safeParseJsonUnknown(raw: string): unknown {
  const trimmed = raw.trim();
  if (!trimmed) return undefined;
  try {
    return JSON.parse(trimmed);
  } catch {
    return undefined;
  }
}

const KERNEL_FILENAME_CANDIDATES = ["vmlinux", "Image", "vmlinuz"] as const;
const ARTIFACT_LOOKUP_TIMEOUT_MS = 10_000;
const BUNDLED_SHA256_STAMP_FILENAME = ".bundled-sha256";
const ALLOWED_EXTRACTED_ARTIFACT_FILENAMES = new Set<string>([
  ...KERNEL_FILENAME_CANDIDATES,
  "initramfs.img",
  "rootfs.ext4",
  "manifest.json",
]);

function parseSha256Sidecar(raw: string): string | null {
  const firstToken = raw.trim().split(/\s+/)[0]?.toLowerCase() ?? "";
  return /^[0-9a-f]{64}$/.test(firstToken) ? firstToken : null;
}

function readSha256SidecarSync(tarballPath: string): string | null {
  try {
    return parseSha256Sidecar(NodeFS.readFileSync(`${tarballPath}.sha256`, "utf8"));
  } catch {
    return null;
  }
}

function readInstalledBundledSha256Sync(artifactsDir: string): string | null {
  try {
    return parseSha256Sidecar(
      NodeFS.readFileSync(NodePath.join(artifactsDir, BUNDLED_SHA256_STAMP_FILENAME), "utf8"),
    );
  } catch {
    return null;
  }
}

function computeFileSha256(filePath: string): Promise<string> {
  return new Promise((resolve, reject) => {
    const hash = NodeCrypto.createHash("sha256");
    const stream = NodeFS.createReadStream(filePath);
    stream.on("data", (chunk) => hash.update(chunk));
    stream.on("error", reject);
    stream.on("end", () => resolve(hash.digest("hex")));
  });
}

function isUnsafeTarEntryPath(entryPath: string): boolean {
  const normalized = entryPath.trim();
  if (normalized.length === 0) return false;
  if (normalized.startsWith("/") || normalized.startsWith("\\") || /^[A-Za-z]:/.test(normalized)) {
    return true;
  }
  const segments = normalized.split(/[\\/]+/);
  return segments.includes("..");
}

function collectExtractedArtifacts(
  dir: string,
  depth = 0,
  found = new Map<string, string>(),
): Map<string, string> {
  if (depth > 2) return found;
  for (const entry of NodeFS.readdirSync(dir)) {
    const fullPath = NodePath.join(dir, entry);
    const stat = NodeFS.lstatSync(fullPath);
    if (stat.isSymbolicLink()) continue;
    if (stat.isDirectory()) {
      collectExtractedArtifacts(fullPath, depth + 1, found);
    } else if (stat.isFile() && ALLOWED_EXTRACTED_ARTIFACT_FILENAMES.has(entry)) {
      if (!found.has(entry)) {
        found.set(entry, fullPath);
      }
    }
  }
  return found;
}

async function extractBundledArtifactsTarGz(tarballPath: string, destDir: string): Promise<void> {
  const actualSha256 = await computeFileSha256(tarballPath);
  const expectedSha256 = readSha256SidecarSync(tarballPath);
  if (expectedSha256 !== null && actualSha256 !== expectedSha256) {
    throw new Error(
      `Bundled Mabox guest artifacts checksum mismatch (expected ${expectedSha256.slice(0, 12)}, got ${actualSha256.slice(0, 12)}).`,
    );
  }

  const listOut = await runSubprocess({
    command: "tar",
    args: ["-tzf", tarballPath],
    cwd: NodePath.dirname(tarballPath),
    timeoutMs: 30_000,
  });
  if (listOut.timedOut || listOut.exitCode !== 0) {
    throw new Error(
      `Failed to inspect bundled Mabox guest artifacts archive '${tarballPath}': ${listOut.stderr.trim() || `exit ${listOut.exitCode ?? "null"}`}`,
    );
  }
  for (const line of listOut.stdout.split(/\r?\n/)) {
    if (isUnsafeTarEntryPath(line)) {
      throw new Error(`Refusing bundled Mabox guest artifacts entry with unsafe path: '${line}'.`);
    }
  }

  NodeFS.mkdirSync(destDir, { recursive: true });
  const stageDir = NodePath.join(
    destDir,
    `.stage-${process.pid}-${NodeCrypto.randomBytes(8).toString("hex")}`,
  );
  NodeFS.mkdirSync(stageDir, { recursive: true });

  try {
    const extractOut = await runSubprocess({
      command: "tar",
      args: ["-xzf", tarballPath, "-C", stageDir],
      cwd: stageDir,
      timeoutMs: 5 * 60_000,
    });
    if (extractOut.timedOut) {
      throw new Error("Timed out extracting bundled Mabox guest artifacts.");
    }
    if (extractOut.exitCode !== 0) {
      throw new Error(
        `Failed to extract bundled Mabox guest artifacts: ${extractOut.stderr.trim() || `exit ${extractOut.exitCode ?? "null"}`}`,
      );
    }

    const found = collectExtractedArtifacts(stageDir);
    const hasKernel = KERNEL_FILENAME_CANDIDATES.some((name) => found.has(name));
    if (!hasKernel || !found.has("rootfs.ext4")) {
      throw new Error(
        "Bundled Mabox guest artifacts archive must contain at least vmlinux and rootfs.ext4.",
      );
    }

    for (const [fileName, stagedPath] of found.entries()) {
      NodeFS.renameSync(stagedPath, NodePath.join(destDir, fileName));
    }

    const stampTmp = NodePath.join(stageDir, BUNDLED_SHA256_STAMP_FILENAME);
    NodeFS.writeFileSync(stampTmp, `${actualSha256}\n`, "utf8");
    NodeFS.renameSync(stampTmp, NodePath.join(destDir, BUNDLED_SHA256_STAMP_FILENAME));
  } finally {
    NodeFS.rmSync(stageDir, { recursive: true, force: true });
  }
}

interface GitHubReleaseAsset {
  readonly name?: string;
  readonly browser_download_url?: string;
}

interface GitHubReleaseSummary {
  readonly draft?: boolean;
  readonly assets?: ReadonlyArray<GitHubReleaseAsset>;
}

function canonicalGuestLinuxArch(hostArch: string): string {
  if (hostArch === "arm64" || hostArch === "aarch64") return "aarch64";
  if (hostArch === "x64" || hostArch === "x86_64" || hostArch === "amd64") return "x86_64";
  return hostArch;
}

function guestArtifactArchNeedles(hostArch: string): ReadonlyArray<string> {
  if (hostArch === "arm64" || hostArch === "aarch64") return ["aarch64", "arm64"];
  if (hostArch === "x64" || hostArch === "x86_64" || hostArch === "amd64") {
    return ["x86_64", "amd64"];
  }
  return [hostArch];
}

export function selectPrebuiltGuestArtifactUrl(
  releases: ReadonlyArray<GitHubReleaseSummary>,
  hostArch: string,
): string | null {
  const needles = guestArtifactArchNeedles(hostArch);
  for (const release of releases) {
    if (release.draft === true) continue;
    const match = release.assets?.find(
      (asset) =>
        typeof asset.name === "string" &&
        typeof asset.browser_download_url === "string" &&
        asset.name.includes("guest-artifacts") &&
        asset.name.endsWith(".tar.gz") &&
        needles.some((needle) => asset.name!.includes(needle)),
    );
    if (match?.browser_download_url) {
      return match.browser_download_url;
    }
  }
  return null;
}

function shouldAutoInitMabox(config?: MaboxRuntimeOptions): boolean {
  if (config?.autoInit !== undefined) {
    return config.autoInit;
  }
  return (
    process.env.VITEST === undefined &&
    process.env.NODE_ENV !== "test" &&
    process.env.MABOX_AUTO_INIT !== "0"
  );
}

function resolveLocalArtifactsDir(config?: MaboxRuntimeOptions): string {
  const configured = config?.artifactsDir?.trim() || process.env.MABOX_ARTIFACTS_DIR?.trim();
  return configured && configured.length > 0
    ? configured
    : NodePath.join(NodeOS.homedir(), ".mabox", "artifacts");
}

function hasLocalMaboxArtifacts(config?: MaboxRuntimeOptions): boolean {
  const explicitKernel = process.env.MABOX_KERNEL_IMAGE?.trim();
  const explicitRootfs =
    process.env.MABOX_ROOTFS_IMAGE?.trim() || process.env.MABOX_ARTIFACT_ROOTFS?.trim();
  if (
    explicitKernel &&
    explicitRootfs &&
    NodeFS.existsSync(explicitKernel) &&
    NodeFS.existsSync(explicitRootfs)
  ) {
    return true;
  }

  const artifactsDir = resolveLocalArtifactsDir(config);
  const hasKernel = KERNEL_FILENAME_CANDIDATES.some((name) =>
    NodeFS.existsSync(NodePath.join(artifactsDir, name)),
  );
  return (
    hasKernel &&
    NodeFS.existsSync(NodePath.join(artifactsDir, "initramfs.img")) &&
    NodeFS.existsSync(NodePath.join(artifactsDir, "rootfs.ext4"))
  );
}

function isMissingArtifactsDaemonError(detail: string): boolean {
  return (
    /no isolated local sandbox runtime is ready/i.test(detail) ||
    /run [`']?mabox init[`']?/i.test(detail) ||
    /install kernel\s*&\s*rootfs/i.test(detail)
  );
}

function safeParseJson(text: string): Record<string, unknown> | null {
  try {
    const parsed: unknown = JSON.parse(text);
    return typeof parsed === "object" && parsed !== null
      ? (parsed as Record<string, unknown>)
      : null;
  } catch {
    return null;
  }
}

function readStringArray(value: unknown): string[] {
  return Array.isArray(value)
    ? value.filter((item): item is string => typeof item === "string")
    : [];
}

function readNumber(value: unknown, fallback = 0): number {
  return typeof value === "number" && Number.isFinite(value) ? value : fallback;
}

export class MaboxRuntime extends Context.Service<
  MaboxRuntime,
  {
    readonly findAnchor: (cwd: string) => MaboxWorkspaceAnchor | null;
    readonly status: () => Effect.Effect<MaboxStatusResult>;
    readonly initialize: (options?: {
      readonly url?: string | undefined;
      readonly force?: boolean | undefined;
    }) => Effect.Effect<MaboxStatusResult, MaboxCommandError>;
    readonly listWorktrees: () => Effect.Effect<
      ReadonlyArray<MaboxWorktreeListEntry>,
      MaboxCommandError
    >;
    readonly logSteps: (
      anchor: MaboxWorkspaceAnchor,
      limit?: number | undefined,
    ) => Effect.Effect<
      { readonly worktreeName: string; readonly steps: ReadonlyArray<MaboxStepLogEntry> },
      MaboxCommandError
    >;
    readonly forkFromWorktree: (
      anchor: MaboxWorkspaceAnchor,
      options?: { readonly name?: string | undefined },
    ) => Effect.Effect<MaboxForkFromResult, MaboxCommandError>;
    readonly ensureDaemon: () => Effect.Effect<void, MaboxCommandError>;
    readonly warmRuntime: () => Effect.Effect<void, MaboxCommandError>;
    readonly warmProject: (
      input: MaboxWarmProjectInput,
    ) => Effect.Effect<MaboxProjectWarmStatus, MaboxCommandError>;
    readonly projectWarmStatus: (repoRoot: string) => MaboxProjectWarmStatus;
    readonly ensureSandboxRunning: (
      anchor: MaboxWorkspaceAnchor,
      options?: { readonly force?: boolean | undefined },
    ) => Effect.Effect<void, MaboxCommandError>;
    readonly prepareWorkspace: (
      input: MaboxForkInput & {
        readonly agentKind?: MaboxGuestAgentKind | null | undefined;
        readonly onPhase?:
          | ((phase: MaboxColdStartPhase, detail?: string) => Effect.Effect<void>)
          | undefined;
      },
    ) => Effect.Effect<MaboxForkResult, MaboxCommandError>;
    readonly forkWorktree: (
      input: MaboxForkInput,
    ) => Effect.Effect<MaboxForkResult, MaboxCommandError>;
    readonly renameBranch: (
      anchor: MaboxWorkspaceAnchor,
      input: {
        readonly oldBranch: string;
        readonly newBranch: string;
        readonly exactName?: boolean | undefined;
      },
    ) => Effect.Effect<{ readonly branch: string }, MaboxCommandError>;
    readonly exec: (
      anchor: MaboxWorkspaceAnchor,
      input: MaboxExecInput,
    ) => Effect.Effect<MaboxExecResult, MaboxCommandError>;
    readonly readFile: (
      anchor: MaboxWorkspaceAnchor,
      relativePath: string,
      options?: {
        readonly allowMissing?: boolean | undefined;
        readonly maxBytes?: number | undefined;
      },
    ) => Effect.Effect<MaboxReadFileResult, MaboxCommandError | MaboxPathEscapeError>;
    readonly writeFile: (
      anchor: MaboxWorkspaceAnchor,
      relativePath: string,
      contents: string,
    ) => Effect.Effect<{ readonly relativePath: string }, MaboxCommandError | MaboxPathEscapeError>;
    readonly statPath: (
      anchor: MaboxWorkspaceAnchor,
      relativePath: string,
    ) => Effect.Effect<MaboxStatResult | null, MaboxCommandError>;
    readonly listFiles: (
      anchor: MaboxWorkspaceAnchor,
      options?: { readonly subdir?: string | undefined; readonly limit?: number | undefined },
    ) => Effect.Effect<ReadonlyArray<MaboxWorkspaceFileEntry>, MaboxCommandError>;
    readonly searchContents: (
      anchor: MaboxWorkspaceAnchor,
      input: {
        readonly query: string;
        readonly limit?: number | undefined;
        readonly caseSensitive?: boolean | undefined;
      },
    ) => Effect.Effect<
      ReadonlyArray<{
        readonly path: string;
        readonly line: number;
        readonly column: number;
        readonly preview: string;
      }>,
      MaboxCommandError
    >;
    readonly diff: (
      anchor: MaboxWorkspaceAnchor,
    ) => Effect.Effect<MaboxDiffResult, MaboxCommandError>;
    readonly step: (
      anchor: MaboxWorkspaceAnchor,
      message: string,
    ) => Effect.Effect<MaboxStepResult, MaboxCommandError>;
    readonly rollback: (
      anchor: MaboxWorkspaceAnchor,
      step?: number | undefined,
    ) => Effect.Effect<
      { readonly worktreeName: string; readonly detail: string },
      MaboxCommandError
    >;
    readonly publish: (
      anchor: MaboxWorkspaceAnchor,
      input?: MaboxPublishInput | undefined,
    ) => Effect.Effect<MaboxPublishResult, MaboxCommandError>;
    readonly startPreview: (
      anchor: MaboxWorkspaceAnchor,
      input: { readonly guestPort: number; readonly hostPort?: number | undefined },
    ) => Effect.Effect<MaboxPreviewResult, MaboxCommandError>;
    readonly listPreviews: (anchor: MaboxWorkspaceAnchor) => Effect.Effect<{
      readonly worktreeName: string;
      readonly forwards: ReadonlyArray<MaboxPreviewResult>;
    }>;
    readonly stopPreview: (
      anchor: MaboxWorkspaceAnchor,
      guestPort: number,
    ) => Effect.Effect<boolean>;
    readonly stopPreviews: (worktreeName: string) => Effect.Effect<void>;
    readonly removeWorktree: (
      anchorDir: string,
      options?: { readonly force?: boolean | undefined },
    ) => Effect.Effect<void, MaboxCommandError>;
    readonly removeWorktreeByName: (input: {
      readonly repoRoot: string;
      readonly worktreeName: string;
      readonly force?: boolean | undefined;
    }) => Effect.Effect<void, MaboxCommandError>;
    readonly buildShellSpawnSpec: (
      anchor: MaboxWorkspaceAnchor,
      options?: { readonly cwd?: string | undefined },
    ) => MaboxShellSpawnSpec;
    readonly listGuestAgents: () => ReadonlyArray<MaboxGuestAgentInstallStatus>;
    readonly ensureGuestAgent: (
      kind: MaboxGuestAgentKind,
      options?: { readonly force?: boolean | undefined },
    ) => Effect.Effect<string, MaboxCommandError>;
    readonly buildPipeSpawnSpec: (
      anchor: MaboxWorkspaceAnchor,
      invocation: Pick<GuestAgentInvocation, "program" | "args" | "cwd" | "env">,
    ) => MaboxShellSpawnSpec;
  }
>()("@t3tools/mabox-runtime/service/MaboxRuntime") {}

export const make = Effect.gen(function* () {
  const scope = yield* Effect.scope;
  const config = yield* MaboxRuntimeConfig;
  const hasExplicitEndpoint = hasExplicitMaboxEndpoint(config.endpoint);
  let activeEndpoint = resolveMaboxEndpoint(config.endpoint);
  const defaultBaseDir = config.baseDir ?? NodePath.join(NodeOS.homedir(), ".t3-mabox");
  const daemonStateDir = config.stateDir
    ? NodePath.join(config.stateDir, "mabox-state")
    : NodePath.join(defaultBaseDir, "state");
  const daemonLogPath = NodePath.join(daemonStateDir, "daemon.log");
  const daemonRuntimePath = NodePath.join(daemonStateDir, DAEMON_RUNTIME_FILENAME);
  const guestAgentsDir = resolveMaboxGuestAgentsDir(defaultBaseDir);
  const getBinaryPath = () =>
    resolveMaboxBinaryPath({
      explicitPath: config.binaryPath,
      resourcesPath: config.resourcesPath,
    });
  const resolveTargetEndpoint = (anchor: MaboxWorkspaceAnchor): string => {
    if (!anchor.endpoint) {
      return activeEndpoint;
    }
    // Anchors from older releases (e.g. default :8080) or prior ephemeral ports belong
    // to this managed local stateDir, so always route them to our active managed daemon.
    if (
      !hasExplicitEndpoint &&
      isLocalMaboxEndpoint(activeEndpoint) &&
      isLocalMaboxEndpoint(anchor.endpoint)
    ) {
      return activeEndpoint;
    }
    return anchor.endpoint;
  };
  const artifactsDirOverride = config.artifactsDir?.trim() || undefined;
  const getMaboxEnvOverrides = (
    binary: string,
    targetEndpoint = activeEndpoint,
  ): Record<string, string> => {
    const vzHelper = resolveMaboxVzHelperPath(binary);
    return {
      MABOX_ENDPOINT: targetEndpoint,
      // Keep CLI subcommands (`wt pipe`, `wt shell`, `wt preview`) pointed at the same
      // isolated `--state-dir` that `ensureDaemon()` passes to `mabox dev`.
      MABOX_STATE_DIR: daemonStateDir,
      ...(vzHelper ? { MABOX_VZ_HELPER_BIN: vzHelper } : {}),
      ...(artifactsDirOverride ? { MABOX_ARTIFACTS_DIR: artifactsDirOverride } : {}),
    };
  };

  let daemonProcess: NodeChildProcess.ChildProcess | null = null;
  let adoptedDaemonPid: number | null = null;
  let daemonGeneration = 0;
  let lastDaemonRecycleAtMs = 0;
  let daemonRecycleInFlight: Deferred.Deferred<boolean, MaboxCommandError> | null = null;
  let initState: MaboxInitState = "idle";
  let initDetail: string | null = null;
  let initInFlight: Promise<void> | null = null;
  const activePreviews = new Map<
    string,
    Map<number, { hostPort: number; child: NodeChildProcess.ChildProcess }>
  >();

  yield* Effect.addFinalizer(() =>
    Effect.sync(() => {
      for (const map of activePreviews.values()) {
        for (const entry of map.values()) {
          entry.child.kill("SIGTERM");
        }
      }
      activePreviews.clear();
      if (daemonProcess && daemonProcess.exitCode === null && daemonProcess.signalCode === null) {
        const pid = daemonProcess.pid;
        daemonProcess.kill("SIGTERM");
        if (typeof pid === "number") {
          removeManagedDaemonRecordIfPidSync(daemonRuntimePath, pid);
        }
        daemonProcess = null;
        adoptedDaemonPid = null;
      } else if (adoptedDaemonPid !== null && !hasExplicitEndpoint) {
        sendSigterm(adoptedDaemonPid);
        removeManagedDaemonRecordIfPidSync(daemonRuntimePath, adoptedDaemonPid);
        adoptedDaemonPid = null;
      }
    }),
  );

  const listGuestAgents = (): ReadonlyArray<MaboxGuestAgentInstallStatus> =>
    listMaboxGuestAgentStatuses(guestAgentsDir);

  const resolveLatestPrebuiltArtifactsUrl = async (): Promise<{
    readonly url: string | null;
    readonly reason: string | null;
  }> => {
    if (config.artifactsUrl !== undefined) {
      const configured = config.artifactsUrl.trim();
      return configured.length > 0
        ? { url: configured, reason: null }
        : { url: null, reason: "no prebuilt guest artifacts URL configured" };
    }
    const envUrl = process.env.MABOX_ARTIFACTS_URL?.trim();
    if (envUrl && envUrl.length > 0) return { url: envUrl, reason: null };

    // oxlint-disable-next-line t3code/no-global-process-runtime -- Leaf @t3tools/mabox-runtime package has no HostProcess service dependency; selects host arch for matching GitHub release assets.
    const hostArch = NodeOS.arch();
    const linuxArch = canonicalGuestLinuxArch(hostArch);
    const reasons: string[] = [];

    {
      const controller = new AbortController();
      const timer = setTimeout(() => controller.abort(), ARTIFACT_LOOKUP_TIMEOUT_MS);
      timer.unref();
      try {
        const response = await fetch(
          "https://api.github.com/repos/openma-ai/mabox/releases?per_page=10",
          {
            headers: {
              accept: "application/vnd.github+json",
              "user-agent": "backchat-mabox-runtime",
            },
            signal: controller.signal,
          },
        );
        if (response.ok) {
          const payload = (await response.json()) as unknown;
          const releases = Array.isArray(payload)
            ? (payload as ReadonlyArray<GitHubReleaseSummary>)
            : [];
          const matched = selectPrebuiltGuestArtifactUrl(releases, hostArch);
          if (matched) return { url: matched, reason: null };
          reasons.push(
            `no prebuilt mabox-guest-artifacts-linux-${linuxArch}.tar.gz asset was found in openma-ai/mabox releases`,
          );
        } else {
          reasons.push(`GitHub Releases API returned HTTP ${response.status}`);
        }
      } catch (error) {
        reasons.push(
          error instanceof Error
            ? `GitHub Releases API lookup failed (${error.message})`
            : "GitHub Releases API lookup failed",
        );
      } finally {
        clearTimeout(timer);
      }
    }

    // Fallback when GitHub REST API is rate-limited (60 req/hr unauthenticated): release asset
    // download URLs are not subject to REST API rate limits.
    const directUrl = `https://github.com/openma-ai/mabox/releases/latest/download/mabox-guest-artifacts-linux-${linuxArch}.tar.gz`;
    {
      const controller = new AbortController();
      const timer = setTimeout(() => controller.abort(), ARTIFACT_LOOKUP_TIMEOUT_MS);
      timer.unref();
      try {
        const head = await fetch(directUrl, {
          method: "HEAD",
          redirect: "follow",
          headers: { "user-agent": "backchat-mabox-runtime" },
          signal: controller.signal,
        });
        if (head.ok) {
          return { url: directUrl, reason: null };
        }
      } catch {
        // Keep the primary failure reason from the releases lookup above.
      } finally {
        clearTimeout(timer);
      }
    }

    return {
      url: null,
      reason:
        reasons[0] ??
        `no prebuilt mabox-guest-artifacts-linux-${linuxArch}.tar.gz asset is available`,
    };
  };

  const getBundledArtifactsPath = (binary = getBinaryPath()): string | undefined =>
    resolveBundledMaboxArtifactsPath(binary, {
      explicitPath: config.bundledArtifactsPath,
      resourcesPath: config.resourcesPath,
    });

  const needsArtifactsInstall = (): boolean => {
    if (!hasLocalMaboxArtifacts(config)) {
      return true;
    }
    const bundledPath = getBundledArtifactsPath();
    if (!bundledPath) return false;
    const bundledSha = readSha256SidecarSync(bundledPath);
    const installedSha = readInstalledBundledSha256Sync(resolveLocalArtifactsDir(config));
    // Auto-refresh artifacts installed from an older bundled app release, while leaving
    // developer-built ~/.mabox/artifacts (which have no stamp) untouched unless forced.
    return bundledSha !== null && installedSha !== null && bundledSha !== installedSha;
  };

  // Shares the caller's span when invoked from ensureDaemon or initialize.
  const ensureArtifactsInitialized = Effect.fnUntraced(function* (options?: {
    readonly url?: string | undefined;
    readonly force?: boolean | undefined;
    readonly requirePrebuiltUrl?: boolean | undefined;
  }) {
    const explicitUrl = options?.url?.trim();
    const force = options?.force === true;
    const requirePrebuiltUrl = options?.requirePrebuiltUrl === true;

    if (initInFlight !== null) {
      const inFlight = initInFlight;
      if (!explicitUrl && !force && requirePrebuiltUrl) {
        yield* Effect.tryPromise({
          try: () => inFlight,
          catch: (cause) =>
            new MaboxCommandError({
              operation: "init",
              detail: cause instanceof Error ? cause.message : "Mabox initialization failed.",
              cause,
            }),
        });
        return;
      }
      // Wait for the active init process to settle before starting an explicit or forced run.
      yield* Effect.promise(() => inFlight.catch(() => undefined));
      if (!force && !needsArtifactsInstall()) {
        return;
      }
    }

    const binary = getBinaryPath();
    const artifactsDir = resolveLocalArtifactsDir(config);
    const bundledPath = explicitUrl ? undefined : getBundledArtifactsPath(binary);
    initState = "running";
    initDetail = bundledPath
      ? "Installing bundled Linux kernel and rootfs artifacts for Mabox microVMs…"
      : "Resolving Linux kernel and rootfs artifacts for Mabox microVMs…";

    const runTask = (async () => {
      if (bundledPath) {
        await extractBundledArtifactsTarGz(bundledPath, artifactsDir);
        return;
      }

      const resolved = explicitUrl
        ? { url: explicitUrl, reason: null }
        : await resolveLatestPrebuiltArtifactsUrl();

      if (!resolved.url && requirePrebuiltUrl) {
        throw new Error(
          `Could not locate bundled or prebuilt Mabox microVM artifacts (${resolved.reason ?? "no release asset found"}). Open Settings → Worktrees → Mabox MicroVM Sandbox to provide a guest-artifacts .tar.gz URL, or set MABOX_ARTIFACTS_URL.`,
        );
      }

      initDetail = resolved.url
        ? "Downloading Linux kernel and rootfs artifacts for Mabox microVMs…"
        : "Preparing Linux kernel and rootfs artifacts for Mabox microVMs…";

      const args = ["init"];
      if (artifactsDirOverride) {
        args.push("--dir", artifactsDir);
      }
      if (resolved.url) {
        args.push("--url", resolved.url);
      }
      if (force) {
        args.push("--force");
      }
      const out = await runSubprocess({
        command: binary,
        args,
        cwd: NodeOS.homedir(),
        env: { ...process.env, ...getMaboxEnvOverrides(binary) },
        timeoutMs: 10 * 60_000,
      });
      if (out.timedOut) {
        throw new Error("Timed out waiting for 'mabox init' to finish.");
      }
      if (out.exitCode !== 0) {
        const rawMessage =
          out.stderr.trim() ||
          out.stdout.trim() ||
          `'mabox init' exited with code ${out.exitCode ?? "null"}.`;
        if (!resolved.url && /build-local-vm-artifacts\.sh/i.test(rawMessage)) {
          throw new Error(
            `Could not locate bundled or prebuilt Mabox microVM artifacts (${resolved.reason ?? "no release asset found"}) and no local mabox source checkout is available. Open Settings → Worktrees → Mabox MicroVM Sandbox to provide a guest-artifacts .tar.gz URL, or set MABOX_ARTIFACTS_URL.`,
          );
        }
        throw new Error(rawMessage.slice(0, 800));
      }
    })();

    initInFlight = runTask;
    yield* Effect.tryPromise({
      try: () => runTask,
      catch: (cause) =>
        new MaboxCommandError({
          operation: "init",
          detail: cause instanceof Error ? cause.message : "Mabox initialization failed.",
          cause,
        }),
    }).pipe(
      Effect.tap(() =>
        Effect.sync(() => {
          initState = "succeeded";
          initDetail = "Mabox microVM artifacts are ready.";
        }),
      ),
      Effect.tapError((error) =>
        Effect.sync(() => {
          initState = "failed";
          initDetail = error.detail;
        }),
      ),
      Effect.ensuring(
        Effect.sync(() => {
          if (initInFlight === runTask) {
            initInFlight = null;
          }
        }),
      ),
    );
  });

  // Shares the enclosing ensureDaemon or recycleManagedLocalDaemon span.
  const stopRecordedDaemon = Effect.fnUntraced(function* (pid: number) {
    if (!sendSigterm(pid)) {
      return;
    }
    const termDeadline = (yield* Clock.currentTimeMillis) + DAEMON_STOP_TIMEOUT_MS;
    while ((yield* Clock.currentTimeMillis) < termDeadline) {
      if (!isProcessAlive(pid)) {
        return;
      }
      yield* Effect.sleep("100 millis");
    }
    if (!isProcessAlive(pid) || !sendSigkill(pid)) {
      return;
    }
    const killDeadline = (yield* Clock.currentTimeMillis) + DAEMON_FORCE_KILL_TIMEOUT_MS;
    while ((yield* Clock.currentTimeMillis) < killDeadline) {
      if (!isProcessAlive(pid)) {
        return;
      }
      yield* Effect.sleep("100 millis");
    }
  });

  // Shares the enclosing MaboxRuntime.ensureDaemon span without creating duplicate child spans on retry.
  const startAndAwaitLocalDaemon = Effect.fnUntraced(function* (
    binary: string,
    listenAddr: string,
    targetEndpoint: string,
  ) {
    const spawnErrorRef: { error: Error | null } = { error: null };
    if (
      daemonProcess === null ||
      daemonProcess.exitCode !== null ||
      daemonProcess.signalCode !== null
    ) {
      const spawned = yield* Effect.try({
        try: () => {
          NodeFS.mkdirSync(daemonStateDir, { recursive: true });
          const logFd = NodeFS.openSync(daemonLogPath, "w");
          try {
            return NodeChildProcess.spawn(
              binary,
              ["dev", "--addr", listenAddr, "--state-dir", daemonStateDir],
              {
                cwd: NodeOS.homedir(),
                env: { ...process.env, ...getMaboxEnvOverrides(binary, targetEndpoint) },
                stdio: ["ignore", logFd, logFd],
              },
            );
          } finally {
            NodeFS.closeSync(logFd);
          }
        },
        catch: (cause) =>
          new MaboxCommandError({
            operation: "ensureDaemon",
            detail: `Could not start 'mabox dev' using '${binary}'.`,
            cause,
          }),
      });
      spawned.on("error", (error) => {
        spawnErrorRef.error = error;
      });
      spawned.unref();
      daemonProcess = spawned;
      adoptedDaemonPid = null;
      daemonGeneration += 1;
    }

    const watchedProcess = daemonProcess;
    const deadline = (yield* Clock.currentTimeMillis) + DAEMON_START_TIMEOUT_MS;
    while ((yield* Clock.currentTimeMillis) < deadline) {
      if (yield* Effect.promise(() => checkEndpointHealth(targetEndpoint))) {
        if (watchedProcess && typeof watchedProcess.pid === "number") {
          const fp = fingerprintBinarySync(binary);
          writeManagedDaemonRecordSync(daemonRuntimePath, {
            pid: watchedProcess.pid,
            endpoint: targetEndpoint,
            ...fp,
            securitySessionId: resolveCurrentMacosSecuritySessionId(),
          });
        }
        return;
      }
      if (spawnErrorRef.error !== null) {
        const spawnError = spawnErrorRef.error;
        if (daemonProcess === watchedProcess) {
          daemonProcess = null;
        }
        return yield* new MaboxCommandError({
          operation: "ensureDaemon",
          detail: `Could not start 'mabox dev' using '${binary}': ${spawnError.message}`,
          cause: spawnError,
        });
      }
      if (watchedProcess && watchedProcess.exitCode !== null) {
        const exitCode = watchedProcess.exitCode;
        if (daemonProcess === watchedProcess) {
          daemonProcess = null;
        }
        const logTail = readDaemonLogTail(daemonLogPath);
        return yield* new MaboxCommandError({
          operation: "ensureDaemon",
          exitCode,
          detail: logTail
            ? `'mabox dev' exited prematurely with code ${exitCode}: ${logTail}`
            : `'mabox dev' exited prematurely with code ${exitCode} (log: ${daemonLogPath}).`,
        });
      }
      if (watchedProcess && watchedProcess.signalCode !== null) {
        const signalCode = watchedProcess.signalCode;
        if (daemonProcess === watchedProcess) {
          daemonProcess = null;
        }
        const logTail = readDaemonLogTail(daemonLogPath);
        return yield* new MaboxCommandError({
          operation: "ensureDaemon",
          exitCode: null,
          detail: logTail
            ? `'mabox dev' terminated prematurely with signal ${signalCode}: ${logTail}`
            : `'mabox dev' terminated prematurely with signal ${signalCode} (log: ${daemonLogPath}).`,
        });
      }
      yield* Effect.sleep("150 millis");
    }

    const logTail = readDaemonLogTail(daemonLogPath);
    return yield* new MaboxCommandError({
      operation: "ensureDaemon",
      detail: logTail
        ? `Timed out waiting for 'mabox dev' at ${targetEndpoint}: ${logTail}`
        : `Timed out waiting for 'mabox dev' at ${targetEndpoint} (log: ${daemonLogPath}).`,
    });
  });

  const ensureDaemonCore = Effect.fn("MaboxRuntime.ensureDaemon")(function* () {
    const binary = getBinaryPath();
    const binaryFp = fingerprintBinarySync(binary);
    const currentSessionId = resolveCurrentMacosSecuritySessionId();

    if (hasExplicitEndpoint) {
      if (yield* Effect.promise(() => checkEndpointHealth(activeEndpoint))) {
        return;
      }
      if (!isLocalMaboxEndpoint(activeEndpoint)) {
        return yield* new MaboxCommandError({
          operation: "ensureDaemon",
          detail: `Remote Mabox endpoint '${activeEndpoint}' is not reachable.`,
        });
      }
    } else {
      // Fast path: our own child daemon process is alive and healthy.
      if (
        daemonProcess !== null &&
        daemonProcess.exitCode === null &&
        daemonProcess.signalCode === null &&
        (yield* Effect.promise(() => checkEndpointHealth(activeEndpoint)))
      ) {
        return;
      }

      // Check whether a previously managed Backchat daemon for this stateDir is still alive.
      // Reuse it only if it was launched from the exact same bundled binary and macOS GUI
      // login session; otherwise stop that recorded PID so upgrades and session restarts never
      // stay stuck on a stale daemon process.
      const recorded = readManagedDaemonRecordSync(daemonRuntimePath);
      if (recorded !== null) {
        if (isProcessAlive(recorded.pid)) {
          if (
            managedDaemonMatchesBinary(recorded, binaryFp) &&
            managedDaemonMatchesSession(recorded, currentSessionId) &&
            isLocalMaboxEndpoint(recorded.endpoint) &&
            (yield* Effect.promise(() => checkEndpointHealth(recorded.endpoint)))
          ) {
            activeEndpoint = recorded.endpoint;
            adoptedDaemonPid = recorded.pid;
            return;
          }
          yield* stopRecordedDaemon(recorded.pid);
        }
        removeManagedDaemonRecordIfPidSync(daemonRuntimePath, recorded.pid);
      }
      adoptedDaemonPid = null;
    }

    let attemptedAutoInit = false;
    let autoInitError: MaboxCommandError | null = null;
    const autoInitEnabled = shouldAutoInitMabox(config);

    if (initInFlight !== null || (autoInitEnabled && needsArtifactsInstall())) {
      attemptedAutoInit = true;
      yield* ensureArtifactsInitialized({ requirePrebuiltUrl: true }).pipe(
        Effect.catchTags({
          MaboxCommandError: (error) =>
            Effect.sync(() => {
              autoInitError = error;
            }),
        }),
      );
    }

    if (hasExplicitEndpoint) {
      if (yield* Effect.promise(() => checkEndpointHealth(activeEndpoint))) {
        return;
      }
    } else if (yield* Effect.promise(() => isTcpEndpointOccupied(activeEndpoint))) {
      // Never reuse an unrelated process (e.g. a system `mabox dev`) bound to our default port;
      // pick a free loopback port so Backchat always runs its own bundled daemon process.
      const freePort = yield* Effect.tryPromise({
        try: allocateFreeLoopbackPort,
        catch: (cause) =>
          new MaboxCommandError({
            operation: "ensureDaemon",
            detail: "Could not allocate a free loopback port for the managed Mabox daemon.",
            cause,
          }),
      });
      activeEndpoint = `http://127.0.0.1:${freePort}`;
    }

    const parsedUrl = new URL(activeEndpoint);
    const listenAddr = `${parsedUrl.hostname}:${parsedUrl.port || "18080"}`;

    const firstAttempt = yield* startAndAwaitLocalDaemon(binary, listenAddr, activeEndpoint).pipe(
      Effect.result,
    );
    if (firstAttempt._tag === "Success") {
      return;
    }

    const daemonError = firstAttempt.failure;
    if (!isMissingArtifactsDaemonError(daemonError.detail)) {
      return yield* daemonError;
    }

    if (!attemptedAutoInit && autoInitEnabled) {
      attemptedAutoInit = true;
      const initResult = yield* ensureArtifactsInitialized({
        force: hasLocalMaboxArtifacts(config),
        requirePrebuiltUrl: true,
      }).pipe(Effect.result);
      if (initResult._tag === "Success") {
        return yield* startAndAwaitLocalDaemon(binary, listenAddr, activeEndpoint);
      }
      autoInitError = initResult.failure;
    }

    const artifactsDir = resolveLocalArtifactsDir(config);
    const reasonSuffix = autoInitError
      ? ` Automatic initialization failed: ${autoInitError.detail}`
      : " Run 'Initialize VM' in Settings → Worktrees → Mabox MicroVM Sandbox (or set MABOX_ARTIFACTS_URL).";
    return yield* new MaboxCommandError({
      operation: "ensureDaemon",
      exitCode: daemonError.exitCode,
      detail: `Mabox local microVM artifacts are missing under ${artifactsDir}.${reasonSuffix}`,
      cause: autoInitError ?? daemonError,
    });
  });

  const recycleManagedLocalDaemon = Effect.fn("MaboxRuntime.recycleManagedLocalDaemon")(function* (
    failedGeneration: number,
  ): Effect.fn.Return<boolean, MaboxCommandError> {
    if (hasExplicitEndpoint || !isLocalMaboxEndpoint(activeEndpoint)) {
      return false;
    }

    if (daemonRecycleInFlight !== null) {
      return yield* Deferred.await(daemonRecycleInFlight);
    }

    const deferred = Deferred.makeUnsafe<boolean, MaboxCommandError>();
    daemonRecycleInFlight = deferred;

    const runRecycle = Effect.gen(function* () {
      if (daemonGeneration !== failedGeneration) {
        yield* ensureDaemonCore();
        return true;
      }

      const nowMs = yield* Clock.currentTimeMillis;
      if (lastDaemonRecycleAtMs > 0 && nowMs - lastDaemonRecycleAtMs < DAEMON_RECYCLE_COOLDOWN_MS) {
        return false;
      }
      lastDaemonRecycleAtMs = nowMs;

      const recorded = readManagedDaemonRecordSync(daemonRuntimePath);
      const pidsToStop = new Set<number>();
      for (const candidate of [daemonProcess?.pid, adoptedDaemonPid, recorded?.pid]) {
        if (typeof candidate === "number" && Number.isInteger(candidate) && candidate > 0) {
          pidsToStop.add(candidate);
        }
      }

      daemonProcess = null;
      adoptedDaemonPid = null;

      for (const pid of pidsToStop) {
        yield* stopRecordedDaemon(pid);
        removeManagedDaemonRecordIfPidSync(daemonRuntimePath, pid);
      }

      activeEndpoint = resolveMaboxEndpoint(config.endpoint);
      daemonGeneration += 1;
      yield* ensureDaemonCore();
      return true;
    }).pipe(
      Effect.onExit((exit) =>
        Effect.sync(() => {
          if (daemonRecycleInFlight === deferred) {
            daemonRecycleInFlight = null;
          }
        }).pipe(Effect.andThen(Deferred.done(deferred, exit))),
      ),
    );

    yield* Effect.forkIn(runRecycle, scope);
    return yield* Deferred.await(deferred);
  });

  const runMaboxCli = Effect.fn("MaboxRuntime.runCli")(function* (input: {
    readonly operation: string;
    readonly args: ReadonlyArray<string>;
    readonly cwd: string;
    readonly stdin?: string | undefined;
    readonly timeoutMs?: number | undefined;
    readonly maxOutputBytes?: number | undefined;
    readonly allowNonZeroExit?: boolean | undefined;
    readonly allowDaemonRecycle?: boolean | undefined;
    readonly onStdoutChunk?: ((chunk: Uint8Array) => void) | undefined;
    readonly extraEnv?: Readonly<Record<string, string | undefined>> | undefined;
  }): Effect.fn.Return<RawSpawnOutput, MaboxCommandError> {
    const binary = getBinaryPath();
    const generationBefore = daemonGeneration;
    const endpointBefore = activeEndpoint;
    const env: NodeJS.ProcessEnv = {
      ...process.env,
      ...getMaboxEnvOverrides(binary, endpointBefore),
      ...input.extraEnv,
    };
    const result = yield* Effect.tryPromise({
      try: () =>
        runSubprocess({
          command: binary,
          args: input.args,
          cwd: input.cwd,
          env,
          stdin: input.stdin,
          timeoutMs: input.timeoutMs,
          maxOutputBytes: input.maxOutputBytes,
          onStdoutChunk: input.onStdoutChunk,
        }),
      catch: (cause) =>
        new MaboxCommandError({
          operation: input.operation,
          detail: `Failed to execute mabox binary '${binary}'.`,
          cause,
        }),
    });

    if (result.timedOut) {
      return yield* new MaboxCommandError({
        operation: input.operation,
        exitCode: result.exitCode,
        detail: `Timed out after ${input.timeoutMs ?? DEFAULT_EXEC_TIMEOUT_MS}ms.`,
      });
    }

    const canRetryInPlace =
      input.allowDaemonRecycle ??
      (input.operation === "wt.refresh-base" ||
        input.operation === "wt.boot" ||
        input.operation.startsWith("exec("));
    const targetedEndpoint = readEndpointArg(input.args) ?? endpointBefore;
    if (
      result.exitCode !== 0 &&
      canRetryInPlace &&
      !hasExplicitEndpoint &&
      isLocalMaboxEndpoint(endpointBefore) &&
      isLocalMaboxEndpoint(targetedEndpoint) &&
      isRecoverableAppleVzDaemonError(`${result.stderr}\n${result.stdout}`)
    ) {
      const recycled = yield* recycleManagedLocalDaemon(generationBefore).pipe(
        Effect.orElseSucceed(() => false),
      );
      if (recycled) {
        return yield* runMaboxCli({
          ...input,
          allowDaemonRecycle: false,
          args: rewriteEndpointArg(input.args, endpointBefore, activeEndpoint),
        });
      }
    }

    if (!input.allowNonZeroExit && result.exitCode !== 0) {
      const stderrLine = result.stderr.trim().slice(0, 800);
      return yield* new MaboxCommandError({
        operation: input.operation,
        exitCode: result.exitCode,
        detail: stderrLine || `Exited with code ${result.exitCode ?? "null"}.`,
      });
    }

    return result;
  });

  // Shares the enclosing forkWorktree or forkFromWorktree span.
  const runForkWithDaemonRecycle = Effect.fnUntraced(function* (input: {
    readonly worktreeName: string;
    readonly args: ReadonlyArray<string>;
    readonly cwd: string;
    readonly targetEndpoint: string;
  }) {
    const generationBefore = daemonGeneration;
    const endpointBefore = input.targetEndpoint;
    return yield* runMaboxCli({
      operation: "wt.fork",
      args: input.args,
      cwd: input.cwd,
      timeoutMs: 120_000,
      allowDaemonRecycle: false,
    }).pipe(
      Effect.catchTags({
        MaboxCommandError: Effect.fnUntraced(function* (error) {
          if (
            hasExplicitEndpoint ||
            !isLocalMaboxEndpoint(endpointBefore) ||
            !isRecoverableAppleVzDaemonError(error.detail)
          ) {
            return yield* error;
          }
          const recycled = yield* recycleManagedLocalDaemon(generationBefore).pipe(
            Effect.orElseSucceed(() => false),
          );
          if (!recycled) {
            return yield* error;
          }
          yield* runMaboxCli({
            operation: "wt.rm",
            args: [
              "wt",
              "rm",
              input.worktreeName,
              "--endpoint",
              activeEndpoint,
              "--force",
              "--json",
            ],
            cwd: input.cwd,
            timeoutMs: 30_000,
            allowNonZeroExit: true,
            allowDaemonRecycle: false,
          }).pipe(Effect.ignore);
          return yield* runMaboxCli({
            operation: "wt.fork",
            args: rewriteEndpointArg(input.args, endpointBefore, activeEndpoint),
            cwd: input.cwd,
            timeoutMs: 120_000,
            allowDaemonRecycle: false,
          });
        }),
      }),
    );
  });

  const status: MaboxRuntime["Service"]["status"] = Effect.fn("MaboxRuntime.status")(function* () {
    const binaryPath = getBinaryPath();
    const daemonHealthy = yield* Effect.promise(() => checkEndpointHealth(activeEndpoint));
    const guestAgents = listGuestAgents();
    const doctor = yield* runMaboxCli({
      operation: "doctor",
      args: ["doctor", "--json"],
      cwd: NodeOS.homedir(),
      timeoutMs: 8_000,
      allowNonZeroExit: true,
    }).pipe(Effect.option);

    if (doctor._tag === "None") {
      return {
        available: false,
        binaryPath,
        endpoint: activeEndpoint,
        daemonHealthy,
        runtimeBackend: null,
        detail: `Mabox binary '${binaryPath}' is not available.`,
        artifactsReady: false,
        helperReady: false,
        kernelPath: null,
        rootfsPath: null,
        initState,
        initDetail,
        guestAgents,
      } satisfies MaboxStatusResult;
    }

    const parsed = safeParseJson(doctor.value.stdout);
    const appleVz =
      parsed?.apple_vz && typeof parsed.apple_vz === "object"
        ? (parsed.apple_vz as Record<string, unknown>)
        : null;
    const linuxNs =
      parsed?.linux_ns && typeof parsed.linux_ns === "object"
        ? (parsed.linux_ns as Record<string, unknown>)
        : null;
    const runtimeBackend =
      typeof parsed?.recommended_local_backend === "string"
        ? parsed.recommended_local_backend
        : typeof parsed?.selected_backend === "string"
          ? parsed.selected_backend
          : typeof parsed?.runtime === "string"
            ? parsed.runtime
            : null;
    const artifactsReady =
      typeof appleVz?.artifacts_ready === "boolean"
        ? appleVz.artifacts_ready
        : typeof linuxNs?.rootfs_ready === "boolean"
          ? linuxNs.rootfs_ready
          : doctor.value.exitCode === 0;
    const helperReady = typeof appleVz?.helper_ready === "boolean" ? appleVz.helper_ready : true;
    const kernelPath = typeof appleVz?.kernel_path === "string" ? appleVz.kernel_path : null;
    const rootfsPath = typeof appleVz?.rootfs_path === "string" ? appleVz.rootfs_path : null;
    const backendDetail =
      typeof appleVz?.detail === "string"
        ? appleVz.detail
        : typeof linuxNs?.detail === "string"
          ? linuxNs.detail
          : null;
    const ok = doctor.value.exitCode === 0 && runtimeBackend !== null;
    return {
      available: ok,
      binaryPath,
      endpoint: activeEndpoint,
      daemonHealthy,
      runtimeBackend,
      detail: ok ? backendDetail : doctor.value.stderr.trim().slice(0, 400) || backendDetail,
      artifactsReady,
      helperReady,
      kernelPath,
      rootfsPath,
      initState,
      initDetail,
      guestAgents,
    } satisfies MaboxStatusResult;
  });

  const initialize: MaboxRuntime["Service"]["initialize"] = Effect.fn("MaboxRuntime.initialize")(
    function* (options) {
      yield* ensureArtifactsInitialized(options);
      return yield* status();
    },
  );

  const coldStart = createMaboxColdStartCoordinator<
    MaboxForkInput,
    MaboxForkResult,
    MaboxCommandError
  >({
    scope,
    getEndpoint: () => activeEndpoint,
    resolveTargetEndpoint,
    ensureDaemon: () => ensureDaemonCore(),
    getDaemonGeneration: () => daemonGeneration,
    makeError: (input) =>
      new MaboxCommandError({
        operation: input.operation,
        ...(input.exitCode === undefined ? {} : { exitCode: input.exitCode }),
        detail: input.detail,
      }),
    runCli: (input) => runMaboxCli(input),
    forkWorktree: (input) => forkWorktree(input),
    getForkAnchor: (result) => result.anchor,
    isForkRunning: (result) => result.sandboxId !== null && result.state === "running",
    isGuestAgentInstalled: (kind) =>
      listGuestAgents().some((item) => item.kind === kind && item.installed),
    ensureGuestAgent: (kind, options) => ensureGuestAgent(kind, options),
  });

  const ensureDaemon: MaboxRuntime["Service"]["ensureDaemon"] = () => coldStart.warmRuntime();

  const listWorktrees: MaboxRuntime["Service"]["listWorktrees"] = Effect.fn(
    "MaboxRuntime.listWorktrees",
  )(function* () {
    const out = yield* runMaboxCli({
      operation: "wt.ls",
      args: ["wt", "ls", "--all-projects", "--endpoint", activeEndpoint, "--json"],
      cwd: NodeOS.homedir(),
      timeoutMs: 15_000,
      allowNonZeroExit: true,
    });
    if (out.exitCode !== 0) {
      return [];
    }
    const parsed = safeParseJsonUnknown(out.stdout);
    if (!Array.isArray(parsed)) return [];
    const results: MaboxWorktreeListEntry[] = [];
    for (const item of parsed) {
      if (item === null || typeof item !== "object") continue;
      const record = item as Record<string, unknown>;
      if (typeof record.name !== "string" || typeof record.repo_root !== "string") continue;
      results.push({
        repoRoot: record.repo_root,
        name: record.name,
        state: typeof record.state === "string" ? record.state : "unknown",
        mode: typeof record.mode === "string" ? record.mode : "isolated",
        sandboxId: typeof record.sandbox_id === "string" ? record.sandbox_id : null,
        parentWorktree: typeof record.parent_worktree === "string" ? record.parent_worktree : null,
        baseSpec: typeof record.base_spec === "string" ? record.base_spec : "HEAD",
        baseCommit: typeof record.base_commit === "string" ? record.base_commit : "",
        stepCount: typeof record.step_count === "number" ? record.step_count : 0,
        lastCheckpointId:
          typeof record.last_checkpoint_id === "string" ? record.last_checkpoint_id : null,
        createdAtUnixMs:
          typeof record.created_at_unix_ms === "number" ? record.created_at_unix_ms : 0,
      });
    }
    return results;
  });

  const logSteps: MaboxRuntime["Service"]["logSteps"] = Effect.fn("MaboxRuntime.logSteps")(
    function* (anchor, limit) {
      const args = [
        "wt",
        "log",
        anchor.worktreeName,
        "--endpoint",
        resolveTargetEndpoint(anchor),
        "--json",
      ];
      if (limit !== undefined && limit > 0) {
        args.push("--limit", String(Math.floor(limit)));
      }
      const out = yield* runMaboxCli({
        operation: "wt.log",
        args,
        cwd: anchor.repoRoot,
        timeoutMs: 15_000,
      });
      const parsed = safeParseJsonUnknown(out.stdout);
      const rawList = Array.isArray(parsed)
        ? parsed
        : parsed &&
            typeof parsed === "object" &&
            Array.isArray((parsed as { steps?: unknown }).steps)
          ? (parsed as { steps: ReadonlyArray<unknown> }).steps
          : [];
      const steps: MaboxStepLogEntry[] = [];
      for (const item of rawList) {
        if (item === null || typeof item !== "object") continue;
        const rec = item as Record<string, unknown>;
        steps.push({
          stepIndex: typeof rec.step_index === "number" ? rec.step_index : 0,
          commitSha: typeof rec.commit_sha === "string" ? rec.commit_sha : "",
          message: typeof rec.message === "string" ? rec.message : "",
          createdAtUnixMs: typeof rec.created_at_unix_ms === "number" ? rec.created_at_unix_ms : 0,
          vmCheckpointId: typeof rec.vm_checkpoint_id === "string" ? rec.vm_checkpoint_id : null,
        });
      }
      return { worktreeName: anchor.worktreeName, steps };
    },
  );

  const forkFromWorktree: MaboxRuntime["Service"]["forkFromWorktree"] = Effect.fn(
    "MaboxRuntime.forkFromWorktree",
  )(function* (anchor, options) {
    yield* ensureDaemon();
    const nowMillis = yield* Clock.currentTimeMillis;
    const rawName =
      options?.name?.trim() || `${anchor.worktreeName}-fork-${nowMillis.toString(36).slice(-4)}`;
    const worktreeName = sanitizeMaboxWorktreeName(rawName);
    const mounts = buildDefaultMaboxGuestMounts({
      baseDir: defaultBaseDir,
      stateDir: config.stateDir,
    });
    const targetEndpoint = resolveTargetEndpoint(anchor);
    const args = [
      "wt",
      "fork",
      worktreeName,
      "--from",
      anchor.worktreeName,
      "--endpoint",
      targetEndpoint,
      "--allow-private-ips",
      "--json",
    ];
    for (const mount of mounts) {
      const mode = mount.readOnly ? "ro" : "rw";
      args.push("--mount", `${mount.hostPath}:${mount.guestPath}:${mode}`);
    }
    yield* runForkWithDaemonRecycle({
      worktreeName,
      args,
      cwd: anchor.repoRoot,
      targetEndpoint,
    });
    const branch = `mabox/${worktreeName}`;
    const anchorDir = resolveMaboxAnchorDir({
      baseDir: defaultBaseDir,
      repoRoot: anchor.repoRoot,
      worktreeName,
    });
    const createdAt = DateTime.formatIso(yield* DateTime.now);
    const nextAnchor: MaboxWorkspaceAnchor = {
      version: 1,
      repoRoot: anchor.repoRoot,
      worktreeName,
      branch,
      baseRef: anchor.branch,
      endpoint: resolveTargetEndpoint(anchor),
      mountPath: anchor.mountPath || DEFAULT_MABOX_GUEST_MOUNT_PATH,
      anchorDir,
      mounts: [...mounts],
      createdAt,
    };
    writeMaboxAnchorSync(nextAnchor);
    return {
      anchor: nextAnchor,
      worktreeName,
      worktreePath: anchorDir,
      branch,
      parentWorktree: anchor.worktreeName,
    } satisfies MaboxForkFromResult;
  });

  const exec: MaboxRuntime["Service"]["exec"] = Effect.fn("MaboxRuntime.exec")(
    function* (anchor, input) {
      yield* coldStart.ensureSandboxRunning(anchor);
      const guestCwd =
        input.cwd !== undefined
          ? resolveGuestCwd(anchor, input.cwd)
          : anchor.mountPath || DEFAULT_MABOX_GUEST_MOUNT_PATH;
      const args: string[] = [
        "wt",
        "exec",
        anchor.worktreeName,
        "--endpoint",
        resolveTargetEndpoint(anchor),
        "--cwd",
        guestCwd,
      ];
      if (input.timeoutMs !== undefined && input.timeoutMs > 0) {
        args.push("--timeout-ms", String(Math.ceil(input.timeoutMs)));
      }
      if (input.env) {
        for (const [key, value] of Object.entries(input.env)) {
          if (value !== undefined && /^[A-Za-z_][A-Za-z0-9_]*$/.test(key)) {
            args.push("-e", `${key}=${value}`);
          }
        }
      }
      args.push("--", input.command, ...input.args);

      // Give the outer CLI wrapper a small buffer above the guest `--timeout-ms` so
      // in-VM timeouts report cleanly before the outer wrapper kills the CLI process.
      const cliTimeoutMs =
        input.timeoutMs !== undefined && input.timeoutMs > 0
          ? Math.ceil(input.timeoutMs) + 5_000
          : undefined;
      const out = yield* runMaboxCli({
        operation: `exec(${input.command})`,
        args,
        cwd: anchor.repoRoot,
        stdin: input.stdin,
        timeoutMs: cliTimeoutMs,
        maxOutputBytes: input.maxOutputBytes,
        allowNonZeroExit: true,
        onStdoutChunk: input.onStdoutChunk,
      }).pipe(
        Effect.tapError(() =>
          Effect.sync(() => {
            coldStart.invalidateSandbox(anchor.anchorDir);
          }),
        ),
      );

      if (!out.timedOut && out.exitCode !== null) {
        coldStart.markSandboxWarm(anchor.anchorDir, yield* Clock.currentTimeMillis);
      } else {
        coldStart.invalidateSandbox(anchor.anchorDir);
      }

      return {
        exitCode: out.exitCode ?? 1,
        stdout: out.stdout,
        stderr: out.stderr,
        stdoutTruncated: out.stdoutTruncated,
        stderrTruncated: out.stderrTruncated,
      } satisfies MaboxExecResult;
    },
  );

  const renameBranch: MaboxRuntime["Service"]["renameBranch"] = Effect.fn(
    "MaboxRuntime.renameBranch",
  )(function* (anchor, input) {
    const oldBranch = input.oldBranch.trim();
    const requestedBranch = input.newBranch.trim();
    if (!requestedBranch) {
      return yield* new MaboxCommandError({
        operation: "renameBranch",
        detail: "Target branch name must not be empty.",
      });
    }
    if (oldBranch === requestedBranch) {
      if (anchor.branch !== requestedBranch) {
        writeMaboxAnchorSync({ ...anchor, branch: requestedBranch });
      }
      return { branch: requestedBranch };
    }

    const exact = input.exactName === true ? "1" : "0";
    // Fresh staged Mabox worktrees stay on `baseRef` until checked out, so rename `oldBranch`
    // if it exists inside `/repo`, or create & switch to `target` with `checkout -B`.
    const script = [
      `OLD=${shellSingleQuote(oldBranch)}`,
      `REQ=${shellSingleQuote(requestedBranch)}`,
      `EXACT=${exact}`,
      'TARGET="$REQ"',
      'if [ "$EXACT" != "1" ]; then',
      "  N=0",
      '  while [ "$TARGET" != "$OLD" ] && git -c safe.directory="*" show-ref --verify --quiet "refs/heads/$TARGET"; do',
      "    N=$((N + 1))",
      '    TARGET="${REQ}-${N}"',
      "  done",
      "fi",
      'if [ -n "$OLD" ] && git -c safe.directory="*" show-ref --verify --quiet "refs/heads/$OLD"; then',
      '  git -c safe.directory="*" branch -m -- "$OLD" "$TARGET"',
      "else",
      '  git -c safe.directory="*" checkout -B "$TARGET" >/dev/null',
      "fi",
      'printf "%s\\n" "$TARGET"',
    ].join("\n");

    const out = yield* exec(anchor, {
      command: "/bin/sh",
      args: ["-ec", script],
      timeoutMs: 60_000,
    });
    if (out.exitCode !== 0) {
      return yield* new MaboxCommandError({
        operation: "renameBranch",
        exitCode: out.exitCode,
        detail:
          out.stderr.trim() ||
          out.stdout.trim() ||
          `Failed to rename Mabox branch from '${oldBranch}' to '${requestedBranch}'.`,
      });
    }
    const finalBranch = out.stdout.trim().split(/\r?\n/).at(-1)?.trim() || requestedBranch;
    writeMaboxAnchorSync({ ...anchor, branch: finalBranch });
    return { branch: finalBranch };
  });

  const forkWorktree: MaboxRuntime["Service"]["forkWorktree"] = Effect.fn(
    "MaboxRuntime.forkWorktree",
  )(function* (input) {
    const repoRoot = NodePath.resolve(input.repoRoot);
    yield* coldStart.warmRuntime();
    yield* coldStart.ensureWorkspaceConfig(repoRoot);

    const nowMs = yield* Clock.currentTimeMillis;
    const nowIso = DateTime.formatIso(yield* DateTime.now);
    const worktreeName = sanitizeMaboxWorktreeName(
      input.worktreeName ?? input.branch ?? `t3-${nowMs.toString(36)}`,
    );
    const branch = input.branch?.trim() || `t3/${worktreeName}`;
    const effectiveBaseDir = input.baseDir ?? defaultBaseDir;
    const guestMounts = buildDefaultMaboxGuestMounts({
      baseDir: effectiveBaseDir,
      stateDir: config.stateDir,
    });
    const targetEndpoint = activeEndpoint;
    const forkArgs: string[] = [
      "wt",
      "fork",
      worktreeName,
      "--endpoint",
      targetEndpoint,
      "--base",
      input.baseRef,
      "--allow-private-ips",
      "--vcpu",
      String(input.vcpu ?? 2),
      "--memory",
      String(input.memoryMib ?? 2048),
      "--json",
    ];
    for (const mount of guestMounts) {
      forkArgs.push(
        "--mount",
        `${mount.hostPath}:${mount.guestPath}:${mount.readOnly ? "ro" : "rw"}`,
      );
    }
    if (input.startFromOrigin) forkArgs.push("--fetch");
    if (input.template) forkArgs.push("--template", input.template);
    if (input.eager) forkArgs.push("--eager");

    const forkOut = yield* runForkWithDaemonRecycle({
      worktreeName,
      args: forkArgs,
      cwd: repoRoot,
      targetEndpoint,
    });

    const parsed = safeParseJson(forkOut.stdout);
    const worktreeObj =
      parsed && typeof parsed.worktree === "object" && parsed.worktree !== null
        ? (parsed.worktree as Record<string, unknown>)
        : null;
    const mountPath =
      typeof worktreeObj?.mount_path === "string" && worktreeObj.mount_path.length > 0
        ? worktreeObj.mount_path
        : DEFAULT_MABOX_GUEST_MOUNT_PATH;
    const sandboxId = typeof worktreeObj?.sandbox_id === "string" ? worktreeObj.sandbox_id : null;
    const state = typeof worktreeObj?.state === "string" ? worktreeObj.state : "staged";

    const anchorDir = resolveMaboxAnchorDir({
      baseDir: input.baseDir ?? defaultBaseDir,
      repoRoot,
      worktreeName,
    });
    const anchor = writeMaboxAnchorSync({
      version: 1,
      anchorDir,
      repoRoot,
      worktreeName,
      branch,
      baseRef: input.baseRef,
      mountPath,
      endpoint: activeEndpoint,
      ...(input.template ? { template: input.template } : {}),
      ...(guestMounts.length > 0 ? { mounts: [...guestMounts] } : {}),
      createdAt: nowIso,
    });

    if (input.eager && sandboxId !== null && state === "running") {
      coldStart.markSandboxWarm(anchor.anchorDir, yield* Clock.currentTimeMillis);
      yield* exec(anchor, {
        command: "/bin/sh",
        args: [
          "-lc",
          `git -c safe.directory='*' checkout -B ${shellSingleQuote(branch)} >/dev/null 2>&1 || true`,
        ],
        timeoutMs: 15_000,
      }).pipe(Effect.ignore);
    }

    return {
      anchor,
      worktreePath: anchor.anchorDir,
      branch,
      worktreeName,
      sandboxId,
      state,
    } satisfies MaboxForkResult;
  });

  const readFile: MaboxRuntime["Service"]["readFile"] = Effect.fn("MaboxRuntime.readFile")(
    function* (anchor, relativePath, options) {
      const resolved = resolveGuestPath(anchor, relativePath);
      if (resolved === null || resolved.relativePath === ".") {
        return yield* new MaboxPathEscapeError({
          workspaceRoot: anchor.anchorDir,
          requestedPath: relativePath,
        });
      }
      const maxBytes = options?.maxBytes ?? PROJECT_READ_FILE_MAX_BYTES;
      const script = [
        `P=${shellSingleQuote(resolved.guestPath)}`,
        'if [ ! -e "$P" ]; then echo "__MABOX_MISSING__"; exit 0; fi',
        'if [ ! -f "$P" ]; then echo "__MABOX_NOT_FILE__"; exit 0; fi',
        'SZ=$(wc -c < "$P" | tr -d " ")',
        'echo "__MABOX_SIZE__:$SZ"',
        `head -c ${Math.max(1, maxBytes)} "$P" | base64 | tr -d '\\n'`,
      ].join("; ");

      const out = yield* exec(anchor, {
        command: "/bin/sh",
        args: ["-lc", script],
        timeoutMs: 20_000,
      });

      if (out.exitCode !== 0) {
        return yield* new MaboxCommandError({
          operation: "readFile",
          exitCode: out.exitCode,
          detail: out.stderr.trim() || `Failed reading '${resolved.relativePath}'.`,
        });
      }

      const trimmed = out.stdout.trim();
      if (trimmed === "__MABOX_MISSING__") {
        if (options?.allowMissing) {
          return {
            relativePath: resolved.relativePath,
            contents: "",
            byteLength: 0,
            truncated: false,
            exists: false,
            isBinary: false,
          } satisfies MaboxReadFileResult;
        }
        return yield* new MaboxCommandError({
          operation: "readFile",
          detail: `File not found in microVM: ${resolved.relativePath}`,
        });
      }
      if (trimmed === "__MABOX_NOT_FILE__") {
        return yield* new MaboxCommandError({
          operation: "readFile",
          detail: `Path is not a regular file in microVM: ${resolved.relativePath}`,
        });
      }

      const newlineIdx = out.stdout.indexOf("\n");
      const header = newlineIdx === -1 ? out.stdout.trim() : out.stdout.slice(0, newlineIdx).trim();
      const b64Body = newlineIdx === -1 ? "" : out.stdout.slice(newlineIdx + 1).trim();
      const sizeMatch = /^__MABOX_SIZE__:(\d+)$/.exec(header);
      const rawBytes = Buffer.from(b64Body, "base64");
      const byteLength = sizeMatch ? Number.parseInt(sizeMatch[1]!, 10) : rawBytes.byteLength;
      const truncated = byteLength > maxBytes;
      if (rawBytes.includes(0)) {
        return {
          relativePath: resolved.relativePath,
          contents: "",
          byteLength,
          truncated,
          exists: true,
          isBinary: true,
        } satisfies MaboxReadFileResult;
      }

      const decoded = yield* Effect.try({
        try: () =>
          new TextDecoder("utf-8", { fatal: true }).decode(rawBytes, {
            stream: truncated,
          }),
        catch: () => null,
      }).pipe(Effect.option);
      if (decoded._tag === "None") {
        return {
          relativePath: resolved.relativePath,
          contents: "",
          byteLength,
          truncated,
          exists: true,
          isBinary: true,
        } satisfies MaboxReadFileResult;
      }
      return {
        relativePath: resolved.relativePath,
        contents: decoded.value,
        byteLength,
        truncated,
        exists: true,
        isBinary: false,
      } satisfies MaboxReadFileResult;
    },
  );

  const writeFile: MaboxRuntime["Service"]["writeFile"] = Effect.fn("MaboxRuntime.writeFile")(
    function* (anchor, relativePath, contents) {
      const resolved = resolveGuestPath(anchor, relativePath);
      if (
        resolved === null ||
        resolved.relativePath === "." ||
        isGitMetadataRelativePath(resolved.relativePath)
      ) {
        return yield* new MaboxPathEscapeError({
          workspaceRoot: anchor.anchorDir,
          requestedPath: relativePath,
        });
      }
      const parentDir = NodePath.posix.dirname(resolved.guestPath);
      const b64 = Buffer.from(contents, "utf8").toString("base64");
      const script = [
        `mkdir -p ${shellSingleQuote(parentDir)}`,
        `printf %s ${shellSingleQuote(b64)} | base64 -d > ${shellSingleQuote(resolved.guestPath)}`,
      ].join(" && ");

      const out = yield* exec(anchor, {
        command: "/bin/sh",
        args: ["-lc", script],
        timeoutMs: 20_000,
      });
      if (out.exitCode !== 0) {
        return yield* new MaboxCommandError({
          operation: "writeFile",
          exitCode: out.exitCode,
          detail: out.stderr.trim() || `Failed writing '${resolved.relativePath}'.`,
        });
      }
      return { relativePath: resolved.relativePath };
    },
  );

  const statPath: MaboxRuntime["Service"]["statPath"] = Effect.fn("MaboxRuntime.statPath")(
    function* (anchor, relativePath) {
      const resolved = resolveGuestPath(anchor, relativePath);
      if (resolved === null) return null;
      const script = [
        `P=${shellSingleQuote(resolved.guestPath)}`,
        'if [ -d "$P" ]; then echo "dir:0"; elif [ -f "$P" ]; then echo "file:$(wc -c < "$P" | tr -d " ")"; elif [ -e "$P" ]; then echo "other:0"; else echo "missing:0"; fi',
      ].join("; ");
      const out = yield* exec(anchor, {
        command: "/bin/sh",
        args: ["-lc", script],
        timeoutMs: 10_000,
      });
      if (out.exitCode !== 0) return null;
      const [kind, sizeRaw] = out.stdout.trim().split(":");
      if (kind === "dir") return { kind: "directory" } satisfies MaboxStatResult;
      if (kind === "file") {
        return {
          kind: "file",
          byteLength: Number.parseInt(sizeRaw ?? "0", 10) || 0,
        } satisfies MaboxStatResult;
      }
      if (kind === "other") return { kind: "other" } satisfies MaboxStatResult;
      return null;
    },
  );

  const listFiles: MaboxRuntime["Service"]["listFiles"] = Effect.fn("MaboxRuntime.listFiles")(
    function* (anchor, options) {
      const limit = Math.max(1, Math.min(options?.limit ?? 2000, 10_000));
      const target = options?.subdir ? resolveGuestPath(anchor, options.subdir) : null;
      const subArg =
        target && target.relativePath !== "." ? shellSingleQuote(target.relativePath) : ".";
      const script = `git -c safe.directory='*' ls-files --cached --others --exclude-standard -- ${subArg} 2>/dev/null | head -n ${limit}`;
      const out = yield* exec(anchor, {
        command: "/bin/sh",
        args: ["-lc", script],
        timeoutMs: 20_000,
      });
      if (out.exitCode !== 0) {
        return yield* new MaboxCommandError({
          operation: "listFiles",
          exitCode: out.exitCode,
          detail: out.stderr.trim() || "Failed to list workspace files inside microVM.",
        });
      }
      const seenDirs = new Set<string>();
      const entries: MaboxWorkspaceFileEntry[] = [];
      for (const rawLine of out.stdout.split(/\r?\n/)) {
        const filePath = rawLine.trim();
        if (!filePath) continue;
        const parts = filePath.split("/");
        for (let i = 1; i < parts.length; i += 1) {
          const dir = parts.slice(0, i).join("/");
          if (!seenDirs.has(dir)) {
            seenDirs.add(dir);
            entries.push({ path: dir, kind: "directory" });
          }
        }
        entries.push({ path: filePath, kind: "file" });
      }
      return entries;
    },
  );

  const searchContents: MaboxRuntime["Service"]["searchContents"] = Effect.fn(
    "MaboxRuntime.searchContents",
  )(function* (anchor, input) {
    const query = input.query.trim();
    if (!query) return [];
    const limit = Math.max(1, Math.min(input.limit ?? 100, 500));
    const caseFlag = input.caseSensitive ? "" : "-i ";
    const script = `git -c safe.directory='*' grep -n --column -F ${caseFlag}-- ${shellSingleQuote(query)} 2>/dev/null | head -n ${limit}`;
    const out = yield* exec(anchor, {
      command: "/bin/sh",
      args: ["-lc", script],
      timeoutMs: 20_000,
    });
    if (out.exitCode !== 0 && out.exitCode !== 1) {
      return yield* new MaboxCommandError({
        operation: "searchContents",
        exitCode: out.exitCode,
        detail: out.stderr.trim() || "Failed to search contents inside microVM.",
      });
    }
    const matches: Array<{
      readonly path: string;
      readonly line: number;
      readonly column: number;
      readonly preview: string;
    }> = [];
    for (const rawLine of out.stdout.split(/\r?\n/)) {
      const m = /^([^:]+):(\d+):(\d+):(.*)$/.exec(rawLine);
      if (!m) continue;
      matches.push({
        path: m[1]!,
        line: Number.parseInt(m[2]!, 10),
        column: Number.parseInt(m[3]!, 10),
        preview: m[4]!.slice(0, 400),
      });
    }
    return matches;
  });

  const diff: MaboxRuntime["Service"]["diff"] = Effect.fn("MaboxRuntime.diff")(function* (anchor) {
    const out = yield* runMaboxCli({
      operation: "wt.diff",
      args: [
        "wt",
        "diff",
        anchor.worktreeName,
        "--endpoint",
        resolveTargetEndpoint(anchor),
        "--json",
      ],
      cwd: anchor.repoRoot,
      timeoutMs: 60_000,
    });
    const parsed = safeParseJson(out.stdout);
    const summary =
      parsed && typeof parsed.summary === "object" && parsed.summary !== null
        ? (parsed.summary as Record<string, unknown>)
        : null;
    return {
      worktreeName: anchor.worktreeName,
      filesChanged: readNumber(summary?.files_changed),
      insertions: readNumber(summary?.insertions),
      deletions: readNumber(summary?.deletions),
      added: readStringArray(summary?.added),
      modified: readStringArray(summary?.modified),
      deleted: readStringArray(summary?.deleted),
      patch: typeof parsed?.patch === "string" ? parsed.patch : "",
    } satisfies MaboxDiffResult;
  });

  const step: MaboxRuntime["Service"]["step"] = Effect.fn("MaboxRuntime.step")(
    function* (anchor, message) {
      const out = yield* runMaboxCli({
        operation: "wt.step",
        args: [
          "wt",
          "step",
          anchor.worktreeName,
          "--endpoint",
          resolveTargetEndpoint(anchor),
          "-m",
          message,
          "--json",
        ],
        cwd: anchor.repoRoot,
        timeoutMs: 60_000,
      });
      const parsed = safeParseJson(out.stdout);
      return {
        worktreeName: anchor.worktreeName,
        stepIndex: readNumber(parsed?.step_index, 1),
        commitSha: typeof parsed?.commit_sha === "string" ? parsed.commit_sha : "",
        message: typeof parsed?.message === "string" ? parsed.message : message,
      } satisfies MaboxStepResult;
    },
  );

  const rollback: MaboxRuntime["Service"]["rollback"] = Effect.fn("MaboxRuntime.rollback")(
    function* (anchor, targetStep) {
      const args = [
        "wt",
        "rollback",
        anchor.worktreeName,
        "--endpoint",
        resolveTargetEndpoint(anchor),
        "--json",
      ];
      if (targetStep !== undefined) {
        args.push(String(targetStep));
      }
      const out = yield* runMaboxCli({
        operation: "wt.rollback",
        args,
        cwd: anchor.repoRoot,
        timeoutMs: 60_000,
      });
      return {
        worktreeName: anchor.worktreeName,
        detail: out.stdout.trim() || `Rolled back ${anchor.worktreeName}.`,
      };
    },
  );

  const publish: MaboxRuntime["Service"]["publish"] = Effect.fn("MaboxRuntime.publish")(
    function* (anchor, input) {
      const mode = input?.mode ?? "branch";
      const args: string[] = [
        "wt",
        "publish",
        anchor.worktreeName,
        "--endpoint",
        resolveTargetEndpoint(anchor),
        "--mode",
        mode,
        "--json",
      ];
      const targetBranch = input?.branch ?? anchor.branch;
      if (mode === "branch" && targetBranch) {
        args.push("--branch", targetBranch);
      }
      if (input?.message) args.push("-m", input.message);
      if (input?.verify) args.push("--verify");
      if (input?.force) args.push("--force");

      const out = yield* runMaboxCli({
        operation: "wt.publish",
        args,
        cwd: anchor.repoRoot,
        timeoutMs: 120_000,
      });
      const parsed = safeParseJson(out.stdout);
      const branchObj =
        parsed && typeof parsed.branch === "object" && parsed.branch !== null
          ? (parsed.branch as Record<string, unknown>)
          : null;
      const summary =
        branchObj && typeof branchObj.summary === "object" && branchObj.summary !== null
          ? (branchObj.summary as Record<string, unknown>)
          : parsed && typeof parsed.summary === "object" && parsed.summary !== null
            ? (parsed.summary as Record<string, unknown>)
            : null;

      return {
        mode,
        branch: typeof branchObj?.branch === "string" ? branchObj.branch : (targetBranch ?? null),
        commitSha: typeof branchObj?.commit_sha === "string" ? branchObj.commit_sha : null,
        filesChanged: readNumber(summary?.files_changed),
        insertions: readNumber(summary?.insertions),
        deletions: readNumber(summary?.deletions),
        patch: typeof parsed?.patch === "string" ? parsed.patch : null,
      } satisfies MaboxPublishResult;
    },
  );

  const listPreviews: MaboxRuntime["Service"]["listPreviews"] = Effect.fn(
    "MaboxRuntime.listPreviews",
  )(function* (anchor) {
    return yield* Effect.sync(() => {
      const byPort = activePreviews.get(anchor.worktreeName);
      if (!byPort) {
        return {
          worktreeName: anchor.worktreeName,
          forwards: [] as ReadonlyArray<MaboxPreviewResult>,
        };
      }
      const forwards: MaboxPreviewResult[] = [];
      for (const [guestPort, entry] of byPort.entries()) {
        if (entry.child.exitCode !== null) {
          byPort.delete(guestPort);
          continue;
        }
        forwards.push({
          worktreeName: anchor.worktreeName,
          guestPort,
          hostPort: entry.hostPort,
          url: `http://127.0.0.1:${entry.hostPort}`,
        });
      }
      return { worktreeName: anchor.worktreeName, forwards };
    });
  });

  const stopPreview: MaboxRuntime["Service"]["stopPreview"] = Effect.fn("MaboxRuntime.stopPreview")(
    function* (anchor, guestPort) {
      return yield* Effect.sync(() => {
        const byPort = activePreviews.get(anchor.worktreeName);
        const entry = byPort?.get(guestPort);
        if (!entry) return false;
        entry.child.kill("SIGTERM");
        byPort?.delete(guestPort);
        return true;
      });
    },
  );

  const stopPreviews: MaboxRuntime["Service"]["stopPreviews"] = Effect.fn(
    "MaboxRuntime.stopPreviews",
  )(function* (worktreeName) {
    yield* Effect.sync(() => {
      const existing = activePreviews.get(worktreeName);
      if (!existing) return;
      for (const entry of existing.values()) {
        entry.child.kill("SIGTERM");
      }
      activePreviews.delete(worktreeName);
    });
  });

  const startPreview: MaboxRuntime["Service"]["startPreview"] = Effect.fn(
    "MaboxRuntime.startPreview",
  )(function* (anchor, input) {
    let byPort = activePreviews.get(anchor.worktreeName);
    if (!byPort) {
      byPort = new Map();
      activePreviews.set(anchor.worktreeName, byPort);
    }
    const existing = byPort.get(input.guestPort);
    if (existing && existing.child.exitCode === null) {
      return {
        worktreeName: anchor.worktreeName,
        guestPort: input.guestPort,
        hostPort: existing.hostPort,
        url: `http://127.0.0.1:${existing.hostPort}`,
      } satisfies MaboxPreviewResult;
    }

    const hostPort =
      input.hostPort ??
      (yield* Effect.tryPromise({
        try: allocateFreeLoopbackPort,
        catch: (cause) =>
          new MaboxCommandError({
            operation: "wt.preview",
            detail: "Could not allocate a free loopback port for preview forwarding.",
            cause,
          }),
      }));

    const binary = getBinaryPath();
    const child = yield* Effect.try({
      try: () =>
        NodeChildProcess.spawn(
          binary,
          [
            "wt",
            "preview",
            anchor.worktreeName,
            `${hostPort}:${input.guestPort}`,
            "--endpoint",
            resolveTargetEndpoint(anchor),
          ],
          {
            cwd: anchor.repoRoot,
            env: {
              ...process.env,
              ...getMaboxEnvOverrides(binary, resolveTargetEndpoint(anchor)),
            },
            stdio: "ignore",
          },
        ),
      catch: (cause) =>
        new MaboxCommandError({
          operation: "wt.preview",
          detail: `Failed to spawn preview forwarder for port ${input.guestPort}.`,
          cause,
        }),
    });
    child.unref();
    byPort.set(input.guestPort, { hostPort, child });

    return {
      worktreeName: anchor.worktreeName,
      guestPort: input.guestPort,
      hostPort,
      url: `http://127.0.0.1:${hostPort}`,
    } satisfies MaboxPreviewResult;
  });

  const removeWorktree: MaboxRuntime["Service"]["removeWorktree"] = Effect.fn(
    "MaboxRuntime.removeWorktree",
  )(function* (anchorDir, options) {
    const anchor = findMaboxAnchorSync(anchorDir);
    if (anchor === null) {
      return;
    }
    yield* stopPreviews(anchor.worktreeName);
    const args = [
      "wt",
      "rm",
      anchor.worktreeName,
      "--endpoint",
      resolveTargetEndpoint(anchor),
      "--json",
    ];
    if (options?.force !== false) {
      args.push("--force");
    }
    yield* runMaboxCli({
      operation: "wt.rm",
      args,
      cwd: anchor.repoRoot,
      timeoutMs: 60_000,
      allowNonZeroExit: true,
    });
    yield* Effect.sync(() => {
      coldStart.invalidateSandbox(anchor.anchorDir);
      NodeFS.rmSync(anchor.anchorDir, { recursive: true, force: true });
      invalidateMaboxAnchorCache(anchor.anchorDir);
    });
  });

  const removeWorktreeByName: MaboxRuntime["Service"]["removeWorktreeByName"] = Effect.fn(
    "MaboxRuntime.removeWorktreeByName",
  )(function* (input) {
    yield* stopPreviews(input.worktreeName);
    const args = ["wt", "rm", input.worktreeName, "--endpoint", activeEndpoint, "--json"];
    if (input.force !== false) {
      args.push("--force");
    }
    yield* runMaboxCli({
      operation: "wt.rm",
      args,
      cwd: input.repoRoot,
      timeoutMs: 60_000,
      allowNonZeroExit: true,
    });
    const anchorDir = resolveMaboxAnchorDir({
      baseDir: defaultBaseDir,
      repoRoot: input.repoRoot,
      worktreeName: input.worktreeName,
    });
    yield* Effect.sync(() => {
      coldStart.invalidateSandbox(anchorDir);
      if (NodeFS.existsSync(anchorDir)) {
        NodeFS.rmSync(anchorDir, { recursive: true, force: true });
        invalidateMaboxAnchorCache(anchorDir);
      }
    });
  });

  const buildShellSpawnSpec: MaboxRuntime["Service"]["buildShellSpawnSpec"] = (anchor, options) => {
    const guestCwd =
      options?.cwd !== undefined
        ? resolveGuestCwd(anchor, options.cwd)
        : anchor.mountPath || DEFAULT_MABOX_GUEST_MOUNT_PATH;
    const binary = getBinaryPath();
    return {
      executable: binary,
      args: [
        "wt",
        "shell",
        anchor.worktreeName,
        "--endpoint",
        resolveTargetEndpoint(anchor),
        "--cwd",
        guestCwd,
      ],
      cwd: anchor.repoRoot,
      env: getMaboxEnvOverrides(binary, resolveTargetEndpoint(anchor)),
    };
  };

  const ensureGuestAgent: MaboxRuntime["Service"]["ensureGuestAgent"] = Effect.fn(
    "MaboxRuntime.ensureGuestAgent",
  )(function* (kind, options) {
    return yield* Effect.tryPromise({
      try: () => ensureMaboxGuestAgentInstalled(kind, guestAgentsDir, options),
      catch: (cause) =>
        new MaboxCommandError({
          operation: `ensureGuestAgent(${kind})`,
          detail:
            cause instanceof Error
              ? cause.message
              : `Failed to prepare Linux arm64 guest agent '${kind}'.`,
          cause,
        }),
    });
  });

  const buildPipeSpawnSpec: MaboxRuntime["Service"]["buildPipeSpawnSpec"] = (
    anchor,
    invocation,
  ) => {
    const args: string[] = [
      "wt",
      "pipe",
      anchor.worktreeName,
      "--endpoint",
      resolveTargetEndpoint(anchor),
      "--cwd",
      invocation.cwd,
    ];
    for (const [key, value] of Object.entries(invocation.env)) {
      if (/^[A-Za-z_][A-Za-z0-9_]*$/.test(key)) {
        args.push("--env", `${key}=${value}`);
      }
    }
    args.push("--", invocation.program, ...invocation.args);
    const binary = getBinaryPath();
    return {
      executable: binary,
      args,
      cwd: anchor.repoRoot,
      env: getMaboxEnvOverrides(binary, resolveTargetEndpoint(anchor)),
    };
  };

  // Non-blocking boot cold-start: unpack bundled guest artifacts offline and pre-start
  // the local `mabox dev` daemon so runtime startup is already warm before the first thread.
  if (
    shouldAutoInitMabox(config) &&
    isLocalMaboxEndpoint(activeEndpoint) &&
    (needsArtifactsInstall() || hasLocalMaboxArtifacts(config))
  ) {
    yield* Effect.forkScoped(coldStart.warmRuntime().pipe(Effect.ignore));
  }

  return MaboxRuntime.of({
    findAnchor: findMaboxAnchorSync,
    status,
    initialize,
    listWorktrees,
    logSteps,
    forkFromWorktree,
    ensureDaemon,
    warmRuntime: coldStart.warmRuntime,
    warmProject: coldStart.warmProject,
    projectWarmStatus: coldStart.projectWarmStatus,
    ensureSandboxRunning: coldStart.ensureSandboxRunning,
    prepareWorkspace: coldStart.prepareWorkspace,
    forkWorktree,
    renameBranch,
    exec,
    readFile,
    writeFile,
    statPath,
    listFiles,
    searchContents,
    diff,
    step,
    rollback,
    publish,
    startPreview,
    listPreviews,
    stopPreview,
    stopPreviews,
    removeWorktree,
    removeWorktreeByName,
    buildShellSpawnSpec,
    listGuestAgents,
    ensureGuestAgent,
    buildPipeSpawnSpec,
  });
});

export const layer = Layer.effect(MaboxRuntime, make);
