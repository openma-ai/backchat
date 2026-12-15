import * as MaboxRuntime from "@t3tools/mabox-runtime";
import { VcsProcessExitError, VcsProcessSpawnError, type VcsError } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { ChildProcessSpawner } from "effect/process";

import * as VcsProcess from "../vcs/VcsProcess.ts";

/**
 * Decorates VcsProcess so git operations targeting a Mabox anchor workspace
 * execute directly inside the microVM `/repo` mount and translate paths back.
 */
export const layer = Layer.effect(
  VcsProcess.VcsProcess,
  Effect.gen(function* () {
    const inner = yield* VcsProcess.VcsProcess;
    const mabox = yield* MaboxRuntime.MaboxRuntime;

    return VcsProcess.VcsProcess.of({
      run: Effect.fn("MaboxVcsProcess.run")(function* (
        input: VcsProcess.VcsProcessInput,
      ): Effect.fn.Return<VcsProcess.VcsProcessOutput, VcsError> {
        if (input.command !== "git") {
          return yield* inner.run(input);
        }
        const anchor = mabox.findAnchor(input.cwd);
        if (anchor === null) {
          return yield* inner.run(input);
        }

        const baseError = {
          operation: input.operation,
          command: input.command,
          cwd: input.cwd,
          argumentCount: input.args.length,
        };
        const guestArgs = [
          "-c",
          "safe.directory=*",
          "-c",
          "gc.auto=0",
          "-c",
          "maintenance.auto=false",
          ...MaboxRuntime.translateGitArgsForGuest(anchor, input.args),
        ];

        // Cold-start / wake the microVM outside the caller's VCS command timeout so short
        // host probes (e.g. 5s `probeWorkTree`) never race a staged or idle-evicted VM boot.
        yield* mabox.ensureSandboxRunning(anchor).pipe(
          Effect.mapError(
            (cause) =>
              new VcsProcessSpawnError({
                ...baseError,
                cause,
              }),
          ),
        );

        const result = yield* mabox
          .exec(anchor, {
            command: "git",
            args: guestArgs,
            cwd: input.cwd,
            env: {
              LANGUAGE: "C",
              ...input.env,
            },
            ...(input.stdin !== undefined ? { stdin: input.stdin } : {}),
            ...(input.timeoutMs !== undefined ? { timeoutMs: input.timeoutMs } : {}),
            ...(input.maxOutputBytes !== undefined ? { maxOutputBytes: input.maxOutputBytes } : {}),
            ...(input.onStdoutChunk !== undefined ? { onStdoutChunk: input.onStdoutChunk } : {}),
          })
          .pipe(
            Effect.mapError(
              (cause) =>
                new VcsProcessSpawnError({
                  ...baseError,
                  cause,
                }),
            ),
          );

        if (!input.allowNonZeroExit && result.exitCode !== 0) {
          const failureKind = input.classifyFailure?.(result.stderr) ?? "command-failed";
          return yield* VcsProcessExitError.fromProcessExit(
            baseError,
            {
              exitCode: result.exitCode,
              stderr: result.stderr,
              stderrTruncated: result.stderrTruncated,
            },
            failureKind,
            {
              retryable: false,
              ...(input.notFoundDetail === undefined
                ? {}
                : { notFoundDetail: input.notFoundDetail }),
            },
          );
        }

        return {
          exitCode: ChildProcessSpawner.ExitCode(result.exitCode),
          stdout: MaboxRuntime.translateGitOutputForHost(anchor, result.stdout),
          stderr: MaboxRuntime.translateGitOutputForHost(anchor, result.stderr),
          stdoutTruncated: result.stdoutTruncated,
          stderrTruncated: result.stderrTruncated,
          stdoutInvalidUtf8: false,
          stderrInvalidUtf8: false,
        } satisfies VcsProcess.VcsProcessOutput;
      }),
    });
  }),
);
