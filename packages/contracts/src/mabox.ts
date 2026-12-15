import * as Schema from "effect/Schema";

import { NonNegativeInt, PortSchema, PositiveInt, TrimmedNonEmptyString } from "./baseSchemas.ts";

export class MaboxRpcError extends Schema.TaggedError<MaboxRpcError>()("MaboxRpcError", {
  operation: Schema.String,
  detail: Schema.String,
  cause: Schema.optional(Schema.Defect()),
}) {
  override get message(): string {
    return `Mabox ${this.operation} failed: ${this.detail}`;
  }
}

export const MaboxGuestAgentKindSchema = Schema.Literals([
  "antigravity",
  "pi",
  "droid",
  "claude",
  "codex",
]);
export type MaboxGuestAgentKindSchema = typeof MaboxGuestAgentKindSchema.Type;

export const MaboxInitState = Schema.Literals(["idle", "running", "succeeded", "failed"]);
export type MaboxInitState = typeof MaboxInitState.Type;

export const MaboxGuestAgentStatus = Schema.Struct({
  kind: MaboxGuestAgentKindSchema,
  installed: Schema.Boolean,
  hostPath: Schema.String,
});
export type MaboxGuestAgentStatus = typeof MaboxGuestAgentStatus.Type;

export const MaboxStatusInput = Schema.Struct({});
export type MaboxStatusInput = typeof MaboxStatusInput.Type;

export const MaboxStatusResult = Schema.Struct({
  available: Schema.Boolean,
  binaryPath: Schema.String,
  endpoint: Schema.String,
  daemonHealthy: Schema.Boolean,
  runtimeBackend: Schema.NullOr(Schema.String),
  detail: Schema.NullOr(Schema.String),
  artifactsReady: Schema.optional(Schema.Boolean),
  helperReady: Schema.optional(Schema.Boolean),
  kernelPath: Schema.optional(Schema.NullOr(Schema.String)),
  rootfsPath: Schema.optional(Schema.NullOr(Schema.String)),
  initState: Schema.optional(MaboxInitState),
  initDetail: Schema.optional(Schema.NullOr(Schema.String)),
  guestAgents: Schema.optional(Schema.Array(MaboxGuestAgentStatus)),
});
export type MaboxStatusResult = typeof MaboxStatusResult.Type;

export const MaboxInitInput = Schema.Struct({
  url: Schema.optional(TrimmedNonEmptyString),
  force: Schema.optional(Schema.Boolean),
});
export type MaboxInitInput = typeof MaboxInitInput.Type;

export const MaboxProvisionAgentInput = Schema.Struct({
  kind: MaboxGuestAgentKindSchema,
  force: Schema.optional(Schema.Boolean),
});
export type MaboxProvisionAgentInput = typeof MaboxProvisionAgentInput.Type;

export const MaboxWorktreeInfo = Schema.Struct({
  repoRoot: Schema.String,
  name: Schema.String,
  state: Schema.String,
  mode: Schema.String,
  sandboxId: Schema.NullOr(Schema.String),
  parentWorktree: Schema.NullOr(Schema.String),
  baseSpec: Schema.String,
  baseCommit: Schema.String,
  stepCount: NonNegativeInt,
  lastCheckpointId: Schema.NullOr(Schema.String),
  createdAtUnixMs: NonNegativeInt,
});
export type MaboxWorktreeInfo = typeof MaboxWorktreeInfo.Type;

export const MaboxListInput = Schema.Struct({});
export type MaboxListInput = typeof MaboxListInput.Type;

export const MaboxListResult = Schema.Struct({
  worktrees: Schema.Array(MaboxWorktreeInfo),
});
export type MaboxListResult = typeof MaboxListResult.Type;

export const MaboxRemoveInput = Schema.Struct({
  cwd: Schema.optional(TrimmedNonEmptyString),
  repoRoot: Schema.optional(TrimmedNonEmptyString),
  worktreeName: Schema.optional(TrimmedNonEmptyString),
  force: Schema.optional(Schema.Boolean),
});
export type MaboxRemoveInput = typeof MaboxRemoveInput.Type;

export const MaboxRemoveResult = Schema.Struct({
  removed: Schema.Boolean,
});
export type MaboxRemoveResult = typeof MaboxRemoveResult.Type;

export const MaboxWorkspaceInput = Schema.Struct({
  cwd: TrimmedNonEmptyString,
});
export type MaboxWorkspaceInput = typeof MaboxWorkspaceInput.Type;

export const MaboxDiffResult = Schema.Struct({
  worktreeName: Schema.String,
  filesChanged: NonNegativeInt,
  insertions: NonNegativeInt,
  deletions: NonNegativeInt,
  added: Schema.Array(Schema.String),
  modified: Schema.Array(Schema.String),
  deleted: Schema.Array(Schema.String),
  patch: Schema.String,
});
export type MaboxDiffResult = typeof MaboxDiffResult.Type;

export const MaboxStepInput = Schema.Struct({
  cwd: TrimmedNonEmptyString,
  message: TrimmedNonEmptyString,
});
export type MaboxStepInput = typeof MaboxStepInput.Type;

export const MaboxStepResult = Schema.Struct({
  worktreeName: Schema.String,
  stepIndex: NonNegativeInt,
  commitSha: Schema.String,
  message: Schema.String,
});
export type MaboxStepResult = typeof MaboxStepResult.Type;

export const MaboxLogInput = Schema.Struct({
  cwd: TrimmedNonEmptyString,
  limit: Schema.optional(PositiveInt),
});
export type MaboxLogInput = typeof MaboxLogInput.Type;

export const MaboxStepLogEntry = Schema.Struct({
  stepIndex: NonNegativeInt,
  commitSha: Schema.String,
  message: Schema.String,
  createdAtUnixMs: NonNegativeInt,
  vmCheckpointId: Schema.NullOr(Schema.String),
});
export type MaboxStepLogEntry = typeof MaboxStepLogEntry.Type;

export const MaboxLogResult = Schema.Struct({
  worktreeName: Schema.String,
  steps: Schema.Array(MaboxStepLogEntry),
});
export type MaboxLogResult = typeof MaboxLogResult.Type;

export const MaboxRollbackInput = Schema.Struct({
  cwd: TrimmedNonEmptyString,
  step: Schema.optional(PositiveInt),
});
export type MaboxRollbackInput = typeof MaboxRollbackInput.Type;

export const MaboxRollbackResult = Schema.Struct({
  worktreeName: Schema.String,
  detail: Schema.String,
});
export type MaboxRollbackResult = typeof MaboxRollbackResult.Type;

export const MaboxForkFromInput = Schema.Struct({
  cwd: TrimmedNonEmptyString,
  name: Schema.optional(TrimmedNonEmptyString),
});
export type MaboxForkFromInput = typeof MaboxForkFromInput.Type;

export const MaboxForkFromResult = Schema.Struct({
  worktreeName: Schema.String,
  worktreePath: Schema.String,
  branch: Schema.String,
  parentWorktree: Schema.String,
});
export type MaboxForkFromResult = typeof MaboxForkFromResult.Type;

export const MaboxPublishMode = Schema.Literals(["branch", "working-tree", "patch"]);
export type MaboxPublishMode = typeof MaboxPublishMode.Type;

export const MaboxPublishInput = Schema.Struct({
  cwd: TrimmedNonEmptyString,
  mode: Schema.optional(MaboxPublishMode),
  branch: Schema.optional(TrimmedNonEmptyString),
  message: Schema.optional(TrimmedNonEmptyString),
  verify: Schema.optional(Schema.Boolean),
  force: Schema.optional(Schema.Boolean),
});
export type MaboxPublishInput = typeof MaboxPublishInput.Type;

export const MaboxPublishResult = Schema.Struct({
  mode: MaboxPublishMode,
  branch: Schema.NullOr(Schema.String),
  commitSha: Schema.NullOr(Schema.String),
  filesChanged: NonNegativeInt,
  insertions: NonNegativeInt,
  deletions: NonNegativeInt,
  patch: Schema.NullOr(Schema.String),
});
export type MaboxPublishResult = typeof MaboxPublishResult.Type;

export const MaboxPreviewInput = Schema.Struct({
  cwd: TrimmedNonEmptyString,
  guestPort: PortSchema,
  hostPort: Schema.optional(PortSchema),
});
export type MaboxPreviewInput = typeof MaboxPreviewInput.Type;

export const MaboxPreviewResult = Schema.Struct({
  worktreeName: Schema.String,
  guestPort: PortSchema,
  hostPort: PortSchema,
  url: Schema.String,
});
export type MaboxPreviewResult = typeof MaboxPreviewResult.Type;

export const MaboxPreviewListResult = Schema.Struct({
  worktreeName: Schema.String,
  forwards: Schema.Array(MaboxPreviewResult),
});
export type MaboxPreviewListResult = typeof MaboxPreviewListResult.Type;

export const MaboxPreviewStopInput = Schema.Struct({
  cwd: TrimmedNonEmptyString,
  guestPort: PortSchema,
});
export type MaboxPreviewStopInput = typeof MaboxPreviewStopInput.Type;

export const MaboxPreviewStopResult = Schema.Struct({
  stopped: Schema.Boolean,
});
export type MaboxPreviewStopResult = typeof MaboxPreviewStopResult.Type;

export const MaboxProjectWarmStateSchema = Schema.Literals(["idle", "warming", "ready", "failed"]);
export type MaboxProjectWarmStateSchema = typeof MaboxProjectWarmStateSchema.Type;

export const MaboxWarmProjectInput = Schema.Struct({
  cwd: TrimmedNonEmptyString,
  baseRef: Schema.optional(TrimmedNonEmptyString),
  startFromOrigin: Schema.optional(Schema.Boolean),
  force: Schema.optional(Schema.Boolean),
});
export type MaboxWarmProjectInput = typeof MaboxWarmProjectInput.Type;

export const MaboxProjectWarmStatusResult = Schema.Struct({
  repoRoot: Schema.String,
  state: MaboxProjectWarmStateSchema,
  detail: Schema.NullOr(Schema.String),
  baseRef: Schema.NullOr(Schema.String),
  checkedOutCommit: Schema.NullOr(Schema.String),
  updatedAt: Schema.NullOr(Schema.String),
});
export type MaboxProjectWarmStatusResult = typeof MaboxProjectWarmStatusResult.Type;
