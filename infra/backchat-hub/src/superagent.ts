// @effect-diagnostics globalFetch:off globalDate:off -- standalone SuperAgent orchestrator runs in Node and Cloudflare Workers without Effect runtime.
import type { ControlHubCore, SuperAgentHistoryEntry } from "./core.ts";

export interface SuperAgentLlmConfig {
  readonly provider?: "openai" | "anthropic" | undefined;
  readonly baseUrl?: string | undefined;
  readonly apiKey?: string | undefined;
  readonly model?: string | undefined;
}

export interface SuperAgentToolTrace {
  readonly name: string;
  readonly summary: string;
}

export interface SuperAgentReply {
  readonly reply: string;
  readonly toolCalls: ReadonlyArray<SuperAgentToolTrace>;
  readonly mode: "llm" | "deterministic";
  readonly timestampMs: number;
}

interface HubToolSpec {
  readonly name: string;
  readonly description: string;
  readonly parameters: Readonly<Record<string, unknown>>;
}

const SUPERAGENT_TOOLS: ReadonlyArray<HubToolSpec> = [
  {
    name: "list_nodes",
    description:
      "List all connected Backchat machines with their egress level, access mode, and Mabox availability.",
    parameters: { type: "object", properties: {}, additionalProperties: false },
  },
  {
    name: "list_projects",
    description: "List registered projects on a specific connected Backchat node.",
    parameters: {
      type: "object",
      properties: { nodeId: { type: "string", description: "Target nodeId from list_nodes" } },
      required: ["nodeId"],
      additionalProperties: false,
    },
  },
  {
    name: "list_threads",
    description:
      "List active threads on a specific Backchat node (optionally filtered by projectId).",
    parameters: {
      type: "object",
      properties: {
        nodeId: { type: "string" },
        projectId: { type: "string" },
        limit: { type: "number" },
      },
      required: ["nodeId"],
      additionalProperties: false,
    },
  },
  {
    name: "read_thread",
    description:
      "Read the clean, sanitized text transcript and pending requests of a thread on a node.",
    parameters: {
      type: "object",
      properties: {
        nodeId: { type: "string" },
        threadId: { type: "string" },
        limit: { type: "number" },
      },
      required: ["nodeId", "threadId"],
      additionalProperties: false,
    },
  },
  {
    name: "launch_thread",
    description:
      "Launch a new coding thread on a node (optionally inside a Mabox MicroVM or Git worktree) with a text prompt.",
    parameters: {
      type: "object",
      properties: {
        nodeId: { type: "string" },
        projectId: { type: "string" },
        title: { type: "string" },
        message: { type: "string" },
        workspaceMode: { type: "string", enum: ["local", "worktree", "mabox"] },
      },
      required: ["nodeId", "projectId", "title", "message"],
      additionalProperties: false,
    },
  },
  {
    name: "send_message",
    description: "Send a plain-text follow-up instruction to an existing thread on a node.",
    parameters: {
      type: "object",
      properties: {
        nodeId: { type: "string" },
        threadId: { type: "string" },
        message: { type: "string" },
      },
      required: ["nodeId", "threadId", "message"],
      additionalProperties: false,
    },
  },
  {
    name: "interrupt_thread",
    description: "Stop the currently running turn in a thread on a node.",
    parameters: {
      type: "object",
      properties: {
        nodeId: { type: "string" },
        threadId: { type: "string" },
      },
      required: ["nodeId", "threadId"],
      additionalProperties: false,
    },
  },
  {
    name: "respond_pending_request",
    description: "Answer a pending user question or approval request on a node's thread.",
    parameters: {
      type: "object",
      properties: {
        nodeId: { type: "string" },
        threadId: { type: "string" },
        requestId: { type: "string" },
        answer: { type: "string" },
      },
      required: ["nodeId", "threadId", "requestId", "answer"],
      additionalProperties: false,
    },
  },
];

const SUPERAGENT_SYSTEM_PROMPT = [
  "You are Backchat SuperAgent — a concise, high-signal multi-machine engineering control plane orchestrator.",
  "Connected Backchat nodes enforce strict text-only / DLP egress hygiene on the host.",
  "Always inspect live nodes/threads with your tools before reporting status or dispatching work.",
  "Never claim a node executed code unless the tool result confirmed it; if a node is in read-only mode, state that clearly.",
  "Keep replies crisp, structured, and easy to read on mobile. Respond in the same language as the user.",
].join("\n");

async function executeHubTool(
  core: ControlHubCore,
  name: string,
  args: Readonly<Record<string, unknown>>,
): Promise<{ readonly output: unknown; readonly summary: string }> {
  switch (name) {
    case "list_nodes": {
      const nodes = core.listNodes();
      return { output: { nodes }, summary: `${nodes.length} node(s) online` };
    }
    case "list_projects": {
      const nodeId = String(args.nodeId ?? "");
      const res = await core.invokeNodeRpc(nodeId, "projects.list", {});
      return { output: res.result, summary: `projects on ${nodeId}` };
    }
    case "list_threads": {
      const nodeId = String(args.nodeId ?? "");
      const res = await core.invokeNodeRpc(nodeId, "threads.list", {
        ...(typeof args.projectId === "string" ? { projectId: args.projectId } : {}),
        ...(typeof args.limit === "number" ? { limit: args.limit } : {}),
      });
      return { output: res.result, summary: `threads on ${nodeId}` };
    }
    case "read_thread": {
      const nodeId = String(args.nodeId ?? "");
      const threadId = String(args.threadId ?? "");
      const res = await core.invokeNodeRpc(nodeId, "threads.read", {
        threadId,
        ...(typeof args.limit === "number" ? { limit: args.limit } : {}),
      });
      return { output: res.result, summary: `read ${threadId} on ${nodeId}` };
    }
    case "launch_thread": {
      const nodeId = String(args.nodeId ?? "");
      const res = await core.invokeNodeRpc(nodeId, "threads.launch", {
        projectId: String(args.projectId ?? ""),
        title: String(args.title ?? "Hub task"),
        message: String(args.message ?? ""),
        ...(typeof args.workspaceMode === "string" ? { workspaceMode: args.workspaceMode } : {}),
      });
      return { output: res.result, summary: `launched thread on ${nodeId}` };
    }
    case "send_message": {
      const nodeId = String(args.nodeId ?? "");
      const threadId = String(args.threadId ?? "");
      const res = await core.invokeNodeRpc(nodeId, "threads.send", {
        threadId,
        message: String(args.message ?? ""),
      });
      return { output: res.result, summary: `sent message to ${threadId}` };
    }
    case "interrupt_thread": {
      const nodeId = String(args.nodeId ?? "");
      const threadId = String(args.threadId ?? "");
      const res = await core.invokeNodeRpc(nodeId, "threads.interrupt", { threadId });
      return { output: res.result, summary: `interrupted ${threadId}` };
    }
    case "respond_pending_request": {
      const nodeId = String(args.nodeId ?? "");
      const threadId = String(args.threadId ?? "");
      const requestId = String(args.requestId ?? "");
      const answer = String(args.answer ?? "");
      const res = await core.invokeNodeRpc(nodeId, "pendingRequests.respond", {
        threadId,
        requestId,
        answer,
      });
      core.resolveApprovalLocally(nodeId, requestId);
      return { output: res.result, summary: `answered ${requestId}` };
    }
    default:
      throw new Error(`Unknown SuperAgent tool: ${name}`);
  }
}

async function runDeterministicSuperAgent(
  core: ControlHubCore,
  prompt: string,
): Promise<SuperAgentReply> {
  const trimmed = prompt.trim();
  const lower = trimmed.toLowerCase();
  const toolCalls: SuperAgentToolTrace[] = [];

  const nodes = core.listNodes();
  toolCalls.push({ name: "list_nodes", summary: `${nodes.length} node(s) online` });

  if (nodes.length === 0) {
    return {
      reply:
        "当前没有在线的 Backchat 节点。请在桌面端 Settings → Sharing & access → Control Hub 中开启连接。",
      toolCalls,
      mode: "deterministic",
      timestampMs: Date.now(),
    };
  }

  // Command: send <nodeId> <threadId> <message...>
  const sendMatch = /^send\s+(\S+)\s+(\S+)\s+([\s\S]+)$/iu.exec(trimmed);
  if (sendMatch) {
    const [, nodeId, threadId, message] = sendMatch;
    try {
      const out = await executeHubTool(core, "send_message", { nodeId, threadId, message });
      toolCalls.push({ name: "send_message", summary: out.summary });
      return {
        reply: `已向节点 \`${nodeId}\` 的线程 \`${threadId}\` 发送消息。`,
        toolCalls,
        mode: "deterministic",
        timestampMs: Date.now(),
      };
    } catch (error) {
      return {
        reply: `发送失败：${error instanceof Error ? error.message : String(error)}`,
        toolCalls,
        mode: "deterministic",
        timestampMs: Date.now(),
      };
    }
  }

  // Command: stop / interrupt <nodeId> <threadId>
  const stopMatch = /^(?:stop|interrupt)\s+(\S+)\s+(\S+)$/iu.exec(trimmed);
  if (stopMatch) {
    const [, nodeId, threadId] = stopMatch;
    try {
      const out = await executeHubTool(core, "interrupt_thread", { nodeId, threadId });
      toolCalls.push({ name: "interrupt_thread", summary: out.summary });
      return {
        reply: `已请求停止节点 \`${nodeId}\` 的线程 \`${threadId}\`。`,
        toolCalls,
        mode: "deterministic",
        timestampMs: Date.now(),
      };
    } catch (error) {
      return {
        reply: `停止失败：${error instanceof Error ? error.message : String(error)}`,
        toolCalls,
        mode: "deterministic",
        timestampMs: Date.now(),
      };
    }
  }

  // Command: read <nodeId> <threadId>
  const readMatch = /^read\s+(\S+)\s+(\S+)$/iu.exec(trimmed);
  if (readMatch) {
    const [, nodeId, threadId] = readMatch;
    try {
      const out = await executeHubTool(core, "read_thread", { nodeId, threadId, limit: 8 });
      toolCalls.push({ name: "read_thread", summary: out.summary });
      const detail = out.output as {
        readonly thread?: { readonly title?: string; readonly status?: string };
        readonly messages?: ReadonlyArray<{ readonly role: string; readonly text: string }>;
      };
      const lines = [
        `**${detail.thread?.title ?? threadId}** (${detail.thread?.status ?? "unknown"})`,
        ...(detail.messages ?? [])
          .slice(-6)
          .map((msg) => `- **${msg.role}**: ${msg.text.slice(0, 300)}`),
      ];
      return {
        reply: lines.join("\n"),
        toolCalls,
        mode: "deterministic",
        timestampMs: Date.now(),
      };
    } catch (error) {
      return {
        reply: `读取失败：${error instanceof Error ? error.message : String(error)}`,
        toolCalls,
        mode: "deterministic",
        timestampMs: Date.now(),
      };
    }
  }

  // Default overview: summarize all nodes, active threads, and pending approvals
  const sections: string[] = [];
  const approvals = core.listApprovals();
  if (
    approvals.length > 0 &&
    (lower.includes("approv") ||
      lower.includes("审批") ||
      lower.includes("status") ||
      lower.includes("状态") ||
      true)
  ) {
    sections.push(
      `### 待处理审批 (${approvals.length})\n` +
        approvals
          .slice(0, 5)
          .map((item) => `- [${item.nodeLabel}] **${item.threadTitle}**: ${item.summary}`)
          .join("\n"),
    );
  }

  const nodeLines: string[] = [];
  for (const node of nodes) {
    let threadSummary = "";
    try {
      const res = await executeHubTool(core, "list_threads", { nodeId: node.nodeId, limit: 5 });
      toolCalls.push({ name: "list_threads", summary: res.summary });
      const payload = res.output as {
        readonly threads?: ReadonlyArray<{
          readonly id: string;
          readonly title: string;
          readonly status: string;
        }>;
      };
      const threads = payload.threads ?? [];
      threadSummary =
        threads.length === 0
          ? "暂无活跃线程"
          : threads
              .slice(0, 5)
              .map((t) => `  - \`${t.id}\` **${t.title}** (${t.status})`)
              .join("\n");
    } catch (error) {
      threadSummary = `  - 查询失败: ${error instanceof Error ? error.message : String(error)}`;
    }
    nodeLines.push(
      `- **${node.label}** (\`${node.nodeId}\`) · ${node.egressLevel} · ${node.accessMode}${node.maboxAvailable ? " · Mabox VM" : ""}\n${threadSummary}`,
    );
  }

  sections.push(`### 在线节点 (${nodes.length})\n${nodeLines.join("\n")}`);
  sections.push(
    `_提示：未配置 HUB_LLM_API_KEY，当前为内置快捷中控模式。支持命令：\`status\`、\`read <nodeId> <threadId>\`、\`send <nodeId> <threadId> <消息>\`、\`stop <nodeId> <threadId>\`。配置 LLM API Key 后即可直接自然语言跨节点调度。_`,
  );

  return {
    reply: sections.join("\n\n"),
    toolCalls,
    mode: "deterministic",
    timestampMs: Date.now(),
  };
}

async function runOpenAiCompatibleSuperAgent(
  core: ControlHubCore,
  prompt: string,
  history: ReadonlyArray<SuperAgentHistoryEntry>,
  llm: SuperAgentLlmConfig,
): Promise<SuperAgentReply> {
  const baseUrl = (llm.baseUrl?.trim() || "https://api.openai.com/v1").replace(/\/+$/u, "");
  const model = llm.model?.trim() || "gpt-4o-mini";
  const toolCalls: SuperAgentToolTrace[] = [];

  type OpenAiMessage =
    | { readonly role: "system" | "user" | "assistant"; readonly content: string }
    | {
        readonly role: "assistant";
        readonly content: string | null;
        readonly tool_calls: ReadonlyArray<{
          readonly id: string;
          readonly type: "function";
          readonly function: { readonly name: string; readonly arguments: string };
        }>;
      }
    | { readonly role: "tool"; readonly tool_call_id: string; readonly content: string };

  const messages: OpenAiMessage[] = [
    { role: "system", content: SUPERAGENT_SYSTEM_PROMPT },
    ...history.slice(-12).map((entry) => ({ role: entry.role, content: entry.text })),
    { role: "user", content: prompt },
  ];

  const openAiTools = SUPERAGENT_TOOLS.map((tool) => ({
    type: "function" as const,
    function: {
      name: tool.name,
      description: tool.description,
      parameters: tool.parameters,
    },
  }));

  for (let step = 0; step < 8; step += 1) {
    const response = await fetch(`${baseUrl}/chat/completions`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        authorization: `Bearer ${llm.apiKey}`,
      },
      body: JSON.stringify({
        model,
        messages,
        tools: openAiTools,
        tool_choice: "auto",
      }),
    });
    if (!response.ok) {
      const errBody = await response.text().catch(() => "");
      throw new Error(`SuperAgent LLM HTTP ${response.status}: ${errBody.slice(0, 240)}`);
    }
    const data = (await response.json()) as {
      readonly choices?: ReadonlyArray<{
        readonly message?: {
          readonly content?: string | null;
          readonly tool_calls?: ReadonlyArray<{
            readonly id: string;
            readonly type: "function";
            readonly function: { readonly name: string; readonly arguments: string };
          }>;
        };
      }>;
    };
    const msg = data.choices?.[0]?.message;
    if (!msg) break;

    if (msg.tool_calls && msg.tool_calls.length > 0) {
      messages.push({
        role: "assistant",
        content: msg.content ?? null,
        tool_calls: msg.tool_calls,
      });
      for (const call of msg.tool_calls) {
        let parsedArgs: Record<string, unknown> = {};
        try {
          parsedArgs = JSON.parse(call.function.arguments || "{}") as Record<string, unknown>;
        } catch {
          parsedArgs = {};
        }
        let toolContent: string;
        try {
          const out = await executeHubTool(core, call.function.name, parsedArgs);
          toolCalls.push({ name: call.function.name, summary: out.summary });
          toolContent = JSON.stringify(out.output);
        } catch (error) {
          const message = error instanceof Error ? error.message : String(error);
          toolCalls.push({ name: call.function.name, summary: `error: ${message.slice(0, 80)}` });
          toolContent = JSON.stringify({ error: message });
        }
        messages.push({ role: "tool", tool_call_id: call.id, content: toolContent });
      }
      continue;
    }

    return {
      reply: msg.content?.trim() || "(No response)",
      toolCalls,
      mode: "llm",
      timestampMs: Date.now(),
    };
  }

  return {
    reply: "SuperAgent reached its tool-call step limit before finishing.",
    toolCalls,
    mode: "llm",
    timestampMs: Date.now(),
  };
}

async function runAnthropicSuperAgent(
  core: ControlHubCore,
  prompt: string,
  history: ReadonlyArray<SuperAgentHistoryEntry>,
  llm: SuperAgentLlmConfig,
): Promise<SuperAgentReply> {
  const baseUrl = (llm.baseUrl?.trim() || "https://api.anthropic.com").replace(/\/+$/u, "");
  const model = llm.model?.trim() || "claude-sonnet-4-5";
  const toolCalls: SuperAgentToolTrace[] = [];

  type AnthropicBlock =
    | { readonly type: "text"; readonly text: string }
    | {
        readonly type: "tool_use";
        readonly id: string;
        readonly name: string;
        readonly input: Readonly<Record<string, unknown>>;
      }
    | { readonly type: "tool_result"; readonly tool_use_id: string; readonly content: string };

  const messages: Array<{
    readonly role: "user" | "assistant";
    readonly content: string | AnthropicBlock[];
  }> = [
    ...history.slice(-12).map((entry) => ({ role: entry.role, content: entry.text })),
    { role: "user", content: prompt },
  ];

  const anthropicTools = SUPERAGENT_TOOLS.map((tool) => ({
    name: tool.name,
    description: tool.description,
    input_schema: tool.parameters,
  }));

  for (let step = 0; step < 8; step += 1) {
    const response = await fetch(`${baseUrl}/v1/messages`, {
      method: "POST",
      headers: {
        "content-type": "application/json",
        "x-api-key": llm.apiKey ?? "",
        "anthropic-version": "2023-06-01",
      },
      body: JSON.stringify({
        model,
        max_tokens: 1500,
        system: SUPERAGENT_SYSTEM_PROMPT,
        messages,
        tools: anthropicTools,
      }),
    });
    if (!response.ok) {
      const errBody = await response.text().catch(() => "");
      throw new Error(`SuperAgent Anthropic HTTP ${response.status}: ${errBody.slice(0, 240)}`);
    }
    const data = (await response.json()) as { readonly content?: ReadonlyArray<AnthropicBlock> };
    const blocks = data.content ?? [];
    const toolUses = blocks.filter(
      (b): b is Extract<AnthropicBlock, { readonly type: "tool_use" }> => b.type === "tool_use",
    );
    if (toolUses.length > 0) {
      messages.push({ role: "assistant", content: [...blocks] });
      const results: AnthropicBlock[] = [];
      for (const use of toolUses) {
        let content: string;
        try {
          const out = await executeHubTool(core, use.name, use.input);
          toolCalls.push({ name: use.name, summary: out.summary });
          content = JSON.stringify(out.output);
        } catch (error) {
          const message = error instanceof Error ? error.message : String(error);
          toolCalls.push({ name: use.name, summary: `error: ${message.slice(0, 80)}` });
          content = JSON.stringify({ error: message });
        }
        results.push({ type: "tool_result", tool_use_id: use.id, content });
      }
      messages.push({ role: "user", content: results });
      continue;
    }

    const text = blocks
      .filter((b): b is Extract<AnthropicBlock, { readonly type: "text" }> => b.type === "text")
      .map((b) => b.text)
      .join("\n")
      .trim();
    return {
      reply: text || "(No response)",
      toolCalls,
      mode: "llm",
      timestampMs: Date.now(),
    };
  }

  return {
    reply: "SuperAgent reached its tool-call step limit before finishing.",
    toolCalls,
    mode: "llm",
    timestampMs: Date.now(),
  };
}

export async function runSuperAgentTurn(
  core: ControlHubCore,
  prompt: string,
  llm?: SuperAgentLlmConfig | undefined,
): Promise<SuperAgentReply> {
  const history = core.listSuperAgentHistory();
  core.appendSuperAgentHistory({
    id: `u-${Date.now()}`,
    role: "user",
    text: prompt,
    timestampMs: Date.now(),
  });

  const result = llm?.apiKey?.trim()
    ? llm.provider === "anthropic"
      ? await runAnthropicSuperAgent(core, prompt, history, llm)
      : await runOpenAiCompatibleSuperAgent(core, prompt, history, llm)
    : await runDeterministicSuperAgent(core, prompt);

  core.appendSuperAgentHistory({
    id: `a-${result.timestampMs}`,
    role: "assistant",
    text: result.reply,
    toolCalls: result.toolCalls,
    timestampMs: result.timestampMs,
  });

  return result;
}
