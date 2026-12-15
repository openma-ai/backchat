import * as MaboxRuntime from "@t3tools/mabox-runtime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as PlatformError from "effect/PlatformError";
import * as Redacted from "effect/Redacted";
import * as Sink from "effect/Sink";
import * as Stream from "effect/Stream";
import * as ChildProcess from "effect/process/ChildProcess";
import * as ChildProcessSpawner from "effect/process/ChildProcessSpawner";

const utf8Encoder = new TextEncoder();

function extractPlainEnv(
  env: ChildProcess.CommandOptions["env"],
): Record<string, string | undefined> | undefined {
  if (env === undefined) return undefined;
  const plain: Record<string, string | undefined> = {};
  for (const [key, value] of Object.entries(env)) {
    if (value === undefined) continue;
    plain[key] = Redacted.isRedacted(value) ? String(Redacted.value(value)) : value;
  }
  return plain;
}

/**
 * Stateful UTF-8 line rewriter that buffers partial lines across chunk boundaries
 * and rewrites each complete `\n`-terminated JSON-RPC / ACP / Pi record.
 */
function makeLineRewriter(
  rewriteLine: (line: string) => string,
): (chunk: Uint8Array) => Uint8Array {
  const decoder = new TextDecoder("utf-8");
  let remainder = "";
  return (chunk: Uint8Array): Uint8Array => {
    if (chunk.byteLength === 0) return chunk;
    const text = remainder + decoder.decode(chunk, { stream: true });
    let start = 0;
    let out = "";
    while (true) {
      const nl = text.indexOf("\n", start);
      if (nl === -1) break;
      const rawLine = text.slice(start, nl);
      const hasCr = rawLine.endsWith("\r");
      const cleanLine = hasCr ? rawLine.slice(0, -1) : rawLine;
      out += rewriteLine(cleanLine) + (hasCr ? "\r\n" : "\n");
      start = nl + 1;
    }
    remainder = text.slice(start);
    return out.length === 0 ? new Uint8Array(0) : utf8Encoder.encode(out);
  };
}

function wrapHandleWithPathTranslation(
  handle: ChildProcessSpawner.ChildProcessHandle,
  anchor: MaboxRuntime.MaboxWorkspaceAnchor,
): ChildProcessSpawner.ChildProcessHandle {
  const rewriteIn = makeLineRewriter((line) =>
    MaboxRuntime.rewriteJsonLineHostToGuest(anchor, line),
  );
  const rewriteOut = makeLineRewriter((line) =>
    MaboxRuntime.rewriteJsonLineGuestToHost(anchor, line),
  );
  const translatedStdin = Sink.mapInput(handle.stdin, rewriteIn);
  const translatedStdout = handle.stdout.pipe(
    Stream.map(rewriteOut),
    Stream.filter((chunk) => chunk.byteLength > 0),
  );
  return ChildProcessSpawner.makeHandle({
    pid: handle.pid,
    exitCode: handle.exitCode,
    exitStatus: handle.exitStatus,
    isRunning: handle.isRunning,
    kill: handle.kill,
    stdin: translatedStdin,
    stdout: translatedStdout,
    stderr: handle.stderr,
    all: handle.all,
    getInputFd: handle.getInputFd,
    getOutputFd: handle.getOutputFd,
    unref: handle.unref,
  });
}

function toSpawnPlatformError(command: string, cause: unknown): PlatformError.PlatformError {
  return PlatformError.systemError({
    _tag: "Unknown",
    module: "ChildProcess",
    method: "spawn",
    pathOrDescriptor: command,
    cause,
  });
}

/**
 * Decorates `ChildProcessSpawner` for provider drivers so supported stdio agents
 * (Antigravity, Pi, Factory Droid) launched inside a Mabox anchor workspace execute
 * natively inside the thread's Linux microVM over `mabox wt pipe` (vsock 3-pipe).
 */
export const layer = Layer.effect(
  ChildProcessSpawner.ChildProcessSpawner,
  Effect.gen(function* () {
    const inner = yield* ChildProcessSpawner.ChildProcessSpawner;
    const mabox = yield* MaboxRuntime.MaboxRuntime;

    return ChildProcessSpawner.make(
      Effect.fn("MaboxAgentSpawner.spawn")(function* (command) {
        if (!ChildProcess.isStandardCommand(command)) {
          return yield* inner.spawn(command);
        }
        const hostCwd = command.options.cwd;
        if (hostCwd === undefined) {
          return yield* inner.spawn(command);
        }
        const anchor = mabox.findAnchor(hostCwd);
        if (anchor === null) {
          return yield* inner.spawn(command);
        }
        const plainArgs = command.args.map((arg) =>
          Redacted.isRedacted(arg) ? String(Redacted.value(arg)) : arg,
        );
        const agentKind = MaboxRuntime.detectMaboxGuestAgent(command.command, plainArgs);
        if (agentKind === null) {
          return yield* inner.spawn(command);
        }

        // Ensure the Linux arm64 guest agent binary/package is cached in /opt/t3-agents
        // and the thread's microVM is materialized before attaching the vsock 3-pipe stream.
        yield* Effect.all(
          [
            mabox
              .ensureGuestAgent(agentKind)
              .pipe(Effect.mapError((err) => toSpawnPlatformError(command.command, err))),
            mabox
              .ensureSandboxRunning(anchor)
              .pipe(Effect.mapError((err) => toSpawnPlatformError(command.command, err))),
          ],
          { concurrency: "unbounded" },
        );

        const invocation = MaboxRuntime.buildGuestAgentInvocation({
          anchor,
          kind: agentKind,
          args: plainArgs,
          cwd: hostCwd,
          env: extractPlainEnv(command.options.env),
        });
        const pipeSpec = mabox.buildPipeSpawnSpec(anchor, invocation);

        const wrappedCommand = ChildProcess.make(pipeSpec.executable, pipeSpec.args, {
          cwd: pipeSpec.cwd,
          env: pipeSpec.env,
          extendEnv: true,
          shell: false,
          ...(command.options.detached === undefined ? {} : { detached: command.options.detached }),
          ...(command.options.stdin === undefined ? {} : { stdin: command.options.stdin }),
          ...(command.options.stdout === undefined ? {} : { stdout: command.options.stdout }),
          ...(command.options.stderr === undefined ? {} : { stderr: command.options.stderr }),
          ...(command.options.forceKillAfter === undefined
            ? {}
            : { forceKillAfter: command.options.forceKillAfter }),
          ...(command.options.killSignal === undefined
            ? {}
            : { killSignal: command.options.killSignal }),
        });

        const handle = yield* inner.spawn(wrappedCommand);
        MaboxRuntime.markActiveMaboxGuestAgent(anchor.anchorDir, agentKind);
        return wrapHandleWithPathTranslation(handle, anchor);
      }),
    );
  }),
);
