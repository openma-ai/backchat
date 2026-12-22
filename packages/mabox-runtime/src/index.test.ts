// oxlint-disable effecttsgo/node-builtin-import -- unit test creates temp directories, mock CLI script, bundled tarballs, and loopback health server.
import * as NodeChildProcess from "node:child_process";
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodeHttp from "node:http";
import * as NodeNet from "node:net";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { it as effectIt } from "@effect/vitest";
import { afterEach, describe, expect, it } from "vite-plus/test";

import {
  DEFAULT_MABOX_GUEST_MCP_BRIDGE_PATH,
  DEFAULT_MABOX_GUEST_MOUNT_PATH,
  MABOX_ANCHOR_FILENAME,
  MaboxRuntime,
  MaboxRuntimeConfig,
  buildGuestAgentInvocation,
  detectDefaultMaboxBaseExcludes,
  detectMaboxGuestAgent,
  driverKindToMaboxGuestAgentKind,
  ensureMaboxGuestMcpBridge,
  findMaboxAnchorSync,
  formatMaboxAgentInstructions,
  formatMaboxNativeVmInstructions,
  invalidateMaboxAnchorCache,
  isInVmMaboxDriverKind,
  isMaboxWorkspaceSync,
  isRecoverableAppleVzDaemonError,
  layer as maboxRuntimeLayer,
  listMaboxGuestAgentStatuses,
  managedDaemonMatchesSession,
  resolveCurrentMacosSecuritySessionId,
  resolveGuestPath,
  resolveBundledMaboxArtifactsPath,
  resolveMaboxAnchorDir,
  resolveMaboxBinaryPath,
  resolveMaboxGuestAgentForDriver,
  resolveMaboxVzHelperPath,
  rewriteJsonLineGuestToHost,
  rewriteJsonLineHostToGuest,
  sanitizeMaboxWorktreeName,
  selectPrebuiltGuestArtifactUrl,
  translateGitArgsForGuest,
  translateGitOutputForHost,
  workspaceConfigDefinesBaseExclude,
  writeMaboxAnchorSync,
  type MaboxWorkspaceAnchor,
} from "./index.ts";

const tempDirs: string[] = [];

function makeTempDir(prefix: string): string {
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), prefix));
  tempDirs.push(dir);
  return dir;
}

function allocateFreePort(): Promise<number> {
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

afterEach(() => {
  invalidateMaboxAnchorCache();
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop();
    if (dir) NodeFS.rmSync(dir, { recursive: true, force: true });
  }
});

describe("mabox anchor and path translation", () => {
  it("sanitizes arbitrary branch names into valid mabox worktree names", () => {
    expect(sanitizeMaboxWorktreeName("feat/My Feature #42")).toBe("feat-my-feature-42");
    expect(sanitizeMaboxWorktreeName("---___---")).toBe("wt");
    expect(sanitizeMaboxWorktreeName("_leading")).toBe("leading");
    expect(sanitizeMaboxWorktreeName("a".repeat(80)).length).toBeLessThanOrEqual(63);
  });

  it("writes, discovers, and invalidates workspace anchor metadata", () => {
    const baseDir = makeTempDir("mabox-base-");
    const repoRoot = makeTempDir("mabox-repo-");
    const anchorDir = resolveMaboxAnchorDir({
      baseDir,
      repoRoot,
      worktreeName: "feat-alpha",
    });

    const anchor = writeMaboxAnchorSync({
      version: 1,
      anchorDir,
      repoRoot,
      worktreeName: "feat-alpha",
      branch: "t3/feat-alpha",
      baseRef: "main",
      mountPath: DEFAULT_MABOX_GUEST_MOUNT_PATH,
      createdAt: "2026-12-03T00:00:00.000Z",
    });

    expect(NodeFS.existsSync(NodePath.join(anchorDir, MABOX_ANCHOR_FILENAME))).toBe(true);
    expect(isMaboxWorkspaceSync(anchorDir)).toBe(true);
    expect(findMaboxAnchorSync(NodePath.join(anchorDir, "nested", "subdir"))?.worktreeName).toBe(
      "feat-alpha",
    );
    expect(isMaboxWorkspaceSync(repoRoot)).toBe(false);
    expect(formatMaboxAgentInstructions(anchor)).toContain("mabox_exec");
    expect(formatMaboxAgentInstructions(anchor)).toContain("feat-alpha");
  });

  it("maps relative and anchor-prefixed paths safely while rejecting escapes", () => {
    const anchor: MaboxWorkspaceAnchor = {
      version: 1,
      anchorDir: "/tmp/t3-mabox/mabox-workspaces/demo/wt-1",
      repoRoot: "/tmp/demo",
      worktreeName: "wt-1",
      branch: "t3/wt-1",
      baseRef: "main",
      mountPath: "/repo",
      createdAt: "2026-12-03T00:00:00.000Z",
    };

    expect(resolveGuestPath(anchor, "src/index.ts")).toEqual({
      relativePath: "src/index.ts",
      guestPath: "/repo/src/index.ts",
    });
    expect(resolveGuestPath(anchor, `${anchor.anchorDir}/src/app.ts`)).toEqual({
      relativePath: "src/app.ts",
      guestPath: "/repo/src/app.ts",
    });
    expect(resolveGuestPath(anchor, "/repo/README.md")).toEqual({
      relativePath: "README.md",
      guestPath: "/repo/README.md",
    });
    expect(resolveGuestPath(anchor, "../secret.txt")).toBeNull();
    expect(resolveGuestPath(anchor, "/etc/passwd")).toBeNull();
  });

  it("translates git arguments and git stdout between host anchor and guest /repo", () => {
    const anchor: MaboxWorkspaceAnchor = {
      version: 1,
      anchorDir: "/Users/test/.t3-mabox/mabox-workspaces/app-12345678/wt-1",
      repoRoot: "/Users/test/app",
      worktreeName: "wt-1",
      branch: "t3/wt-1",
      baseRef: "main",
      mountPath: "/repo",
      createdAt: "2026-12-03T00:00:00.000Z",
    };

    expect(
      translateGitArgsForGuest(anchor, [
        "-C",
        anchor.anchorDir,
        "status",
        `${anchor.anchorDir}/src/main.ts`,
      ]),
    ).toEqual(["-C", "/repo", "status", "/repo/src/main.ts"]);

    expect(translateGitOutputForHost(anchor, "/repo\n/repo/.git\n/repo-other\n")).toBe(
      `${anchor.anchorDir}\n${anchor.anchorDir}/.git\n/repo-other\n`,
    );
  });

  it("detects supported in-VM guest agents and builds Linux invocations + JSON-line translations", () => {
    expect(
      detectMaboxGuestAgent("/Users/botty/.t3/antigravity", ["acp", "--gemini-dir", "/tmp"]),
    ).toBe("antigravity");
    expect(detectMaboxGuestAgent("/Users/botty/.t3/antigravity", ["acp", "--login"])).toBeNull();
    expect(detectMaboxGuestAgent("pi", ["--mode", "rpc"])).toBe("pi");
    expect(
      detectMaboxGuestAgent("/usr/local/bin/node", [
        "/tmp/pi-coding-agent/dist/bundle/cli.js",
        "--mode",
        "rpc",
      ]),
    ).toBe("pi");
    expect(
      detectMaboxGuestAgent("/Users/botty/.local/bin/droid", [
        "exec",
        "--output-format",
        "acp-daemon",
      ]),
    ).toBe("droid");
    expect(detectMaboxGuestAgent("claude", ["--print"])).toBeNull();
    expect(detectMaboxGuestAgent("/usr/local/bin/claude", ["--output-format", "stream-json"])).toBe(
      "claude",
    );
    expect(detectMaboxGuestAgent("/opt/homebrew/bin/codex", ["app-server"])).toBe("codex");
    expect(detectMaboxGuestAgent("/opt/homebrew/bin/codex", ["--version"])).toBeNull();

    expect(driverKindToMaboxGuestAgentKind("antigravity")).toBe("antigravity");
    expect(driverKindToMaboxGuestAgentKind("pi")).toBe("pi");
    expect(driverKindToMaboxGuestAgentKind("acpRegistry")).toBe("droid");
    expect(driverKindToMaboxGuestAgentKind("claudeAgent")).toBe("claude");
    expect(driverKindToMaboxGuestAgentKind("codex")).toBe("codex");
    expect(driverKindToMaboxGuestAgentKind("unknown")).toBeNull();
    expect(isInVmMaboxDriverKind("claudeAgent")).toBe(true);
    expect(isInVmMaboxDriverKind("codex")).toBe(true);
    expect(isInVmMaboxDriverKind("cursor")).toBe(false);

    const anchor: MaboxWorkspaceAnchor = {
      version: 1,
      anchorDir: "/Users/test/.t3-mabox/mabox-workspaces/app-12345678/wt-1",
      repoRoot: "/Users/test/app",
      worktreeName: "wt-1",
      branch: "t3/wt-1",
      baseRef: "main",
      mountPath: "/repo",
      mounts: [
        {
          hostPath: "/Users/test/.t3-mabox/guest-agents",
          guestPath: "/opt/t3-agents",
          readOnly: true,
        },
        { hostPath: "/Users/test/.t3/userdata", guestPath: "/mnt/t3-state", readOnly: false },
      ],
      createdAt: "2026-12-03T00:00:00.000Z",
    };

    expect(formatMaboxNativeVmInstructions(anchor)).toContain("Native In-VM Execution");

    const agyInv = buildGuestAgentInvocation({
      anchor,
      kind: "antigravity",
      args: ["acp", "--gemini-dir", "/Users/test/.t3/userdata/providers/antigravity/abc"],
      cwd: anchor.anchorDir,
      env: {
        DYLD_LIBRARY_PATH: "/bad",
        ELECTRON_RUN_AS_NODE: "1",
        CUSTOM_PATH: `${anchor.anchorDir}/src`,
      },
    });
    expect(agyInv.program).toBe("/opt/t3-agents/antigravity/antigravity");
    expect(agyInv.args).toEqual(["acp", "--gemini-dir", "/mnt/t3-state/providers/antigravity/abc"]);
    expect(agyInv.cwd).toBe("/repo");
    expect(agyInv.env.HTTP_PROXY).toBe("http://127.0.0.1:8118");
    expect(agyInv.env.NODE_USE_ENV_PROXY).toBe("1");
    expect(agyInv.env.CUSTOM_PATH).toBe("/repo/src");
    expect(agyInv.env.DYLD_LIBRARY_PATH).toBeUndefined();
    expect(agyInv.env.ELECTRON_RUN_AS_NODE).toBeUndefined();

    const piInv = buildGuestAgentInvocation({
      anchor,
      kind: "pi",
      args: [
        "/opt/host/pi-coding-agent/cli.js",
        "--mode",
        "rpc",
        "--extension",
        "/Users/test/.t3/userdata/pi-ext.mjs",
      ],
      cwd: anchor.anchorDir,
    });
    expect(piInv.program).toBe("/usr/bin/node");
    expect(piInv.args[0]).toBe(
      "/opt/t3-agents/pi/node_modules/@earendil-works/pi-coding-agent/dist/bundle/cli.js",
    );
    expect(piInv.args.slice(1)).toEqual([
      "--mode",
      "rpc",
      "--extension",
      "/mnt/t3-state/pi-ext.mjs",
    ]);

    const droidInv = buildGuestAgentInvocation({
      anchor,
      kind: "droid",
      args: ["exec", "--output-format", "acp-daemon"],
      cwd: anchor.anchorDir,
    });
    expect(droidInv.program).toBe("/opt/t3-agents/glibc/lib/ld-linux-aarch64.so.1");
    expect(droidInv.args).toEqual([
      "--library-path",
      "/opt/t3-agents/glibc/lib",
      "/opt/t3-agents/droid/droid",
      "exec",
      "--output-format",
      "acp-daemon",
    ]);

    const claudeInv = buildGuestAgentInvocation({
      anchor,
      kind: "claude",
      args: ["--output-format", "stream-json", "--input-format", "stream-json"],
      cwd: anchor.anchorDir,
    });
    expect(claudeInv.program).toBe("/opt/t3-agents/claude/claude");
    expect(claudeInv.args).toEqual([
      "--output-format",
      "stream-json",
      "--input-format",
      "stream-json",
    ]);
    expect(claudeInv.env.CLAUDE_CONFIG_DIR).toBe("/root/.claude");
    expect(claudeInv.env.DISABLE_AUTOUPDATER).toBe("1");

    const codexInv = buildGuestAgentInvocation({
      anchor,
      kind: "codex",
      args: ["app-server"],
      cwd: anchor.anchorDir,
    });
    expect(codexInv.program).toBe("/opt/t3-agents/codex/codex");
    expect(codexInv.args).toEqual(["app-server"]);
    expect(codexInv.env.CODEX_HOME).toBe("/root/.codex");

    const initLine = JSON.stringify({
      jsonrpc: "2.0",
      id: 1,
      method: "initialize",
      params: { clientCapabilities: { fs: { readTextFile: true, writeTextFile: false } } },
    });
    const rewrittenInit = JSON.parse(rewriteJsonLineHostToGuest(anchor, initLine)) as {
      params: { clientCapabilities: { fs: { readTextFile: boolean } } };
    };
    expect(rewrittenInit.params.clientCapabilities.fs.readTextFile).toBe(false);

    const sessionNewLine = JSON.stringify({
      jsonrpc: "2.0",
      id: 2,
      method: "session/new",
      params: {
        cwd: anchor.anchorDir,
        mcpServers: [
          {
            name: "t3-code",
            command: "/Applications/T3 Code.app/Contents/MacOS/Electron",
            args: ["/app/dist/index.mjs", "acp-mcp-bridge"],
            env: [
              { name: "ELECTRON_RUN_AS_NODE", value: "1" },
              { name: "T3_ACP_MCP_ENDPOINT", value: "http://127.0.0.1:5000/mcp" },
              { name: "T3_ACP_MCP_AUTHORIZATION", value: "Bearer tok" },
            ],
          },
        ],
      },
    });
    const rewrittenSession = JSON.parse(rewriteJsonLineHostToGuest(anchor, sessionNewLine)) as {
      params: {
        cwd: string;
        mcpServers: Array<{
          command: string;
          args: string[];
          env: Array<{ name: string; value: string }>;
        }>;
      };
    };
    expect(rewrittenSession.params.cwd).toBe("/repo");
    expect(rewrittenSession.params.mcpServers[0]?.command).toBe("/usr/bin/node");
    expect(rewrittenSession.params.mcpServers[0]?.args).toEqual([
      DEFAULT_MABOX_GUEST_MCP_BRIDGE_PATH,
    ]);
    expect(
      rewrittenSession.params.mcpServers[0]?.env.some(
        (entry) => entry.name === "NODE_USE_ENV_PROXY" && entry.value === "1",
      ),
    ).toBe(true);
    expect(
      rewrittenSession.params.mcpServers[0]?.env.some(
        (entry) => entry.name === "ELECTRON_RUN_AS_NODE",
      ),
    ).toBe(false);

    const guestOut = JSON.stringify({
      jsonrpc: "2.0",
      method: "session/update",
      params: {
        path: "/repo/src/app.ts",
        state: "/mnt/t3-state/x.json",
        bin: "/opt/t3-agents/droid/droid",
      },
    });
    const hostOut = JSON.parse(rewriteJsonLineGuestToHost(anchor, guestOut)) as {
      params: { path: string; state: string; bin: string };
    };
    expect(hostOut.params.path).toBe(`${anchor.anchorDir}/src/app.ts`);
    expect(hostOut.params.state).toBe("/Users/test/.t3/userdata/x.json");
    expect(hostOut.params.bin).toBe("/opt/t3-agents/droid/droid");

    const tempAgentsDir = makeTempDir("mabox-agents-");
    const bridgeFile = ensureMaboxGuestMcpBridge(tempAgentsDir);
    expect(NodeFS.existsSync(bridgeFile)).toBe(true);

    const statuses = listMaboxGuestAgentStatuses(tempAgentsDir);
    expect(statuses.map((entry) => entry.kind)).toEqual([
      "antigravity",
      "pi",
      "droid",
      "claude",
      "codex",
    ]);
    expect(statuses.every((entry) => entry.installed === false)).toBe(true);

    const fakeBundleDir = makeTempDir("mabox-bin-bundle-");
    const fakeMaboxBin = NodePath.join(fakeBundleDir, "mabox");
    const fakeVzHelper = NodePath.join(fakeBundleDir, "mabox-vz-helper");
    NodeFS.writeFileSync(fakeMaboxBin, "");
    expect(resolveMaboxVzHelperPath(fakeMaboxBin)).toBeUndefined();
    NodeFS.writeFileSync(fakeVzHelper, "");
    expect(resolveMaboxVzHelperPath(fakeMaboxBin)).toBe(fakeVzHelper);
  });
});

function readEnvValue(key: string): string | undefined {
  return process.env[key];
}

function setEnvValue(key: string, value: string | undefined): void {
  if (value === undefined) delete process.env[key];
  else process.env[key] = value;
}

function isPidAlive(pid: number | null): boolean {
  if (!pid || pid <= 0) return false;
  try {
    process.kill(pid, 0);
    return true;
  } catch {
    return false;
  }
}

function stopPidQuietly(pid: number | null): void {
  if (!pid || pid <= 0) return;
  try {
    process.kill(pid, "SIGTERM");
  } catch {}
}

function waitForReadyLine(child: NodeChildProcess.ChildProcess) {
  return Effect.callback<void>((resume) => {
    let buffer = "";
    const onData = (chunk: Buffer) => {
      buffer += chunk.toString("utf8");
      if (buffer.includes("READY\n")) {
        cleanup();
        resume(Effect.void);
      }
    };
    const onExit = () => {
      cleanup();
      resume(Effect.void);
    };
    const cleanup = () => {
      child.stdout?.off("data", onData);
      child.off("exit", onExit);
    };
    child.stdout?.on("data", onData);
    child.once("exit", onExit);
    return Effect.sync(cleanup);
  });
}

function waitForChildExit(child: NodeChildProcess.ChildProcess) {
  if (child.exitCode !== null || child.signalCode !== null) {
    return Effect.void;
  }
  return Effect.callback<void>((resume) => {
    const onExit = () => {
      child.off("exit", onExit);
      resume(Effect.void);
    };
    child.once("exit", onExit);
    return Effect.sync(() => {
      child.off("exit", onExit);
    });
  });
}

describe("MaboxRuntime service", () => {
  effectIt.effect(
    "runs status, fork, exec, read/write, diff, step, rollback, publish, and remove against mabox CLI",
    () =>
      Effect.gen(function* () {
        const baseDir = makeTempDir("mabox-rt-base-");
        const repoRoot = makeTempDir("mabox-rt-repo-");
        const guestFsDir = makeTempDir("mabox-rt-guest-");
        const binDir = makeTempDir("mabox-rt-bin-");
        NodeChildProcess.execFileSync("git", ["init", "-b", "main"], { cwd: guestFsDir });
        NodeChildProcess.execFileSync("git", ["config", "user.email", "test@test.com"], {
          cwd: guestFsDir,
        });
        NodeChildProcess.execFileSync("git", ["config", "user.name", "Test"], { cwd: guestFsDir });
        NodeFS.writeFileSync(NodePath.join(guestFsDir, "README.md"), "init\n");
        NodeChildProcess.execFileSync("git", ["add", "."], { cwd: guestFsDir });
        NodeChildProcess.execFileSync("git", ["commit", "-m", "init"], { cwd: guestFsDir });
        NodeFS.mkdirSync(NodePath.join(repoRoot, ".mabox"), { recursive: true });
        NodeFS.writeFileSync(
          NodePath.join(repoRoot, ".mabox", "workspace.toml"),
          "workdir = '/repo'\n",
        );

        const server = yield* Effect.acquireRelease(
          Effect.promise(
            () =>
              new Promise<NodeHttp.Server>((resolve) => {
                const srv = NodeHttp.createServer((req, res) => {
                  if (req.url === "/healthz") {
                    res.writeHead(200, { "content-type": "application/json" });
                    res.end('{"ok":true}');
                    return;
                  }
                  res.writeHead(404);
                  res.end();
                });
                srv.listen(0, "127.0.0.1", () => resolve(srv));
              }),
          ),
          (srv) => Effect.sync(() => srv.close()),
        );
        const address = server.address();
        const port = typeof address === "object" && address ? address.port : 0;
        const endpoint = `http://127.0.0.1:${port}`;

        const fakeBin = NodePath.join(binDir, "mabox");
        NodeFS.writeFileSync(
          fakeBin,
          `#!/usr/bin/env node
const { spawnSync } = require("node:child_process");
const guestRoot = ${JSON.stringify(guestFsDir)};
const args = process.argv.slice(2);
if (args[0] === "doctor") {
  console.log(JSON.stringify({ selected_backend: "vz-darwin" }));
  process.exit(0);
}
if (args[0] === "wt" && args[1] === "fork") {
  console.log(JSON.stringify({
    worktree: { name: args[2], state: "staged", mount_path: "/repo", sandbox_id: "sb-test-1" }
  }));
  process.exit(0);
}
if (args[0] === "wt" && args[1] === "refresh-base") {
  console.log(JSON.stringify({
    backend: "block-ext4",
    checked_out_commit: "abc1234",
    rebuilt: false,
    incremental_updated: false
  }));
  process.exit(0);
}
if (args[0] === "wt" && args[1] === "exec") {
  const sep = args.indexOf("--");
  const cmd = args.slice(sep + 1);
  if (cmd[0] === "/bin/sh" && cmd[1] === "-lc") {
    const rewritten = cmd[2].replaceAll("/repo", guestRoot);
    const out = spawnSync("/bin/sh", ["-lc", rewritten], { cwd: guestRoot, encoding: "utf8" });
    process.stdout.write(out.stdout || "");
    process.stderr.write(out.stderr || "");
    process.exit(out.status ?? 1);
  }
  const out = spawnSync(cmd[0], cmd.slice(1), { cwd: guestRoot, encoding: "utf8" });
  process.stdout.write(out.stdout || "");
  process.stderr.write(out.stderr || "");
  process.exit(out.status ?? 1);
}
if (args[0] === "wt" && args[1] === "diff") {
  console.log(JSON.stringify({
    summary: { files_changed: 1, insertions: 2, deletions: 0, added: ["hello.txt"], modified: [], deleted: [] },
    patch: "diff --git a/hello.txt b/hello.txt\\n+hello"
  }));
  process.exit(0);
}
if (args[0] === "wt" && args[1] === "step") {
  console.log(JSON.stringify({ step_index: 1, commit_sha: "abc1234", message: "checkpoint" }));
  process.exit(0);
}
if (args[0] === "wt" && args[1] === "rollback") {
  console.log(JSON.stringify({ ok: true }));
  process.exit(0);
}
if (args[0] === "wt" && args[1] === "publish") {
  console.log(JSON.stringify({
    mode: "branch",
    branch: { branch: "t3/feat-box", commit_sha: "def5678", summary: { files_changed: 1, insertions: 2, deletions: 0 } }
  }));
  process.exit(0);
}
if (args[0] === "wt" && args[1] === "rm") {
  console.log(JSON.stringify({ removed: [args[2]] }));
  process.exit(0);
}
process.exit(1);
`,
          { mode: 0o755 },
        );

        const testLayer = maboxRuntimeLayer.pipe(
          Layer.provide(
            Layer.succeed(MaboxRuntimeConfig, {
              binaryPath: fakeBin,
              endpoint,
              baseDir,
            }),
          ),
        );

        yield* Effect.gen(function* () {
          const mabox = yield* MaboxRuntime;
          const st = yield* mabox.status();
          expect(st.available).toBe(true);
          expect(st.daemonHealthy).toBe(true);
          expect(st.runtimeBackend).toBe("vz-darwin");

          const forked = yield* mabox.forkWorktree({
            repoRoot,
            baseRef: "main",
            branch: "t3/feat-box",
            worktreeName: "feat-box",
          });
          expect(forked.worktreeName).toBe("feat-box");
          expect(NodeFS.existsSync(forked.worktreePath)).toBe(true);

          yield* mabox.writeFile(forked.anchor, "hello.txt", "hello mabox\n");
          const read = yield* mabox.readFile(forked.anchor, "hello.txt");
          expect(read.exists).toBe(true);
          expect(read.isBinary).toBe(false);
          expect(read.contents).toBe("hello mabox\n");

          const escaped = yield* mabox
            .writeFile(forked.anchor, ".git/config", "bad")
            .pipe(Effect.flip);
          expect(escaped._tag).toBe("MaboxPathEscapeError");

          const diffRes = yield* mabox.diff(forked.anchor);
          expect(diffRes.filesChanged).toBe(1);
          expect(diffRes.added).toEqual(["hello.txt"]);

          const stepRes = yield* mabox.step(forked.anchor, "checkpoint");
          expect(stepRes.stepIndex).toBe(1);
          expect(stepRes.commitSha).toBe("abc1234");

          const rb = yield* mabox.rollback(forked.anchor, 1);
          expect(rb.worktreeName).toBe("feat-box");

          const pub = yield* mabox.publish(forked.anchor, {
            mode: "branch",
            branch: "t3/feat-box",
          });
          expect(pub.branch).toBe("t3/feat-box");
          expect(pub.commitSha).toBe("def5678");

          const shellSpec = mabox.buildShellSpawnSpec(forked.anchor);
          expect(shellSpec.executable).toBe(fakeBin);
          expect(shellSpec.args).toContain("shell");
          expect(shellSpec.args).toContain("feat-box");
          expect(shellSpec.env.MABOX_STATE_DIR).toBe(NodePath.join(baseDir, "state"));

          const pipeSpec = mabox.buildPipeSpawnSpec(forked.anchor, {
            program: "/opt/t3-agents/antigravity/antigravity",
            args: ["acp"],
            cwd: "/repo",
            env: {},
          });
          expect(pipeSpec.env.MABOX_STATE_DIR).toBe(NodePath.join(baseDir, "state"));

          const renamed = yield* mabox.renameBranch(forked.anchor, {
            oldBranch: "t3/feat-box",
            newBranch: "t3/better-branch",
          });
          expect(renamed.branch).toBe("t3/better-branch");
          expect(findMaboxAnchorSync(forked.worktreePath)?.branch).toBe("t3/better-branch");
          expect(
            NodeChildProcess.execFileSync("git", ["rev-parse", "--abbrev-ref", "HEAD"], {
              cwd: guestFsDir,
              encoding: "utf8",
            }).trim(),
          ).toBe("t3/better-branch");

          const renamedAgain = yield* mabox.renameBranch(
            findMaboxAnchorSync(forked.worktreePath)!,
            {
              oldBranch: "t3/better-branch",
              newBranch: "t3/final-branch",
            },
          );
          expect(renamedAgain.branch).toBe("t3/final-branch");
          expect(findMaboxAnchorSync(forked.worktreePath)?.branch).toBe("t3/final-branch");

          yield* mabox.removeWorktree(forked.worktreePath);
          expect(NodeFS.existsSync(forked.worktreePath)).toBe(false);
        }).pipe(Effect.provide(testLayer));
      }).pipe(Effect.scoped),
  );

  effectIt.live(
    "ensureDaemon passes isolated --state-dir and succeeds when mabox dev becomes healthy",
    () =>
      Effect.gen(function* () {
        const baseDir = makeTempDir("mabox-daemon-base-");
        const stateDir = makeTempDir("mabox-daemon-state-");
        const binDir = makeTempDir("mabox-daemon-bin-");
        const port = yield* Effect.promise(allocateFreePort);
        const endpoint = `http://127.0.0.1:${port}`;
        const argsRecordPath = NodePath.join(stateDir, "spawn-args.json");

        const fakeBin = NodePath.join(binDir, "mabox");
        NodeFS.writeFileSync(
          fakeBin,
          `#!/usr/bin/env node
const fs = require("node:fs");
const http = require("node:http");
const args = process.argv.slice(2);
if (args[0] === "dev") {
  fs.writeFileSync(${JSON.stringify(argsRecordPath)}, JSON.stringify(args));
  const addrIdx = args.indexOf("--addr");
  const addr = addrIdx >= 0 ? args[addrIdx + 1] : "127.0.0.1:8080";
  const [host, portRaw] = addr.split(":");
  const server = http.createServer((req, res) => {
    if (req.url === "/healthz") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end('{"ok":true}');
      return;
    }
    res.writeHead(404);
    res.end();
  });
  process.on("SIGTERM", () => server.close(() => process.exit(0)));
  server.listen(Number(portRaw), host, () => {
    process.stdout.write("READY\\n");
  });
} else {
  process.exit(1);
}
`,
          { mode: 0o755 },
        );

        const testLayer = maboxRuntimeLayer.pipe(
          Layer.provide(
            Layer.succeed(MaboxRuntimeConfig, {
              binaryPath: fakeBin,
              endpoint,
              baseDir,
              stateDir,
            }),
          ),
        );

        yield* Effect.gen(function* () {
          const mabox = yield* MaboxRuntime;
          yield* mabox.ensureDaemon();
        }).pipe(Effect.provide(testLayer));

        const expectedStateDir = NodePath.join(stateDir, "mabox-state");
        const capturedArgs = JSON.parse(
          NodeFS.readFileSync(argsRecordPath, "utf8"),
        ) as ReadonlyArray<string>;
        expect(capturedArgs).toEqual([
          "dev",
          "--addr",
          `127.0.0.1:${port}`,
          "--state-dir",
          expectedStateDir,
        ]);
        expect(NodeFS.existsSync(NodePath.join(expectedStateDir, "daemon.log"))).toBe(true);
      }).pipe(Effect.scoped),
  );

  effectIt.live(
    "ensureDaemon surfaces mabox dev stderr in MaboxCommandError.detail on premature exit",
    () =>
      Effect.gen(function* () {
        const baseDir = makeTempDir("mabox-daemon-fail-base-");
        const binDir = makeTempDir("mabox-daemon-fail-bin-");
        const port = yield* Effect.promise(allocateFreePort);
        const endpoint = `http://127.0.0.1:${port}`;

        const fakeBin = NodePath.join(binDir, "mabox");
        NodeFS.writeFileSync(
          fakeBin,
          `#!/usr/bin/env node
process.stderr.write("Error: migration checksum mismatch for v1 (baseline_control_schema)\\n");
process.exit(1);
`,
          { mode: 0o755 },
        );

        const testLayer = maboxRuntimeLayer.pipe(
          Layer.provide(
            Layer.succeed(MaboxRuntimeConfig, {
              binaryPath: fakeBin,
              endpoint,
              baseDir,
            }),
          ),
        );

        const error = yield* Effect.gen(function* () {
          const mabox = yield* MaboxRuntime;
          return yield* mabox.ensureDaemon().pipe(Effect.flip);
        }).pipe(Effect.provide(testLayer));

        expect(error._tag).toBe("MaboxCommandError");
        expect(error.operation).toBe("ensureDaemon");
        expect(error.exitCode).toBe(1);
        expect(error.detail).toContain(
          "migration checksum mismatch for v1 (baseline_control_schema)",
        );
        expect(NodeFS.existsSync(NodePath.join(baseDir, "state", "daemon.log"))).toBe(true);
      }).pipe(Effect.scoped),
  );

  it("selectPrebuiltGuestArtifactUrl matches host arch accurately and scans past CLI-only releases", () => {
    const releases = [
      {
        draft: false,
        assets: [
          {
            name: "mabox-v0.1.0-aarch64-apple-darwin.tar.gz",
            browser_download_url: "https://example.invalid/cli.tar.gz",
          },
        ],
      },
      {
        draft: true,
        assets: [
          {
            name: "mabox-guest-artifacts-linux-aarch64.tar.gz",
            browser_download_url: "https://example.invalid/draft-arm64.tar.gz",
          },
        ],
      },
      {
        draft: false,
        assets: [
          {
            name: "mabox-guest-artifacts-linux-aarch64.tar.gz",
            browser_download_url: "https://example.invalid/guest-aarch64.tar.gz",
          },
          {
            name: "mabox-guest-artifacts-linux-x86_64.tar.gz",
            browser_download_url: "https://example.invalid/guest-x86_64.tar.gz",
          },
        ],
      },
    ];

    expect(selectPrebuiltGuestArtifactUrl(releases, "arm64")).toBe(
      "https://example.invalid/guest-aarch64.tar.gz",
    );
    expect(selectPrebuiltGuestArtifactUrl(releases, "x64")).toBe(
      "https://example.invalid/guest-x86_64.tar.gz",
    );
    expect(selectPrebuiltGuestArtifactUrl(releases.slice(0, 2), "arm64")).toBeNull();
  });

  effectIt.live(
    "ensureDaemon auto-initializes missing artifacts once before starting mabox dev",
    () =>
      Effect.gen(function* () {
        const baseDir = makeTempDir("mabox-autoinit-base-");
        const stateDir = makeTempDir("mabox-autoinit-state-");
        const binDir = makeTempDir("mabox-autoinit-bin-");
        const artifactsDir = makeTempDir("mabox-autoinit-artifacts-");
        const port = yield* Effect.promise(allocateFreePort);
        const endpoint = `http://127.0.0.1:${port}`;
        const initCountPath = NodePath.join(stateDir, "init-calls.json");
        const artifactsUrl = "https://example.invalid/mabox-guest-artifacts-linux-aarch64.tar.gz";

        const fakeBin = NodePath.join(binDir, "mabox");
        NodeFS.writeFileSync(
          fakeBin,
          `#!/usr/bin/env node
const fs = require("node:fs");
const http = require("node:http");
const path = require("node:path");
const args = process.argv.slice(2);
const artifactsDir = process.env.MABOX_ARTIFACTS_DIR;
if (args[0] === "init") {
  const existing = fs.existsSync(${JSON.stringify(initCountPath)})
    ? JSON.parse(fs.readFileSync(${JSON.stringify(initCountPath)}, "utf8"))
    : [];
  existing.push(args);
  fs.writeFileSync(${JSON.stringify(initCountPath)}, JSON.stringify(existing));
  fs.mkdirSync(artifactsDir, { recursive: true });
  fs.writeFileSync(path.join(artifactsDir, "vmlinux"), "kernel");
  fs.writeFileSync(path.join(artifactsDir, "initramfs.img"), "initramfs");
  fs.writeFileSync(path.join(artifactsDir, "rootfs.ext4"), "rootfs");
  process.exit(0);
}
if (args[0] === "dev") {
  const ready =
    fs.existsSync(path.join(artifactsDir, "vmlinux")) &&
    fs.existsSync(path.join(artifactsDir, "initramfs.img")) &&
    fs.existsSync(path.join(artifactsDir, "rootfs.ext4"));
  if (!ready) {
    process.stderr.write(
      "mabox: no isolated local sandbox runtime is ready on macos/aarch64 (Virtualization.framework ready; run \`mabox init\` to install kernel & rootfs)\\n",
    );
    process.exit(1);
  }
  const addrIdx = args.indexOf("--addr");
  const addr = addrIdx >= 0 ? args[addrIdx + 1] : "127.0.0.1:8080";
  const [host, portRaw] = addr.split(":");
  const server = http.createServer((req, res) => {
    if (req.url === "/healthz") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end('{"ok":true}');
      return;
    }
    res.writeHead(404);
    res.end();
  });
  process.on("SIGTERM", () => server.close(() => process.exit(0)));
  server.listen(Number(portRaw), host, () => {
    process.stdout.write("READY\\n");
  });
} else {
  process.exit(1);
}
`,
          { mode: 0o755 },
        );

        const testLayer = maboxRuntimeLayer.pipe(
          Layer.provide(
            Layer.succeed(MaboxRuntimeConfig, {
              binaryPath: fakeBin,
              endpoint,
              baseDir,
              stateDir,
              artifactsDir,
              artifactsUrl,
              autoInit: true,
            }),
          ),
        );

        yield* Effect.gen(function* () {
          const mabox = yield* MaboxRuntime;
          yield* mabox.ensureDaemon();
        }).pipe(Effect.provide(testLayer));

        const initCalls = JSON.parse(NodeFS.readFileSync(initCountPath, "utf8")) as ReadonlyArray<
          ReadonlyArray<string>
        >;
        expect(initCalls).toHaveLength(1);
        expect(initCalls[0]).toEqual(["init", "--dir", artifactsDir, "--url", artifactsUrl]);
      }).pipe(Effect.scoped),
  );

  effectIt.live(
    "ensureDaemon reports actionable missing-artifacts error when no prebuilt release URL is available",
    () =>
      Effect.gen(function* () {
        const baseDir = makeTempDir("mabox-no-artifacts-base-");
        const binDir = makeTempDir("mabox-no-artifacts-bin-");
        const artifactsDir = makeTempDir("mabox-no-artifacts-dir-");
        const port = yield* Effect.promise(allocateFreePort);
        const endpoint = `http://127.0.0.1:${port}`;

        const fakeBin = NodePath.join(binDir, "mabox");
        NodeFS.writeFileSync(
          fakeBin,
          `#!/usr/bin/env node
process.stderr.write(
  "mabox: no isolated local sandbox runtime is ready on macos/aarch64 (Virtualization.framework ready; run \`mabox init\` (or scripts/build-local-vm-artifacts.sh) to install kernel & rootfs under " +
    process.env.MABOX_ARTIFACTS_DIR +
    ")\\n",
);
process.exit(1);
`,
          { mode: 0o755 },
        );

        const testLayer = maboxRuntimeLayer.pipe(
          Layer.provide(
            Layer.succeed(MaboxRuntimeConfig, {
              binaryPath: fakeBin,
              endpoint,
              baseDir,
              artifactsDir,
              artifactsUrl: "",
              autoInit: true,
            }),
          ),
        );

        const error = yield* Effect.gen(function* () {
          const mabox = yield* MaboxRuntime;
          return yield* mabox.ensureDaemon().pipe(Effect.flip);
        }).pipe(Effect.provide(testLayer));

        expect(error._tag).toBe("MaboxCommandError");
        expect(error.operation).toBe("ensureDaemon");
        expect(error.detail).toContain(artifactsDir);
        expect(error.detail).toContain("Automatic initialization failed:");
        expect(error.detail).toContain("Settings → Worktrees → Mabox MicroVM Sandbox");
      }).pipe(Effect.scoped),
  );

  effectIt.live(
    "ensureDaemon extracts sibling bundled guest-artifacts.tar.gz offline and upgrades when bundled sha256 changes",
    () =>
      Effect.gen(function* () {
        const baseDir = makeTempDir("mabox-bundled-base-");
        const stateDir = makeTempDir("mabox-bundled-state-");
        const binDir = makeTempDir("mabox-bundled-bin-");
        const artifactsDir = makeTempDir("mabox-bundled-artifacts-");
        const srcDir = makeTempDir("mabox-bundled-src-");
        const tarballPath = NodePath.join(binDir, "guest-artifacts.tar.gz");

        const writeTarball = (versionTag: string): string => {
          NodeFS.writeFileSync(NodePath.join(srcDir, "vmlinux"), `kernel-${versionTag}`);
          NodeFS.writeFileSync(NodePath.join(srcDir, "initramfs.img"), `initramfs-${versionTag}`);
          NodeFS.writeFileSync(NodePath.join(srcDir, "rootfs.ext4"), `rootfs-${versionTag}`);
          NodeFS.writeFileSync(
            NodePath.join(srcDir, "manifest.json"),
            JSON.stringify({ version: versionTag }),
          );
          const tarResult = NodeChildProcess.spawnSync(
            "tar",
            [
              "-C",
              srcDir,
              "-czf",
              tarballPath,
              "vmlinux",
              "initramfs.img",
              "rootfs.ext4",
              "manifest.json",
            ],
            { encoding: "utf8" },
          );
          expect(tarResult.status).toBe(0);
          const sha256 = NodeCrypto.createHash("sha256")
            .update(NodeFS.readFileSync(tarballPath))
            .digest("hex");
          NodeFS.writeFileSync(`${tarballPath}.sha256`, `${sha256}  guest-artifacts.tar.gz\n`);
          return sha256;
        };

        const shaV1 = writeTarball("v1");
        const fakeBin = NodePath.join(binDir, "mabox");
        NodeFS.writeFileSync(
          fakeBin,
          `#!/usr/bin/env node
const fs = require("node:fs");
const http = require("node:http");
const path = require("node:path");
const args = process.argv.slice(2);
const artifactsDir = process.env.MABOX_ARTIFACTS_DIR;
if (args[0] === "init") {
  // Bundled offline extraction must not shell out to 'mabox init'.
  process.stderr.write("unexpected mabox init call\\n");
  process.exit(99);
}
if (args[0] === "dev") {
  const ready =
    fs.existsSync(path.join(artifactsDir, "vmlinux")) &&
    fs.existsSync(path.join(artifactsDir, "initramfs.img")) &&
    fs.existsSync(path.join(artifactsDir, "rootfs.ext4"));
  if (!ready) {
    process.stderr.write("mabox: no isolated local sandbox runtime is ready\\n");
    process.exit(1);
  }
  const addrIdx = args.indexOf("--addr");
  const addr = addrIdx >= 0 ? args[addrIdx + 1] : "127.0.0.1:8080";
  const [host, portRaw] = addr.split(":");
  const server = http.createServer((req, res) => {
    if (req.url === "/healthz") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end('{"ok":true}');
      return;
    }
    res.writeHead(404);
    res.end();
  });
  process.on("SIGTERM", () => server.close(() => process.exit(0)));
  server.listen(Number(portRaw), host, () => {
    process.stdout.write("READY\\n");
  });
} else {
  process.exit(1);
}
`,
          { mode: 0o755 },
        );

        expect(resolveBundledMaboxArtifactsPath(fakeBin)).toBe(tarballPath);

        const port1 = yield* Effect.promise(allocateFreePort);
        const layerV1 = maboxRuntimeLayer.pipe(
          Layer.provide(
            Layer.succeed(MaboxRuntimeConfig, {
              binaryPath: fakeBin,
              endpoint: `http://127.0.0.1:${port1}`,
              baseDir,
              stateDir,
              artifactsDir,
              artifactsUrl: "",
              autoInit: true,
            }),
          ),
        );

        yield* Effect.gen(function* () {
          const mabox = yield* MaboxRuntime;
          yield* mabox.ensureDaemon();
        }).pipe(Effect.provide(layerV1), Effect.scoped);

        expect(NodeFS.readFileSync(NodePath.join(artifactsDir, "vmlinux"), "utf8")).toBe(
          "kernel-v1",
        );
        expect(NodeFS.readFileSync(NodePath.join(artifactsDir, "rootfs.ext4"), "utf8")).toBe(
          "rootfs-v1",
        );
        expect(
          NodeFS.readFileSync(NodePath.join(artifactsDir, ".bundled-sha256"), "utf8").trim(),
        ).toBe(shaV1);

        // Simulate a Backchat app upgrade bundling newer guest artifacts.
        const shaV2 = writeTarball("v2");
        expect(shaV2).not.toBe(shaV1);

        const port2 = yield* Effect.promise(allocateFreePort);
        const layerV2 = maboxRuntimeLayer.pipe(
          Layer.provide(
            Layer.succeed(MaboxRuntimeConfig, {
              binaryPath: fakeBin,
              endpoint: `http://127.0.0.1:${port2}`,
              baseDir,
              stateDir,
              artifactsDir,
              artifactsUrl: "",
              autoInit: true,
            }),
          ),
        );

        yield* Effect.gen(function* () {
          const mabox = yield* MaboxRuntime;
          yield* mabox.ensureDaemon();
        }).pipe(Effect.provide(layerV2), Effect.scoped);

        expect(NodeFS.readFileSync(NodePath.join(artifactsDir, "vmlinux"), "utf8")).toBe(
          "kernel-v2",
        );
        expect(NodeFS.readFileSync(NodePath.join(artifactsDir, "rootfs.ext4"), "utf8")).toBe(
          "rootfs-v2",
        );
        expect(
          NodeFS.readFileSync(NodePath.join(artifactsDir, ".bundled-sha256"), "utf8").trim(),
        ).toBe(shaV2);
      }),
  );

  it("detects safe base_exclude patterns and narrows driver-to-guest-agent resolution", () => {
    const repo = makeTempDir("mabox-excludes-");
    expect(detectDefaultMaboxBaseExcludes(repo)).toEqual([]);

    NodeFS.writeFileSync(NodePath.join(repo, "package.json"), '{"name":"demo"}');
    NodeFS.writeFileSync(NodePath.join(repo, "Cargo.toml"), '[package]\nname = "demo"\n');
    NodeFS.writeFileSync(NodePath.join(repo, "uv.lock"), "");
    const excludes = detectDefaultMaboxBaseExcludes(repo);
    expect(excludes).toContain("**/node_modules");
    expect(excludes).toContain("target");
    expect(excludes).toContain(".venv");

    expect(resolveMaboxGuestAgentForDriver("antigravity")).toBe("antigravity");
    expect(resolveMaboxGuestAgentForDriver("claudeAgent")).toBe("claude");
    expect(resolveMaboxGuestAgentForDriver("acpRegistry", "provider:acpRegistry:droid")).toBe(
      "droid",
    );
    expect(resolveMaboxGuestAgentForDriver("acpRegistry", "provider:acpRegistry:kimi")).toBeNull();
  });

  effectIt.live(
    "cold-start coordinator deduplicates warmProject, excludes node_modules on init, and coalesces sandbox boots",
    () =>
      Effect.gen(function* () {
        const baseDir = makeTempDir("mabox-coldstart-base-");
        const repoRoot = makeTempDir("mabox-coldstart-repo-");
        const binDir = makeTempDir("mabox-coldstart-bin-");
        const callsLogPath = NodePath.join(baseDir, "calls.jsonl");
        NodeFS.writeFileSync(NodePath.join(repoRoot, "package.json"), '{"name":"demo"}');

        const healthServer = NodeHttp.createServer((req, res) => {
          if (req.url === "/healthz") {
            res.writeHead(200, { "content-type": "application/json" });
            res.end('{"ok":true}');
            return;
          }
          res.writeHead(404);
          res.end();
        });
        yield* Effect.promise(
          () =>
            new Promise<void>((resolve) => {
              healthServer.listen(0, "127.0.0.1", () => resolve());
            }),
        );
        const port = (healthServer.address() as NodeNet.AddressInfo).port;
        const endpoint = `http://127.0.0.1:${port}`;

        const fakeBin = NodePath.join(binDir, "mabox");
        NodeFS.writeFileSync(
          fakeBin,
          `#!/usr/bin/env node
const fs = require("node:fs");
const path = require("node:path");
const args = process.argv.slice(2);
fs.appendFileSync(${JSON.stringify(callsLogPath)}, JSON.stringify(args) + "\\n");

if (args[0] === "wt" && args[1] === "init") {
  fs.mkdirSync(path.join(process.cwd(), ".mabox"), { recursive: true });
  fs.writeFileSync(path.join(process.cwd(), ".mabox", "workspace.toml"), "version = 1\\n");
  process.stdout.write('{"written":true}\\n');
  process.exit(0);
}
if (args[0] === "wt" && args[1] === "refresh-base") {
  setTimeout(() => {
    process.stdout.write(JSON.stringify({
      backend: "block-ext4",
      base_disk_path: "/tmp/base.ext4",
      checked_out_commit: "deadbeef1234",
      synced_commits: 1,
      rebuilt: true,
      incremental_updated: false
    }) + "\\n");
    process.exit(0);
  }, 60);
  return;
}
if (args[0] === "wt" && args[1] === "fork") {
  process.stdout.write(JSON.stringify({
    worktree: {
      name: args[2],
      state: args.includes("--eager") ? "running" : "staged",
      mount_path: "/repo",
      sandbox_id: "sb-cold-1"
    }
  }) + "\\n");
  process.exit(0);
}
if (args[0] === "wt" && args[1] === "exec") {
  const sep = args.indexOf("--");
  const cmd = sep >= 0 ? args.slice(sep + 1) : [];
  if (cmd[0] === "true") {
    setTimeout(() => process.exit(0), 40);
    return;
  }
  process.stdout.write("ok\\n");
  process.exit(0);
}
process.exit(0);
`,
          { mode: 0o755 },
        );

        const testLayer = maboxRuntimeLayer.pipe(
          Layer.provide(
            Layer.succeed(MaboxRuntimeConfig, {
              binaryPath: fakeBin,
              endpoint,
              baseDir,
            }),
          ),
        );

        try {
          yield* Effect.gen(function* () {
            const mabox = yield* MaboxRuntime;

            // Two concurrent warmProject calls coalesce into one wt init + one wt refresh-base.
            const [warmA, warmB] = yield* Effect.all(
              [
                mabox.warmProject({ repoRoot, baseRef: "main" }),
                mabox.warmProject({ repoRoot, baseRef: "main" }),
              ],
              { concurrency: "unbounded" },
            );
            expect(warmA.state).toBe("ready");
            expect(warmA.checkedOutCommit).toBe("deadbeef1234");
            expect(warmB.checkedOutCommit).toBe("deadbeef1234");
            expect(mabox.projectWarmStatus(repoRoot).state).toBe("ready");

            // prepareWorkspace emits cold-start phases, forks with --eager, and marks the sandbox warm.
            const phases: Array<string> = [];
            const prepared = yield* mabox.prepareWorkspace({
              repoRoot,
              baseRef: "main",
              branch: "t3/cold-1",
              worktreeName: "cold-1",
              onPhase: (phase) =>
                Effect.sync(() => {
                  phases.push(phase);
                }),
            });
            expect(phases).toEqual(["runtime", "base-image", "boot-vm"]);
            expect(prepared.state).toBe("running");

            // Subsequent exec sees the sandbox is already warm (no extra `wt exec -- true` boot probe).
            const execRes = yield* mabox.exec(prepared.anchor, {
              command: "git",
              args: ["status"],
            });
            expect(execRes.exitCode).toBe(0);

            // Separate staged anchor coalesces concurrent ensureSandboxRunning calls into one boot probe.
            const stagedAnchor = writeMaboxAnchorSync({
              version: 1,
              anchorDir: NodePath.join(baseDir, "mabox-workspaces", "staged-box"),
              repoRoot,
              worktreeName: "staged-box",
              branch: "t3/staged-box",
              baseRef: "main",
              mountPath: "/repo",
              endpoint,
              createdAt: "2026-01-01T00:00:00.000Z",
            });
            yield* Effect.all(
              [
                mabox.ensureSandboxRunning(stagedAnchor),
                mabox.ensureSandboxRunning(stagedAnchor),
                mabox.ensureSandboxRunning(stagedAnchor),
              ],
              { concurrency: "unbounded" },
            );
          }).pipe(Effect.provide(testLayer), Effect.scoped);
        } finally {
          yield* Effect.promise(
            () =>
              new Promise<void>((resolve) => {
                healthServer.close(() => resolve());
              }),
          );
        }

        const recordedCalls = NodeFS.readFileSync(callsLogPath, "utf8")
          .trim()
          .split("\n")
          .map((line) => JSON.parse(line) as ReadonlyArray<string>);
        const initCalls = recordedCalls.filter((args) => args[0] === "wt" && args[1] === "init");
        const refreshCalls = recordedCalls.filter(
          (args) => args[0] === "wt" && args[1] === "refresh-base",
        );
        const forkCalls = recordedCalls.filter((args) => args[0] === "wt" && args[1] === "fork");
        const bootProbes = recordedCalls.filter(
          (args) => args[0] === "wt" && args[1] === "exec" && args.at(-1) === "true",
        );

        expect(initCalls).toHaveLength(1);
        expect(initCalls[0]).toContain("--no-warmup");
        expect(initCalls[0]).toContain("--base-exclude");
        expect(initCalls[0]).toContain("**/node_modules");
        expect(initCalls[0]).not.toContain("--preset");

        // 1 from the two coalesced warmProject calls + 1 from prepareWorkspace.
        expect(refreshCalls).toHaveLength(2);
        expect(forkCalls).toHaveLength(1);
        expect(forkCalls[0]).toContain("--eager");
        // Only the staged anchor needed a boot probe, coalesced across 3 concurrent callers.
        expect(bootProbes).toHaveLength(1);
        expect(bootProbes[0]).toContain("staged-box");
      }),
  );

  it("workspaceConfigDefinesBaseExclude parses TOML sections, comments, and explicit empty arrays", () => {
    // Legacy config without base_exclude
    expect(
      workspaceConfigDefinesBaseExclude(
        ["version = 1", "", "[runtime]", "idle_evict_secs = 120", "vcpu = 2", ""].join("\n"),
      ),
    ).toBe(false);

    // Commented out base_exclude inside [runtime]
    expect(
      workspaceConfigDefinesBaseExclude(
        ["[runtime]", '# base_exclude = ["node_modules"]', "idle_evict_secs = 120"].join("\n"),
      ),
    ).toBe(false);

    // Explicit empty opt-out MUST be preserved
    expect(workspaceConfigDefinesBaseExclude(["[runtime]", "base_exclude = []"].join("\n"))).toBe(
      true,
    );

    // Explicit non-empty base_exclude under [runtime] (with inline comments)
    expect(
      workspaceConfigDefinesBaseExclude(
        ["[runtime] # runtime settings", 'base_exclude = ["**/node_modules"] # keep small'].join(
          "\n",
        ),
      ),
    ).toBe(true);

    // base_exclude under another section must not count
    expect(
      workspaceConfigDefinesBaseExclude(
        ["[other]", 'base_exclude = ["**/node_modules"]'].join("\n"),
      ),
    ).toBe(false);

    // Section switches away from [runtime] before base_exclude
    expect(
      workspaceConfigDefinesBaseExclude(
        ["[runtime]", "vcpu = 2", "[other]", 'base_exclude = ["**/node_modules"]'].join("\n"),
      ),
    ).toBe(false);

    // Top-level dotted key runtime.base_exclude
    expect(workspaceConfigDefinesBaseExclude('runtime.base_exclude = ["**/node_modules"]\n')).toBe(
      true,
    );
    expect(workspaceConfigDefinesBaseExclude("runtime.base_exclude = []\n")).toBe(true);

    // Dotted key inside another section is other.runtime.base_exclude, not top-level
    expect(
      workspaceConfigDefinesBaseExclude(
        ["[other]", 'runtime.base_exclude = ["**/node_modules"]'].join("\n"),
      ),
    ).toBe(false);
  });

  effectIt.live(
    "backfills legacy .mabox/workspace.toml base_exclude once while respecting explicit base_exclude = []",
    () =>
      Effect.gen(function* () {
        const baseDir = makeTempDir("mabox-backfill-base-");
        const legacyRepo = makeTempDir("mabox-backfill-legacy-");
        const optOutRepo = makeTempDir("mabox-backfill-optout-");
        const binDir = makeTempDir("mabox-backfill-bin-");
        const callsLogPath = NodePath.join(baseDir, "calls.jsonl");

        NodeFS.writeFileSync(NodePath.join(legacyRepo, "package.json"), '{"name":"legacy"}');
        NodeFS.mkdirSync(NodePath.join(legacyRepo, ".mabox"), { recursive: true });
        NodeFS.writeFileSync(
          NodePath.join(legacyRepo, ".mabox", "workspace.toml"),
          ["version = 1", "[runtime]", "idle_evict_secs = 300", ""].join("\n"),
        );

        NodeFS.writeFileSync(NodePath.join(optOutRepo, "package.json"), '{"name":"optout"}');
        NodeFS.mkdirSync(NodePath.join(optOutRepo, ".mabox"), { recursive: true });
        NodeFS.writeFileSync(
          NodePath.join(optOutRepo, ".mabox", "workspace.toml"),
          ["version = 1", "[runtime]", "base_exclude = []", ""].join("\n"),
        );

        const healthServer = yield* Effect.acquireRelease(
          Effect.promise(
            () =>
              new Promise<NodeHttp.Server>((resolve) => {
                const srv = NodeHttp.createServer((req, res) => {
                  if (req.url === "/healthz") {
                    res.writeHead(200, { "content-type": "application/json" });
                    res.end('{"ok":true}');
                    return;
                  }
                  res.writeHead(404);
                  res.end();
                });
                srv.listen(0, "127.0.0.1", () => resolve(srv));
              }),
          ),
          (srv) =>
            Effect.promise(
              () =>
                new Promise<void>((resolve) => {
                  srv.close(() => resolve());
                }),
            ),
        );
        const port = (healthServer.address() as NodeNet.AddressInfo).port;
        const endpoint = `http://127.0.0.1:${port}`;

        const fakeBin = NodePath.join(binDir, "mabox");
        NodeFS.writeFileSync(
          fakeBin,
          `#!/usr/bin/env node
const fs = require("node:fs");
const args = process.argv.slice(2);
fs.appendFileSync(${JSON.stringify(callsLogPath)}, JSON.stringify({ cwd: process.cwd(), args }) + "\\n");

if (args[0] === "wt" && args[1] === "init") {
  // Deliberately leave workspace.toml without base_exclude to verify the once-per-coordinator guard.
  process.stdout.write('{"written":true}\\n');
  process.exit(0);
}
if (args[0] === "wt" && args[1] === "refresh-base") {
  process.stdout.write(JSON.stringify({
    backend: "block-ext4",
    checked_out_commit: "1111aaaa",
    rebuilt: false,
    incremental_updated: false
  }) + "\\n");
  process.exit(0);
}
process.exit(0);
`,
          { mode: 0o755 },
        );

        const testLayer = maboxRuntimeLayer.pipe(
          Layer.provide(
            Layer.succeed(MaboxRuntimeConfig, {
              binaryPath: fakeBin,
              endpoint,
              baseDir,
            }),
          ),
        );

        yield* Effect.gen(function* () {
          const mabox = yield* MaboxRuntime;
          // Warm legacyRepo twice: wt init should backfill base_exclude exactly once.
          yield* mabox.warmProject({ repoRoot: legacyRepo, baseRef: "main" });
          yield* mabox.warmProject({ repoRoot: legacyRepo, baseRef: "main", force: true });
          // Warm optOutRepo: explicit base_exclude = [] must never trigger wt init.
          yield* mabox.warmProject({ repoRoot: optOutRepo, baseRef: "main" });
        }).pipe(Effect.provide(testLayer));

        const recordedCalls = NodeFS.readFileSync(callsLogPath, "utf8")
          .trim()
          .split("\n")
          .map((line) => JSON.parse(line) as { readonly cwd: string; readonly args: string[] });
        const initCalls = recordedCalls.filter(
          (entry) => entry.args[0] === "wt" && entry.args[1] === "init",
        );

        expect(initCalls).toHaveLength(1);
        expect(NodeFS.realpathSync(initCalls[0]!.cwd)).toBe(NodeFS.realpathSync(legacyRepo));
        expect(initCalls[0]!.args).toContain("--no-warmup");
        expect(initCalls[0]!.args).toContain("--base-exclude");
        expect(initCalls[0]!.args).toContain("**/node_modules");
        expect(
          initCalls.filter(
            (entry) => NodeFS.realpathSync(entry.cwd) === NodeFS.realpathSync(optOutRepo),
          ),
        ).toHaveLength(0);
      }).pipe(Effect.scoped),
  );

  effectIt.live(
    "serializes cold base-disk warm across concurrent sibling staged worktrees before any boot probe",
    () =>
      Effect.gen(function* () {
        const baseDir = makeTempDir("mabox-siblings-base-");
        const repoRoot = makeTempDir("mabox-siblings-repo-");
        const binDir = makeTempDir("mabox-siblings-bin-");
        const eventsLogPath = NodePath.join(baseDir, "events.jsonl");

        NodeFS.writeFileSync(NodePath.join(repoRoot, "package.json"), '{"name":"siblings"}');
        NodeFS.mkdirSync(NodePath.join(repoRoot, ".mabox"), { recursive: true });
        NodeFS.writeFileSync(
          NodePath.join(repoRoot, ".mabox", "workspace.toml"),
          ["version = 1", "[runtime]", "idle_evict_secs = 120", ""].join("\n"),
        );

        const healthServer = yield* Effect.acquireRelease(
          Effect.promise(
            () =>
              new Promise<NodeHttp.Server>((resolve) => {
                const srv = NodeHttp.createServer((req, res) => {
                  if (req.url === "/healthz") {
                    res.writeHead(200, { "content-type": "application/json" });
                    res.end('{"ok":true}');
                    return;
                  }
                  res.writeHead(404);
                  res.end();
                });
                srv.listen(0, "127.0.0.1", () => resolve(srv));
              }),
          ),
          (srv) =>
            Effect.promise(
              () =>
                new Promise<void>((resolve) => {
                  srv.close(() => resolve());
                }),
            ),
        );
        const port = (healthServer.address() as NodeNet.AddressInfo).port;
        const endpoint = `http://127.0.0.1:${port}`;

        const fakeBin = NodePath.join(binDir, "mabox");
        NodeFS.writeFileSync(
          fakeBin,
          `#!/usr/bin/env node
const fs = require("node:fs");
const path = require("node:path");
const args = process.argv.slice(2);
const log = (event) => fs.appendFileSync(${JSON.stringify(eventsLogPath)}, JSON.stringify(event) + "\\n");

if (args[0] === "wt" && args[1] === "init") {
  log({ type: "init", args });
  fs.writeFileSync(
    path.join(process.cwd(), ".mabox", "workspace.toml"),
    'version = 1\\n[runtime]\\nbase_exclude = ["**/node_modules"]\\n',
  );
  process.stdout.write('{"written":true}\\n');
  process.exit(0);
}
if (args[0] === "wt" && args[1] === "refresh-base") {
  log({ type: "refresh-start", args });
  setTimeout(() => {
    log({ type: "refresh-end", args });
    process.stdout.write(JSON.stringify({
      backend: "block-ext4",
      checked_out_commit: "cafe1234",
      rebuilt: true,
      incremental_updated: false
    }) + "\\n");
    process.exit(0);
  }, 80);
  return;
}
if (args[0] === "wt" && args[1] === "exec") {
  const wtName = args[2];
  log({ type: "exec-start", worktreeName: wtName, args });
  setTimeout(() => {
    log({ type: "exec-end", worktreeName: wtName });
    process.exit(0);
  }, 20);
  return;
}
process.exit(0);
`,
          { mode: 0o755 },
        );

        const testLayer = maboxRuntimeLayer.pipe(
          Layer.provide(
            Layer.succeed(MaboxRuntimeConfig, {
              binaryPath: fakeBin,
              endpoint,
              baseDir,
            }),
          ),
        );

        const anchors = (["wt-alpha", "wt-beta", "wt-gamma"] as const).map((name, idx) =>
          writeMaboxAnchorSync({
            version: 1,
            anchorDir: NodePath.join(baseDir, "mabox-workspaces", name),
            repoRoot,
            worktreeName: name,
            branch: `t3/${name}`,
            baseRef: idx === 0 ? "main" : idx === 1 ? "deleted-historical-branch" : "feat/other",
            mountPath: "/repo",
            endpoint,
            createdAt: "2026-01-01T00:00:00.000Z",
          }),
        );

        yield* Effect.gen(function* () {
          const mabox = yield* MaboxRuntime;
          yield* Effect.forEach(anchors, (anchor) => mabox.ensureSandboxRunning(anchor), {
            concurrency: "unbounded",
          });
        }).pipe(Effect.provide(testLayer));

        const events = NodeFS.readFileSync(eventsLogPath, "utf8")
          .trim()
          .split("\n")
          .map(
            (line) =>
              JSON.parse(line) as {
                readonly type: string;
                readonly worktreeName?: string;
                readonly args?: ReadonlyArray<string>;
              },
          );

        const initEvents = events.filter((e) => e.type === "init");
        const refreshStarts = events.filter((e) => e.type === "refresh-start");
        const refreshEnds = events.filter((e) => e.type === "refresh-end");
        const execStarts = events.filter((e) => e.type === "exec-start");

        expect(initEvents).toHaveLength(1);
        expect(initEvents[0]!.args).toContain("--base-exclude");
        expect(initEvents[0]!.args).toContain("**/node_modules");

        expect(refreshStarts).toHaveLength(1);
        expect(refreshEnds).toHaveLength(1);
        expect(refreshStarts[0]!.args).not.toContain("--base");

        expect(execStarts).toHaveLength(3);
        expect(execStarts.map((e) => e.worktreeName).toSorted()).toEqual([
          "wt-alpha",
          "wt-beta",
          "wt-gamma",
        ]);

        // refresh-base must finish strictly before any sibling wt exec -- true boot probe begins.
        const refreshEndIndex = events.findIndex((e) => e.type === "refresh-end");
        const firstExecStartIndex = events.findIndex((e) => e.type === "exec-start");
        expect(refreshEndIndex).toBeGreaterThan(-1);
        expect(firstExecStartIndex).toBeGreaterThan(refreshEndIndex);
      }).pipe(Effect.scoped),
  );

  effectIt.live(
    "prepareWorkspace falls back to ensureSandboxRunning when wt fork --eager returns staged without sandbox_id",
    () =>
      Effect.gen(function* () {
        const baseDir = makeTempDir("mabox-degraded-fork-base-");
        const repoRoot = makeTempDir("mabox-degraded-fork-repo-");
        const binDir = makeTempDir("mabox-degraded-fork-bin-");
        const callsLogPath = NodePath.join(baseDir, "calls.jsonl");
        NodeFS.mkdirSync(NodePath.join(repoRoot, ".mabox"), { recursive: true });
        NodeFS.writeFileSync(
          NodePath.join(repoRoot, ".mabox", "workspace.toml"),
          ["version = 1", "[runtime]", "base_exclude = []", ""].join("\n"),
        );

        const healthServer = yield* Effect.acquireRelease(
          Effect.promise(
            () =>
              new Promise<NodeHttp.Server>((resolve) => {
                const srv = NodeHttp.createServer((req, res) => {
                  if (req.url === "/healthz") {
                    res.writeHead(200, { "content-type": "application/json" });
                    res.end('{"ok":true}');
                    return;
                  }
                  res.writeHead(404);
                  res.end();
                });
                srv.listen(0, "127.0.0.1", () => resolve(srv));
              }),
          ),
          (srv) =>
            Effect.promise(
              () =>
                new Promise<void>((resolve) => {
                  srv.close(() => resolve());
                }),
            ),
        );
        const port = (healthServer.address() as NodeNet.AddressInfo).port;
        const endpoint = `http://127.0.0.1:${port}`;

        const fakeBin = NodePath.join(binDir, "mabox");
        NodeFS.writeFileSync(
          fakeBin,
          `#!/usr/bin/env node
const fs = require("node:fs");
const args = process.argv.slice(2);
fs.appendFileSync(${JSON.stringify(callsLogPath)}, JSON.stringify(args) + "\\n");

if (args[0] === "wt" && args[1] === "refresh-base") {
  process.stdout.write(JSON.stringify({
    backend: "block-ext4",
    checked_out_commit: "beef9999",
    rebuilt: false,
    incremental_updated: false
  }) + "\\n");
  process.exit(0);
}
if (args[0] === "wt" && args[1] === "fork") {
  // Simulate degraded --eager fork that left the worktree staged with no sandbox_id.
  process.stdout.write(JSON.stringify({
    worktree: {
      name: args[2],
      state: "staged",
      mount_path: "/repo",
      sandbox_id: null
    }
  }) + "\\n");
  process.exit(0);
}
if (args[0] === "wt" && args[1] === "exec") {
  process.stdout.write("ok\\n");
  process.exit(0);
}
process.exit(0);
`,
          { mode: 0o755 },
        );

        const testLayer = maboxRuntimeLayer.pipe(
          Layer.provide(
            Layer.succeed(MaboxRuntimeConfig, {
              binaryPath: fakeBin,
              endpoint,
              baseDir,
            }),
          ),
        );

        yield* Effect.gen(function* () {
          const mabox = yield* MaboxRuntime;

          // 1. Direct forkWorktree({ eager: true }) returning staged/null must NOT mark warm,
          //    so a subsequent exec triggers a boot probe (`wt exec -- true`).
          const directForked = yield* mabox.forkWorktree({
            repoRoot,
            baseRef: "main",
            branch: "t3/degraded-direct",
            worktreeName: "degraded-direct",
            eager: true,
          });
          expect(directForked.state).toBe("staged");
          expect(directForked.sandboxId).toBeNull();

          const directExec = yield* mabox.exec(directForked.anchor, {
            command: "echo",
            args: ["hi"],
          });
          expect(directExec.exitCode).toBe(0);

          // 2. prepareWorkspace receiving staged/null from wt fork --eager must materialize
          //    the sandbox via ensureSandboxRunning (`wt exec -- true`) before returning.
          const prepared = yield* mabox.prepareWorkspace({
            repoRoot,
            baseRef: "main",
            branch: "t3/degraded-prepared",
            worktreeName: "degraded-prepared",
          });
          expect(prepared.state).toBe("staged");
          expect(prepared.sandboxId).toBeNull();
        }).pipe(Effect.provide(testLayer));

        const recordedCalls = NodeFS.readFileSync(callsLogPath, "utf8")
          .trim()
          .split("\n")
          .map((line) => JSON.parse(line) as ReadonlyArray<string>);

        // Neither degraded fork should have attempted the eager branch-align checkout inside forkWorktree.
        const branchAlignCalls = recordedCalls.filter(
          (args) =>
            args[0] === "wt" &&
            args[1] === "exec" &&
            args.some((arg) => arg.includes("checkout -B")),
        );
        expect(branchAlignCalls).toHaveLength(0);

        const bootProbes = recordedCalls.filter(
          (args) => args[0] === "wt" && args[1] === "exec" && args.at(-1) === "true",
        );
        expect(bootProbes).toHaveLength(2);
        expect(bootProbes[0]).toContain("degraded-direct");
        expect(bootProbes[1]).toContain("degraded-prepared");

        // For directForked, the boot probe must precede the user exec (`echo hi`).
        const directBootIdx = recordedCalls.findIndex(
          (args) =>
            args[0] === "wt" &&
            args[1] === "exec" &&
            args[2] === "degraded-direct" &&
            args.at(-1) === "true",
        );
        const directEchoIdx = recordedCalls.findIndex(
          (args) =>
            args[0] === "wt" &&
            args[1] === "exec" &&
            args[2] === "degraded-direct" &&
            args.at(-1) === "hi",
        );
        expect(directBootIdx).toBeGreaterThan(-1);
        expect(directEchoIdx).toBeGreaterThan(directBootIdx);
      }).pipe(Effect.scoped),
  );

  it("prefers bundled mabox and sibling vz helper over generic MABOX_BIN / MABOX_VZ_HELPER_BIN", () => {
    const resourcesDir = makeTempDir("mabox-resources-");
    const bundledDir = NodePath.join(resourcesDir, "mabox");
    NodeFS.mkdirSync(bundledDir, { recursive: true });
    const bundledBin = NodePath.join(bundledDir, "mabox");
    const bundledHelper = NodePath.join(bundledDir, "mabox-vz-helper");
    NodeFS.writeFileSync(bundledBin, "#!/bin/sh\n", { mode: 0o755 });
    NodeFS.writeFileSync(bundledHelper, "#!/bin/sh\n", { mode: 0o755 });

    const systemDir = makeTempDir("mabox-system-");
    const systemBin = NodePath.join(systemDir, "mabox");
    const systemHelper = NodePath.join(systemDir, "mabox-vz-helper");
    NodeFS.writeFileSync(systemBin, "#!/bin/sh\n", { mode: 0o755 });
    NodeFS.writeFileSync(systemHelper, "#!/bin/sh\n", { mode: 0o755 });

    const prevMaboxBin = process.env.MABOX_BIN;
    const prevT3MaboxBin = process.env.T3CODE_MABOX_BIN;
    const prevVzHelper = process.env.MABOX_VZ_HELPER_BIN;
    try {
      delete process.env.T3CODE_MABOX_BIN;
      process.env.MABOX_BIN = systemBin;
      process.env.MABOX_VZ_HELPER_BIN = systemHelper;

      expect(resolveMaboxBinaryPath({ resourcesPath: resourcesDir, platform: "darwin" })).toBe(
        bundledBin,
      );
      expect(resolveMaboxVzHelperPath(bundledBin)).toBe(bundledHelper);
    } finally {
      if (prevMaboxBin === undefined) delete process.env.MABOX_BIN;
      else process.env.MABOX_BIN = prevMaboxBin;
      if (prevT3MaboxBin === undefined) delete process.env.T3CODE_MABOX_BIN;
      else process.env.T3CODE_MABOX_BIN = prevT3MaboxBin;
      if (prevVzHelper === undefined) delete process.env.MABOX_VZ_HELPER_BIN;
      else process.env.MABOX_VZ_HELPER_BIN = prevVzHelper;
    }
  });

  effectIt.live(
    "isolates managed daemon process from external servers, restarts on binary upgrade, and routes legacy local anchors",
    () =>
      Effect.gen(function* () {
        const baseDir = makeTempDir("mabox-isolated-base-");
        const stateDir = makeTempDir("mabox-isolated-state-");
        const binDirV1 = makeTempDir("mabox-isolated-bin-v1-");
        const binDirV2 = makeTempDir("mabox-isolated-bin-v2-");
        const repoRoot = makeTempDir("mabox-isolated-repo-");
        const callsLogPath = NodePath.join(stateDir, "cli-calls.jsonl");
        const pidV1Path = NodePath.join(stateDir, "pid-v1.txt");
        const pidV2Path = NodePath.join(stateDir, "pid-v2.txt");

        const writeFakeMabox = (binPath: string, pidOutPath: string, versionTag: string) => {
          NodeFS.writeFileSync(
            binPath,
            `#!/usr/bin/env node
const fs = require("node:fs");
const http = require("node:http");
const args = process.argv.slice(2);
if (args[0] === "dev") {
  fs.writeFileSync(${JSON.stringify(pidOutPath)}, String(process.pid));
  const addrIdx = args.indexOf("--addr");
  const addr = addrIdx >= 0 ? args[addrIdx + 1] : "127.0.0.1:18080";
  const [host, portRaw] = addr.split(":");
  const server = http.createServer((req, res) => {
    if (req.url === "/healthz") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ ok: true, version: ${JSON.stringify(versionTag)} }));
      return;
    }
    res.writeHead(404);
    res.end();
  });
  process.on("SIGTERM", () => server.close(() => process.exit(0)));
  server.listen(Number(portRaw), host, () => {
    process.stdout.write("READY\\n");
  });
} else {
  fs.appendFileSync(${JSON.stringify(callsLogPath)}, JSON.stringify(args) + "\\n");
  if (args[0] === "wt" && args[1] === "refresh-base") {
    process.stdout.write(JSON.stringify({ checked_out_commit: "abc123", rebuilt: false }));
  } else if (args[0] === "wt" && args[1] === "init") {
    process.stdout.write(JSON.stringify({ ok: true }));
  } else {
    process.stdout.write("ok\\n");
  }
  process.exit(0);
}
`,
            { mode: 0o755 },
          );
        };

        const fakeBinV1 = NodePath.join(binDirV1, "mabox");
        const fakeBinV2 = NodePath.join(binDirV2, "mabox");
        writeFakeMabox(fakeBinV1, pidV1Path, "v1");
        writeFakeMabox(fakeBinV2, pidV2Path, "v2");

        const prevEndpointEnv = readEnvValue("MABOX_ENDPOINT");
        setEnvValue("MABOX_ENDPOINT", undefined);
        let staleV1Pid: number | null = null;
        try {
          // 1. Start managed daemon v1 without explicit endpoint and keep it running outside
          //    Scope by spawning directly via runtime-recorded metadata (simulating a stale
          //    daemon left behind by an older Backchat release).
          const v1Port = yield* Effect.promise(allocateFreePort);
          const v1Endpoint = `http://127.0.0.1:${v1Port}`;
          const v1Daemon = NodeChildProcess.spawn(
            fakeBinV1,
            [
              "dev",
              "--addr",
              `127.0.0.1:${v1Port}`,
              "--state-dir",
              NodePath.join(stateDir, "mabox-state"),
            ],
            { stdio: ["ignore", "pipe", "ignore"] },
          );
          staleV1Pid = v1Daemon.pid ?? null;
          yield* waitForReadyLine(v1Daemon);
          const v1Stat = NodeFS.statSync(fakeBinV1);
          const daemonStateDir = NodePath.join(stateDir, "mabox-state");
          NodeFS.mkdirSync(daemonStateDir, { recursive: true });
          NodeFS.writeFileSync(
            NodePath.join(daemonStateDir, "daemon-runtime.json"),
            JSON.stringify({
              pid: staleV1Pid,
              endpoint: v1Endpoint,
              binaryPath: NodePath.resolve(fakeBinV1),
              binaryMtimeMs: v1Stat.mtimeMs,
              binarySize: v1Stat.size,
            }),
          );

          // 2. Boot runtime v2 (no explicit endpoint): must terminate stale v1 daemon PID,
          //    spawn v2, and route a legacy :8080 local anchor to the live v2 endpoint.
          const layerV2 = maboxRuntimeLayer.pipe(
            Layer.provide(
              Layer.succeed(MaboxRuntimeConfig, {
                binaryPath: fakeBinV2,
                baseDir,
                stateDir,
              }),
            ),
          );

          const { liveEndpoint } = yield* Effect.gen(function* () {
            const mabox = yield* MaboxRuntime;
            yield* mabox.ensureDaemon();
            const st = yield* mabox.status();

            const legacyAnchor = writeMaboxAnchorSync({
              version: 1,
              anchorDir: NodePath.join(baseDir, "legacy-wt"),
              repoRoot,
              worktreeName: "legacy-wt",
              branch: "t3/legacy-wt",
              baseRef: "main",
              mountPath: "/repo",
              endpoint: "http://127.0.0.1:8080",
              createdAt: "2026-12-14T00:00:00.000Z",
            });
            const res = yield* mabox.exec(legacyAnchor, {
              command: "echo",
              args: ["hello"],
            });
            expect(res.exitCode).toBe(0);
            return { liveEndpoint: st.endpoint };
          }).pipe(Effect.provide(layerV2), Effect.scoped);

          // Stale v1 PID must have been stopped and replaced by v2.
          expect(NodeFS.existsSync(pidV2Path)).toBe(true);
          const v2Pid = Number(NodeFS.readFileSync(pidV2Path, "utf8").trim());
          expect(v2Pid).not.toBe(staleV1Pid);
          expect(isPidAlive(staleV1Pid)).toBe(false);

          // Legacy :8080 anchor must have been routed to the live v2 managed endpoint (not :8080).
          const recordedCalls = NodeFS.readFileSync(callsLogPath, "utf8")
            .trim()
            .split("\n")
            .map((line) => JSON.parse(line) as ReadonlyArray<string>);
          const execCall = recordedCalls.find(
            (args) => args[0] === "wt" && args[1] === "exec" && args.at(-1) === "hello",
          );
          expect(execCall).toBeDefined();
          const epIdx = execCall!.indexOf("--endpoint");
          expect(execCall![epIdx + 1]).toBe(liveEndpoint);
          expect(liveEndpoint).not.toBe("http://127.0.0.1:8080");
        } finally {
          stopPidQuietly(staleV1Pid);
          setEnvValue("MABOX_ENDPOINT", prevEndpointEnv);
        }
      }),
  );

  it("resolves macOS GUI login session ids, matches daemon records, and detects Apple VZ helper failures", () => {
    expect(resolveCurrentMacosSecuritySessionId({ SECURITYSESSIONID: " 18746 " }, "darwin")).toBe(
      "18746",
    );
    expect(resolveCurrentMacosSecuritySessionId({ SECURITYSESSIONID: "   " }, "darwin")).toBeNull();
    expect(resolveCurrentMacosSecuritySessionId({}, "darwin")).toBeNull();
    expect(
      resolveCurrentMacosSecuritySessionId({ SECURITYSESSIONID: "18746" }, "linux"),
    ).toBeNull();

    expect(managedDaemonMatchesSession({ securitySessionId: "186b6" }, "18746", "darwin")).toBe(
      false,
    );
    expect(managedDaemonMatchesSession({ securitySessionId: null }, "18746", "darwin")).toBe(false);
    expect(managedDaemonMatchesSession({ securitySessionId: "18746" }, null, "darwin")).toBe(false);
    expect(managedDaemonMatchesSession({ securitySessionId: "18746" }, "18746", "darwin")).toBe(
      true,
    );
    expect(managedDaemonMatchesSession({ securitySessionId: null }, null, "darwin")).toBe(true);
    expect(managedDaemonMatchesSession({ securitySessionId: "186b6" }, "18746", "linux")).toBe(
      true,
    );
    expect(managedDaemonMatchesSession({ securitySessionId: null }, "18746", "linux")).toBe(true);

    expect(
      isRecoverableAppleVzDaemonError(
        "mabox: runtime operation failed: apple-vz control error: mabox-vz-helper exited early with status exit status: 1: mabox-vz-helper: VM startup failed: Internal Virtualization error. The virtual machine failed to start.",
      ),
    ).toBe(true);
    expect(isRecoverableAppleVzDaemonError("guest command exited with status 1")).toBe(false);
    expect(
      isRecoverableAppleVzDaemonError(
        "mabox: no isolated local sandbox runtime is ready; run mabox init",
      ),
    ).toBe(false);
    expect(isRecoverableAppleVzDaemonError("Timed out after 60000ms.")).toBe(false);
    expect(
      isRecoverableAppleVzDaemonError(
        "apple-vz control error: mabox-vz-helper exited early with status 1: invalid config",
      ),
    ).toBe(false);
  });

  effectIt.live(
    "replaces stale or legacy macOS session daemons and reuses matching session daemons",
    () =>
      Effect.gen(function* () {
        // oxlint-disable-next-line t3code/no-global-process-runtime -- macOS SECURITYSESSIONID binding only applies on darwin.
        if (NodeOS.platform() !== "darwin") {
          return;
        }

        const baseDir = makeTempDir("mabox-session-base-");
        const stateDir = makeTempDir("mabox-session-state-");
        const binDir = makeTempDir("mabox-session-bin-");
        const daemonStateDir = NodePath.join(stateDir, "mabox-state");
        const runtimeRecordPath = NodePath.join(daemonStateDir, "daemon-runtime.json");
        const spawnLogPath = NodePath.join(stateDir, "daemon-spawns.jsonl");

        const fakeBin = NodePath.join(binDir, "mabox");
        NodeFS.writeFileSync(
          fakeBin,
          `#!/usr/bin/env node
const fs = require("node:fs");
const http = require("node:http");
const args = process.argv.slice(2);
if (args[0] === "dev") {
  const addrIdx = args.indexOf("--addr");
  const addr = addrIdx >= 0 ? args[addrIdx + 1] : "127.0.0.1:18080";
  const [host, portRaw] = addr.split(":");
  fs.appendFileSync(
    ${JSON.stringify(spawnLogPath)},
    JSON.stringify({ pid: process.pid, endpoint: "http://" + addr }) + "\\n",
  );
  const server = http.createServer((req, res) => {
    if (req.url === "/healthz") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end('{"ok":true}');
      return;
    }
    res.writeHead(404);
    res.end();
  });
  process.on("SIGTERM", () => server.close(() => process.exit(0)));
  server.listen(Number(portRaw), host, () => {
    process.stdout.write("READY\\n");
  });
} else {
  process.exit(0);
}
`,
          { mode: 0o755 },
        );

        const binStat = NodeFS.statSync(fakeBin);
        const readSpawns = () =>
          NodeFS.existsSync(spawnLogPath)
            ? NodeFS.readFileSync(spawnLogPath, "utf8")
                .trim()
                .split("\n")
                .filter(Boolean)
                .map(
                  (line) => JSON.parse(line) as { readonly pid: number; readonly endpoint: string },
                )
            : [];

        const prevEndpointEnv = readEnvValue("MABOX_ENDPOINT");
        const prevSessionEnv = readEnvValue("SECURITYSESSIONID");
        setEnvValue("MABOX_ENDPOINT", undefined);
        setEnvValue("SECURITYSESSIONID", "18746");
        const orphanPids: number[] = [];

        const spawnExternalDaemon = (recordSessionId: string | null | undefined) =>
          Effect.gen(function* () {
            const port = yield* Effect.promise(allocateFreePort);
            const endpoint = `http://127.0.0.1:${port}`;
            const child = NodeChildProcess.spawn(
              fakeBin,
              ["dev", "--addr", `127.0.0.1:${port}`, "--state-dir", daemonStateDir],
              { stdio: ["ignore", "pipe", "ignore"] },
            );
            const pid = child.pid!;
            orphanPids.push(pid);
            yield* waitForReadyLine(child);
            NodeFS.mkdirSync(daemonStateDir, { recursive: true });
            const record: Record<string, unknown> = {
              pid,
              endpoint,
              binaryPath: NodePath.resolve(fakeBin),
              binaryMtimeMs: binStat.mtimeMs,
              binarySize: binStat.size,
            };
            if (recordSessionId !== undefined) {
              record.securitySessionId = recordSessionId;
            }
            NodeFS.writeFileSync(runtimeRecordPath, JSON.stringify(record));
            return { pid, endpoint, child };
          });

        const makeLayer = () =>
          maboxRuntimeLayer.pipe(
            Layer.provide(
              Layer.succeed(MaboxRuntimeConfig, {
                binaryPath: fakeBin,
                baseDir,
                stateDir,
              }),
            ),
          );

        try {
          // 1. Stale GUI login session id ("186b6" !== "18746") must stop and replace the daemon.
          const staleDaemon = yield* spawnExternalDaemon("186b6");
          const replacedFromStale = yield* Effect.gen(function* () {
            const mabox = yield* MaboxRuntime;
            yield* mabox.ensureDaemon();
            return JSON.parse(NodeFS.readFileSync(runtimeRecordPath, "utf8")) as {
              readonly pid: number;
              readonly endpoint: string;
              readonly securitySessionId: string | null;
            };
          }).pipe(Effect.provide(makeLayer()), Effect.scoped);

          expect(replacedFromStale.pid).not.toBe(staleDaemon.pid);
          expect(replacedFromStale.securitySessionId).toBe("18746");
          expect(isPidAlive(staleDaemon.pid)).toBe(false);

          // 2. Legacy daemon-runtime.json without securitySessionId must also be replaced.
          const legacyDaemon = yield* spawnExternalDaemon(undefined);
          const replacedFromLegacy = yield* Effect.gen(function* () {
            const mabox = yield* MaboxRuntime;
            yield* mabox.ensureDaemon();
            return JSON.parse(NodeFS.readFileSync(runtimeRecordPath, "utf8")) as {
              readonly pid: number;
              readonly endpoint: string;
              readonly securitySessionId: string | null;
            };
          }).pipe(Effect.provide(makeLayer()), Effect.scoped);

          expect(replacedFromLegacy.pid).not.toBe(legacyDaemon.pid);
          expect(replacedFromLegacy.securitySessionId).toBe("18746");
          expect(isPidAlive(legacyDaemon.pid)).toBe(false);

          // 3. Matching SECURITYSESSIONID ("18746") adopts the existing daemon without respawning,
          //    and closing the adopting scope cleans up the adopted PID via Effect.addFinalizer.
          const matchingDaemon = yield* spawnExternalDaemon("18746");
          const spawnsBeforeAdopt = readSpawns().length;
          const adoptedEndpoint = yield* Effect.gen(function* () {
            const mabox = yield* MaboxRuntime;
            yield* mabox.ensureDaemon();
            return (yield* mabox.status()).endpoint;
          }).pipe(Effect.provide(makeLayer()), Effect.scoped);

          expect(adoptedEndpoint).toBe(matchingDaemon.endpoint);
          expect(readSpawns().length).toBe(spawnsBeforeAdopt);
          expect(NodeFS.existsSync(runtimeRecordPath)).toBe(false);
          yield* waitForChildExit(matchingDaemon.child);
          expect(isPidAlive(matchingDaemon.pid)).toBe(false);
        } finally {
          for (const pid of orphanPids) {
            stopPidQuietly(pid);
          }
          setEnvValue("MABOX_ENDPOINT", prevEndpointEnv);
          setEnvValue("SECURITYSESSIONID", prevSessionEnv);
        }
      }),
  );

  effectIt.live(
    "coalesces concurrent Apple VZ startup failures into one daemon recycle and enforces recycle cooldown",
    () =>
      Effect.gen(function* () {
        const baseDir = makeTempDir("mabox-vz-heal-base-");
        const stateDir = makeTempDir("mabox-vz-heal-state-");
        const binDir = makeTempDir("mabox-vz-heal-bin-");
        const repoA = makeTempDir("mabox-vz-heal-repo-a-");
        const repoB = makeTempDir("mabox-vz-heal-repo-b-");
        for (const repo of [repoA, repoB]) {
          NodeFS.mkdirSync(NodePath.join(repo, ".mabox"), { recursive: true });
          NodeFS.writeFileSync(
            NodePath.join(repo, ".mabox", "workspace.toml"),
            "version = 1\n[runtime]\nbase_exclude = []\n",
          );
        }

        const genCounterPath = NodePath.join(stateDir, "gen-counter.txt");
        const spawnsLogPath = NodePath.join(stateDir, "spawns.jsonl");
        const failGen2FlagPath = NodePath.join(stateDir, "fail-gen2.flag");
        const vzErrorLine =
          "mabox: runtime operation failed: apple-vz control error: mabox-vz-helper exited early with status exit status: 1: mabox-vz-helper: VM startup failed: Internal Virtualization error. The virtual machine failed to start.\n";

        const fakeBin = NodePath.join(binDir, "mabox");
        NodeFS.writeFileSync(
          fakeBin,
          `#!/usr/bin/env node
const fs = require("node:fs");
const http = require("node:http");
const args = process.argv.slice(2);
const genCounterPath = ${JSON.stringify(genCounterPath)};
const spawnsLogPath = ${JSON.stringify(spawnsLogPath)};
const failGen2FlagPath = ${JSON.stringify(failGen2FlagPath)};
const vzErrorLine = ${JSON.stringify(vzErrorLine)};

if (args[0] === "dev") {
  const prev = fs.existsSync(genCounterPath)
    ? Number(fs.readFileSync(genCounterPath, "utf8").trim()) || 0
    : 0;
  const gen = prev + 1;
  fs.writeFileSync(genCounterPath, String(gen));
  const addrIdx = args.indexOf("--addr");
  const addr = addrIdx >= 0 ? args[addrIdx + 1] : "127.0.0.1:18080";
  const [host, portRaw] = addr.split(":");
  fs.appendFileSync(
    spawnsLogPath,
    JSON.stringify({ gen, pid: process.pid, endpoint: "http://" + addr }) + "\\n",
  );
  const server = http.createServer((req, res) => {
    if (req.url === "/healthz") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ ok: true, gen }));
      return;
    }
    if (req.url === "/gen") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ gen, pid: process.pid }));
      return;
    }
    res.writeHead(404);
    res.end();
  });
  process.on("SIGTERM", () => server.close(() => process.exit(0)));
  server.listen(Number(portRaw), host, () => {
    process.stdout.write("READY\\n");
  });
  return;
}

const epIdx = args.indexOf("--endpoint");
const endpoint = epIdx >= 0 ? args[epIdx + 1] : process.env.MABOX_ENDPOINT;
const req = http.get(endpoint + "/gen", (res) => {
  let body = "";
  res.on("data", (chunk) => { body += chunk; });
  res.on("end", () => {
    const info = JSON.parse(body);
    if (info.gen === 1 || (info.gen >= 2 && fs.existsSync(failGen2FlagPath))) {
      setTimeout(() => {
        process.stderr.write(vzErrorLine);
        process.exit(1);
      }, 25);
      return;
    }
    if (args[0] === "wt" && args[1] === "refresh-base") {
      process.stdout.write(JSON.stringify({
        backend: "block-ext4",
        checked_out_commit: "healed-commit",
        rebuilt: false,
        incremental_updated: false,
      }) + "\\n");
      process.exit(0);
    }
    process.stdout.write("ok\\n");
    process.exit(0);
  });
});
req.on("error", (err) => {
  process.stderr.write(String(err) + "\\n");
  process.exit(1);
});
`,
          { mode: 0o755 },
        );

        const prevEndpointEnv = readEnvValue("MABOX_ENDPOINT");
        setEnvValue("MABOX_ENDPOINT", undefined);

        const testLayer = maboxRuntimeLayer.pipe(
          Layer.provide(
            Layer.succeed(MaboxRuntimeConfig, {
              binaryPath: fakeBin,
              baseDir,
              stateDir,
            }),
          ),
        );

        const readSpawns = () =>
          NodeFS.readFileSync(spawnsLogPath, "utf8")
            .trim()
            .split("\n")
            .filter(Boolean)
            .map(
              (line) =>
                JSON.parse(line) as {
                  readonly gen: number;
                  readonly pid: number;
                  readonly endpoint: string;
                },
            );

        try {
          yield* Effect.gen(function* () {
            const mabox = yield* MaboxRuntime;
            yield* mabox.ensureDaemon();

            // Two concurrent callers fail on generation 1 and must coalesce into one daemon recycle.
            const [warmA, warmB] = yield* Effect.all(
              [
                mabox.warmProject({ repoRoot: repoA, baseRef: "main" }),
                mabox.warmProject({ repoRoot: repoB, baseRef: "main" }),
              ],
              { concurrency: "unbounded" },
            );
            expect(warmA.state).toBe("ready");
            expect(warmA.checkedOutCommit).toBe("healed-commit");
            expect(warmB.state).toBe("ready");
            expect(warmB.checkedOutCommit).toBe("healed-commit");

            const spawnsAfterHeal = readSpawns();
            expect(spawnsAfterHeal).toHaveLength(2);
            expect(isPidAlive(spawnsAfterHeal[0]!.pid)).toBe(false);
            expect(isPidAlive(spawnsAfterHeal[1]!.pid)).toBe(true);

            // If generation 2 also fails immediately within the 15s cooldown, fail fast without thrashing.
            NodeFS.writeFileSync(failGen2FlagPath, "1");
            const cooldownErr = yield* mabox
              .warmProject({ repoRoot: repoA, baseRef: "main", force: true })
              .pipe(Effect.flip);
            expect(cooldownErr._tag).toBe("MaboxCommandError");
            expect(cooldownErr.detail).toContain("Internal Virtualization error");

            const spawnsAfterCooldown = readSpawns();
            expect(spawnsAfterCooldown).toHaveLength(2);
            expect(isPidAlive(spawnsAfterCooldown[1]!.pid)).toBe(true);
          }).pipe(Effect.provide(testLayer), Effect.scoped);
        } finally {
          setEnvValue("MABOX_ENDPOINT", prevEndpointEnv);
        }
      }),
  );

  effectIt.live(
    "recycles daemon, cleans up staged worktree via wt rm --force, and retries wt fork --eager once on Apple VZ failure",
    () =>
      Effect.gen(function* () {
        const baseDir = makeTempDir("mabox-vz-fork-base-");
        const stateDir = makeTempDir("mabox-vz-fork-state-");
        const binDir = makeTempDir("mabox-vz-fork-bin-");
        const repoRoot = makeTempDir("mabox-vz-fork-repo-");
        NodeFS.mkdirSync(NodePath.join(repoRoot, ".mabox"), { recursive: true });
        NodeFS.writeFileSync(
          NodePath.join(repoRoot, ".mabox", "workspace.toml"),
          "version = 1\n[runtime]\nbase_exclude = []\n",
        );

        const genCounterPath = NodePath.join(stateDir, "gen-counter.txt");
        const spawnsLogPath = NodePath.join(stateDir, "spawns.jsonl");
        const callsLogPath = NodePath.join(stateDir, "cli-calls.jsonl");
        const stagedStatePath = NodePath.join(stateDir, "staged-worktrees.json");
        const vzErrorLine =
          "mabox: runtime operation failed: apple-vz control error: mabox-vz-helper exited early with status exit status: 1: mabox-vz-helper: VM startup failed: Internal Virtualization error. The virtual machine failed to start.\n";

        const fakeBin = NodePath.join(binDir, "mabox");
        NodeFS.writeFileSync(
          fakeBin,
          `#!/usr/bin/env node
const fs = require("node:fs");
const http = require("node:http");
const args = process.argv.slice(2);
const genCounterPath = ${JSON.stringify(genCounterPath)};
const spawnsLogPath = ${JSON.stringify(spawnsLogPath)};
const callsLogPath = ${JSON.stringify(callsLogPath)};
const stagedStatePath = ${JSON.stringify(stagedStatePath)};
const vzErrorLine = ${JSON.stringify(vzErrorLine)};

if (args[0] === "dev") {
  const prev = fs.existsSync(genCounterPath)
    ? Number(fs.readFileSync(genCounterPath, "utf8").trim()) || 0
    : 0;
  const gen = prev + 1;
  fs.writeFileSync(genCounterPath, String(gen));
  const addrIdx = args.indexOf("--addr");
  const addr = addrIdx >= 0 ? args[addrIdx + 1] : "127.0.0.1:18080";
  const [host, portRaw] = addr.split(":");
  fs.appendFileSync(
    spawnsLogPath,
    JSON.stringify({ gen, pid: process.pid, endpoint: "http://" + addr }) + "\\n",
  );
  const server = http.createServer((req, res) => {
    if (req.url === "/healthz") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ ok: true, gen }));
      return;
    }
    if (req.url === "/gen") {
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ gen, pid: process.pid }));
      return;
    }
    res.writeHead(404);
    res.end();
  });
  process.on("SIGTERM", () => server.close(() => process.exit(0)));
  server.listen(Number(portRaw), host, () => {
    process.stdout.write("READY\\n");
  });
  return;
}

const readStaged = () =>
  fs.existsSync(stagedStatePath) ? JSON.parse(fs.readFileSync(stagedStatePath, "utf8")) : [];
const writeStaged = (list) => fs.writeFileSync(stagedStatePath, JSON.stringify(list));

const epIdx = args.indexOf("--endpoint");
const endpoint = epIdx >= 0 ? args[epIdx + 1] : process.env.MABOX_ENDPOINT;
fs.appendFileSync(callsLogPath, JSON.stringify({ args, endpoint }) + "\\n");

if (args[0] === "wt" && args[1] === "rm") {
  const name = args[2];
  writeStaged(readStaged().filter((item) => item !== name));
  process.stdout.write(JSON.stringify({ removed: [name] }) + "\\n");
  process.exit(0);
}

if (args[0] === "wt" && args[1] === "exec") {
  process.stdout.write("ok\\n");
  process.exit(0);
}

const req = http.get(endpoint + "/gen", (res) => {
  let body = "";
  res.on("data", (chunk) => { body += chunk; });
  res.on("end", () => {
    const info = JSON.parse(body);
    if (args[0] === "wt" && args[1] === "fork") {
      const name = args[2];
      const staged = readStaged();
      if (staged.includes(name)) {
        process.stderr.write("AlreadyExists: worktree '" + name + "' already exists\\n");
        process.exit(1);
      }
      staged.push(name);
      writeStaged(staged);
      if (info.gen === 1 && args.includes("--eager")) {
        process.stderr.write(vzErrorLine);
        process.exit(1);
      }
      process.stdout.write(JSON.stringify({
        worktree: {
          name,
          state: "running",
          mount_path: "/repo",
          sandbox_id: "sb-recovered-1",
        },
      }) + "\\n");
      process.exit(0);
    }
    process.exit(0);
  });
});
req.on("error", (err) => {
  process.stderr.write(String(err) + "\\n");
  process.exit(1);
});
`,
          { mode: 0o755 },
        );

        const prevEndpointEnv = readEnvValue("MABOX_ENDPOINT");
        setEnvValue("MABOX_ENDPOINT", undefined);

        const testLayer = maboxRuntimeLayer.pipe(
          Layer.provide(
            Layer.succeed(MaboxRuntimeConfig, {
              binaryPath: fakeBin,
              baseDir,
              stateDir,
            }),
          ),
        );

        try {
          const forked = yield* Effect.gen(function* () {
            const mabox = yield* MaboxRuntime;
            return yield* mabox.forkWorktree({
              repoRoot,
              baseRef: "main",
              branch: "t3/eager-recover",
              worktreeName: "eager-recover",
              eager: true,
            });
          }).pipe(Effect.provide(testLayer), Effect.scoped);

          expect(forked.worktreeName).toBe("eager-recover");
          expect(forked.sandboxId).toBe("sb-recovered-1");
          expect(forked.state).toBe("running");

          const spawns = NodeFS.readFileSync(spawnsLogPath, "utf8")
            .trim()
            .split("\n")
            .filter(Boolean)
            .map(
              (line) =>
                JSON.parse(line) as {
                  readonly gen: number;
                  readonly pid: number;
                  readonly endpoint: string;
                },
            );
          expect(spawns).toHaveLength(2);
          expect(isPidAlive(spawns[0]!.pid)).toBe(false);
          expect(forked.anchor.endpoint).toBe(spawns[1]!.endpoint);

          const calls = NodeFS.readFileSync(callsLogPath, "utf8")
            .trim()
            .split("\n")
            .filter(Boolean)
            .map(
              (line) =>
                JSON.parse(line) as {
                  readonly args: ReadonlyArray<string>;
                  readonly endpoint: string;
                },
            );
          const firstForkIdx = calls.findIndex((c) => c.args[0] === "wt" && c.args[1] === "fork");
          const rmIdx = calls.findIndex(
            (c) =>
              c.args[0] === "wt" &&
              c.args[1] === "rm" &&
              c.args[2] === "eager-recover" &&
              c.args.includes("--force"),
          );
          const secondForkIdx = calls.findIndex(
            (c, idx) => idx > firstForkIdx && c.args[0] === "wt" && c.args[1] === "fork",
          );
          expect(firstForkIdx).toBeGreaterThan(-1);
          expect(rmIdx).toBeGreaterThan(firstForkIdx);
          expect(secondForkIdx).toBeGreaterThan(rmIdx);
          expect(calls[secondForkIdx]!.endpoint).toBe(spawns[1]!.endpoint);
        } finally {
          setEnvValue("MABOX_ENDPOINT", prevEndpointEnv);
        }
      }),
  );
});
