// @effect-diagnostics nodeBuiltinImport:off -- unit test creates temp directories, mock CLI script, and loopback health server.
import * as NodeFS from "node:fs";
import * as NodeHttp from "node:http";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { it as effectIt } from "@effect/vitest";
import { afterEach, describe, expect, it } from "vite-plus/test";

import {
  DEFAULT_MABOX_GUEST_MOUNT_PATH,
  MABOX_ANCHOR_FILENAME,
  MaboxRuntime,
  MaboxRuntimeConfig,
  findMaboxAnchorSync,
  formatMaboxAgentInstructions,
  invalidateMaboxAnchorCache,
  isMaboxWorkspaceSync,
  layer as maboxRuntimeLayer,
  resolveGuestPath,
  resolveMaboxAnchorDir,
  sanitizeMaboxWorktreeName,
  translateGitArgsForGuest,
  translateGitOutputForHost,
  writeMaboxAnchorSync,
  type MaboxWorkspaceAnchor,
} from "./index.ts";

const tempDirs: string[] = [];

function makeTempDir(prefix: string): string {
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), prefix));
  tempDirs.push(dir);
  return dir;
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
});

describe("MaboxRuntime service", () => {
  effectIt.effect(
    "runs status, fork, exec, read/write, diff, step, rollback, publish, and remove against mabox CLI",
    () =>
      Effect.gen(function* () {
        const baseDir = makeTempDir("mabox-rt-base-");
        const repoRoot = makeTempDir("mabox-rt-repo-");
        const guestFsDir = makeTempDir("mabox-rt-guest-");
        const binDir = makeTempDir("mabox-rt-bin-");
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

          yield* mabox.removeWorktree(forked.worktreePath);
          expect(NodeFS.existsSync(forked.worktreePath)).toBe(false);
        }).pipe(Effect.provide(testLayer));
      }).pipe(Effect.scoped),
  );
});
