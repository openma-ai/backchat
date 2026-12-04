import * as MaboxRuntime from "@t3tools/mabox-runtime";
import {
  MaboxDiffResult,
  MaboxPreviewResult,
  MaboxPublishMode,
  MaboxPublishResult,
  MaboxRollbackResult,
  MaboxStepResult,
  OrchestratorMcpFailure,
  PortSchema,
  PositiveInt,
  TrimmedNonEmptyString,
} from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { McpSchema, Tool, Toolkit } from "effect/ai";

import * as McpInvocationContext from "../mcp/McpInvocationContext.ts";
import * as McpToolAccess from "../mcp/McpToolAccess.ts";
import { unavailable } from "../mcp/threadAccess.ts";
import * as ThreadManagementService from "../orchestration-v2/ThreadManagementService.ts";

const dependencies = [
  McpInvocationContext.McpInvocationContext,
  ThreadManagementService.ThreadManagementService,
];

const MaboxExecOutput = Schema.Struct({
  exitCode: Schema.Number,
  stdout: Schema.String,
  stderr: Schema.String,
  stdoutTruncated: Schema.Boolean,
  stderrTruncated: Schema.Boolean,
});

const MaboxReadFileOutput = Schema.Struct({
  relativePath: Schema.String,
  contents: Schema.String,
  byteLength: Schema.Number,
  truncated: Schema.Boolean,
  exists: Schema.Boolean,
});

const MaboxWriteFileOutput = Schema.Struct({
  relativePath: Schema.String,
});

const MaboxListFilesOutput = Schema.Struct({
  entries: Schema.Array(
    Schema.Struct({
      path: Schema.String,
      kind: Schema.Literals(["file", "directory"]),
    }),
  ),
});

const MaboxExecTool = Tool.make("mabox_exec", {
  description:
    "Run a shell command inside this thread's isolated Mabox Linux microVM (`/repo`). Use for builds, tests, git, package installs, and inspections.",
  parameters: Schema.Struct({
    command: TrimmedNonEmptyString,
    cwd: Schema.optional(TrimmedNonEmptyString),
    timeoutMs: Schema.optional(PositiveInt),
  }),
  success: MaboxExecOutput,
  failure: OrchestratorMcpFailure,
  failureMode: "return",
  dependencies,
})
  .annotate(Tool.Title, "Run command in Mabox microVM")
  .annotate(Tool.Readonly, false)
  .annotate(Tool.Destructive, false)
  .annotate(Tool.OpenWorld, true)
  .annotate(McpSchema.EnabledWhen, McpInvocationContext.hiddenFromOutsideClients);

const MaboxReadFileTool = Tool.make("mabox_read_file", {
  description: "Read a UTF-8 file inside this thread's Mabox microVM `/repo`.",
  parameters: Schema.Struct({
    relativePath: TrimmedNonEmptyString,
  }),
  success: MaboxReadFileOutput,
  failure: OrchestratorMcpFailure,
  failureMode: "return",
  dependencies,
})
  .annotate(Tool.Title, "Read file in Mabox microVM")
  .annotate(Tool.Readonly, true)
  .annotate(Tool.Destructive, false)
  .annotate(McpSchema.EnabledWhen, McpInvocationContext.hiddenFromOutsideClients);

const MaboxWriteFileTool = Tool.make("mabox_write_file", {
  description: "Write a UTF-8 file inside this thread's Mabox microVM `/repo`.",
  parameters: Schema.Struct({
    relativePath: TrimmedNonEmptyString,
    contents: Schema.String,
  }),
  success: MaboxWriteFileOutput,
  failure: OrchestratorMcpFailure,
  failureMode: "return",
  dependencies,
})
  .annotate(Tool.Title, "Write file in Mabox microVM")
  .annotate(Tool.Readonly, false)
  .annotate(Tool.Destructive, false)
  .annotate(McpSchema.EnabledWhen, McpInvocationContext.hiddenFromOutsideClients);

const MaboxListFilesTool = Tool.make("mabox_list_files", {
  description: "List workspace files inside this thread's Mabox microVM `/repo`.",
  parameters: Schema.Struct({
    subdir: Schema.optional(TrimmedNonEmptyString),
    limit: Schema.optional(PositiveInt),
  }),
  success: MaboxListFilesOutput,
  failure: OrchestratorMcpFailure,
  failureMode: "return",
  dependencies,
})
  .annotate(Tool.Title, "List files in Mabox microVM")
  .annotate(Tool.Readonly, true)
  .annotate(Tool.Destructive, false)
  .annotate(McpSchema.EnabledWhen, McpInvocationContext.hiddenFromOutsideClients);

const MaboxDiffTool = Tool.make("mabox_diff", {
  description:
    "Return the unified diff and file summary of changes inside this thread's Mabox microVM.",
  success: MaboxDiffResult,
  failure: OrchestratorMcpFailure,
  failureMode: "return",
  dependencies,
})
  .annotate(Tool.Title, "Diff Mabox microVM worktree")
  .annotate(Tool.Readonly, true)
  .annotate(Tool.Destructive, false)
  .annotate(McpSchema.EnabledWhen, McpInvocationContext.hiddenFromOutsideClients);

const MaboxStepTool = Tool.make("mabox_step", {
  description: "Record an instant savepoint inside this thread's Mabox microVM.",
  parameters: Schema.Struct({
    message: TrimmedNonEmptyString,
  }),
  success: MaboxStepResult,
  failure: OrchestratorMcpFailure,
  failureMode: "return",
  dependencies,
})
  .annotate(Tool.Title, "Create Mabox savepoint")
  .annotate(Tool.Readonly, false)
  .annotate(Tool.Destructive, false)
  .annotate(McpSchema.EnabledWhen, McpInvocationContext.hiddenFromOutsideClients);

const MaboxRollbackTool = Tool.make("mabox_rollback", {
  description: "Roll back this thread's Mabox microVM to a previous savepoint.",
  parameters: Schema.Struct({
    step: Schema.optional(PositiveInt),
  }),
  success: MaboxRollbackResult,
  failure: OrchestratorMcpFailure,
  failureMode: "return",
  dependencies,
})
  .annotate(Tool.Title, "Rollback Mabox microVM")
  .annotate(Tool.Readonly, false)
  .annotate(Tool.Destructive, true)
  .annotate(McpSchema.EnabledWhen, McpInvocationContext.hiddenFromOutsideClients);

const MaboxPreviewTool = Tool.make("mabox_preview", {
  description:
    "Forward a TCP port from this thread's Mabox microVM to host 127.0.0.1 over vsock and return its local URL.",
  parameters: Schema.Struct({
    guestPort: PortSchema,
    hostPort: Schema.optional(PortSchema),
  }),
  success: MaboxPreviewResult,
  failure: OrchestratorMcpFailure,
  failureMode: "return",
  dependencies,
})
  .annotate(Tool.Title, "Forward port from Mabox microVM")
  .annotate(Tool.Readonly, false)
  .annotate(Tool.Destructive, false)
  .annotate(McpSchema.EnabledWhen, McpInvocationContext.hiddenFromOutsideClients);

const MaboxPublishTool = Tool.make("mabox_publish", {
  description:
    "Validate and export changes from this thread's Mabox microVM onto a host Git branch, working tree, or unified patch.",
  parameters: Schema.Struct({
    mode: Schema.optional(MaboxPublishMode),
    branch: Schema.optional(TrimmedNonEmptyString),
    message: Schema.optional(TrimmedNonEmptyString),
    verify: Schema.optional(Schema.Boolean),
    force: Schema.optional(Schema.Boolean),
  }),
  success: MaboxPublishResult,
  failure: OrchestratorMcpFailure,
  failureMode: "return",
  dependencies,
})
  .annotate(Tool.Title, "Publish Mabox microVM changes")
  .annotate(Tool.Readonly, false)
  .annotate(Tool.Destructive, false)
  .annotate(McpSchema.EnabledWhen, McpInvocationContext.hiddenFromOutsideClients);

export const MaboxToolkit = Toolkit.make(
  MaboxExecTool,
  MaboxReadFileTool,
  MaboxWriteFileTool,
  MaboxListFilesTool,
  MaboxDiffTool,
  MaboxStepTool,
  MaboxRollbackTool,
  MaboxPreviewTool,
  MaboxPublishTool,
);

const resolveCallerAnchor = Effect.fn("MaboxMcpToolkit.resolveCallerAnchor")(function* () {
  const scope = yield* McpInvocationContext.McpInvocationContext;
  const threadId = scope.thread?.threadId;
  if (threadId === undefined) {
    return yield* new OrchestratorMcpFailure({
      code: "invalid_request",
      message: "Mabox tools require an active thread context.",
    });
  }
  const threads = yield* ThreadManagementService.ThreadManagementService;
  const shell = yield* threads.getThreadShell(threadId).pipe(Effect.mapError(unavailable));
  const worktreePath = shell?.worktreePath ?? null;
  const maboxOption = yield* Effect.serviceOption(MaboxRuntime.MaboxRuntime);
  if (Option.isNone(maboxOption)) {
    return yield* new OrchestratorMcpFailure({
      code: "orchestration_error",
      message: "Mabox runtime is not enabled on this server.",
    });
  }
  const mabox = maboxOption.value;
  const anchor = worktreePath === null ? null : mabox.findAnchor(worktreePath);
  if (anchor === null) {
    return yield* new OrchestratorMcpFailure({
      code: "invalid_request",
      message: "This thread is not running in a Mabox microVM workspace.",
    });
  }
  return { anchor, mabox };
});

const mapMaboxFailure = (error: { readonly message: string }) =>
  new OrchestratorMcpFailure({
    code: "orchestration_error",
    message: error.message,
  });

const handlers = {
  mabox_exec: McpToolAccess.actsAsCaller((input) =>
    Effect.gen(function* () {
      const { anchor, mabox } = yield* resolveCallerAnchor();
      return yield* mabox
        .exec(anchor, {
          command: "/bin/sh",
          args: ["-lc", input.command],
          ...(input.cwd === undefined ? {} : { cwd: input.cwd }),
          ...(input.timeoutMs === undefined ? {} : { timeoutMs: input.timeoutMs }),
        })
        .pipe(Effect.mapError(mapMaboxFailure));
    }),
  ),
  mabox_read_file: McpToolAccess.readsAsCaller((input) =>
    Effect.gen(function* () {
      const { anchor, mabox } = yield* resolveCallerAnchor();
      const result = yield* mabox
        .readFile(anchor, input.relativePath, { allowMissing: true })
        .pipe(Effect.mapError(mapMaboxFailure));
      if (result.isBinary) {
        return yield* new OrchestratorMcpFailure({
          code: "invalid_request",
          message: `File '${result.relativePath}' is binary.`,
        });
      }
      return {
        relativePath: result.relativePath,
        contents: result.contents,
        byteLength: result.byteLength,
        truncated: result.truncated,
        exists: result.exists,
      };
    }),
  ),
  mabox_write_file: McpToolAccess.actsAsCaller((input) =>
    Effect.gen(function* () {
      const { anchor, mabox } = yield* resolveCallerAnchor();
      return yield* mabox
        .writeFile(anchor, input.relativePath, input.contents)
        .pipe(Effect.mapError(mapMaboxFailure));
    }),
  ),
  mabox_list_files: McpToolAccess.readsAsCaller((input) =>
    Effect.gen(function* () {
      const { anchor, mabox } = yield* resolveCallerAnchor();
      const entries = yield* mabox
        .listFiles(anchor, {
          ...(input.subdir === undefined ? {} : { subdir: input.subdir }),
          ...(input.limit === undefined ? {} : { limit: input.limit }),
        })
        .pipe(Effect.mapError(mapMaboxFailure));
      return { entries };
    }),
  ),
  mabox_diff: McpToolAccess.readsAsCaller(() =>
    Effect.gen(function* () {
      const { anchor, mabox } = yield* resolveCallerAnchor();
      return yield* mabox.diff(anchor).pipe(Effect.mapError(mapMaboxFailure));
    }),
  ),
  mabox_step: McpToolAccess.actsAsCaller((input) =>
    Effect.gen(function* () {
      const { anchor, mabox } = yield* resolveCallerAnchor();
      return yield* mabox.step(anchor, input.message).pipe(Effect.mapError(mapMaboxFailure));
    }),
  ),
  mabox_rollback: McpToolAccess.actsAsCaller((input) =>
    Effect.gen(function* () {
      const { anchor, mabox } = yield* resolveCallerAnchor();
      return yield* mabox.rollback(anchor, input.step).pipe(Effect.mapError(mapMaboxFailure));
    }),
  ),
  mabox_preview: McpToolAccess.actsAsCaller((input) =>
    Effect.gen(function* () {
      const { anchor, mabox } = yield* resolveCallerAnchor();
      return yield* mabox
        .startPreview(anchor, {
          guestPort: input.guestPort,
          ...(input.hostPort === undefined ? {} : { hostPort: input.hostPort }),
        })
        .pipe(Effect.mapError(mapMaboxFailure));
    }),
  ),
  mabox_publish: McpToolAccess.actsAsCaller((input) =>
    Effect.gen(function* () {
      const { anchor, mabox } = yield* resolveCallerAnchor();
      return yield* mabox
        .publish(anchor, {
          ...(input.mode === undefined ? {} : { mode: input.mode }),
          ...(input.branch === undefined ? {} : { branch: input.branch }),
          ...(input.message === undefined ? {} : { message: input.message }),
          ...(input.verify === undefined ? {} : { verify: input.verify }),
          ...(input.force === undefined ? {} : { force: input.force }),
        })
        .pipe(Effect.mapError(mapMaboxFailure));
    }),
  ),
} satisfies McpToolAccess.Handlers<typeof MaboxToolkit.tools>;

export const layer = McpToolAccess.toLayer(MaboxToolkit, handlers);
