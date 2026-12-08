import { assert, describe, it } from "@effect/vitest";
import type * as AcpSchema from "effect-acp/compat";
import type { AcpToolCallState } from "@t3tools/provider-acp/server/runtimeModel";

import { applyBackchatRegistryOverlays } from "./AcpRegistrySupport.ts";
import {
  extractDshElicitationForm,
  extractDshSubagentSessionEvent,
  extractDshSubagentUpdate,
  isDshProvisionalSubagentTool,
} from "./dshAcp.ts";

describe("dshAcp", () => {
  it("parses _meta['dsh.userQuestions'] with descriptions, multiSelect, and __other custom fields", () => {
    const request = {
      sessionId: "sess-1",
      mode: "form" as const,
      message: "Clarify requirements",
      requestedSchema: {
        type: "object",
        properties: {
          question_0: {
            type: "string",
            enum: ["SQLite", "Postgres", "Other"],
          },
          question_0__other: {
            type: "string",
          },
          question_1: {
            type: "array",
            items: {
              type: "string",
              enum: ["Unit", "E2E"],
            },
          },
          question_2: {
            type: "string",
          },
        },
        required: ["question_0"],
      },
      _meta: {
        "dsh.userQuestions": {
          version: 1,
          questions: [
            {
              id: "db",
              header: "Storage",
              question: "Which database should we use?",
              detail: "Local mode only needs embedded storage.",
              options: [
                { label: "SQLite", description: "Zero-config embedded DB" },
                { label: "Postgres", description: "Managed external cluster" },
              ],
            },
            {
              id: "tests",
              header: "Verification",
              question: "Which test suites should run?",
              multiSelect: true,
              options: [
                { label: "Unit", description: "Fast Vitest unit suite" },
                { label: "E2E", description: "Full browser flow" },
              ],
            },
            {
              id: "notes",
              header: "Notes",
              question: "Any extra constraints?",
            },
          ],
        },
      },
    } as unknown as Parameters<typeof extractDshElicitationForm>[0];

    const form = extractDshElicitationForm(request);
    assert.isDefined(form);
    assert.equal(form!.questions.length, 3);
    assert.equal(form!.questions[0]?.header, "Storage");
    assert.include(form!.questions[0]?.question ?? "", "Which database should we use?");
    assert.include(form!.questions[0]?.question ?? "", "Local mode only needs embedded storage.");
    assert.deepEqual(form!.questions[0]?.options, [
      { label: "SQLite", description: "Zero-config embedded DB", value: "SQLite" },
      { label: "Postgres", description: "Managed external cluster", value: "Postgres" },
    ]);
    assert.equal(form!.questions[1]?.multiSelect, true);
    assert.equal(form!.questions[1]?.allowCustomAnswer, false);

    // Selecting a standard choice
    assert.deepEqual(
      form!.respond({
        question_0: "SQLite",
        question_1: ["Unit", "E2E"],
        question_2: "keep it fast",
      }),
      {
        action: "accept",
        content: {
          question_0: "SQLite",
          question_1: ["Unit", "E2E"],
          question_2: "keep it fast",
        },
      },
    );

    // Providing custom free-text routes to question_0__other and selects Other sentinel
    assert.deepEqual(
      form!.respond({
        question_0: "DuckDB",
      }),
      {
        action: "accept",
        content: {
          question_0: "Other",
          question_0__other: "DuckDB",
        },
      },
    );

    // Missing required field cancels
    assert.deepEqual(form!.respond({}), { action: "cancel" });
  });

  it("extracts DSH RFD subagent_update, session_message, and legacy _meta.dsh lifecycle", () => {
    const rfdState = extractDshSubagentSessionEvent({
      sessionId: "parent-1",
      update: {
        sessionUpdate: "_t3_unknown",
        originalSessionUpdate: "subagent_update",
        raw: {
          sessionId: "child-1",
          state: { state: "running" },
        },
      },
    } as unknown as AcpSchema.SessionNotification);
    assert.deepEqual(rfdState, {
      type: "state",
      childSessionId: "child-1",
      parentSessionId: "parent-1",
      status: "running",
      result: null,
    });

    const rfdDelegation = extractDshSubagentSessionEvent({
      sessionId: "child-1",
      update: {
        sessionUpdate: "_t3_unknown",
        originalSessionUpdate: "session_message",
        raw: {
          messageId: "msg-1",
          senderSessionId: "parent-1",
          content: [{ type: "text", text: "Audit the DAG engine" }],
        },
      },
    } as unknown as AcpSchema.SessionNotification);
    assert.deepEqual(rfdDelegation, {
      type: "delegation",
      childSessionId: "child-1",
      parentSessionId: "parent-1",
      delegationId: "msg-1",
      prompt: "Audit the DAG engine",
    });

    const legacyStarted = extractDshSubagentSessionEvent({
      sessionId: "parent-1",
      update: {
        sessionUpdate: "session_info_update",
        _meta: {
          dsh: {
            event: "subagent/lifecycle",
            subagent: {
              childSessionId: "child-legacy",
              runId: "run-9",
              provider: "dsh",
              state: "started",
            },
          },
        },
      },
    } as unknown as AcpSchema.SessionNotification);
    assert.deepEqual(legacyStarted, {
      type: "state",
      childSessionId: "child-legacy",
      parentSessionId: "parent-1",
      status: "running",
      result: null,
    });

    const legacyAborted = extractDshSubagentSessionEvent({
      sessionId: "parent-1",
      update: {
        sessionUpdate: "session_info_update",
        _meta: {
          dsh: {
            event: "subagent/lifecycle",
            subagent: {
              childSessionId: "child-legacy",
              runId: "run-9",
              provider: "dsh",
              state: "finished",
              stopReason: "aborted",
            },
          },
        },
      },
    } as unknown as AcpSchema.SessionNotification);
    assert.deepEqual(legacyAborted, {
      type: "state",
      childSessionId: "child-legacy",
      parentSessionId: "parent-1",
      status: "cancelled",
      result: null,
    });
  });

  it("recognizes DSH Subagent tool calls and provisional streaming state", () => {
    const provisional = {
      toolCallId: "tc-1",
      status: "in_progress",
      data: { name: "Subagent", rawInput: {} },
    } as unknown as AcpToolCallState;
    assert.equal(isDshProvisionalSubagentTool(provisional), true);
    assert.isUndefined(extractDshSubagentUpdate(provisional));

    const ready = {
      toolCallId: "tc-1",
      status: "in_progress",
      data: {
        name: "Subagent",
        rawInput: { prompt: "Fix tests", description: "Fix failing suite" },
      },
    } as unknown as AcpToolCallState;
    assert.equal(isDshProvisionalSubagentTool(ready), false);
    assert.deepEqual(extractDshSubagentUpdate(ready), {
      nativeTaskId: "tc-1",
      childSessionId: null,
      prompt: "Fix tests",
      title: "Fix failing suite",
      model: null,
      status: "running",
      result: null,
    });
  });

  it("applies OpenMA overlays for dsh-acp and pi-acp while preserving upstream icon and official dsh-acp", () => {
    const merged = applyBackchatRegistryOverlays({
      version: "1.0.0",
      agents: [
        {
          id: "pi-acp",
          name: "pi ACP",
          version: "0.0.35",
          description: "old",
          icon: "https://cdn.agentclientprotocol.com/registry/v1/latest/pi-acp.svg",
          distribution: { npx: { package: "pi-acp@0.0.35" } },
        },
      ],
    });
    const pi = merged.agents.find((agent) => agent.id === "pi-acp");
    const dsh = merged.agents.find((agent) => agent.id === "dsh-acp");
    assert.isDefined(pi);
    assert.equal(pi?.distribution.npx?.package, "@openma/pi-acp@0.1.9");
    assert.equal(pi?.icon, "https://cdn.agentclientprotocol.com/registry/v1/latest/pi-acp.svg");
    assert.isDefined(dsh);
    assert.equal(dsh?.distribution.npx?.package, "@openma/deepseek-harness-acp@0.4.43");
  });
});
