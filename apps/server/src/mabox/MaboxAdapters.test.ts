import * as MaboxRuntime from "@t3tools/mabox-runtime";
import * as PtyAdapter from "@t3tools/shared/PtyAdapter";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as NodePath from "@effect/platform-node/NodePath";
import { ChildProcessSpawner } from "effect/process";
import { describe, expect, it } from "@effect/vitest";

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

const makeFakeMaboxRuntime = (overrides?: Partial<MaboxRuntime.MaboxRuntimeShape>) => {
  const execCalls: Array<MaboxRuntime.MaboxExecOptions> = [];
  const defaultShape: MaboxRuntime.MaboxRuntimeShape = {
    findAnchor: (cwd) => (cwd.startsWith(sampleAnchor.anchorDir) ? sampleAnchor : null),
    status: () =>
      Effect.succeed({
        available: true,
        binaryPath: "/usr/local/bin/mabox",
        endpoint: "http://127.0.0.1:4183",
        daemonHealthy: true,
        runtimeBackend: "vz",
        detail: null,
      }),
    ensureDaemon: () => Effect.succeed("http://127.0.0.1:4183"),
    forkWorktree: () => Effect.succeed(sampleAnchor),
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
    statPath: () => Effect.succeed({ kind: "file", byteLength: 18 }),
    listFiles: () => Effect.succeed([{ path: "src/index.ts", kind: "file" }]),
    searchContents: () => Effect.succeed([]),
    diff: () =>
      Effect.succeed({
        worktreeName: "wt-1",
        summary: "1 file changed",
        patch: "diff --git a/a.txt b/a.txt",
        files: ["a.txt"],
      }),
    step: (_anchor, message) => Effect.succeed({ worktreeName: "wt-1", message, output: "step 1" }),
    rollback: (_anchor, step) =>
      Effect.succeed({ worktreeName: "wt-1", step: step ?? null, output: "rolled back" }),
    publish: () =>
      Effect.succeed({
        worktreeName: "wt-1",
        mode: "branch",
        branch: "mabox/wt-1",
        output: "published",
      }),
    startPreview: (_anchor, options) =>
      Effect.succeed({
        worktreeName: "wt-1",
        guestPort: options.guestPort,
        hostPort: options.hostPort ?? 41830,
        url: `http://127.0.0.1:${options.hostPort ?? 41830}`,
      }),
    stopPreviews: () => Effect.void,
    removeWorktree: () => Effect.void,
    buildShellSpawnSpec: (anchor, options) => ({
      executable: "/usr/local/bin/mabox",
      args: ["wt", "shell", anchor.worktreeName, "--cwd", "/repo"],
      cwd: options?.cwd ?? anchor.anchorDir,
      env: { MABOX_ENDPOINT: "http://127.0.0.1:4183" },
    }),
    ...overrides,
  };
  return {
    execCalls,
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
        });
        const hostOut = yield* vcs.run({
          operation: "rev-parse",
          command: "git",
          cwd: "/tmp/regular-host-workspace",
          args: ["rev-parse", "--show-toplevel"],
        });
        return { vmOut, hostOut };
      }).pipe(Effect.provide(layer));

      expect(fakeMabox.execCalls).toHaveLength(1);
      expect(fakeMabox.execCalls[0]?.command).toBe("git");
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
});
