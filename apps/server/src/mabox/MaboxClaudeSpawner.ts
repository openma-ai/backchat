// oxlint-disable effecttsgo/node-builtin-import -- spawns `mabox wt pipe` for Claude Code SDK in-VM execution with bidirectional NDJSON path translation.
import * as NodeChildProcess from "node:child_process";
import * as NodeStream from "node:stream";

import * as MaboxRuntime from "@t3tools/mabox-runtime";

function createJsonLineTransform(rewriteLine: (line: string) => string): NodeStream.Transform {
  let remainder = "";
  return new NodeStream.Transform({
    transform(chunk: Buffer | string, _encoding, callback) {
      const text = remainder + (typeof chunk === "string" ? chunk : chunk.toString("utf8"));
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
      if (out.length > 0) {
        this.push(Buffer.from(out, "utf8"));
      }
      callback();
    },
    flush(callback) {
      if (remainder.length > 0) {
        this.push(Buffer.from(rewriteLine(remainder), "utf8"));
        remainder = "";
      }
      callback();
    },
  });
}

export interface MaboxClaudeSpawnOptions {
  readonly command: string;
  readonly args: string[];
  readonly cwd?: string;
  readonly env: Record<string, string | undefined>;
  readonly signal: AbortSignal;
}

export function spawnClaudeCodeInMabox(input: {
  readonly mabox: MaboxRuntime.MaboxRuntime["Service"];
  readonly anchor: MaboxRuntime.MaboxWorkspaceAnchor;
  readonly spawnOptions: MaboxClaudeSpawnOptions;
  readonly onStderr?: ((chunk: string) => void) | undefined;
}): NodeChildProcess.ChildProcess {
  const { mabox, anchor, spawnOptions, onStderr } = input;
  const invocation = MaboxRuntime.buildGuestAgentInvocation({
    anchor,
    kind: "claude",
    args: spawnOptions.args,
    cwd: spawnOptions.cwd ?? anchor.anchorDir,
    env: spawnOptions.env,
  });
  const pipeSpec = mabox.buildPipeSpawnSpec(anchor, invocation);

  const rawChild = NodeChildProcess.spawn(pipeSpec.executable, [...pipeSpec.args], {
    cwd: pipeSpec.cwd,
    env: { ...process.env, ...pipeSpec.env },
    signal: spawnOptions.signal,
    stdio: ["pipe", "pipe", "pipe"],
  });

  MaboxRuntime.markActiveMaboxGuestAgent(anchor.anchorDir, "claude");

  const stdinTransform = createJsonLineTransform((line) =>
    MaboxRuntime.rewriteJsonLineHostToGuest(anchor, line),
  );
  const stdoutTransform = createJsonLineTransform((line) =>
    MaboxRuntime.rewriteJsonLineGuestToHost(anchor, line),
  );

  stdinTransform.pipe(rawChild.stdin);
  rawChild.stdout.pipe(stdoutTransform);
  if (onStderr) {
    rawChild.stderr.setEncoding("utf8").on("data", (chunk: string) => onStderr(chunk));
  }

  return new Proxy(rawChild, {
    get(target, prop, receiver) {
      if (prop === "stdin") return stdinTransform;
      if (prop === "stdout") return stdoutTransform;
      const value = Reflect.get(target, prop, receiver);
      return typeof value === "function" ? value.bind(target) : value;
    },
  });
}
