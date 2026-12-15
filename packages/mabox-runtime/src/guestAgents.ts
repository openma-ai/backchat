// oxlint-disable effecttsgo/node-builtin-import, effecttsgo/global-fetch -- guest agent cache downloads verified Linux arm64 binaries to host disk for read-only virtiofs mounting.
import * as NodeChildProcess from "node:child_process";
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeZlib from "node:zlib";

import {
  DEFAULT_MABOX_GUEST_MOUNT_PATH,
  resolveGuestCwd,
  type MaboxMountMapping,
  type MaboxWorkspaceAnchor,
} from "./anchor.ts";

export type MaboxGuestAgentKind = "antigravity" | "pi" | "droid" | "claude" | "codex";

export const ALL_MABOX_GUEST_AGENT_KINDS: ReadonlyArray<MaboxGuestAgentKind> = [
  "antigravity",
  "pi",
  "droid",
  "claude",
  "codex",
];

export const DEFAULT_MABOX_GUEST_AGENTS_MOUNT = "/opt/t3-agents";
export const DEFAULT_MABOX_GUEST_GLIBC_LIB_DIR = `${DEFAULT_MABOX_GUEST_AGENTS_MOUNT}/glibc/lib`;
export const DEFAULT_MABOX_GUEST_GLIBC_LOADER = `${DEFAULT_MABOX_GUEST_GLIBC_LIB_DIR}/ld-linux-aarch64.so.1`;
export const DEFAULT_MABOX_STATE_MOUNT = "/mnt/t3-state";
export const DEFAULT_MABOX_GUEST_PROXY_URL = "http://127.0.0.1:8118";

const ANTIGRAVITY_MUSL_MANIFEST_URL =
  "https://antigravity-cli-auto-updater-974169037036.us-central1.run.app/manifests/linux_arm64_musl.json";
const PI_NPM_PACKAGE = "@earendil-works/pi-coding-agent";
const DROID_LINUX_ARM64_PACKAGE = "@factory/cli-linux-arm64";
const DROID_DEFAULT_VERSION = "1.26.0";
const CLAUDE_LINUX_ARM64_MUSL_PACKAGE = "@anthropic-ai/claude-code-linux-arm64-musl";
const CODEX_NPM_PACKAGE = "@openai/codex";

const STRIPPED_HOST_ENV_KEYS = new Set([
  "PATH",
  "HOME",
  "USER",
  "LOGNAME",
  "SHELL",
  "TMPDIR",
  "PWD",
  "OLDPWD",
  "SHLVL",
  "ELECTRON_RUN_AS_NODE",
  "NODE_OPTIONS",
  "NODE_PATH",
  "CHROME_CRASHPAD_PIPE_NAME",
  "T3_ACP_MCP_NODE",
  "T3_ACP_MCP_ENTRYPOINT",
  "BROWSER",
  "SSL_CERT_FILE",
  "SSL_CERT_DIR",
  "NODE_EXTRA_CA_CERTS",
  "__CF_USER_TEXT_ENCODING",
  "__CFBundleIdentifier",
  "Apple_PubSub_Socket_Render",
  "XPC_FLAGS",
  "XPC_SERVICE_NAME",
]);

const STRIPPED_HOST_ENV_PREFIXES = ["DYLD_", "LD_", "LC_", "TERM_PROGRAM", "VSCODE_", "ELECTRON_"];

export function resolveMaboxGuestAgentsDir(baseDir: string): string {
  return NodePath.join(NodePath.resolve(baseDir), "guest-agents");
}

export function buildDefaultMaboxGuestMounts(input: {
  readonly baseDir: string;
  readonly stateDir?: string | undefined;
  readonly homeDir?: string | undefined;
}): ReadonlyArray<MaboxMountMapping> {
  const homeDir = NodePath.resolve(input.homeDir ?? NodeOS.homedir());
  const guestAgentsDir = resolveMaboxGuestAgentsDir(input.baseDir);
  const stateDir = NodePath.resolve(input.stateDir ?? input.baseDir);
  const piDir = NodePath.join(homeDir, ".pi");
  const factoryDir = NodePath.join(homeDir, ".factory");
  const geminiDir = NodePath.join(homeDir, ".gemini");
  const claudeDir = NodePath.join(homeDir, ".claude");
  const codexDir = NodePath.join(homeDir, ".codex");

  const candidates: ReadonlyArray<MaboxMountMapping> = [
    { hostPath: guestAgentsDir, guestPath: DEFAULT_MABOX_GUEST_AGENTS_MOUNT, readOnly: true },
    { hostPath: stateDir, guestPath: DEFAULT_MABOX_STATE_MOUNT, readOnly: false },
    { hostPath: piDir, guestPath: "/root/.pi", readOnly: false },
    { hostPath: factoryDir, guestPath: "/root/.factory", readOnly: false },
    { hostPath: geminiDir, guestPath: "/root/.gemini", readOnly: false },
    { hostPath: claudeDir, guestPath: "/root/.claude", readOnly: false },
    { hostPath: codexDir, guestPath: "/root/.codex", readOnly: false },
  ];

  const mounts: MaboxMountMapping[] = [];
  for (const mount of candidates) {
    try {
      NodeFS.mkdirSync(mount.hostPath, { recursive: true });
      mounts.push(mount);
    } catch {
      // Skip non-creatable optional host directories rather than failing fork.
    }
  }
  return mounts;
}

export function driverKindToMaboxGuestAgentKind(
  driverKind: string | null | undefined,
): MaboxGuestAgentKind | null {
  switch (driverKind) {
    case "antigravity":
      return "antigravity";
    case "pi":
      return "pi";
    case "acpRegistry":
      return "droid";
    case "claudeAgent":
    case "claude":
      return "claude";
    case "codex":
      return "codex";
    default:
      return null;
  }
}

export function isInVmMaboxDriverKind(driverKind: string | null | undefined): boolean {
  return driverKindToMaboxGuestAgentKind(driverKind) !== null;
}

const activeGuestAgents = new Map<string, MaboxGuestAgentKind>();

export function markActiveMaboxGuestAgent(anchorDir: string, kind: MaboxGuestAgentKind): void {
  activeGuestAgents.set(NodePath.resolve(anchorDir), kind);
}

export function getActiveMaboxGuestAgent(anchorDir: string): MaboxGuestAgentKind | null {
  return activeGuestAgents.get(NodePath.resolve(anchorDir)) ?? null;
}

export const DEFAULT_MABOX_GUEST_MCP_BRIDGE_PATH = `${DEFAULT_MABOX_GUEST_AGENTS_MOUNT}/bin/t3-acp-mcp-bridge.mjs`;

const GUEST_MCP_BRIDGE_SOURCE = `#!/usr/bin/env node
import * as readline from "node:readline";

const endpoint = process.env.T3_ACP_MCP_ENDPOINT || "";
const authorization = process.env.T3_ACP_MCP_AUTHORIZATION || "";
const toolExposure = process.env.T3_ACP_MCP_TOOL_EXPOSURE || "";

if (!endpoint || !authorization) {
  process.stderr.write("t3-acp-mcp-bridge: missing T3_ACP_MCP_ENDPOINT or T3_ACP_MCP_AUTHORIZATION\\n");
  process.exit(1);
}

let sessionId = null;
let protocolVersion = null;

function buildHeaders() {
  const headers = {
    accept: "application/json, text/event-stream",
    authorization,
  };
  if (sessionId) headers["mcp-session-id"] = sessionId;
  if (protocolVersion) headers["mcp-protocol-version"] = protocolVersion;
  if (toolExposure) headers["x-t3-mcp-tool-exposure"] = toolExposure;
  return headers;
}

function writeOut(obj) {
  process.stdout.write(JSON.stringify(obj) + "\\n");
}

function parseSsePayloads(text) {
  const payloads = [];
  const blocks = text.split(/\\r?\\n\\r?\\n/);
  for (const block of blocks) {
    const dataLines = [];
    for (const line of block.split(/\\r?\\n/)) {
      if (line.startsWith("data:")) {
        dataLines.push(line.slice(5).trimStart());
      }
    }
    if (dataLines.length === 0) continue;
    const raw = dataLines.join("\\n").trim();
    if (!raw || raw === "[DONE]") continue;
    try {
      payloads.push(JSON.parse(raw));
    } catch {}
  }
  return payloads;
}

async function handlePayload(payload) {
  if (!payload || typeof payload !== "object") return;
  if (payload.result && typeof payload.result === "object" && typeof payload.result.protocolVersion === "string") {
    protocolVersion = payload.result.protocolVersion;
  }
  if (payload.id !== undefined && typeof payload.method === "string") {
    const reply =
      payload.method === "ping"
        ? { jsonrpc: "2.0", id: payload.id, result: {} }
        : { jsonrpc: "2.0", id: payload.id, error: { code: -32601, message: "Method not found" } };
    await sendJsonRpc(reply);
    return;
  }
  writeOut(payload);
}

async function sendJsonRpc(message) {
  const response = await fetch(endpoint, {
    method: "POST",
    headers: { "content-type": "application/json", ...buildHeaders() },
    body: JSON.stringify(message),
  });
  const nextSession = response.headers.get("mcp-session-id");
  if (nextSession) sessionId = nextSession;
  if (response.status === 202 || response.status === 204) {
    await response.arrayBuffer();
    return;
  }
  const contentType = (response.headers.get("content-type") || "").toLowerCase();
  const body = await response.text();
  if (!response.ok) {
    if (message && message.id !== undefined) {
      writeOut({
        jsonrpc: "2.0",
        id: message.id,
        error: { code: -32000, message: \`T3 Code MCP HTTP \${response.status}: \${body.slice(0, 300)}\` },
      });
    }
    return;
  }
  if (!body.trim()) return;
  if (contentType.includes("text/event-stream")) {
    for (const payload of parseSsePayloads(body)) {
      await handlePayload(payload);
    }
    return;
  }
  try {
    const parsed = JSON.parse(body);
    if (Array.isArray(parsed)) {
      for (const entry of parsed) await handlePayload(entry);
    } else {
      await handlePayload(parsed);
    }
  } catch {}
}

let queue = Promise.resolve();
const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  const trimmed = line.trim();
  if (!trimmed) return;
  let parsed;
  try {
    parsed = JSON.parse(trimmed);
  } catch {
    return;
  }
  queue = queue.then(() =>
    sendJsonRpc(parsed).catch((err) => {
      if (parsed && parsed.id !== undefined) {
        writeOut({
          jsonrpc: "2.0",
          id: parsed.id,
          error: { code: -32000, message: err instanceof Error ? err.message : String(err) },
        });
      }
    }),
  );
});
rl.on("close", () => {
  queue.finally(async () => {
    if (sessionId) {
      try {
        await fetch(endpoint, { method: "DELETE", headers: buildHeaders() });
      } catch {}
    }
    process.exit(0);
  });
});
`;

export function ensureMaboxGuestMcpBridge(guestAgentsDir: string): string {
  const bridgePath = NodePath.join(
    NodePath.resolve(guestAgentsDir),
    "bin",
    "t3-acp-mcp-bridge.mjs",
  );
  NodeFS.mkdirSync(NodePath.dirname(bridgePath), { recursive: true });
  let needsWrite = true;
  try {
    if (NodeFS.existsSync(bridgePath)) {
      needsWrite = NodeFS.readFileSync(bridgePath, "utf8") !== GUEST_MCP_BRIDGE_SOURCE;
    }
  } catch {
    needsWrite = true;
  }
  if (needsWrite) {
    const tmp = `${bridgePath}.tmp-${process.pid}-${NodeCrypto.randomBytes(4).toString("hex")}`;
    NodeFS.writeFileSync(tmp, GUEST_MCP_BRIDGE_SOURCE, "utf8");
    NodeFS.chmodSync(tmp, 0o755);
    NodeFS.renameSync(tmp, bridgePath);
  }
  return bridgePath;
}

export function detectMaboxGuestAgent(
  command: string,
  args: ReadonlyArray<string>,
): MaboxGuestAgentKind | null {
  const base = NodePath.basename(command.trim()).toLowerCase();
  if (/^(?:antigravity|agy)(?:\.exe)?$/.test(base)) {
    if (args.includes("acp") && !args.includes("--login") && !args.includes("--version")) {
      return "antigravity";
    }
    return null;
  }
  if (/^pi(?:\.(?:exe|cmd|bat))?$/.test(base)) {
    if (args.includes("--mode") && args.includes("rpc")) {
      return "pi";
    }
    return null;
  }
  if (/^(?:factory-)?droid(?:\.(?:exe|cmd|bat))?$/.test(base)) {
    if (args.includes("acp-daemon") || args.includes("exec")) {
      return "droid";
    }
    return null;
  }
  if (/^codex(?:\.(?:exe|cmd|bat))?$/.test(base)) {
    if (args.includes("app-server") && !args.includes("--help") && !args.includes("--version")) {
      return "codex";
    }
    return null;
  }
  if (/^claude(?:\.(?:exe|cmd|bat))?$/.test(base)) {
    if (
      (args.includes("--output-format") && args.includes("stream-json")) ||
      args.includes("--input-format")
    ) {
      return "claude";
    }
    return null;
  }
  if (/^(?:node|npx|npm)(?:\.(?:exe|cmd|bat))?$/.test(base)) {
    const joined = args.join(" ");
    if (joined.includes("pi-coding-agent") && args.includes("--mode") && args.includes("rpc")) {
      return "pi";
    }
    if (
      (joined.includes("acp-daemon") || joined.includes("factory-droid")) &&
      /droid/i.test(joined)
    ) {
      return "droid";
    }
  }
  return null;
}

export function guestBinaryHostPath(kind: MaboxGuestAgentKind, guestAgentsDir: string): string {
  switch (kind) {
    case "antigravity":
      return NodePath.join(guestAgentsDir, "antigravity", "antigravity");
    case "pi":
      return NodePath.join(
        guestAgentsDir,
        "pi",
        "node_modules",
        "@earendil-works",
        "pi-coding-agent",
        "dist",
        "bundle",
        "cli.js",
      );
    case "droid":
      return NodePath.join(guestAgentsDir, "droid", "droid");
    case "claude":
      return NodePath.join(guestAgentsDir, "claude", "claude");
    case "codex":
      return NodePath.join(guestAgentsDir, "codex", "codex");
  }
}

export function guestBinaryInVmPath(kind: MaboxGuestAgentKind): string {
  switch (kind) {
    case "antigravity":
      return `${DEFAULT_MABOX_GUEST_AGENTS_MOUNT}/antigravity/antigravity`;
    case "pi":
      return `${DEFAULT_MABOX_GUEST_AGENTS_MOUNT}/pi/node_modules/@earendil-works/pi-coding-agent/dist/bundle/cli.js`;
    case "droid":
      return `${DEFAULT_MABOX_GUEST_AGENTS_MOUNT}/droid/droid`;
    case "claude":
      return `${DEFAULT_MABOX_GUEST_AGENTS_MOUNT}/claude/claude`;
    case "codex":
      return `${DEFAULT_MABOX_GUEST_AGENTS_MOUNT}/codex/codex`;
  }
}

export function isMaboxGuestAgentInstalled(
  kind: MaboxGuestAgentKind,
  guestAgentsDir: string,
): boolean {
  const existing = guestBinaryHostPath(kind, guestAgentsDir);
  return (
    NodeFS.existsSync(existing) && (kind !== "droid" || isGlibcRuntimeInstalled(guestAgentsDir))
  );
}

export interface MaboxGuestAgentInstallStatus {
  readonly kind: MaboxGuestAgentKind;
  readonly installed: boolean;
  readonly hostPath: string;
}

export function listMaboxGuestAgentStatuses(
  guestAgentsDir: string,
): ReadonlyArray<MaboxGuestAgentInstallStatus> {
  return ALL_MABOX_GUEST_AGENT_KINDS.map((kind) => ({
    kind,
    installed: isMaboxGuestAgentInstalled(kind, guestAgentsDir),
    hostPath: guestBinaryHostPath(kind, guestAgentsDir),
  }));
}

function runHostCommand(
  command: string,
  args: ReadonlyArray<string>,
  cwd: string,
): Promise<{ readonly stdout: string; readonly stderr: string }> {
  return new Promise((resolve, reject) => {
    const child = NodeChildProcess.spawn(command, [...args], {
      cwd,
      env: process.env,
      stdio: ["ignore", "pipe", "pipe"],
    });
    const out: Buffer[] = [];
    const err: Buffer[] = [];
    child.stdout.on("data", (chunk: Buffer) => out.push(chunk));
    child.stderr.on("data", (chunk: Buffer) => err.push(chunk));
    child.on("error", reject);
    child.on("close", (code) => {
      const stdout = Buffer.concat(out).toString("utf8");
      const stderr = Buffer.concat(err).toString("utf8");
      if (code === 0) {
        resolve({ stdout, stderr });
      } else {
        reject(
          new Error(`${command} ${args.join(" ")} failed (exit ${code}): ${stderr.slice(0, 600)}`),
        );
      }
    });
  });
}

async function downloadToFile(url: string, destPath: string): Promise<Buffer> {
  const response = await fetch(url, { redirect: "follow" });
  if (!response.ok) {
    throw new Error(`HTTP ${response.status} downloading ${url}`);
  }
  const bytes = Buffer.from(await response.arrayBuffer());
  NodeFS.mkdirSync(NodePath.dirname(destPath), { recursive: true });
  NodeFS.writeFileSync(destPath, bytes);
  return bytes;
}

async function installAntigravityGuestBinary(guestAgentsDir: string): Promise<string> {
  const targetBin = guestBinaryHostPath("antigravity", guestAgentsDir);
  if (NodeFS.existsSync(targetBin)) return targetBin;

  const manifestRes = await fetch(ANTIGRAVITY_MUSL_MANIFEST_URL);
  if (!manifestRes.ok) {
    throw new Error(
      `Failed to fetch Antigravity linux_arm64_musl manifest (HTTP ${manifestRes.status})`,
    );
  }
  const manifest = (await manifestRes.json()) as {
    readonly version?: string;
    readonly url?: string;
    readonly sha512?: string;
  };
  if (!manifest.url || !manifest.sha512) {
    throw new Error("Invalid Antigravity linux_arm64_musl release manifest.");
  }

  const stageDir = NodePath.join(
    guestAgentsDir,
    `.tmp-antigravity-${process.pid}-${NodeCrypto.randomBytes(4).toString("hex")}`,
  );
  NodeFS.mkdirSync(stageDir, { recursive: true });
  try {
    const archivePath = NodePath.join(stageDir, "cli_linux_arm64_musl.tar.gz");
    const bytes = await downloadToFile(manifest.url, archivePath);
    const actualSha512 = NodeCrypto.createHash("sha512").update(bytes).digest("hex");
    if (actualSha512.toLowerCase() !== manifest.sha512.toLowerCase()) {
      throw new Error("Antigravity linux_arm64_musl SHA-512 verification failed.");
    }
    await runHostCommand("tar", ["-xzf", archivePath, "-C", stageDir], stageDir);
    const extracted = NodePath.join(stageDir, "antigravity");
    if (!NodeFS.existsSync(extracted)) {
      throw new Error("Antigravity archive did not contain expected 'antigravity' binary.");
    }
    const targetDir = NodePath.dirname(targetBin);
    NodeFS.mkdirSync(targetDir, { recursive: true });
    const tmpBin = `${targetBin}.tmp-${process.pid}`;
    NodeFS.copyFileSync(extracted, tmpBin);
    NodeFS.chmodSync(tmpBin, 0o755);
    NodeFS.renameSync(tmpBin, targetBin);
    return targetBin;
  } finally {
    NodeFS.rmSync(stageDir, { recursive: true, force: true });
  }
}

async function installPiGuestPackage(guestAgentsDir: string): Promise<string> {
  const targetEntry = guestBinaryHostPath("pi", guestAgentsDir);
  if (NodeFS.existsSync(targetEntry)) return targetEntry;

  const piRoot = NodePath.join(guestAgentsDir, "pi");
  NodeFS.mkdirSync(piRoot, { recursive: true });
  const pkgJsonPath = NodePath.join(piRoot, "package.json");
  if (!NodeFS.existsSync(pkgJsonPath)) {
    NodeFS.writeFileSync(pkgJsonPath, '{"private":true}\n', "utf8");
  }
  await runHostCommand(
    "npm",
    [
      "install",
      "--prefix",
      piRoot,
      "--no-audit",
      "--no-fund",
      "--omit=dev",
      "--ignore-scripts",
      PI_NPM_PACKAGE,
    ],
    piRoot,
  );
  if (!NodeFS.existsSync(targetEntry)) {
    throw new Error(`Pi package installed, but entrypoint '${targetEntry}' was not found.`);
  }
  return targetEntry;
}

const DEBIAN_BOOKWORM_BASE = "https://deb.debian.org/debian";
const GLIBC_REQUIRED_PACKAGES = new Set(["libc6", "libstdc++6", "libgcc-s1"]);

function isGlibcRuntimeInstalled(guestAgentsDir: string): boolean {
  const libDir = NodePath.join(NodePath.resolve(guestAgentsDir), "glibc", "lib");
  return ["ld-linux-aarch64.so.1", "libc.so.6", "libstdc++.so.6", "libgcc_s.so.1"].every((file) =>
    NodeFS.existsSync(NodePath.join(libDir, file)),
  );
}

async function ensureGlibcRuntimeInstalled(guestAgentsDir: string): Promise<string> {
  const libDir = NodePath.join(NodePath.resolve(guestAgentsDir), "glibc", "lib");
  if (isGlibcRuntimeInstalled(guestAgentsDir)) return libDir;

  const indexRes = await fetch(
    `${DEBIAN_BOOKWORM_BASE}/dists/bookworm/main/binary-arm64/Packages.gz`,
  );
  if (!indexRes.ok) {
    throw new Error(
      `Failed to fetch Debian bookworm arm64 package index (HTTP ${indexRes.status})`,
    );
  }
  const indexText = NodeZlib.gunzipSync(Buffer.from(await indexRes.arrayBuffer())).toString("utf8");
  const pkgPaths = new Map<string, string>();
  let currentPkg: string | null = null;
  for (const line of indexText.split("\n")) {
    if (line.startsWith("Package: ")) {
      const name = line.slice("Package: ".length).trim();
      currentPkg = GLIBC_REQUIRED_PACKAGES.has(name) ? name : null;
    } else if (currentPkg !== null && line.startsWith("Filename: ")) {
      pkgPaths.set(currentPkg, line.slice("Filename: ".length).trim());
      currentPkg = null;
    } else if (line.trim() === "") {
      currentPkg = null;
    }
  }
  for (const pkg of GLIBC_REQUIRED_PACKAGES) {
    if (!pkgPaths.has(pkg)) {
      throw new Error(`Debian bookworm arm64 index missing required package '${pkg}'.`);
    }
  }

  const stageDir = NodePath.join(
    guestAgentsDir,
    `.tmp-glibc-${process.pid}-${NodeCrypto.randomBytes(4).toString("hex")}`,
  );
  const outStage = NodePath.join(stageDir, "lib");
  NodeFS.mkdirSync(outStage, { recursive: true });
  try {
    for (const [pkg, relPath] of pkgPaths.entries()) {
      const pkgStage = NodePath.join(stageDir, pkg);
      NodeFS.mkdirSync(pkgStage, { recursive: true });
      const debPath = NodePath.join(pkgStage, `${pkg}.deb`);
      await downloadToFile(`${DEBIAN_BOOKWORM_BASE}/${relPath}`, debPath);
      await runHostCommand("ar", ["x", debPath], pkgStage);
      const dataTar = NodeFS.readdirSync(pkgStage).find((entry) => entry.startsWith("data.tar."));
      if (!dataTar) {
        throw new Error(`Debian package '${pkg}' archive did not contain data.tar.*`);
      }
      await runHostCommand(
        "tar",
        ["-xf", NodePath.join(pkgStage, dataTar), "-C", pkgStage],
        pkgStage,
      );
      for (const relLibDir of [
        NodePath.join("lib", "aarch64-linux-gnu"),
        NodePath.join("usr", "lib", "aarch64-linux-gnu"),
      ]) {
        const srcDir = NodePath.join(pkgStage, relLibDir);
        if (NodeFS.existsSync(srcDir)) {
          await runHostCommand("cp", ["-a", `${srcDir}/.`, outStage], pkgStage);
        }
      }
    }
    NodeFS.mkdirSync(libDir, { recursive: true });
    await runHostCommand("cp", ["-a", `${outStage}/.`, libDir], stageDir);
    return libDir;
  } finally {
    NodeFS.rmSync(stageDir, { recursive: true, force: true });
  }
}

async function installDroidGuestBinary(guestAgentsDir: string): Promise<string> {
  await ensureGlibcRuntimeInstalled(guestAgentsDir);
  const targetBin = guestBinaryHostPath("droid", guestAgentsDir);
  if (NodeFS.existsSync(targetBin)) return targetBin;

  const metaRes = await fetch(
    `https://registry.npmjs.org/${encodeURIComponent(DROID_LINUX_ARM64_PACKAGE)}/${DROID_DEFAULT_VERSION}`,
  );
  if (!metaRes.ok) {
    throw new Error(
      `Failed to fetch ${DROID_LINUX_ARM64_PACKAGE}@${DROID_DEFAULT_VERSION} metadata (HTTP ${metaRes.status})`,
    );
  }
  const meta = (await metaRes.json()) as { readonly dist?: { readonly tarball?: string } };
  const tarballUrl = meta.dist?.tarball;
  if (!tarballUrl) {
    throw new Error(`Missing tarball URL in ${DROID_LINUX_ARM64_PACKAGE} metadata.`);
  }

  const stageDir = NodePath.join(
    guestAgentsDir,
    `.tmp-droid-${process.pid}-${NodeCrypto.randomBytes(4).toString("hex")}`,
  );
  NodeFS.mkdirSync(stageDir, { recursive: true });
  try {
    const archivePath = NodePath.join(stageDir, "droid.tgz");
    await downloadToFile(tarballUrl, archivePath);
    await runHostCommand("tar", ["-xzf", archivePath, "-C", stageDir], stageDir);
    const candidates = [
      NodePath.join(stageDir, "package", "droid"),
      NodePath.join(stageDir, "package", "bin", "droid"),
    ];
    const extracted = candidates.find((candidate) => NodeFS.existsSync(candidate));
    if (!extracted) {
      throw new Error("Factory Droid linux-arm64 archive did not contain 'droid' binary.");
    }
    const targetDir = NodePath.dirname(targetBin);
    NodeFS.mkdirSync(targetDir, { recursive: true });
    const tmpBin = `${targetBin}.tmp-${process.pid}`;
    NodeFS.copyFileSync(extracted, tmpBin);
    NodeFS.chmodSync(tmpBin, 0o755);
    NodeFS.renameSync(tmpBin, targetBin);
    return targetBin;
  } finally {
    NodeFS.rmSync(stageDir, { recursive: true, force: true });
  }
}

function findFileRecursive(rootDir: string, targetFileName: string): string | null {
  const stack = [rootDir];
  while (stack.length > 0) {
    const current = stack.pop()!;
    let entries: NodeFS.Dirent[];
    try {
      entries = NodeFS.readdirSync(current, { withFileTypes: true });
    } catch {
      continue;
    }
    for (const entry of entries) {
      const fullPath = NodePath.join(current, entry.name);
      if (entry.isDirectory()) {
        stack.push(fullPath);
      } else if (entry.isFile() && entry.name === targetFileName) {
        return fullPath;
      }
    }
  }
  return null;
}

async function installClaudeGuestBinary(guestAgentsDir: string, force = false): Promise<string> {
  const targetBin = guestBinaryHostPath("claude", guestAgentsDir);
  if (!force && NodeFS.existsSync(targetBin)) return targetBin;

  const metaRes = await fetch(
    `https://registry.npmjs.org/${encodeURIComponent(CLAUDE_LINUX_ARM64_MUSL_PACKAGE)}/latest`,
  );
  if (!metaRes.ok) {
    throw new Error(
      `Failed to fetch ${CLAUDE_LINUX_ARM64_MUSL_PACKAGE} metadata (HTTP ${metaRes.status})`,
    );
  }
  const meta = (await metaRes.json()) as { readonly dist?: { readonly tarball?: string } };
  const tarballUrl = meta.dist?.tarball;
  if (!tarballUrl) {
    throw new Error(`Missing tarball URL in ${CLAUDE_LINUX_ARM64_MUSL_PACKAGE} metadata.`);
  }

  const stageDir = NodePath.join(
    guestAgentsDir,
    `.tmp-claude-${process.pid}-${NodeCrypto.randomBytes(4).toString("hex")}`,
  );
  NodeFS.mkdirSync(stageDir, { recursive: true });
  try {
    const archivePath = NodePath.join(stageDir, "claude-musl.tgz");
    await downloadToFile(tarballUrl, archivePath);
    await runHostCommand("tar", ["-xzf", archivePath, "-C", stageDir], stageDir);
    const extracted =
      [
        NodePath.join(stageDir, "package", "claude"),
        NodePath.join(stageDir, "package", "bin", "claude"),
      ].find((candidate) => NodeFS.existsSync(candidate)) ??
      findFileRecursive(NodePath.join(stageDir, "package"), "claude");
    if (!extracted) {
      throw new Error(
        `Archive from ${CLAUDE_LINUX_ARM64_MUSL_PACKAGE} did not contain expected 'claude' binary.`,
      );
    }
    const targetDir = NodePath.dirname(targetBin);
    NodeFS.mkdirSync(targetDir, { recursive: true });
    const tmpBin = `${targetBin}.tmp-${process.pid}`;
    NodeFS.copyFileSync(extracted, tmpBin);
    NodeFS.chmodSync(tmpBin, 0o755);
    NodeFS.renameSync(tmpBin, targetBin);
    return targetBin;
  } finally {
    NodeFS.rmSync(stageDir, { recursive: true, force: true });
  }
}

async function installCodexGuestBinary(guestAgentsDir: string, force = false): Promise<string> {
  const targetBin = guestBinaryHostPath("codex", guestAgentsDir);
  if (!force && NodeFS.existsSync(targetBin)) return targetBin;

  const metaRes = await fetch(
    `https://registry.npmjs.org/${encodeURIComponent(CODEX_NPM_PACKAGE)}/latest`,
  );
  if (!metaRes.ok) {
    throw new Error(`Failed to fetch ${CODEX_NPM_PACKAGE} metadata (HTTP ${metaRes.status})`);
  }
  const meta = (await metaRes.json()) as {
    readonly version?: string;
    readonly optionalDependencies?: Readonly<Record<string, string>>;
  };
  const arm64Dep = meta.optionalDependencies?.["@openai/codex-linux-arm64"];
  const versionTag =
    arm64Dep && arm64Dep.startsWith("npm:@openai/codex@")
      ? arm64Dep.slice("npm:@openai/codex@".length)
      : meta.version
        ? `${meta.version}-linux-arm64`
        : null;
  if (!versionTag) {
    throw new Error(`Could not determine Linux arm64 version for ${CODEX_NPM_PACKAGE}.`);
  }
  const pkgMetaRes = await fetch(
    `https://registry.npmjs.org/${encodeURIComponent(CODEX_NPM_PACKAGE)}/${encodeURIComponent(versionTag)}`,
  );
  if (!pkgMetaRes.ok) {
    throw new Error(
      `Failed to fetch ${CODEX_NPM_PACKAGE}@${versionTag} metadata (HTTP ${pkgMetaRes.status})`,
    );
  }
  const pkgMeta = (await pkgMetaRes.json()) as { readonly dist?: { readonly tarball?: string } };
  const tarballUrl = pkgMeta.dist?.tarball;
  if (!tarballUrl) {
    throw new Error(`Missing tarball URL in ${CODEX_NPM_PACKAGE}@${versionTag} metadata.`);
  }

  const stageDir = NodePath.join(
    guestAgentsDir,
    `.tmp-codex-${process.pid}-${NodeCrypto.randomBytes(4).toString("hex")}`,
  );
  NodeFS.mkdirSync(stageDir, { recursive: true });
  try {
    const archivePath = NodePath.join(stageDir, "codex-linux-arm64.tgz");
    await downloadToFile(tarballUrl, archivePath);
    await runHostCommand("tar", ["-xzf", archivePath, "-C", stageDir], stageDir);
    const extracted =
      [
        NodePath.join(stageDir, "package", "vendor", "aarch64-unknown-linux-musl", "bin", "codex"),
        NodePath.join(
          stageDir,
          "package",
          "vendor",
          "aarch64-unknown-linux-musl",
          "codex",
          "codex",
        ),
      ].find((candidate) => NodeFS.existsSync(candidate)) ??
      findFileRecursive(NodePath.join(stageDir, "package"), "codex");
    if (!extracted) {
      throw new Error(
        `Archive from ${CODEX_NPM_PACKAGE}@${versionTag} did not contain expected 'codex' binary.`,
      );
    }
    const targetDir = NodePath.dirname(targetBin);
    NodeFS.mkdirSync(targetDir, { recursive: true });
    const tmpBin = `${targetBin}.tmp-${process.pid}`;
    NodeFS.copyFileSync(extracted, tmpBin);
    NodeFS.chmodSync(tmpBin, 0o755);
    NodeFS.renameSync(tmpBin, targetBin);
    const extractedRg = findFileRecursive(NodePath.join(stageDir, "package"), "rg");
    if (extractedRg) {
      const targetRg = NodePath.join(targetDir, "rg");
      const tmpRg = `${targetRg}.tmp-${process.pid}`;
      NodeFS.copyFileSync(extractedRg, tmpRg);
      NodeFS.chmodSync(tmpRg, 0o755);
      NodeFS.renameSync(tmpRg, targetRg);
    }
    return targetBin;
  } finally {
    NodeFS.rmSync(stageDir, { recursive: true, force: true });
  }
}

const inFlightInstalls = new Map<string, Promise<string>>();

export function ensureMaboxGuestAgentInstalled(
  kind: MaboxGuestAgentKind,
  guestAgentsDir: string,
  options?: { readonly force?: boolean | undefined },
): Promise<string> {
  ensureMaboxGuestMcpBridge(guestAgentsDir);
  const force = options?.force === true;
  if (!force && isMaboxGuestAgentInstalled(kind, guestAgentsDir)) {
    return Promise.resolve(guestBinaryHostPath(kind, guestAgentsDir));
  }
  const key = `${kind}:${NodePath.resolve(guestAgentsDir)}`;
  const active = inFlightInstalls.get(key);
  if (active) return active;

  const task = (async () => {
    if (force) {
      try {
        NodeFS.rmSync(NodePath.join(guestAgentsDir, kind), { recursive: true, force: true });
      } catch {
        // Ignore cleanup failures before fresh install.
      }
    }
    switch (kind) {
      case "antigravity":
        return installAntigravityGuestBinary(guestAgentsDir);
      case "pi":
        return installPiGuestPackage(guestAgentsDir);
      case "droid":
        return installDroidGuestBinary(guestAgentsDir);
      case "claude":
        return installClaudeGuestBinary(guestAgentsDir, force);
      case "codex":
        return installCodexGuestBinary(guestAgentsDir, force);
    }
  })().finally(() => {
    inFlightInstalls.delete(key);
  });
  inFlightInstalls.set(key, task);
  return task;
}

interface PathPair {
  readonly hostPath: string;
  readonly guestPath: string;
}

function sortedPathPairs(anchor: MaboxWorkspaceAnchor): ReadonlyArray<PathPair> {
  const pairs: PathPair[] = [
    {
      hostPath: NodePath.resolve(anchor.anchorDir),
      guestPath: NodePath.posix.resolve(anchor.mountPath || DEFAULT_MABOX_GUEST_MOUNT_PATH),
    },
  ];
  for (const mount of anchor.mounts ?? []) {
    pairs.push({
      hostPath: NodePath.resolve(mount.hostPath),
      guestPath: NodePath.posix.resolve(mount.guestPath),
    });
  }
  return pairs;
}

function replacePathPrefix(value: string, fromPrefix: string, toPrefix: string): string | null {
  if (value === fromPrefix) return toPrefix;
  if (value.startsWith(`${fromPrefix}/`)) {
    return `${toPrefix}${value.slice(fromPrefix.length)}`;
  }
  return null;
}

export function translateHostStringToGuest(anchor: MaboxWorkspaceAnchor, value: string): string {
  const pairs = [...sortedPathPairs(anchor)].toSorted(
    (a, b) => b.hostPath.length - a.hostPath.length,
  );
  for (const pair of pairs) {
    const exact = replacePathPrefix(value, pair.hostPath, pair.guestPath);
    if (exact !== null) return exact;
  }
  let rewritten = value;
  for (const pair of pairs) {
    if (rewritten.includes(pair.hostPath)) {
      const escaped = pair.hostPath.replaceAll(/[.*+?^${}()|[\]\\]/g, "\\$&");
      rewritten = rewritten.replaceAll(
        new RegExp(`${escaped}(?=/|\\s|"|'|:|$)`, "g"),
        pair.guestPath,
      );
    }
  }
  return rewritten;
}

export function translateGuestStringToHost(anchor: MaboxWorkspaceAnchor, value: string): string {
  const pairs = [...sortedPathPairs(anchor)].toSorted(
    (a, b) => b.guestPath.length - a.guestPath.length,
  );
  for (const pair of pairs) {
    if (pair.guestPath === DEFAULT_MABOX_GUEST_AGENTS_MOUNT) continue;
    const exact = replacePathPrefix(value, pair.guestPath, pair.hostPath);
    if (exact !== null) return exact;
  }
  let rewritten = value;
  for (const pair of pairs) {
    if (pair.guestPath === DEFAULT_MABOX_GUEST_AGENTS_MOUNT) continue;
    if (rewritten.includes(pair.guestPath)) {
      const escaped = pair.guestPath.replaceAll(/[.*+?^${}()|[\]\\]/g, "\\$&");
      rewritten = rewritten.replaceAll(
        new RegExp(`${escaped}(?=/|\\s|"|'|:|$)`, "g"),
        pair.hostPath,
      );
    }
  }
  return rewritten;
}

function mapJsonStrings(value: unknown, mapString: (input: string) => string): unknown {
  if (typeof value === "string") {
    return mapString(value);
  }
  if (Array.isArray(value)) {
    let changed = false;
    const next = value.map((item) => {
      const mapped = mapJsonStrings(item, mapString);
      if (mapped !== item) changed = true;
      return mapped;
    });
    return changed ? next : value;
  }
  if (value !== null && typeof value === "object") {
    const record = value as Record<string, unknown>;
    let changed = false;
    const next: Record<string, unknown> = {};
    for (const [key, entry] of Object.entries(record)) {
      const mapped = mapJsonStrings(entry, mapString);
      if (mapped !== entry) changed = true;
      next[key] = mapped;
    }
    return changed ? next : value;
  }
  return value;
}

function rewriteAcpPayloadForGuest(parsed: unknown): unknown {
  if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) {
    return parsed;
  }
  const envelope = parsed as Record<string, unknown>;
  const params = envelope.params;
  if (params === null || typeof params !== "object" || Array.isArray(params)) {
    return parsed;
  }
  const paramsObj = params as Record<string, unknown>;
  let nextParams: Record<string, unknown> | null = null;

  // Disable host-side `fs/read_text_file` delegation so in-VM agents read `/repo` directly.
  if (envelope.method === "initialize") {
    const caps = paramsObj.clientCapabilities;
    if (caps !== null && typeof caps === "object" && !Array.isArray(caps)) {
      const capsObj = caps as Record<string, unknown>;
      const fsCaps = capsObj.fs;
      if (
        fsCaps !== null &&
        typeof fsCaps === "object" &&
        !Array.isArray(fsCaps) &&
        (fsCaps as Record<string, unknown>).readTextFile === true
      ) {
        nextParams = {
          ...paramsObj,
          clientCapabilities: {
            ...capsObj,
            fs: {
              ...(fsCaps as Record<string, unknown>),
              readTextFile: false,
            },
          },
        };
      }
    }
  }

  // Rewrite host stdio `acp-mcp-bridge` entries to the in-VM Node 22 HTTP MCP bridge.
  const mcpServers = (nextParams ?? paramsObj).mcpServers;
  if (Array.isArray(mcpServers)) {
    let serversChanged = false;
    const nextServers = mcpServers.map((entry) => {
      if (entry === null || typeof entry !== "object" || Array.isArray(entry)) return entry;
      const server = entry as Record<string, unknown>;
      const args = server.args;
      if (
        typeof server.command === "string" &&
        Array.isArray(args) &&
        args.some((arg) => arg === "acp-mcp-bridge")
      ) {
        serversChanged = true;
        const existingEnv = Array.isArray(server.env)
          ? server.env.filter(
              (item): item is { readonly name: string; readonly value: string } =>
                item !== null &&
                typeof item === "object" &&
                typeof (item as Record<string, unknown>).name === "string" &&
                typeof (item as Record<string, unknown>).value === "string" &&
                (item as Record<string, unknown>).name !== "ELECTRON_RUN_AS_NODE",
            )
          : [];
        const envByName = new Map(existingEnv.map((item) => [item.name, item.value]));
        envByName.set("NODE_USE_ENV_PROXY", "1");
        envByName.set("HTTP_PROXY", DEFAULT_MABOX_GUEST_PROXY_URL);
        envByName.set("HTTPS_PROXY", DEFAULT_MABOX_GUEST_PROXY_URL);
        envByName.set("http_proxy", DEFAULT_MABOX_GUEST_PROXY_URL);
        envByName.set("https_proxy", DEFAULT_MABOX_GUEST_PROXY_URL);
        envByName.set("NO_PROXY", "");
        envByName.set("no_proxy", "");
        return {
          ...server,
          command: "/usr/bin/node",
          args: [DEFAULT_MABOX_GUEST_MCP_BRIDGE_PATH],
          env: [...envByName.entries()].map(([name, value]) => ({ name, value })),
        };
      }
      return entry;
    });
    if (serversChanged) {
      nextParams = {
        ...(nextParams ?? paramsObj),
        mcpServers: nextServers,
      };
    }
  }

  return nextParams === null ? parsed : { ...envelope, params: nextParams };
}

export function rewriteJsonLineHostToGuest(anchor: MaboxWorkspaceAnchor, line: string): string {
  const trimmed = line.trim();
  if (!trimmed.startsWith("{") && !trimmed.startsWith("[")) {
    return translateHostStringToGuest(anchor, line);
  }
  try {
    const parsed: unknown = JSON.parse(line);
    const protocolRewritten = rewriteAcpPayloadForGuest(parsed);
    const rewritten = mapJsonStrings(protocolRewritten, (text) =>
      translateHostStringToGuest(anchor, text),
    );
    return rewritten === parsed ? line : JSON.stringify(rewritten);
  } catch {
    return translateHostStringToGuest(anchor, line);
  }
}

export function rewriteJsonLineGuestToHost(anchor: MaboxWorkspaceAnchor, line: string): string {
  const trimmed = line.trim();
  if (!trimmed.startsWith("{") && !trimmed.startsWith("[")) {
    return translateGuestStringToHost(anchor, line);
  }
  try {
    const parsed: unknown = JSON.parse(line);
    const rewritten = mapJsonStrings(parsed, (text) => translateGuestStringToHost(anchor, text));
    return rewritten === parsed ? line : JSON.stringify(rewritten);
  } catch {
    return translateGuestStringToHost(anchor, line);
  }
}

export interface GuestAgentInvocation {
  readonly kind: MaboxGuestAgentKind;
  readonly program: string;
  readonly args: ReadonlyArray<string>;
  readonly cwd: string;
  readonly env: Readonly<Record<string, string>>;
}

export function buildGuestAgentInvocation(input: {
  readonly anchor: MaboxWorkspaceAnchor;
  readonly kind: MaboxGuestAgentKind;
  readonly args: ReadonlyArray<string>;
  readonly cwd?: string | undefined;
  readonly env?: Readonly<Record<string, string | undefined>> | undefined;
}): GuestAgentInvocation {
  const guestCwd =
    input.cwd !== undefined
      ? resolveGuestCwd(input.anchor, input.cwd)
      : input.anchor.mountPath || DEFAULT_MABOX_GUEST_MOUNT_PATH;

  const translatedArgs = input.args.map((arg) => translateHostStringToGuest(input.anchor, arg));

  const guestEnv: Record<string, string> = {
    HOME: "/root",
    USER: "root",
    TMPDIR: "/tmp",
    PATH: `${DEFAULT_MABOX_GUEST_AGENTS_MOUNT}/bin:${DEFAULT_MABOX_GUEST_AGENTS_MOUNT}/antigravity:${DEFAULT_MABOX_GUEST_AGENTS_MOUNT}/droid:${DEFAULT_MABOX_GUEST_AGENTS_MOUNT}/claude:${DEFAULT_MABOX_GUEST_AGENTS_MOUNT}/codex:/usr/local/sbin:/usr/local/bin:/usr/sbin:/usr/bin:/sbin:/bin`,
    HTTP_PROXY: DEFAULT_MABOX_GUEST_PROXY_URL,
    HTTPS_PROXY: DEFAULT_MABOX_GUEST_PROXY_URL,
    http_proxy: DEFAULT_MABOX_GUEST_PROXY_URL,
    https_proxy: DEFAULT_MABOX_GUEST_PROXY_URL,
    NO_PROXY: "",
    no_proxy: "",
    SSL_CERT_FILE: "/etc/ssl/certs/ca-certificates.crt",
    NODE_EXTRA_CA_CERTS: "/etc/ssl/certs/ca-certificates.crt",
    NODE_USE_ENV_PROXY: "1",
  };

  if (input.env) {
    for (const [key, rawVal] of Object.entries(input.env)) {
      if (rawVal === undefined) continue;
      if (STRIPPED_HOST_ENV_KEYS.has(key)) continue;
      if (STRIPPED_HOST_ENV_PREFIXES.some((prefix) => key.startsWith(prefix))) continue;
      if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(key)) continue;
      guestEnv[key] = translateHostStringToGuest(input.anchor, rawVal);
    }
  }

  switch (input.kind) {
    case "antigravity": {
      guestEnv.AGY_CLI_DISABLE_AUTO_UPDATE = "true";
      guestEnv.AGY_ACP_FORCE_FILE_STORAGE = "1";
      return {
        kind: "antigravity",
        program: guestBinaryInVmPath("antigravity"),
        args: translatedArgs,
        cwd: guestCwd,
        env: guestEnv,
      };
    }
    case "pi": {
      const piArgs: string[] = [];
      let skippingLeadingScript = true;
      for (const arg of translatedArgs) {
        if (
          skippingLeadingScript &&
          (arg.endsWith(".js") || arg.endsWith(".mjs") || arg.includes("pi-coding-agent"))
        ) {
          skippingLeadingScript = false;
          continue;
        }
        skippingLeadingScript = false;
        piArgs.push(arg);
      }
      guestEnv.PI_CODING_AGENT_DIR = guestEnv.PI_CODING_AGENT_DIR ?? "/root/.pi/agent";
      return {
        kind: "pi",
        program: "/usr/bin/node",
        args: [guestBinaryInVmPath("pi"), ...piArgs],
        cwd: guestCwd,
        env: guestEnv,
      };
    }
    case "droid": {
      const execIdx = translatedArgs.findIndex((arg) => arg === "exec");
      const droidArgs =
        execIdx >= 0 ? translatedArgs.slice(execIdx) : ["exec", "--output-format", "acp-daemon"];
      guestEnv.DROID_DISABLE_AUTO_UPDATE = "true";
      guestEnv.FACTORY_DROID_AUTO_UPDATE_ENABLED = "false";
      return {
        kind: "droid",
        program: DEFAULT_MABOX_GUEST_GLIBC_LOADER,
        args: [
          "--library-path",
          DEFAULT_MABOX_GUEST_GLIBC_LIB_DIR,
          guestBinaryInVmPath("droid"),
          ...droidArgs,
        ],
        cwd: guestCwd,
        env: guestEnv,
      };
    }
    case "claude": {
      guestEnv.CLAUDE_CONFIG_DIR = guestEnv.CLAUDE_CONFIG_DIR ?? "/root/.claude";
      guestEnv.DISABLE_AUTOUPDATER = "1";
      return {
        kind: "claude",
        program: guestBinaryInVmPath("claude"),
        args: translatedArgs,
        cwd: guestCwd,
        env: guestEnv,
      };
    }
    case "codex": {
      guestEnv.CODEX_HOME = guestEnv.CODEX_HOME ?? "/root/.codex";
      return {
        kind: "codex",
        program: guestBinaryInVmPath("codex"),
        args: translatedArgs,
        cwd: guestCwd,
        env: guestEnv,
      };
    }
  }
}
