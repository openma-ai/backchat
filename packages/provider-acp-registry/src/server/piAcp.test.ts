import { assert, describe, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import type * as AcpSessionRuntime from "@t3tools/provider-acp/server/AcpSessionRuntime";
import type * as AcpSchema from "effect-acp/compat";

import { piAcpForkFromTurn, piAcpSteering } from "./piAcp.ts";

describe("piAcp", () => {
  it.effect("sends _session/steering and succeeds when outcome is injected", () =>
    Effect.gen(function* () {
      const calls: Array<{ readonly method: string; readonly payload: unknown }> = [];
      const runtime = {
        request: (method: string, payload: unknown) => {
          calls.push({ method, payload });
          return Effect.succeed({ outcome: "injected" });
        },
      } as unknown as AcpSessionRuntime.AcpSessionRuntime["Service"];

      const steerId = yield* piAcpSteering.send(runtime, "sess-1", "Pivot to SQLite", []);
      assert.isUndefined(steerId);
      assert.equal(calls.length, 1);
      assert.equal(calls[0]?.method, "_session/steering");
      assert.deepEqual(calls[0]?.payload, {
        sessionId: "sess-1",
        prompt: [{ type: "text", text: "Pivot to SQLite" }],
        _meta: { steering: { idleBehavior: "promptRequired" } },
      });
    }),
  );

  it.effect("fails with AcpRequestError when _session/steering replies promptRequired", () =>
    Effect.gen(function* () {
      const runtime = {
        request: () => Effect.succeed({ outcome: "promptRequired", reason: "noRunningTurn" }),
      } as unknown as AcpSessionRuntime.AcpSessionRuntime["Service"];

      const exit = yield* Effect.exit(piAcpSteering.send(runtime, "sess-1", "Follow up", []));
      assert.isTrue(Exit.isFailure(exit));
    }),
  );

  it("detects jetbrains.air.fork inclusive capability and extracts messageId", () => {
    assert.equal(
      piAcpForkFromTurn.supported({
        protocolVersion: 1,
        agentCapabilities: {
          _meta: {
            jetbrains: { air: { fork: { version: 1, inclusive: true } } },
          },
        },
      } as unknown as AcpSchema.InitializeResponse),
      true,
    );
    assert.equal(
      piAcpForkFromTurn.supported({
        protocolVersion: 1,
        agentCapabilities: {},
      } as unknown as AcpSchema.InitializeResponse),
      false,
    );

    const turnId = piAcpForkFromTurn.nativeTurnId({
      sessionId: "sess-1",
      update: {
        sessionUpdate: "agent_message_chunk",
        messageId: "msg-42",
        content: { type: "text", text: "hi" },
      },
    } as unknown as AcpSchema.SessionNotification);
    assert.equal(turnId, "msg-42");
    assert.deepEqual(piAcpForkFromTurn.forkMeta("msg-42"), {
      jetbrains: { air: { fork: { version: 1, messageId: "msg-42" } } },
    });
  });
});
