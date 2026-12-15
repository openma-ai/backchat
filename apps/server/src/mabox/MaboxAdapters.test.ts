import * as MaboxRuntime from "@t3tools/mabox-runtime";
import * as PtyAdapter from "@t3tools/shared/PtyAdapter";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as NodePath from "@effect/platform-node/NodePath";
import * as Redacted from "effect/Redacted";
import * as Sink from "effect/Sink";
import * as Stream from "effect/Stream";
import { ChildProcess, ChildProcessSpawner } from "effect/process";
import { describe, expect, it } from "@effect/vitest";

import * as MaboxAgentSpawner from "./MaboxAgentSpawner.ts";
import * as MaboxPtyAdapter from "./MaboxPtyAdapter.ts";
import * as MaboxVcsProcess from "./MaboxVcsProcess.ts";
import * as MaboxWorkspaceLayer from "./MaboxWorkspaceLayer.ts";
import * as VcsProcess from "../vcs/VcsProcess.ts";
import * as WorkspaceFileSystem from "../workspace/WorkspaceFileSystem.ts";

const sampleAnchor: MaboxRuntime.MaboxWorkspaceAnchor = {
  version: 1,
  anchorDir: "/tmp/t3-mabox-test/mabox-workspaces/demo/wt-1",
  repoRoot: "/tmp/t3-mabox-test/repo",
  worktreeName: "wt-1",
  branch: "mabox/wt-1",
  baseRef: "main",
  mountPath: "/repo",
  createdAt: "2026-01-01T00:00:00.000Z",
};

const makeFakeMaboxRuntime = (overrides?: Partial<MaboxRuntime.MaboxRuntime["Service"]>) => {
  const execCalls: Array<MaboxRuntime.MaboxExecInput> = [];
  const ensureSandboxCalls: Array<string> = [];
  const defaultShape: MaboxRuntime.MaboxRuntime["Service"] = {
    findAnchor: (cwd) => (cwd.startsWith(sampleAnchor.anchorDir) ? sampleAnchor : null),
    status: () =>
      Effect.succeed({
        available: true,
        binaryPath: "/usr/local/bin/mabox",
        endpoint: "http://127.0.0.1:4183",
        daemonHealthy: true,
        runtimeBackend: "vz",
        detail: null,
        artifactsReady: true,
        helperReady: true,
        kernelPath: "/Users/test/.mabox/artifacts/vmlinux",
        rootfsPath: "/Users/test/.mabox/artifacts/rootfs.ext4",
        initState: "idle" as const,
        initDetail: null,
        guestAgents: MaboxRuntime.ALL_MABOX_GUEST_AGENT_KINDS.map((kind) => ({
          kind,
          installed: true,
          hostPath: `/tmp/guest-agents/${kind}`,
        })),
      }),
    initialize: () =>
      Effect.succeed({
        available: true,
        binaryPath: "/usr/local/bin/mabox",
        endpoint: "http://127.0.0.1:4183",
        daemonHealthy: true,
        runtimeBackend: "vz",
        detail: null,
        artifactsReady: true,
        helperReady: true,
        kernelPath: "/Users/test/.mabox/artifacts/vmlinux",
        rootfsPath: "/Users/test/.mabox/artifacts/rootfs.ext4",
        initState: "succeeded" as const,
        initDetail: "Ready",
        guestAgents: MaboxRuntime.ALL_MABOX_GUEST_AGENT_KINDS.map((kind) => ({
          kind,
          installed: true,
          hostPath: `/tmp/guest-agents/${kind}`,
        })),
      }),
    listWorktrees: () => Effect.succeed([]),
    logSteps: (anchor) => Effect.succeed({ worktreeName: anchor.worktreeName, steps: [] }),
    forkFromWorktree: (anchor, options) => {
      const worktreeName = options?.name ?? "wt-forked";
      const branch = `mabox/${worktreeName}`;
      return Effect.succeed({
        anchor: {
          ...sampleAnchor,
          worktreeName,
          branch,
        },
        worktreeName,
        worktreePath: `/tmp/t3-mabox-test/mabox-workspaces/demo/${worktreeName}`,
        branch,
        parentWorktree: anchor.worktreeName,
      });
    },
    ensureDaemon: () => Effect.void,
    warmRuntime: () => Effect.void,
    warmProject: (input) =>
      Effect.succeed({
        repoRoot: input.repoRoot,
        state: "ready" as const,
        detail: "Base disk image is ready.",
        baseRef: input.baseRef ?? null,
        checkedOutCommit: "abc123",
        updatedAt: "2026-01-01T00:00:00.000Z",
      }),
    projectWarmStatus: (repoRoot) => ({
      repoRoot,
      state: "ready" as const,
      detail: "Base disk image is ready.",
      baseRef: null,
      checkedOutCommit: "abc123",
      updatedAt: "2026-01-01T00:00:00.000Z",
    }),
    ensureSandboxRunning: (anchor) =>
      Effect.sync(() => {
        ensureSandboxCalls.push(anchor.anchorDir);
      }),
    prepareWorkspace: () =>
      Effect.succeed({
        anchor: sampleAnchor,
        worktreePath: sampleAnchor.anchorDir,
        branch: sampleAnchor.branch,
        worktreeName: sampleAnchor.worktreeName,
        sandboxId: "sb-1",
        state: "running",
      }),
    forkWorktree: () =>
      Effect.succeed({
        anchor: sampleAnchor,
        worktreePath: sampleAnchor.anchorDir,
        branch: sampleAnchor.branch,
        worktreeName: sampleAnchor.worktreeName,
        sandboxId: "sb-1",
        state: "staged",
      }),
    renameBranch: (_anchor, input) => Effect.succeed({ branch: input.newBranch }),
    exec: (_anchor, options) => {
      execCalls.push(options);
      return Effect.succeed({
        exitCode: 0,
        stdout: "/repo\n",
        stderr: "",
        stdoutTruncated: false,
        stderrTruncated: false,
      });
    },
    readFile: (_anchor, relativePath) =>
      Effect.succeed({
        relativePath,
        contents: "hello from microvm",
        byteLength: 18,
        truncated: false,
        exists: true,
        isBinary: false,
      }),
    writeFile: (_anchor, relativePath) => Effect.succeed({ relativePath }),
    statPath: () => Effect.succeed({ kind: "file" as const, byteLength: 18 }),
    listFiles: () => Effect.succeed([{ path: "src/index.ts", kind: "file" as const }]),
    searchContents: () => Effect.succeed([]),
    diff: () =>
      Effect.succeed({
        worktreeName: "wt-1",
        filesChanged: 1,
        insertions: 1,
        deletions: 0,
        added: ["a.txt"],
        modified: [],
        deleted: [],
        patch: "diff --git a/a.txt b/a.txt",
      }),
    step: (_anchor, message) =>
      Effect.succeed({
        worktreeName: "wt-1",
        stepIndex: 1,
        commitSha: "abc1234",
        message,
      }),
    rollback: (_anchor, _step) => Effect.succeed({ worktreeName: "wt-1", detail: "rolled back" }),
    publish: () =>
      Effect.succeed({
        mode: "branch" as const,
        branch: "mabox/wt-1",
        commitSha: "def5678",
        filesChanged: 1,
        insertions: 1,
        deletions: 0,
        patch: null,
      }),
    startPreview: (_anchor, options) =>
      Effect.succeed({
        worktreeName: "wt-1",
        guestPort: options.guestPort,
        hostPort: options.hostPort ?? 41830,
        url: `http://127.0.0.1:${options.hostPort ?? 41830}`,
      }),
    listPreviews: (anchor) => Effect.succeed({ worktreeName: anchor.worktreeName, forwards: [] }),
    stopPreview: () => Effect.succeed(true),
    stopPreviews: () => Effect.void,
    removeWorktree: () => Effect.void,
    removeWorktreeByName: () => Effect.void,
    buildShellSpawnSpec: (anchor, options) => ({
      executable: "/usr/local/bin/mabox",
      args: ["wt", "shell", anchor.worktreeName, "--cwd", "/repo"],
      cwd: options?.cwd ?? anchor.anchorDir,
      env: { MABOX_ENDPOINT: "http://127.0.0.1:4183" },
    }),
    listGuestAgents: () =>
      MaboxRuntime.ALL_MABOX_GUEST_AGENT_KINDS.map((kind) => ({
        kind,
        installed: true,
        hostPath: `/tmp/guest-agents/${kind}`,
      })),
    ensureGuestAgent: (kind) => Effect.succeed(`/tmp/guest-agents/${kind}`),
    buildPipeSpawnSpec: (anchor, invocation) => ({
      executable: "/usr/local/bin/mabox",
      args: [
        "wt",
        "pipe",
        anchor.worktreeName,
        "--cwd",
        invocation.cwd,
        "--",
        invocation.program,
        ...invocation.args,
      ],
      cwd: anchor.repoRoot,
      env: { MABOX_ENDPOINT: "http://127.0.0.1:4183" },
    }),
    ...overrides,
  };
  return {
    execCalls,
    ensureSandboxCalls,
    layer: Layer.succeed(MaboxRuntime.MaboxRuntime, MaboxRuntime.MaboxRuntime.of(defaultShape)),
  };
};

describe("Mabox server Effect-TS service decorators", () => {
  it.effect("routes MaboxPtyAdapter spawns through mabox wt shell", () =>
    Effect.gen(function* () {
      const spawns: Array<PtyAdapter.PtySpawnInput> = [];
      const fakeInner = Layer.succeed(
        PtyAdapter.PtyAdapter,
        PtyAdapter.PtyAdapter.of({
          spawn: (input) => {
            spawns.push(input);
            return Effect.succeed({
              pid: 1234,
              write: () => {},
              resize: () => {},
              kill: () => {},
              onData: () => () => {},
              onExit: () => () => {},
            });
          },
        }),
      );
      const fakeMabox = makeFakeMaboxRuntime();
      const layer = MaboxPtyAdapter.layer.pipe(
        Layer.provide(fakeInner),
        Layer.provide(fakeMabox.layer),
      );

      yield* Effect.gen(function* () {
        const pty = yield* PtyAdapter.PtyAdapter;
        yield* pty.spawn({
          shell: "/bin/zsh",
          cwd: sampleAnchor.anchorDir,
          cols: 80,
          rows: 24,
          env: { PATH: "/usr/bin" },
        });
        yield* pty.spawn({
          shell: "/bin/zsh",
          cwd: "/tmp/regular-host-workspace",
          cols: 80,
          rows: 24,
          env: { PATH: "/usr/bin" },
        });
      }).pipe(Effect.provide(layer));

      expect(spawns).toHaveLength(2);
      expect(fakeMabox.ensureSandboxCalls).toEqual([sampleAnchor.anchorDir]);
      expect(spawns[0]?.shell).toBe("/usr/local/bin/mabox");
      expect(spawns[0]?.args).toEqual(["wt", "shell", "wt-1", "--cwd", "/repo"]);
      expect(spawns[1]?.shell).toBe("/bin/zsh");
      expect(spawns[1]?.args).toBeUndefined();
    }),
  );

  it.effect("routes git commands in MaboxVcsProcess into the microVM and translates paths", () =>
    Effect.gen(function* () {
      const hostCalls: Array<VcsProcess.VcsProcessInput> = [];
      const fakeInner = Layer.succeed(
        VcsProcess.VcsProcess,
        VcsProcess.VcsProcess.of({
          run: (input) => {
            hostCalls.push(input);
            return Effect.succeed({
              exitCode: ChildProcessSpawner.ExitCode(0),
              stdout: "host-output",
              stderr: "",
              stdoutTruncated: false,
              stderrTruncated: false,
              stdoutInvalidUtf8: false,
              stderrInvalidUtf8: false,
            });
          },
        }),
      );
      const fakeMabox = makeFakeMaboxRuntime();
      const layer = MaboxVcsProcess.layer.pipe(
        Layer.provide(fakeInner),
        Layer.provide(fakeMabox.layer),
      );

      const results = yield* Effect.gen(function* () {
        const vcs = yield* VcsProcess.VcsProcess;
        const vmOut = yield* vcs.run({
          operation: "rev-parse",
          command: "git",
          cwd: sampleAnchor.anchorDir,
          args: ["rev-parse", "--show-toplevel"],
          timeoutMs: 5_000,
        });
        const hostOut = yield* vcs.run({
          operation: "rev-parse",
          command: "git",
          cwd: "/tmp/regular-host-workspace",
          args: ["rev-parse", "--show-toplevel"],
        });
        return { vmOut, hostOut };
      }).pipe(Effect.provide(layer));

      expect(fakeMabox.ensureSandboxCalls).toEqual([sampleAnchor.anchorDir]);
      expect(fakeMabox.execCalls).toHaveLength(1);
      expect(fakeMabox.execCalls[0]?.command).toBe("git");
      expect(fakeMabox.execCalls[0]?.timeoutMs).toBe(5_000);
      expect(results.vmOut.stdout).toBe(`${sampleAnchor.anchorDir}\n`);
      expect(hostCalls).toHaveLength(1);
      expect(results.hostOut.stdout).toBe("host-output");
    }),
  );

  it.effect("routes MaboxWorkspaceFileSystem reads into the microVM", () =>
    Effect.gen(function* () {
      const fakeInner = Layer.succeed(
        WorkspaceFileSystem.WorkspaceFileSystem,
        WorkspaceFileSystem.WorkspaceFileSystem.of({
          getMetadata: () => Effect.succeed({ entries: [null] }),
          readFile: (input) =>
            Effect.succeed({
              relativePath: input.relativePath,
              contents: "host-file",
              byteLength: 9,
              truncated: false,
            }),
          writeFile: (input) => Effect.succeed({ relativePath: input.relativePath }),
        }),
      );
      const fakeMabox = makeFakeMaboxRuntime();
      const layer = MaboxWorkspaceLayer.layerWorkspaceFileSystem.pipe(
        Layer.provide(fakeInner),
        Layer.provide(fakeMabox.layer),
        Layer.provide(NodePath.layer),
      );

      const { vmFile, hostFile } = yield* Effect.gen(function* () {
        const fs = yield* WorkspaceFileSystem.WorkspaceFileSystem;
        const vm = yield* fs.readFile({
          cwd: sampleAnchor.anchorDir,
          relativePath: "README.md",
        });
        const host = yield* fs.readFile({
          cwd: "/tmp/regular-host-workspace",
          relativePath: "README.md",
        });
        return { vmFile: vm, hostFile: host };
      }).pipe(Effect.provide(layer));

      expect(vmFile.contents).toBe("hello from microvm");
      expect(hostFile.contents).toBe("host-file");
    }),
  );

  it.effect(
    "routes Antigravity/Pi/Droid spawns through MaboxAgentSpawner with JSON-line path translation",
    () =>
      Effect.gen(function* () {
        const spawned: Array<{
          readonly command: string;
          readonly args: ReadonlyArray<string>;
          readonly detached?: boolean;
        }> = [];
        const stdinWrites: string[] = [];
        const decoder = new TextDecoder();
        const encoder = new TextEncoder();

        const fakeInner = Layer.succeed(
          ChildProcessSpawner.ChildProcessSpawner,
          ChildProcessSpawner.make((command) => {
            if (ChildProcess.isStandardCommand(command)) {
              spawned.push({
                command: command.command,
                args: command.args.map((arg) =>
                  Redacted.isRedacted(arg) ? String(Redacted.value(arg)) : arg,
                ),
                ...(command.options.detached === undefined
                  ? {}
                  : { detached: command.options.detached }),
              });
            }
            const stdoutLine = `${JSON.stringify({ jsonrpc: "2.0", params: { file: "/repo/a.ts" } })}\n`;
            const half = Math.floor(stdoutLine.length / 2);
            return Effect.succeed(
              ChildProcessSpawner.makeHandle({
                pid: ChildProcessSpawner.ProcessId(4242),
                exitCode: Effect.succeed(ChildProcessSpawner.ExitCode(0)),
                exitStatus: Effect.succeed({
                  _tag: "Exited",
                  code: ChildProcessSpawner.ExitCode(0),
                }),
                isRunning: Effect.succeed(true),
                kill: () => Effect.void,
                stdin: Sink.forEach((chunk: Uint8Array) =>
                  Effect.sync(() => {
                    stdinWrites.push(decoder.decode(chunk));
                  }),
                ),
                stdout: Stream.fromIterable([
                  encoder.encode(stdoutLine.slice(0, half)),
                  encoder.encode(stdoutLine.slice(half)),
                ]),
                stderr: Stream.empty,
                all: Stream.empty,
                getInputFd: () => Sink.drain,
                getOutputFd: () => Stream.empty,
                unref: Effect.succeed(Effect.void),
              }),
            );
          }),
        );
        const fakeMabox = makeFakeMaboxRuntime();
        const layer = MaboxAgentSpawner.layer.pipe(
          Layer.provide(fakeInner),
          Layer.provide(fakeMabox.layer),
        );

        const decodedStdout = yield* Effect.gen(function* () {
          const spawner = yield* ChildProcessSpawner.ChildProcessSpawner;
          const vmHandle = yield* spawner.spawn(
            ChildProcess.make("/Users/test/.t3/antigravity", ["acp"], {
              cwd: sampleAnchor.anchorDir,
              detached: true,
            }),
          );
          const req = `${JSON.stringify({ jsonrpc: "2.0", id: 1, method: "session/new", params: { cwd: sampleAnchor.anchorDir } })}\n`;
          yield* Stream.make(encoder.encode(req)).pipe(Stream.run(vmHandle.stdin));
          const chunks = yield* Stream.runCollect(vmHandle.stdout);
          yield* spawner.spawn(
            ChildProcess.make("/Users/test/.t3/antigravity", ["acp"], {
              cwd: "/tmp/regular-host-workspace",
            }),
          );
          return [...chunks].map((chunk) => decoder.decode(chunk)).join("");
        }).pipe(Effect.provide(layer), Effect.scoped);

        expect(spawned).toHaveLength(2);
        expect(spawned[0]?.command).toBe("/usr/local/bin/mabox");
        expect(spawned[0]?.args.slice(0, 6)).toEqual([
          "wt",
          "pipe",
          "wt-1",
          "--cwd",
          "/repo",
          "--",
        ]);
        expect(spawned[0]?.args[6]).toBe("/opt/t3-agents/antigravity/antigravity");
        expect(spawned[0]?.detached).toBe(true);
        expect(spawned[1]?.command).toBe("/Users/test/.t3/antigravity");

        expect(JSON.parse(stdinWrites.join("")).params.cwd).toBe("/repo");
        expect(JSON.parse(decodedStdout).params.file).toBe(`${sampleAnchor.anchorDir}/a.ts`);
        expect(MaboxRuntime.getActiveMaboxGuestAgent(sampleAnchor.anchorDir)).toBe("antigravity");

        // Codex app-server spawns inside a Mabox anchor also route through mabox wt pipe.
        yield* Effect.gen(function* () {
          const spawner = yield* ChildProcessSpawner.ChildProcessSpawner;
          yield* spawner.spawn(
            ChildProcess.make("/opt/homebrew/bin/codex", ["app-server"], {
              cwd: sampleAnchor.anchorDir,
            }),
          );
        }).pipe(Effect.provide(layer), Effect.scoped);

        expect(spawned).toHaveLength(3);
        expect(fakeMabox.ensureSandboxCalls).toEqual([
          sampleAnchor.anchorDir,
          sampleAnchor.anchorDir,
        ]);
        expect(spawned[2]?.command).toBe("/usr/local/bin/mabox");
        expect(spawned[2]?.args[6]).toBe("/opt/t3-agents/codex/codex");
        expect(spawned[2]?.args[7]).toBe("app-server");
        expect(MaboxRuntime.getActiveMaboxGuestAgent(sampleAnchor.anchorDir)).toBe("codex");
      }),
  );
});
