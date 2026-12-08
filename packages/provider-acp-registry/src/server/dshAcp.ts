import { type OrchestrationV2UserInputQuestion, TrimmedNonEmptyString } from "@t3tools/contracts";
import {
  acpUnfinishedStopMessage,
  type AcpAdapterV2Flavor,
  type AcpAdapterV2SubagentUpdate,
  type AcpSubagentSessionEvent,
} from "@t3tools/provider-acp/server/adapter";
import type { AcpToolCallState } from "@t3tools/provider-acp/server/runtimeModel";
import * as Option from "effect/Option";
import * as Predicate from "effect/Predicate";
import * as Schema from "effect/Schema";
import type * as AcpSchema from "effect-acp/compat";

const isRecord = (value: unknown): value is Record<string, unknown> =>
  Predicate.isObject(value) && !Array.isArray(value);

const nonEmptyText = (value: unknown): string | undefined =>
  typeof value === "string" && value.trim().length > 0 ? value.trim() : undefined;

const DshMetaOption = Schema.Struct({
  label: TrimmedNonEmptyString,
  description: Schema.optionalKey(Schema.String),
});

const DshMetaQuestion = Schema.Struct({
  id: TrimmedNonEmptyString,
  question: TrimmedNonEmptyString,
  header: Schema.optionalKey(Schema.String),
  detail: Schema.optionalKey(Schema.String),
  multiSelect: Schema.optionalKey(Schema.Boolean),
  options: Schema.optionalKey(Schema.Array(DshMetaOption)),
});

const DshUserQuestionsMeta = Schema.Struct({
  version: Schema.Literal(1),
  questions: Schema.Array(DshMetaQuestion),
});

const decodeDshUserQuestionsMeta = Schema.decodeUnknownOption(DshUserQuestionsMeta);

const isSchemaEnvelope = Schema.is(
  Schema.Struct({
    properties: Schema.Record(Schema.String, Schema.Unknown),
    required: Schema.optionalKey(Schema.Array(Schema.String)),
  }),
);

interface NormalizedChoiceOption {
  readonly value: string;
  readonly label: string;
}

function extractSchemaFieldOptions(
  field: Record<string, unknown>,
  multiSelect: boolean,
): ReadonlyArray<NormalizedChoiceOption> | undefined {
  if (multiSelect) {
    if (field.type !== "array") return undefined;
    const items = isRecord(field.items) ? field.items : undefined;
    if (items === undefined) return undefined;
    if (Array.isArray(items.enum)) {
      const entries = items.enum.filter((v): v is string => typeof v === "string");
      return entries.length === items.enum.length
        ? entries.map((value) => ({ value, label: value }))
        : undefined;
    }
    if (Array.isArray(items.anyOf)) {
      const entries: Array<NormalizedChoiceOption> = [];
      for (const candidate of items.anyOf) {
        if (!isRecord(candidate) || typeof candidate.const !== "string") return undefined;
        const label = nonEmptyText(candidate.title) ?? candidate.const;
        entries.push({ value: candidate.const, label });
      }
      return entries;
    }
    return undefined;
  }

  if (field.type !== "string") return undefined;
  if (Array.isArray(field.enum)) {
    const entries = field.enum.filter((v): v is string => typeof v === "string");
    return entries.length === field.enum.length
      ? entries.map((value) => ({ value, label: value }))
      : undefined;
  }
  if (Array.isArray(field.oneOf)) {
    const entries: Array<NormalizedChoiceOption> = [];
    for (const candidate of field.oneOf) {
      if (!isRecord(candidate) || typeof candidate.const !== "string") return undefined;
      const label = nonEmptyText(candidate.title) ?? candidate.const;
      entries.push({ value: candidate.const, label });
    }
    return entries;
  }
  return undefined;
}

interface ParsedDshQuestionBinding {
  readonly question: OrchestrationV2UserInputQuestion;
  readonly fieldName: string;
  readonly customFieldName: string | undefined;
  readonly multiSelect: boolean;
  readonly optionValues: ReadonlySet<string>;
  readonly otherChoiceValue: string | undefined;
}

/**
 * Parses DeepSeek Harness (`dsh-acp`) `_meta["dsh.userQuestions"]` elicitation forms.
 * Preserves per-option descriptions, headers, detail text, and `question_i__other` free-text
 * bindings; falls back to the standard ACP form parser for any non-matching schema.
 */
export const extractDshElicitationForm: NonNullable<
  AcpAdapterV2Flavor["extractElicitationForm"]
> = (request) => {
  if (request.mode !== "form" || !isSchemaEnvelope(request.requestedSchema)) return undefined;
  const metaRecord = isRecord(request._meta) ? request._meta : undefined;
  const decodedMeta = decodeDshUserQuestionsMeta(metaRecord?.["dsh.userQuestions"]);
  if (Option.isNone(decodedMeta) || decodedMeta.value.questions.length === 0) return undefined;

  const { properties } = request.requestedSchema;
  const required = new Set(request.requestedSchema.required ?? []);
  const seenIds = new Set<string>();
  const claimedFields = new Set<string>();
  const bindings: Array<ParsedDshQuestionBinding> = [];

  for (const [index, metaQuestion] of decodedMeta.value.questions.entries()) {
    if (seenIds.has(metaQuestion.id)) return undefined;
    seenIds.add(metaQuestion.id);

    const fieldName = `question_${index}`;
    const rawField = properties[fieldName];
    if (!isRecord(rawField)) return undefined;
    claimedFields.add(fieldName);

    const multiSelect = metaQuestion.multiSelect === true;
    const metaOptions = metaQuestion.options ?? [];
    const customCandidateName = `${fieldName}__other`;
    const customCandidate = properties[customCandidateName];
    const hasCustomField = isRecord(customCandidate) && customCandidate.type === "string";

    const options: Array<OrchestrationV2UserInputQuestion["options"][number]> = [];
    let otherChoiceValue: string | undefined;

    if (metaOptions.length > 0) {
      const schemaOptions = extractSchemaFieldOptions(rawField, multiSelect);
      if (
        schemaOptions === undefined ||
        schemaOptions.length < metaOptions.length ||
        schemaOptions.length > metaOptions.length + 1
      ) {
        return undefined;
      }
      for (const [optionIndex, metaOption] of metaOptions.entries()) {
        const schemaOption = schemaOptions[optionIndex];
        if (!schemaOption || schemaOption.label !== metaOption.label) return undefined;
        options.push({
          label: metaOption.label,
          description: nonEmptyText(metaOption.description) ?? metaOption.label,
          value: schemaOption.value,
        });
      }
      if (schemaOptions.length === metaOptions.length + 1) {
        otherChoiceValue = schemaOptions[metaOptions.length]?.value;
      }
      if (hasCustomField) {
        claimedFields.add(customCandidateName);
      }
    } else if (rawField.type !== "string") {
      return undefined;
    }

    const header = nonEmptyText(metaQuestion.header) ?? `Question ${index + 1}`;
    const detail = nonEmptyText(metaQuestion.detail);
    const questionText = detail ? `${metaQuestion.question}\n\n${detail}` : metaQuestion.question;
    const isRequired = required.has(fieldName);

    bindings.push({
      fieldName,
      customFieldName: hasCustomField ? customCandidateName : undefined,
      multiSelect,
      optionValues: new Set(options.map((option) => option.value ?? option.label)),
      otherChoiceValue,
      question: {
        id: fieldName,
        header,
        question: questionText,
        options,
        ...(metaOptions.length > 0 && !hasCustomField ? { allowCustomAnswer: false } : {}),
        ...(multiSelect ? { multiSelect: true } : {}),
        ...(multiSelect
          ? isRequired
            ? { required: true }
            : {}
          : isRequired
            ? {}
            : { required: false }),
      },
    });
  }

  if (claimedFields.size !== Object.keys(properties).length) return undefined;

  return {
    questions: bindings.map((binding) => binding.question),
    respond: (answers) => {
      const entries: Array<[string, AcpSchema.ElicitationContentValue]> = [];
      for (const binding of bindings) {
        const answer = Object.hasOwn(answers, binding.fieldName)
          ? answers[binding.fieldName]
          : undefined;
        const isRequired = required.has(binding.fieldName);

        if (binding.multiSelect) {
          if (Array.isArray(answer)) {
            const matched: Array<string> = [];
            const customTexts: Array<string> = [];
            for (const item of answer) {
              if (typeof item !== "string" || item.trim().length === 0) continue;
              if (binding.optionValues.has(item)) {
                matched.push(item);
              } else {
                customTexts.push(item);
              }
            }
            if (customTexts.length > 0 && binding.customFieldName !== undefined) {
              if (binding.otherChoiceValue !== undefined) {
                matched.push(binding.otherChoiceValue);
              }
              entries.push([binding.customFieldName, customTexts.join("\n")]);
            }
            if (matched.length > 0 || customTexts.length === 0) {
              entries.push([binding.fieldName, [...new Set(matched)]]);
            }
          } else if (typeof answer === "string" && answer.trim().length > 0) {
            if (binding.customFieldName !== undefined) {
              if (binding.otherChoiceValue !== undefined) {
                entries.push([binding.fieldName, [binding.otherChoiceValue]]);
              }
              entries.push([binding.customFieldName, answer]);
            } else if (binding.optionValues.has(answer)) {
              entries.push([binding.fieldName, [answer]]);
            } else {
              return { action: "cancel" };
            }
          } else if (isRequired) {
            return { action: "cancel" };
          }
          continue;
        }

        if (binding.optionValues.size === 0) {
          if (typeof answer === "string" && (answer.length > 0 || !isRequired)) {
            if (answer.length > 0) entries.push([binding.fieldName, answer]);
          } else if (isRequired) {
            return { action: "cancel" };
          }
          continue;
        }

        if (typeof answer === "string" && answer.trim().length > 0) {
          if (binding.optionValues.has(answer)) {
            entries.push([binding.fieldName, answer]);
          } else if (binding.customFieldName !== undefined) {
            if (binding.otherChoiceValue !== undefined) {
              entries.push([binding.fieldName, binding.otherChoiceValue]);
            }
            entries.push([binding.customFieldName, answer]);
          } else {
            return { action: "cancel" };
          }
        } else if (isRequired) {
          return { action: "cancel" };
        }
      }
      return { action: "accept", content: Object.fromEntries(entries) };
    },
  };
};

const decodeDshSubagentInput = Schema.decodeUnknownOption(
  Schema.Struct({
    prompt: Schema.String,
    description: Schema.optionalKey(Schema.String),
    model: Schema.optionalKey(Schema.String),
    run_in_background: Schema.optionalKey(Schema.Boolean),
  }),
);

export function isDshProvisionalSubagentTool(tool: AcpToolCallState): boolean {
  return (
    (tool.data.name === "Subagent" || tool.data.name === "Agent" || tool.data.name === "Task") &&
    tool.status !== "failed" &&
    tool.status !== "completed" &&
    Option.isNone(decodeDshSubagentInput(tool.data.rawInput))
  );
}

export function extractDshSubagentUpdate(
  tool: AcpToolCallState,
): AcpAdapterV2SubagentUpdate | undefined {
  if (tool.data.name !== "Subagent" && tool.data.name !== "Agent" && tool.data.name !== "Task") {
    return undefined;
  }
  const input = decodeDshSubagentInput(tool.data.rawInput);
  if (Option.isNone(input)) return undefined;
  const background = input.value.run_in_background === true;
  return {
    nativeTaskId: tool.toolCallId,
    childSessionId: null,
    prompt: input.value.prompt,
    title: input.value.description ?? null,
    model: input.value.model ?? null,
    status:
      tool.status === "failed"
        ? "failed"
        : tool.status === "completed" && !background
          ? "completed"
          : "running",
    result: null,
  };
}

const decodeRfdChildState = Schema.decodeUnknownOption(
  Schema.Struct({
    sessionId: Schema.String,
    state: Schema.Struct({
      state: Schema.String,
      stopReason: Schema.optionalKey(Schema.NullOr(Schema.String)),
      error: Schema.optionalKey(Schema.NullOr(Schema.Struct({ message: Schema.String }))),
    }),
  }),
);

const decodeRfdDelegation = Schema.decodeUnknownOption(
  Schema.Struct({
    messageId: Schema.String,
    senderSessionId: Schema.optionalKey(Schema.String),
    content: Schema.Array(
      Schema.Struct({ type: Schema.String, text: Schema.optionalKey(Schema.String) }),
    ),
  }),
);

const decodeLegacyDshLifecycle = Schema.decodeUnknownOption(
  Schema.Struct({
    dsh: Schema.Struct({
      event: Schema.Literal("subagent/lifecycle"),
      subagent: Schema.Struct({
        childSessionId: TrimmedNonEmptyString,
        runId: TrimmedNonEmptyString,
        provider: TrimmedNonEmptyString,
        state: Schema.Literals(["started", "finished"]),
        stopReason: Schema.optionalKey(Schema.String),
      }),
    }),
  }),
);

/**
 * Extracts subagent lifecycle & delegation events from both DSH ACP RFD (`subagent_update` /
 * `session_message`) and legacy DSH 0.4.39+ `_meta.dsh` `subagent/lifecycle` notifications.
 */
export function extractDshSubagentSessionEvent(
  notification: AcpSchema.SessionNotification,
): AcpSubagentSessionEvent | undefined {
  const update = notification.update;

  if (update.sessionUpdate === "_t3_unknown") {
    if (update.originalSessionUpdate === "subagent_update") {
      const child = decodeRfdChildState(update.raw);
      if (Option.isNone(child)) return undefined;
      const { sessionId, state } = child.value;
      const unfinishedMessage = acpUnfinishedStopMessage(state.stopReason);
      return {
        type: "state",
        childSessionId: sessionId,
        parentSessionId: notification.sessionId,
        status:
          state.state === "running" || state.state === "requires_action"
            ? "running"
            : state.stopReason === "error" || unfinishedMessage !== undefined
              ? "failed"
              : state.stopReason === "cancelled" || state.state === "unknown"
                ? "cancelled"
                : "completed",
        result: state.error?.message ?? unfinishedMessage ?? null,
      };
    }
    if (update.originalSessionUpdate === "session_message") {
      const delegation = decodeRfdDelegation(update.raw);
      if (Option.isNone(delegation)) return undefined;
      return {
        type: "delegation",
        childSessionId: notification.sessionId,
        parentSessionId: delegation.value.senderSessionId ?? null,
        delegationId: delegation.value.messageId,
        prompt: delegation.value.content
          .flatMap((block) =>
            block.type === "text" && block.text !== undefined ? [block.text] : [],
          )
          .join("\n"),
      };
    }
    return undefined;
  }

  if (update.sessionUpdate === "session_info_update") {
    const legacy = decodeLegacyDshLifecycle(update._meta);
    if (Option.isNone(legacy)) return undefined;
    const { childSessionId, state, stopReason } = legacy.value.dsh.subagent;
    return {
      type: "state",
      childSessionId,
      parentSessionId: notification.sessionId,
      status:
        state === "started"
          ? "running"
          : stopReason === "error"
            ? "failed"
            : stopReason === "aborted" || stopReason === "cancelled"
              ? "cancelled"
              : "completed",
      result: null,
    };
  }

  return undefined;
}
