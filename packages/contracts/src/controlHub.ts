import * as Schema from "effect/Schema";

export const ControlHubEgressLevelSchema = Schema.Literals([
  "text-only",
  "text-and-summary",
  "full-session",
]);
export type ControlHubEgressLevelSchema = typeof ControlHubEgressLevelSchema.Type;

export const ControlHubAccessModeSchema = Schema.Literals(["read-only", "chat-only"]);
export type ControlHubAccessModeSchema = typeof ControlHubAccessModeSchema.Type;

export const ControlHubConnectionStatusSchema = Schema.Literals([
  "disabled",
  "connecting",
  "connected",
  "error",
]);
export type ControlHubConnectionStatusSchema = typeof ControlHubConnectionStatusSchema.Type;

export const ControlHubAuditEntrySchema = Schema.Struct({
  id: Schema.String,
  timestampMs: Schema.Number,
  direction: Schema.Literals(["outbound-response", "outbound-event"]),
  method: Schema.String,
  bytes: Schema.Number,
  redactionCount: Schema.Number,
  blocked: Schema.Boolean,
  detail: Schema.NullOr(Schema.String),
});
export type ControlHubAuditEntrySchema = typeof ControlHubAuditEntrySchema.Type;

export const ControlHubConfigView = Schema.Struct({
  enabled: Schema.Boolean,
  hubUrl: Schema.String,
  nodeLabel: Schema.String,
  hasToken: Schema.Boolean,
  egressLevel: ControlHubEgressLevelSchema,
  accessMode: ControlHubAccessModeSchema,
  dlpEnabled: Schema.Boolean,
});
export type ControlHubConfigView = typeof ControlHubConfigView.Type;

export const ControlHubStateResult = Schema.Struct({
  nodeId: Schema.String,
  config: ControlHubConfigView,
  status: ControlHubConnectionStatusSchema,
  hubName: Schema.NullOr(Schema.String),
  consoleUrl: Schema.NullOr(Schema.String),
  lastConnectedAtMs: Schema.NullOr(Schema.Number),
  lastError: Schema.NullOr(Schema.String),
  recentAudit: Schema.Array(ControlHubAuditEntrySchema),
});
export type ControlHubStateResult = typeof ControlHubStateResult.Type;

export const ControlHubGetStateInput = Schema.Struct({});
export type ControlHubGetStateInput = typeof ControlHubGetStateInput.Type;

export const ControlHubUpdateConfigInput = Schema.Struct({
  enabled: Schema.optional(Schema.Boolean),
  hubUrl: Schema.optional(Schema.String),
  nodeLabel: Schema.optional(Schema.String),
  hubToken: Schema.optional(Schema.String),
  egressLevel: Schema.optional(ControlHubEgressLevelSchema),
  accessMode: Schema.optional(ControlHubAccessModeSchema),
  dlpEnabled: Schema.optional(Schema.Boolean),
});
export type ControlHubUpdateConfigInput = typeof ControlHubUpdateConfigInput.Type;

export const ControlHubPairInput = Schema.Struct({
  hubUrl: Schema.String,
  pairingCode: Schema.String,
  nodeLabel: Schema.optional(Schema.String),
  egressLevel: Schema.optional(ControlHubEgressLevelSchema),
  accessMode: Schema.optional(ControlHubAccessModeSchema),
  dlpEnabled: Schema.optional(Schema.Boolean),
});
export type ControlHubPairInput = typeof ControlHubPairInput.Type;

export class ControlHubRpcError extends Schema.TaggedError<ControlHubRpcError>()(
  "ControlHubRpcError",
  {
    operation: Schema.String,
    detail: Schema.String,
    cause: Schema.optional(Schema.Defect()),
  },
) {
  override get message(): string {
    return `Control Hub ${this.operation} failed: ${this.detail}`;
  }
}
