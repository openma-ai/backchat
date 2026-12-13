#!/usr/bin/env node
// oxlint-disable effecttsgo/global-console, effecttsgo/global-date, effecttsgo/global-fetch, effecttsgo/global-timers, effecttsgo/node-builtin-import -- standalone zero-dependency Mabox CI worker daemon and CLI.
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

const DEFAULT_CONTROL_URL = "https://ci.openma.ai";

function resolveDefaultCiHome(): string {
  const explicit = process.env.MABOX_CI_HOME?.trim();
  if (explicit) return NodePath.resolve(explicit);
  if (NodeFS.existsSync("/Volumes/Media")) {
    return "/Volumes/Media/mabox-ci";
  }
  return NodePath.join(NodeOS.homedir(), ".mabox-ci");
}

function loadWorkerEnvFile(): Record<string, string> {
  const envPath = NodePath.join(NodeOS.homedir(), ".mabox", "worker.env");
  if (!NodeFS.existsSync(envPath)) return {};
  const out: Record<string, string> = {};
  for (const rawLine of NodeFS.readFileSync(envPath, "utf8").split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line || line.startsWith("#")) continue;
    const eq = line.indexOf("=");
    if (eq <= 0) continue;
    const key = line.slice(0, eq).trim();
    const val = line.slice(eq + 1).trim();
    if (key) out[key] = val;
  }
  return out;
}

function readTokenFromEnvOrFile(): string {
  const envToken = process.env.MABOX_CI_TOKEN?.trim() || process.env.CI_WORKER_TOKEN?.trim();
  if (envToken) return envToken;
  for (const candidate of [
    NodePath.join(NodeOS.homedir(), ".mabox", "ci-worker-token"),
    NodePath.join(NodeOS.homedir(), ".mabox", "ci-admin-secret"),
  ]) {
    try {
      const value = NodeFS.readFileSync(candidate, "utf8").trim();
      if (value) return value;
    } catch {}
  }
  return "";
}

function parseFlags(argv: readonly string[]): {
  readonly positionals: string[];
  readonly flags: Record<string, string | boolean>;
} {
  const positionals: string[] = [];
  const flags: Record<string, string | boolean> = {};
  for (let i = 0; i < argv.length; i++) {
    const arg = argv[i]!;
    if (!arg.startsWith("--")) {
      positionals.push(arg);
      continue;
    }
    const key = arg.slice(2);
    const eq = key.indexOf("=");
    if (eq >= 0) {
      flags[key.slice(0, eq)] = key.slice(eq + 1);
      continue;
    }
    const next = argv[i + 1];
    if (next && !next.startsWith("--")) {
      flags[key] = next;
      i++;
    } else {
      flags[key] = true;
    }
  }
  return { positionals, flags };
}

function commandWorks(
  cmd: string,
  args: readonly string[] = ["--version"],
  env?: NodeJS.ProcessEnv,
): boolean {
  const res = NodeChildProcess.spawnSync(cmd, args, {
    stdio: "ignore",
    env: { ...process.env, ...env },
  });
  return res.status === 0;
}

function detectFreeDiskGb(dirPath: string): number {
  try {
    NodeFS.mkdirSync(dirPath, { recursive: true });
    const stat = NodeFS.statfsSync(dirPath);
    return Math.floor((stat.bavail * stat.bsize) / (1024 * 1024 * 1024));
  } catch {
    return 0;
  }
}

interface SyspolicydHealth {
  readonly pid: number;
  readonly cpuPercent: number;
  readonly rssMb: number;
  readonly wedged: boolean;
}

function probeSyspolicydHealth(): SyspolicydHealth | null {
  if (detectHostPlatform() !== "darwin") return null;
  const res = NodeChildProcess.spawnSync("ps", ["-axo", "pid,pcpu,rss,comm"], {
    encoding: "utf8",
    timeout: 3_000,
  });
  if (res.status !== 0 || typeof res.stdout !== "string") return null;
  for (const rawLine of res.stdout.split(/\r?\n/)) {
    const trimmed = rawLine.trim();
    if (!trimmed.endsWith("/usr/libexec/syspolicyd")) continue;
    const parts = trimmed.split(/\s+/);
    const pid = Number(parts[0]);
    const cpuPercent = Number(parts[1]);
    const rssKb = Number(parts[2]);
    if (!Number.isFinite(pid) || !Number.isFinite(cpuPercent) || !Number.isFinite(rssKb)) {
      return null;
    }
    const rssMb = Math.round(rssKb / 1024);
    return {
      pid,
      cpuPercent,
      rssMb,
      wedged: cpuPercent >= 350 && rssMb >= 1500,
    };
  }
  return null;
}

function runPostJobGc(ciHome: string): void {
  const tmpDir = NodeOS.tmpdir();
  try {
    for (const entry of NodeFS.readdirSync(tmpDir, { withFileTypes: true })) {
      if (entry.isDirectory() && entry.name.startsWith("t3code-desktop-mac-stage-")) {
        NodeFS.rmSync(NodePath.join(tmpDir, entry.name), { recursive: true, force: true });
      }
    }
  } catch {}

  const logsDir = NodePath.join(ciHome, "logs");
  const cutoffMs = Date.now() - 7 * 24 * 60 * 60 * 1000;
  try {
    for (const entry of NodeFS.readdirSync(logsDir, { withFileTypes: true })) {
      if (!entry.isFile() || !entry.name.endsWith(".log")) continue;
      const fullPath = NodePath.join(logsDir, entry.name);
      if (NodeFS.statSync(fullPath).mtimeMs < cutoffMs) {
        NodeFS.rmSync(fullPath, { force: true });
      }
    }
  } catch {}

  const maboxCacheDir = NodePath.join(ciHome, "cache", "mabox");
  try {
    const shaDirs = NodeFS.readdirSync(maboxCacheDir, { withFileTypes: true })
      .filter((entry) => entry.isDirectory())
      .map((entry) => {
        const fullPath = NodePath.join(maboxCacheDir, entry.name);
        return { fullPath, mtimeMs: NodeFS.statSync(fullPath).mtimeMs };
      })
      .toSorted((left, right) => right.mtimeMs - left.mtimeMs);
    for (const stale of shaDirs.slice(2)) {
      NodeFS.rmSync(stale.fullPath, { recursive: true, force: true });
    }
  } catch {}

  const ghDiagDir = NodePath.join(ciHome, "gh-runner", "_diag");
  const diagCutoffMs = Date.now() - 3 * 24 * 60 * 60 * 1000;
  try {
    for (const entry of NodeFS.readdirSync(ghDiagDir, { withFileTypes: true })) {
      if (!entry.isFile() || !entry.name.endsWith(".log")) continue;
      const fullPath = NodePath.join(ghDiagDir, entry.name);
      if (NodeFS.statSync(fullPath).mtimeMs < diagCutoffMs) {
        NodeFS.rmSync(fullPath, { force: true });
      }
    }
  } catch {}
}

function killJobProcessTree(child: NodeChildProcess.ChildProcess, signal: NodeJS.Signals): void {
  const pid = child.pid;
  if (typeof pid === "number" && pid > 0) {
    try {
      process.kill(-pid, signal);
      return;
    } catch {}
  }
  child.kill(signal);
}

function detectDeveloperDir(): string | null {
  if (process.env.DEVELOPER_DIR?.trim() && NodeFS.existsSync(process.env.DEVELOPER_DIR.trim())) {
    return process.env.DEVELOPER_DIR.trim();
  }
  for (const candidate of [
    "/Applications/Xcode.app/Contents/Developer",
    "/Volumes/Media/Applications/Xcode.app/Contents/Developer",
  ]) {
    if (NodeFS.existsSync(candidate)) {
      return candidate;
    }
  }
  return null;
}

function detectHostPlatform(): string {
  // oxlint-disable-next-line t3code/no-global-process-runtime -- standalone non-Effect CI worker probes host OS directly
  return NodeOS.platform();
}

function detectHostArch(): string {
  // oxlint-disable-next-line t3code/no-global-process-runtime -- standalone non-Effect CI worker probes host arch directly
  return NodeOS.arch();
}

function detectCapabilities(): string[] {
  const caps = new Set<string>(["any"]);
  const hasNode = commandWorks("node", ["--version"]);
  const hasPnpm = commandWorks("pnpm", ["--version"]);
  const hasCargo = commandWorks("cargo", ["--version"]);
  const platform = detectHostPlatform();
  if (hasNode && hasPnpm) caps.add("web");
  if (hasCargo) caps.add("rust");
  if (platform === "darwin" && hasNode && hasPnpm && hasCargo) {
    caps.add("macos-dmg");
  }
  const devDir = detectDeveloperDir();
  if (
    platform === "darwin" &&
    commandWorks("xcodebuild", ["-version"], devDir ? { DEVELOPER_DIR: devDir } : undefined)
  ) {
    caps.add("ios-xcode");
  }
  if (commandWorks("mabox", ["--version"])) {
    caps.add("mabox-sandbox");
  }
  return [...caps];
}

function ensureCiLayout(ciHome: string) {
  const dirs = {
    root: ciHome,
    workspaces: NodePath.join(ciHome, "workspaces"),
    cargoTarget: NodePath.join(ciHome, "cache", "cargo-target"),
    pnpmStore: NodePath.join(ciHome, "cache", "pnpm-store"),
    iosCache: NodePath.join(ciHome, "cache", "ios"),
    artifacts: NodePath.join(ciHome, "artifacts"),
    logs: NodePath.join(ciHome, "logs"),
  };
  for (const dir of Object.values(dirs)) {
    NodeFS.mkdirSync(dir, { recursive: true });
  }
  return dirs;
}

function buildRecipeScript(input: {
  readonly pipeline: string;
  readonly repo: string;
  readonly ref: string;
  readonly command: string | null;
  readonly dirs: ReturnType<typeof ensureCiLayout>;
}): string {
  const repoSlug = input.repo.replaceAll(/[^a-zA-Z0-9._-]/g, "_");
  const wsDir = NodePath.join(input.dirs.workspaces, repoSlug);
  const localBackchatMirror = NodePath.join(NodeOS.homedir(), ".t3", "projects", "t3code-mabox");
  const localMaboxMirror = NodePath.join(NodeOS.homedir(), ".t3", "projects", "mabox");
  const q = (s: string) => `'${s.replaceAll("'", "'\\''")}'`;

  const syncRepo = (repoName: string, targetDir: string, ref: string, referenceMirror?: string) => `
if [ ! -d ${q(NodePath.join(targetDir, ".git"))} ]; then
  echo "[mabox-ci] Cloning ${repoName} into ${targetDir}..."
  gh repo clone ${q(repoName)} ${q(targetDir)} -- ${referenceMirror && NodeFS.existsSync(referenceMirror) ? `--reference-if-able ${q(referenceMirror)}` : ""}
fi
cd ${q(targetDir)}
git fetch origin ${q(ref)} --depth 1 2>/dev/null || git fetch origin --prune
git checkout -f FETCH_HEAD 2>/dev/null || git checkout -f ${q(ref)}
git clean -fd -e apps/mobile/ios -e node_modules -e target || true
if [ "$(uname -s)" = "Darwin" ]; then xattr -dr com.apple.quarantine ${q(targetDir)} 2>/dev/null || true; fi
echo "[mabox-ci] Checked out $(git rev-parse --short HEAD)"
`;

  if (input.pipeline === "custom" && input.command) {
    return `set -euo pipefail
${syncRepo(input.repo, wsDir, input.ref, input.repo.includes("mabox") ? localMaboxMirror : localBackchatMirror)}
${input.command}
`;
  }

  if (input.pipeline === "backchat-check") {
    return `set -euo pipefail
${syncRepo(input.repo, wsDir, input.ref, localBackchatMirror)}
pnpm install --frozen-lockfile --store-dir ${q(input.dirs.pnpmStore)}
export PATH="${wsDir}/node_modules/.bin:$PATH"
vp lint apps/server/src/migration apps/web/src/components/settings/T3MigrationSettings.tsx apps/mobile/src/features/settings/T3MigrationSection.tsx
(cd apps/server && vp test run src/migration/T3CodeMigration.test.ts src/tunnel/BackchatTunnelClient.test.ts)
(cd packages/mabox-ios-ci && vp test run)
`;
  }

  if (input.pipeline === "mabox-rust-check") {
    const maboxWs = NodePath.join(input.dirs.workspaces, "openma-ai_mabox");
    const targetRepo = input.repo === "openma-ai/backchat" ? "openma-ai/mabox" : input.repo;
    const targetRef = input.ref === "feat/backchat-v2" ? "main" : input.ref;
    return `set -euo pipefail
${syncRepo(targetRepo, maboxWs, targetRef, localMaboxMirror)}
export CARGO_TARGET_DIR=${q(input.dirs.cargoTarget)}
cargo test --workspace --locked
`;
  }

  if (input.pipeline === "backchat-macos-dmg") {
    const maboxWs = NodePath.join(input.dirs.workspaces, "openma-ai_mabox");
    return `set -euo pipefail
${syncRepo(input.repo, wsDir, input.ref, localBackchatMirror)}
${syncRepo("openma-ai/mabox", maboxWs, "main", localMaboxMirror)}
export CARGO_TARGET_DIR=${q(input.dirs.cargoTarget)}
echo "[mabox-ci] Building bundled Mabox binary (warm Cargo cache on external SSD)..."
(cd ${q(maboxWs)} && cargo build --release --locked -p mabox-cli)
cd ${q(wsDir)}
pnpm install --frozen-lockfile --store-dir ${q(input.dirs.pnpmStore)}
export PATH="${wsDir}/node_modules/.bin:$PATH"
export MABOX_BIN_PATH="${input.dirs.cargoTarget}/release/mabox"
echo "[mabox-ci] Building Backchat server, web, and desktop bundle..."
vp run --filter @t3tools/contracts build 2>/dev/null || true
(cd apps/desktop && pnpm run build)
echo "[mabox-ci] Desktop build artifacts ready under ${wsDir}/apps/desktop/dist-electron"
`;
  }

  if (input.pipeline === "backchat-ios-testflight") {
    return `set -euo pipefail
${syncRepo(input.repo, wsDir, input.ref, localBackchatMirror)}
pnpm install --frozen-lockfile --store-dir ${q(input.dirs.pnpmStore)}
export MABOX_IOS_CACHE_DIR=${q(input.dirs.iosCache)}
node packages/mabox-ios-ci/src/cli.ts doctor --runner local-macos --spec apps/mobile/ios-ci.json
node packages/mabox-ios-ci/src/cli.ts build \\
  --spec apps/mobile/ios-ci.json \\
  --runner local-macos \\
  --distribution testflight \\
  --output-dir ${q(NodePath.join(input.dirs.artifacts, "ios"))}
`;
  }

  return `set -euo pipefail
echo "[mabox-ci] Unknown pipeline: ${input.pipeline}"
exit 2
`;
}

async function runWorker(flags: Record<string, string | boolean>): Promise<void> {
  const controlUrl = String(
    flags.control ?? process.env.MABOX_CI_URL ?? DEFAULT_CONTROL_URL,
  ).replace(/\/+$/, "");
  const ciHome =
    typeof flags.home === "string" ? NodePath.resolve(flags.home) : resolveDefaultCiHome();
  const token = typeof flags.token === "string" ? flags.token : readTokenFromEnvOrFile();
  if (!token) {
    console.error(
      "Missing worker token. Set MABOX_CI_TOKEN or save it to ~/.mabox/ci-worker-token.",
    );
    process.exit(1);
  }

  const dirs = ensureCiLayout(ciHome);
  runPostJobGc(ciHome);
  const hostname = NodeOS.hostname();
  const workerId =
    typeof flags.name === "string" && flags.name.trim()
      ? flags.name.trim()
      : `${hostname.toLowerCase().replaceAll(/[^a-z0-9-]/g, "-")}-${detectHostArch()}`;
  const capabilities = detectCapabilities();
  const devDir = detectDeveloperDir();

  console.log(`[mabox-ci] Starting worker ${workerId}`);
  console.log(`[mabox-ci] Control plane: ${controlUrl}`);
  console.log(`[mabox-ci] CI Home (SSD): ${ciHome} (${detectFreeDiskGb(ciHome)} GB free)`);
  console.log(`[mabox-ci] Capabilities:  ${capabilities.join(", ")}`);

  let activeJob: {
    readonly id: string;
    readonly child: NodeChildProcess.ChildProcess;
    cancelled: boolean;
  } | null = null;
  let backoffMs = 1_000;

  const connect = () => {
    const wsUrl = `${controlUrl.replace(/^http/, "ws")}/v1/worker/connect`;
    // Node 24 undici WebSocket supports custom headers via the 2nd options argument.
    const ws = new (WebSocket as unknown as new (
      url: string,
      opts?: { headers?: Record<string, string> },
    ) => WebSocket)(wsUrl, {
      headers: { authorization: `Bearer ${token}` },
    });

    let heartbeatTimer: ReturnType<typeof setInterval> | null = null;

    const sendJson = (payload: unknown) => {
      if (ws.readyState === WebSocket.OPEN) {
        ws.send(JSON.stringify(payload));
      }
    };

    ws.addEventListener("open", () => {
      backoffMs = 1_000;
      console.log(`[mabox-ci] Connected to ${controlUrl}`);
      sendJson({
        type: "hello",
        workerId,
        hostname,
        os: detectHostPlatform(),
        arch: detectHostArch(),
        cpuCores: NodeOS.cpus().length,
        diskFreeGb: detectFreeDiskGb(ciHome),
        ciHome,
        capabilities: detectCapabilities(),
      });
      heartbeatTimer = setInterval(() => {
        const syspolicyd = probeSyspolicydHealth();
        if (syspolicyd?.wedged) {
          console.error(
            `[mabox-ci] WARNING: macOS syspolicyd (pid=${syspolicyd.pid}) looks wedged (${syspolicyd.cpuPercent}% CPU, ${syspolicyd.rssMb} MB RAM).`,
          );
        }
        sendJson({
          type: "heartbeat",
          diskFreeGb: detectFreeDiskGb(ciHome),
          ...(syspolicyd ? { syspolicyd } : {}),
        });
      }, 20_000);
    });

    ws.addEventListener("message", (event) => {
      if (typeof event.data !== "string") return;
      let msg: Record<string, unknown>;
      try {
        msg = JSON.parse(event.data) as Record<string, unknown>;
      } catch {
        return;
      }
      if (msg.type === "cancel" && activeJob && msg.jobId === activeJob.id) {
        activeJob.cancelled = true;
        console.log(`[mabox-ci] Cancelling job ${activeJob.id}`);
        killJobProcessTree(activeJob.child, "SIGTERM");
        setTimeout(() => {
          if (activeJob && activeJob.id === msg.jobId) {
            killJobProcessTree(activeJob.child, "SIGKILL");
          }
        }, 5_000).unref();
        return;
      }

      if (msg.type === "dispatch" && typeof msg.job === "object" && msg.job !== null) {
        const job = msg.job as {
          id: string;
          pipeline: string;
          repo: string;
          ref: string;
          command: string | null;
        };
        if (activeJob) {
          sendJson({ type: "complete", jobId: job.id, exitCode: 1, summary: "worker busy" });
          return;
        }
        const syspolicyd = probeSyspolicydHealth();
        if (syspolicyd?.wedged) {
          const reason = `host syspolicyd wedged (pid=${syspolicyd.pid}, ${syspolicyd.cpuPercent}% CPU, ${syspolicyd.rssMb} MB RAM)`;
          console.error(`[mabox-ci] Refusing job ${job.id}: ${reason}`);
          sendJson({ type: "complete", jobId: job.id, exitCode: 1, summary: reason });
          return;
        }
        console.log(`[mabox-ci] Running ${job.id} (${job.pipeline} @ ${job.ref})`);
        const script = buildRecipeScript({
          pipeline: job.pipeline,
          repo: job.repo,
          ref: job.ref,
          command: job.command,
          dirs,
        });
        const extraPath = [
          NodePath.join(NodeOS.homedir(), ".local", "bin"),
          NodePath.join(NodeOS.homedir(), ".cargo", "bin"),
          NodePath.join(NodeOS.homedir(), ".local", "share", "pi-bot", "node", "bin"),
          "/opt/homebrew/bin",
          process.env.PATH ?? "",
        ]
          .filter(Boolean)
          .join(":");

        const child = NodeChildProcess.spawn("/bin/bash", ["-lc", script], {
          cwd: dirs.root,
          detached: true,
          env: {
            ...process.env,
            ...loadWorkerEnvFile(),
            PATH: extraPath,
            MABOX_CI_HOME: ciHome,
            CARGO_TARGET_DIR: dirs.cargoTarget,
            MABOX_IOS_CACHE_DIR: dirs.iosCache,
            ...(devDir ? { DEVELOPER_DIR: devDir } : {}),
          },
        });

        activeJob = { id: job.id, child, cancelled: false };
        const logFile = NodePath.join(dirs.logs, `${job.id}.log`);
        const logStream = NodeFS.createWriteStream(logFile, { flags: "a" });

        const forwardChunk = (buf: Buffer) => {
          const text = buf.toString("utf8");
          logStream.write(text);
          sendJson({ type: "log", jobId: job.id, chunk: text });
        };
        child.stdout.on("data", forwardChunk);
        child.stderr.on("data", forwardChunk);

        child.on("close", (code: number | null) => {
          const cancelled = activeJob?.cancelled === true;
          activeJob = null;
          logStream.end();
          runPostJobGc(ciHome);
          const exitCode = typeof code === "number" ? code : 1;
          console.log(`[mabox-ci] Finished ${job.id} (exit=${exitCode}, cancelled=${cancelled})`);
          sendJson({
            type: "complete",
            jobId: job.id,
            exitCode,
            cancelled,
            summary: cancelled ? "cancelled" : exitCode === 0 ? "ok" : `exit ${exitCode}`,
          });
        });
      }
    });

    ws.addEventListener("close", () => {
      if (heartbeatTimer) clearInterval(heartbeatTimer);
      console.log(`[mabox-ci] Disconnected. Reconnecting in ${backoffMs}ms...`);
      setTimeout(connect, backoffMs);
      backoffMs = Math.min(backoffMs * 2, 15_000);
    });

    ws.addEventListener("error", (err) => {
      console.error(
        "[mabox-ci] WebSocket error:",
        (err as { message?: string }).message ?? "connection failed",
      );
    });
  };

  connect();
}

async function apiFetch<T>(
  controlUrl: string,
  token: string,
  path: string,
  init: RequestInit = {},
): Promise<T> {
  const res = await fetch(`${controlUrl}${path}`, {
    ...init,
    headers: {
      accept: "application/json",
      authorization: `Bearer ${token}`,
      ...(init.body ? { "content-type": "application/json" } : {}),
      ...(init.headers as Record<string, string> | undefined),
    },
  });
  const data = (await res.json().catch(() => ({}))) as T & { error?: string };
  if (!res.ok) {
    throw new Error(`HTTP ${res.status}: ${data.error ?? "request failed"}`);
  }
  return data;
}

async function runTrigger(
  positionals: readonly string[],
  flags: Record<string, string | boolean>,
): Promise<void> {
  const pipeline = positionals[0] ?? "backchat-check";
  const controlUrl = String(
    flags.control ?? process.env.MABOX_CI_URL ?? DEFAULT_CONTROL_URL,
  ).replace(/\/+$/, "");
  const token = typeof flags.token === "string" ? flags.token : readTokenFromEnvOrFile();
  if (!token) {
    console.error("Missing API token. Set MABOX_CI_TOKEN or save it to ~/.mabox/ci-worker-token.");
    process.exit(1);
  }
  const repo = typeof flags.repo === "string" ? flags.repo : "openma-ai/backchat";
  const ref = typeof flags.ref === "string" ? flags.ref : "feat/backchat-v2";
  const command = typeof flags.command === "string" ? flags.command : undefined;
  const watch = flags.watch === true;

  const { job } = await apiFetch<{ job: { id: string; status: string; pipeline: string } }>(
    controlUrl,
    token,
    "/v1/jobs",
    {
      method: "POST",
      body: JSON.stringify({ pipeline, repo, ref, ...(command ? { command } : {}) }),
    },
  );
  console.log(`Triggered ${job.id} (${job.pipeline}) -> ${job.status}`);
  console.log(`Dashboard: ${controlUrl}/`);

  if (!watch) return;

  let printedLen = 0;
  while (true) {
    await new Promise((r) => setTimeout(r, 1500));
    const data = await apiFetch<{ id: string; status: string; logs: string }>(
      controlUrl,
      token,
      `/v1/jobs/${encodeURIComponent(job.id)}/logs`,
    );
    if (data.logs.length > printedLen) {
      process.stdout.write(data.logs.slice(printedLen));
      printedLen = data.logs.length;
    }
    if (data.status === "succeeded" || data.status === "failed" || data.status === "cancelled") {
      console.log(`\nJob ${job.id} finished: ${data.status}`);
      process.exit(data.status === "succeeded" ? 0 : 1);
    }
  }
}

async function runStatus(flags: Record<string, string | boolean>): Promise<void> {
  const controlUrl = String(
    flags.control ?? process.env.MABOX_CI_URL ?? DEFAULT_CONTROL_URL,
  ).replace(/\/+$/, "");
  const token = typeof flags.token === "string" ? flags.token : readTokenFromEnvOrFile();
  if (!token) {
    console.error("Missing API token.");
    process.exit(1);
  }
  const [{ workers }, { jobs }] = await Promise.all([
    apiFetch<{
      workers: Array<{
        workerId: string;
        hostname: string;
        online: boolean;
        cpuCores: number;
        diskFreeGb: number;
        ciHome: string;
        capabilities: string[];
      }>;
    }>(controlUrl, token, "/v1/workers"),
    apiFetch<{
      jobs: Array<{
        id: string;
        pipeline: string;
        ref: string;
        status: string;
        workerId: string | null;
      }>;
    }>(controlUrl, token, "/v1/jobs"),
  ]);
  console.log("=== Workers ===");
  for (const w of workers) {
    console.log(
      `${w.online ? "ONLINE " : "OFFLINE"} ${w.workerId} (${w.cpuCores}c, ${w.diskFreeGb}GB free @ ${w.ciHome}) [${w.capabilities.join(",")}]`,
    );
  }
  console.log("=== Recent Jobs ===");
  for (const j of jobs.slice(0, 10)) {
    console.log(
      `${j.id}  ${j.status.padEnd(9)}  ${j.pipeline.padEnd(24)}  ${j.ref}  (${j.workerId ?? "-"})`,
    );
  }
}

async function main(): Promise<void> {
  const [subcommand, ...rest] = process.argv.slice(2);
  const { positionals, flags } = parseFlags(rest);
  if (subcommand === "worker") {
    await runWorker(flags);
    return;
  }
  if (subcommand === "trigger") {
    await runTrigger(positionals, flags);
    return;
  }
  if (subcommand === "status") {
    await runStatus(flags);
    return;
  }
  console.log(`Usage:
  mabox-ci worker  [--control https://ci.openma.ai] [--home /Volumes/Media/mabox-ci] [--name <id>]
  mabox-ci trigger <pipeline> [--ref feat/backchat-v2] [--repo openma-ai/backchat] [--watch]
  mabox-ci status  [--control https://ci.openma.ai]

Pipelines:
  backchat-check            Warm lint + unit tests
  backchat-macos-dmg        Warm Mabox Cargo + Backchat arm64 desktop build
  backchat-ios-testflight   Warm native-fingerprint iOS archive + TestFlight upload
  mabox-rust-check          Warm Mabox workspace cargo test
  custom --command "..."    Run custom command in warm workspace`);
}

main().catch((err) => {
  console.error(err instanceof Error ? err.message : String(err));
  process.exit(1);
});
