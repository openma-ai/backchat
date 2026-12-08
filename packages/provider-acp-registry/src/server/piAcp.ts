import type { AcpAdapterV2Flavor } from "@t3tools/provider-acp/server/adapter";
import * as Effect from "effect/Effect";
import * as Predicate from "effect/Predicate";
import * as EffectAcpErrors from "effect-acp/errors";
import type * as EffectAcpSchema from "effect-acp/compat";

const isRecord = (value: unknown): value is Record<string, unknown> =>
  Predicate.isObject(value) && !Array.isArray(value);

/** Native mid-turn steering for `@openma/pi-acp` over `_session/steering`. */
export const piAcpSteering: NonNullable<AcpAdapterV2Flavor["steering"]> = {
  send: Effect.fn("piAcp.steering.send")(function* (runtime, sessionId, text, images) {
    const prompt: Array<EffectAcpSchema.ContentBlock> = [
      ...(text.length > 0 ? [{ type: "text" as const, text }] : []),
      ...images,
    ];
    if (prompt.length === 0) return undefined;
    const response = yield* runtime.request("_session/steering", {
      sessionId,
      prompt,
      _meta: {
        steering: {
          idleBehavior: "promptRequired",
        },
      },
    });
    if (isRecord(response) && response.outcome === "promptRequired") {
      return yield* new EffectAcpErrors.AcpRequestError({
        method: "_session/steering",
        code: -32600,
        errorMessage:
          typeof response.reason === "string"
            ? `Pi ACP turn is not active (${response.reason}).`
            : "Pi ACP turn is not active.",
        data: response,
      });
    }
    return undefined;
  }),
};

/**
 * Inclusive assistant-message fork support advertised by `@openma/pi-acp`
 * (`agentCapabilities._meta.jetbrains.air.fork = { version: 1, inclusive: true }`).
 */
export const piAcpForkFromTurn: NonNullable<AcpAdapterV2Flavor["forkFromTurn"]> = {
  supported: (initializeResult) => {
    const meta = isRecord(initializeResult.agentCapabilities?._meta)
      ? initializeResult.agentCapabilities._meta
      : undefined;
    const jetbrains = isRecord(meta?.jetbrains) ? meta.jetbrains : undefined;
    const air = isRecord(jetbrains?.air) ? jetbrains.air : undefined;
    const fork = isRecord(air?.fork) ? air.fork : undefined;
    return fork?.version === 1 && fork?.inclusive === true;
  },
  nativeTurnId: (notification) => {
    const update = notification.update;
    if (update.sessionUpdate !== "agent_message_chunk") return undefined;
    const messageId = (update as { readonly messageId?: unknown }).messageId;
    return typeof messageId === "string" && messageId.trim().length > 0
      ? messageId.trim()
      : undefined;
  },
  forkMeta: (nativeTurnId) => ({
    jetbrains: {
      air: {
        fork: {
          version: 1,
          messageId: nativeTurnId,
        },
      },
    },
  }),
};
