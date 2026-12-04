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

export const MaboxStatusInput = Schema.Struct({});
export type MaboxStatusInput = typeof MaboxStatusInput.Type;

export const MaboxStatusResult = Schema.Struct({
  available: Schema.Boolean,
  binaryPath: Schema.String,
  endpoint: Schema.String,
  daemonHealthy: Schema.Boolean,
  runtimeBackend: Schema.NullOr(Schema.String),
  detail: Schema.NullOr(Schema.String),
});
export type MaboxStatusResult = typeof MaboxStatusResult.Type;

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
