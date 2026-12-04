// @effect-diagnostics nodeBuiltinImport:off globalTimers:off globalDate:off globalFetch:off -- persists host-local control-hub.json config (0600), redeems pairing codes over HTTPS, and manages outbound WebSocket reconnect timers.
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import {
  CommandId,
  ControlHubRpcError,
  GitRefName,
  MessageId,
  ProjectId,
  RuntimeRequestId,
  ThreadId,
  TrimmedNonEmptyString,
  type ControlHubAuditEntrySchema,
  type ControlHubConnectionStatusSchema,
  type ControlHubPairInput,
  type ControlHubStateResult,
  type ControlHubUpdateConfigInput,
  type OrchestrationV2DomainEvent,
  type ProviderApprovalDecision,
} from "@t3tools/contracts";
import * as MaboxRuntime from "@t3tools/mabox-runtime";
import {
  CONTROL_HUB_PROTOCOL_VERSION,
  decodeControlHubFrame,
  encodeControlHubFrame,
  isControlHubMethodAllowed,
  normalizeControlHubWsUrl,
  sanitizeToolItemForEgress,
  scrubOutboundText,
  type ControlHubAccessMode,
  type ControlHubEgressLevel,
  type ControlHubMessageSummary,
  type ControlHubMethod,
  type ControlHubNodeEvent,
  type ControlHubPendingRequestSummary,
  type ControlHubProjectSummary,
  type ControlHubThreadDetail,
  type ControlHubThreadSummary,
  type HubToNodeFrame,
  type NodeToHubFrame,
} from "@t3tools/shared/controlHub";
import * as HostProcess from "@t3tools/shared/HostProcess";
import * as Cause from "effect/Cause";
import * as Clock from "effect/Clock";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Fiber from "effect/Fiber";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Queue from "effect/Queue";
import * as Scope from "effect/Scope";
import * as Stream from "effect/Stream";
import { WebSocket as UndiciWebSocket } from "undici";

import * as ServerConfig from "../config.ts";
import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import * as Orchestrator from "../orchestration-v2/Orchestrator.ts";
import * as ProjectStore from "../orchestration-v2/ProjectStore.ts";
import * as ThreadManagementService from "../orchestration-v2/ThreadManagementService.ts";
import * as ServerSettings from "../serverSettings.ts";

interface PersistedControlHubConfig {
  readonly enabled: boolean;
  readonly hubUrl: string;
  readonly nodeLabel: string;
  readonly hubToken: string;
  readonly egressLevel: ControlHubEgressLevel;
  readonly accessMode: ControlHubAccessMode;
  readonly dlpEnabled: boolean;
}

const DEFAULT_EGRESS_LEVEL: ControlHubEgressLevel = "text-only";
const DEFAULT_ACCESS_MODE: ControlHubAccessMode = "chat-only";
const MAX_AUDIT_ENTRIES = 60;
const textEncoder = new TextEncoder();

function defaultNodeLabel(): string {
  try {
    return NodeOS.hostname().replace(/\.local$/u, "") || "Backchat Node";
  } catch {
    return "Backchat Node";
  }
}

function defaultPersistedConfig(): PersistedControlHubConfig {
  return {
    enabled: false,
    hubUrl: "",
    nodeLabel: defaultNodeLabel(),
    hubToken: "",
    egressLevel: DEFAULT_EGRESS_LEVEL,
    accessMode: DEFAULT_ACCESS_MODE,
    dlpEnabled: true,
  };
}

function loadPersistedConfig(configPath: string): PersistedControlHubConfig {
  const fallback = defaultPersistedConfig();
  try {
    if (!NodeFS.existsSync(configPath)) return fallback;
    const parsed = JSON.parse(NodeFS.readFileSync(configPath, "utf8")) as Partial<
      Record<keyof PersistedControlHubConfig, unknown>
    >;
    const egressLevel: ControlHubEgressLevel =
      parsed.egressLevel === "text-only" ||
      parsed.egressLevel === "text-and-summary" ||
      parsed.egressLevel === "full-session"
        ? parsed.egressLevel
        : fallback.egressLevel;
    const accessMode: ControlHubAccessMode =
      parsed.accessMode === "read-only" || parsed.accessMode === "chat-only"
        ? parsed.accessMode
        : fallback.accessMode;
    return {
      enabled: parsed.enabled === true,
      hubUrl: typeof parsed.hubUrl === "string" ? parsed.hubUrl : "",
      nodeLabel:
        typeof parsed.nodeLabel === "string" && parsed.nodeLabel.trim().length > 0
          ? parsed.nodeLabel.trim()
          : fallback.nodeLabel,
      hubToken: typeof parsed.hubToken === "string" ? parsed.hubToken : "",
      egressLevel,
      accessMode,
      dlpEnabled: parsed.dlpEnabled !== false,
    };
  } catch {
    return fallback;
  }
}

function savePersistedConfig(configPath: string, config: PersistedControlHubConfig): void {
  const dir = NodePath.dirname(configPath);
  NodeFS.mkdirSync(dir, { recursive: true });
  const tmpPath = `${configPath}.tmp-${NodeCrypto.randomBytes(4).toString("hex")}`;
  NodeFS.writeFileSync(tmpPath, `${JSON.stringify(config, null, 2)}\n`, { mode: 0o600 });
  NodeFS.renameSync(tmpPath, configPath);
}

function toConsoleHttpUrl(rawUrl: string): string | null {
  const trimmed = rawUrl.trim();
  if (!trimmed) return null;
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol === "ws:") parsed.protocol = "http:";
    else if (parsed.protocol === "wss:") parsed.protocol = "https:";
    else if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return null;
    parsed.pathname = parsed.pathname.replace(/\/v1\/(?:node|console)\/?$/u, "") || "/";
    parsed.search = "";
    parsed.hash = "";
    return parsed.toString();
  } catch {
    return null;
  }
}

async function redeemHubPairingCode(input: {
  readonly redeemUrl: string;
  readonly code: string;
  readonly nodeId: string;
  readonly label: string;
  readonly platform: string;
}): Promise<{ readonly nodeToken: string; readonly hubName: string | null }> {
  const response = await fetch(input.redeemUrl, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      code: input.code,
      nodeId: input.nodeId,
      label: input.label,
      platform: input.platform,
    }),
  });
  const payload = (await response.json().catch(() => ({}))) as {
    readonly nodeToken?: unknown;
    readonly hubName?: unknown;
    readonly error?: unknown;
  };
  if (!response.ok) {
    const msg =
      typeof payload.error === "string" && payload.error.trim().length > 0
        ? payload.error.trim()
        : `Pairing rejected (HTTP ${response.status})`;
    throw new Error(msg);
  }
  if (typeof payload.nodeToken !== "string" || payload.nodeToken.trim().length === 0) {
    throw new Error("Control Hub did not return a node credential.");
  }
  return {
    nodeToken: payload.nodeToken.trim(),
    hubName: typeof payload.hubName === "string" ? payload.hubName : null,
  };
}

function formatIsoTime(value: unknown): string {
  if (typeof value === "string") return value;
  if (DateTime.isDateTime(value)) return DateTime.formatIso(value);
  return new Date().toISOString();
}

function approvalDecisionFromAnswer(answer: string): ProviderApprovalDecision {
  const normalized = answer.trim().toLowerCase();
  if (
    normalized === "accept" ||
    normalized === "approve" ||
    normalized === "approved" ||
    normalized === "allow" ||
    normalized === "yes" ||
    normalized === "y" ||
    normalized === "同意" ||
    normalized === "批准"
  ) {
    return "accept";
  }
  if (normalized === "acceptforsession" || normalized === "session") {
    return "acceptForSession";
  }
  if (normalized === "cancel" || normalized === "取消") {
    return "cancel";
  }
  return "decline";
}

type InboundSocketSignal =
  | { readonly kind: "frame"; readonly frame: HubToNodeFrame }
  | { readonly kind: "opened" }
  | { readonly kind: "closed"; readonly reason: string }
  | { readonly kind: "error"; readonly detail: string };

export class ControlHubAgent extends Context.Service<
  ControlHubAgent,
  {
    readonly getState: () => Effect.Effect<ControlHubStateResult>;
    readonly updateConfig: (
      input: ControlHubUpdateConfigInput,
    ) => Effect.Effect<ControlHubStateResult, ControlHubRpcError>;
    readonly pair: (
      input: ControlHubPairInput,
    ) => Effect.Effect<ControlHubStateResult, ControlHubRpcError>;
    readonly disconnect: () => Effect.Effect<ControlHubStateResult>;
    readonly clearAudit: () => Effect.Effect<ControlHubStateResult>;
  }
>()("t3/hub/ControlHubAgent") {}

const make: Effect.Effect<
  ControlHubAgent["Service"],
  never,
  | Scope.Scope
  | ServerConfig.ServerConfig
  | ServerEnvironment.ServerEnvironment
  | ProjectStore.ProjectStoreV2
  | Orchestrator.OrchestratorV2
  | ThreadManagementService.ThreadManagementService
  | ServerSettings.ServerSettingsService
> = Effect.gen(function* () {
  const serverConfig = yield* ServerConfig.ServerConfig;
  const serverEnv = yield* ServerEnvironment.ServerEnvironment;
  const nodeId = yield* serverEnv.getEnvironmentId;
  const platform = yield* HostProcess.Platform;
  const projectStore = yield* ProjectStore.ProjectStoreV2;
  const orchestrator = yield* Orchestrator.OrchestratorV2;
  const threadManagement = yield* ThreadManagementService.ThreadManagementService;
  const serverSettings = yield* ServerSettings.ServerSettingsService;
  const maboxOption = yield* Effect.serviceOption(MaboxRuntime.MaboxRuntime);

  const configPath = NodePath.join(serverConfig.stateDir, "control-hub.json");
  let currentConfig = loadPersistedConfig(configPath);
  let status: ControlHubConnectionStatusSchema = currentConfig.enabled ? "connecting" : "disabled";
  let hubName: string | null = null;
  let lastConnectedAtMs: number | null = null;
  let lastError: string | null = null;
  let activeSocket: UndiciWebSocket | null = null;
  let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  let pingTimer: ReturnType<typeof setInterval> | null = null;
  let reconnectAttempt = 0;
  let closed = false;
  let auditSeq = 0;
  const recentAudit: ControlHubAuditEntrySchema[] = [];

  const signalQueue = yield* Queue.unbounded<InboundSocketSignal>();

  const recordAudit = (entry: Omit<ControlHubAuditEntrySchema, "id" | "timestampMs">): void => {
    recentAudit.unshift({
      id: `audit-${Date.now()}-${++auditSeq}`,
      timestampMs: Date.now(),
      ...entry,
    });
    if (recentAudit.length > MAX_AUDIT_ENTRIES) {
      recentAudit.length = MAX_AUDIT_ENTRIES;
    }
  };

  const buildState = (): ControlHubStateResult => ({
    nodeId,
    config: {
      enabled: currentConfig.enabled,
      hubUrl: currentConfig.hubUrl,
      nodeLabel: currentConfig.nodeLabel,
      hasToken: currentConfig.hubToken.trim().length > 0,
      egressLevel: currentConfig.egressLevel,
      accessMode: currentConfig.accessMode,
      dlpEnabled: currentConfig.dlpEnabled,
    },
    status,
    hubName,
    consoleUrl: toConsoleHttpUrl(currentConfig.hubUrl),
    lastConnectedAtMs,
    lastError,
    recentAudit: [...recentAudit],
  });

  const sendFrame = (
    frame: NodeToHubFrame,
    auditMeta?: {
      readonly direction: "outbound-response" | "outbound-event";
      readonly method: string;
      readonly redactionCount: number;
      readonly blocked: boolean;
      readonly detail: string | null;
    },
  ): boolean => {
    const ws = activeSocket;
    if (!ws || ws.readyState !== UndiciWebSocket.OPEN) return false;
    try {
      const encoded = encodeControlHubFrame(frame);
      ws.send(encoded);
      if (auditMeta) {
        recordAudit({
          ...auditMeta,
          bytes: textEncoder.encode(encoded).byteLength,
        });
      }
      return true;
    } catch (error) {
      if (auditMeta) {
        recordAudit({
          ...auditMeta,
          bytes: 0,
          blocked: true,
          detail: error instanceof Error ? error.message : String(error),
        });
      }
      return false;
    }
  };

  const clearTimers = (): void => {
    if (reconnectTimer) {
      clearTimeout(reconnectTimer);
      reconnectTimer = null;
    }
    if (pingTimer) {
      clearInterval(pingTimer);
      pingTimer = null;
    }
  };

  const teardownSocket = (reason: string): void => {
    clearTimers();
    const ws = activeSocket;
    activeSocket = null;
    if (ws) {
      try {
        ws.close(1000, reason);
      } catch {
        // Ignore close errors.
      }
    }
  };

  const scheduleReconnect = (): void => {
    if (closed || !currentConfig.enabled) return;
    if (reconnectTimer) return;
    const delayMs = Math.min(30_000, 1_500 * 2 ** Math.min(reconnectAttempt, 4));
    reconnectAttempt += 1;
    reconnectTimer = setTimeout(() => {
      reconnectTimer = null;
      connectNow();
    }, delayMs);
    reconnectTimer.unref();
  };

  const connectNow = (): void => {
    if (closed) return;
    teardownSocket("Reconnecting");
    if (!currentConfig.enabled) {
      status = "disabled";
      hubName = null;
      lastError = null;
      return;
    }
    const wsUrl = normalizeControlHubWsUrl(currentConfig.hubUrl, "node");
    if (!wsUrl) {
      status = "error";
      lastError = "Invalid Control Hub URL. Provide an http(s):// or ws(s):// endpoint.";
      return;
    }

    status = "connecting";
    lastError = null;
    const token = currentConfig.hubToken.trim();
    const ws = new UndiciWebSocket(
      wsUrl,
      token
        ? {
            headers: {
              authorization: `Bearer ${token}`,
            },
          }
        : undefined,
    );
    activeSocket = ws;

    ws.addEventListener("open", () => {
      if (activeSocket !== ws) return;
      reconnectAttempt = 0;
      Queue.offerUnsafe(signalQueue, { kind: "opened" });
      pingTimer = setInterval(() => {
        if (activeSocket === ws && ws.readyState === UndiciWebSocket.OPEN) {
          sendFrame({ v: CONTROL_HUB_PROTOCOL_VERSION, t: "ping", ts: Date.now() });
        }
      }, 25_000);
      pingTimer.unref();
    });

    ws.addEventListener("message", (event) => {
      if (activeSocket !== ws) return;
      if (typeof event.data !== "string") {
        ws.close(1003, "Binary frames are forbidden");
        return;
      }
      const frame = decodeControlHubFrame(event.data);
      if (!frame) return;
      if (
        frame.t === "hub.welcome" ||
        frame.t === "hub.rpc.req" ||
        frame.t === "hub.kick" ||
        frame.t === "ping" ||
        frame.t === "pong"
      ) {
        Queue.offerUnsafe(signalQueue, { kind: "frame", frame });
      }
    });

    ws.addEventListener("error", () => {
      if (activeSocket !== ws) return;
      Queue.offerUnsafe(signalQueue, {
        kind: "error",
        detail: `Could not reach Control Hub at ${wsUrl}`,
      });
    });

    ws.addEventListener("close", (event) => {
      if (activeSocket !== ws) return;
      activeSocket = null;
      clearTimers();
      Queue.offerUnsafe(signalQueue, {
        kind: "closed",
        reason: event.reason || `Closed (code ${event.code})`,
      });
    });
  };

  const getWorkspaceRoots = (): Effect.Effect<ReadonlyArray<string>> =>
    projectStore.listShells().pipe(
      Effect.map((shells) => shells.map((shell) => shell.workspaceRoot)),
      Effect.orElseSucceed(() => [] as ReadonlyArray<string>),
    );

  const handleHubRpc = Effect.fn("ControlHubAgent.handleHubRpc")(function* (
    req: Extract<HubToNodeFrame, { readonly t: "hub.rpc.req" }>,
  ) {
    const cfg = currentConfig;
    if (!isControlHubMethodAllowed(req.method, cfg.accessMode)) {
      sendFrame(
        {
          v: CONTROL_HUB_PROTOCOL_VERSION,
          t: "node.rpc.res",
          id: req.id,
          ok: false,
          code: "forbidden",
          error: `Blocked by host policy: node is in '${cfg.accessMode}' mode.`,
        },
        {
          direction: "outbound-response",
          method: req.method,
          redactionCount: 0,
          blocked: true,
          detail: `Denied in ${cfg.accessMode} mode`,
        },
      );
      return;
    }

    const workspaceRoots = yield* getWorkspaceRoots();
    const scrub = (raw: string, maxChars?: number) =>
      scrubOutboundText(raw, {
        dlpEnabled: cfg.dlpEnabled,
        stripBinary: true,
        scrubPaths: true,
        workspaceRoots,
        maxChars,
      });

    const respondOk = (result: unknown, redactionCount: number, detail: string | null = null) => {
      sendFrame(
        {
          v: CONTROL_HUB_PROTOCOL_VERSION,
          t: "node.rpc.res",
          id: req.id,
          ok: true,
          result,
          redactionCount,
        },
        {
          direction: "outbound-response",
          method: req.method,
          redactionCount,
          blocked: false,
          detail,
        },
      );
    };

    const respondErr = (
      code: "forbidden" | "not_found" | "bad_request" | "internal",
      error: string,
    ) => {
      const cleanErr = scrub(error, 400);
      sendFrame(
        {
          v: CONTROL_HUB_PROTOCOL_VERSION,
          t: "node.rpc.res",
          id: req.id,
          ok: false,
          code,
          error: cleanErr.text,
        },
        {
          direction: "outbound-response",
          method: req.method,
          redactionCount: cleanErr.redactionCount,
          blocked: code === "forbidden",
          detail: `${code}: ${cleanErr.text.slice(0, 120)}`,
        },
      );
    };

    const executeMethod = (method: ControlHubMethod): Effect.Effect<void> => {
      switch (method) {
        case "projects.list":
          return projectStore.listShells().pipe(
            Effect.map((shells) => {
              let redactions = 0;
              const projects: ControlHubProjectSummary[] = shells
                .filter((shell) => !shell.archivedAt)
                .map((shell) => {
                  const cleanTitle = scrub(shell.title, 120);
                  redactions += cleanTitle.redactionCount;
                  return {
                    id: shell.id,
                    title: cleanTitle.text,
                    defaultEnvMode: shell.defaultThreadEnvMode ?? null,
                  };
                });
              respondOk({ projects }, redactions, `${projects.length} project(s)`);
            }),
            Effect.catch((cause) => Effect.sync(() => respondErr("internal", String(cause)))),
          );

        case "threads.list":
          return Effect.gen(function* () {
            const rawProjectId =
              typeof req.params.projectId === "string" && req.params.projectId.trim().length > 0
                ? ProjectId.make(req.params.projectId.trim())
                : undefined;
            const limit =
              typeof req.params.limit === "number" && Number.isFinite(req.params.limit)
                ? Math.max(1, Math.min(30, Math.floor(req.params.limit)))
                : 15;
            const entries = yield* threadManagement.listProjectThreads({
              ...(rawProjectId ? { projectId: rawProjectId } : {}),
              includeSubagents: false,
            });
            let redactions = 0;
            const threads: ControlHubThreadSummary[] = [];
            for (const entry of entries.slice(0, limit)) {
              const projection = yield* threadManagement
                .getThreadProjection(entry.id)
                .pipe(Effect.orElseSucceed(() => null));
              const latestRun = projection?.runs.at(-1);
              const pendingCount =
                projection?.runtimeRequests.filter((r) => r.status === "pending").length ?? 0;
              const cleanTitle = scrub(entry.title, 160);
              redactions += cleanTitle.redactionCount;
              const worktreePath = projection?.thread.worktreePath ?? null;
              threads.push({
                id: entry.id,
                projectId: entry.projectId,
                title: cleanTitle.text,
                status: latestRun?.status ?? "idle",
                updatedAt: formatIsoTime(entry.updatedAt),
                pendingRequestCount: pendingCount,
                isMabox: worktreePath !== null && MaboxRuntime.isMaboxWorkspaceSync(worktreePath),
              });
            }
            respondOk({ threads }, redactions, `${threads.length} thread(s)`);
          }).pipe(
            Effect.catch((cause) => Effect.sync(() => respondErr("internal", String(cause)))),
          );

        case "threads.read":
          return Effect.gen(function* () {
            const threadIdRaw =
              typeof req.params.threadId === "string" ? req.params.threadId.trim() : "";
            if (!threadIdRaw) {
              respondErr("bad_request", "Missing threadId");
              return;
            }
            const threadId = ThreadId.make(threadIdRaw);
            const limit =
              typeof req.params.limit === "number" && Number.isFinite(req.params.limit)
                ? Math.max(1, Math.min(30, Math.floor(req.params.limit)))
                : 15;
            const projection = yield* threadManagement.getThreadProjection(threadId);
            let redactions = 0;
            const cleanTitle = scrub(projection.thread.title, 160);
            redactions += cleanTitle.redactionCount;

            const messages: ControlHubMessageSummary[] = [];
            for (const msg of projection.messages.slice(-limit)) {
              const maxMsgChars =
                cfg.egressLevel === "text-only"
                  ? 1_800
                  : cfg.egressLevel === "text-and-summary"
                    ? 4_000
                    : 8_000;
              const cleanBody = scrub(msg.text, maxMsgChars);
              redactions += cleanBody.redactionCount;
              const attachSuffix =
                msg.attachments.length > 0
                  ? ` [${msg.attachments.length} attachment(s) omitted by host egress policy]`
                  : "";
              messages.push({
                id: msg.id,
                role: msg.role,
                text: `${cleanBody.text}${attachSuffix}`.trim(),
                createdAt: formatIsoTime(msg.createdAt),
              });
            }

            // Include strictly sanitized tool summaries if present on recent turn items
            if (cfg.egressLevel !== "text-only") {
              const toolItems = projection.turnItems
                .filter(
                  (item) =>
                    item.type === "command_execution" ||
                    item.type === "file_change" ||
                    item.type === "dynamic_tool",
                )
                .slice(-6);
              for (const item of toolItems) {
                if (
                  item.type !== "command_execution" &&
                  item.type !== "file_change" &&
                  item.type !== "dynamic_tool"
                ) {
                  continue;
                }
                const cleanTool = sanitizeToolItemForEgress({
                  toolName:
                    item.type === "dynamic_tool" ? (item.toolName ?? "dynamic_tool") : item.type,
                  summary: item.status,
                  egressLevel: cfg.egressLevel,
                  dlpEnabled: cfg.dlpEnabled,
                  workspaceRoots,
                });
                redactions += cleanTool.redactionCount;
                messages.push({
                  id: item.id,
                  role: "tool",
                  text: cleanTool.text,
                  createdAt: formatIsoTime(item.startedAt),
                });
              }
            }

            const pendingRequests: ControlHubPendingRequestSummary[] = projection.runtimeRequests
              .filter((r) => r.status === "pending")
              .map((r) => ({
                requestId: r.id,
                threadId: projection.thread.id,
                threadTitle: cleanTitle.text,
                kind: r.kind,
                prompt: `${r.kind} request (${r.id})`,
                options: r.kind === "user_input" ? [] : ["Approve", "Decline"],
              }));

            const worktreePath = projection.thread.worktreePath ?? null;
            const detail: ControlHubThreadDetail = {
              thread: {
                id: projection.thread.id,
                projectId: projection.thread.projectId,
                title: cleanTitle.text,
                status: projection.runs.at(-1)?.status ?? "idle",
                updatedAt: formatIsoTime(projection.thread.updatedAt),
                pendingRequestCount: pendingRequests.length,
                isMabox: worktreePath !== null && MaboxRuntime.isMaboxWorkspaceSync(worktreePath),
              },
              messages,
              pendingRequests,
              egressLevel: cfg.egressLevel,
              redactionCount: redactions,
            };
            respondOk(detail, redactions, `${messages.length} message(s), ${cfg.egressLevel}`);
          }).pipe(
            Effect.catch((cause) => Effect.sync(() => respondErr("not_found", String(cause)))),
          );

        case "threads.send":
          return Effect.gen(function* () {
            const threadIdRaw =
              typeof req.params.threadId === "string" ? req.params.threadId.trim() : "";
            const message = typeof req.params.message === "string" ? req.params.message.trim() : "";
            if (!threadIdRaw || !message) {
              respondErr("bad_request", "Missing threadId or message");
              return;
            }
            const threadId = ThreadId.make(threadIdRaw);
            const projection = yield* threadManagement.getThreadProjection(threadId);
            const sent = yield* threadManagement.sendToThread({
              projectId: projection.thread.projectId,
              commandId: CommandId.make(`hub-send-${NodeCrypto.randomUUID()}`),
              threadId,
              messageId: MessageId.make(`hub-msg-${NodeCrypto.randomUUID()}`),
              text: message,
              attachments: [],
              mode: "auto",
              createdBy: "user",
              creationSource: "web",
            });
            respondOk(
              {
                threadId,
                runId: sent.run.id,
                delivery: sent.delivery,
              },
              0,
              `delivered (${sent.delivery})`,
            );
          }).pipe(
            Effect.catch((cause) => Effect.sync(() => respondErr("internal", String(cause)))),
          );

        case "threads.launch":
          return Effect.gen(function* () {
            const projectIdRaw =
              typeof req.params.projectId === "string" ? req.params.projectId.trim() : "";
            const titleRaw =
              typeof req.params.title === "string" && req.params.title.trim().length > 0
                ? req.params.title.trim()
                : "Hub task";
            const message = typeof req.params.message === "string" ? req.params.message.trim() : "";
            const workspaceMode =
              req.params.workspaceMode === "mabox" ||
              req.params.workspaceMode === "worktree" ||
              req.params.workspaceMode === "local"
                ? req.params.workspaceMode
                : "local";
            if (!projectIdRaw || !message) {
              respondErr("bad_request", "Missing projectId or message");
              return;
            }
            const shells = yield* projectStore.listShells();
            const project = shells.find((s) => s.id === projectIdRaw);
            if (!project) {
              respondErr("not_found", `Project '${projectIdRaw}' not found`);
              return;
            }
            const settingsSnapshot = yield* serverSettings.getSettings;
            const modelSelection =
              project.defaultModelSelection ?? settingsSnapshot.defaultModelSelection;
            if (!modelSelection) {
              respondErr(
                "bad_request",
                "No default model configured on this project or environment. Set a default model in Backchat first.",
              );
              return;
            }

            let worktreePath: typeof TrimmedNonEmptyString.Type | null = null;
            let branch: typeof GitRefName.Type | null = null;
            if (workspaceMode === "mabox" && Option.isSome(maboxOption)) {
              const nowMs = yield* Clock.currentTimeMillis;
              const forked = yield* maboxOption.value.forkWorktree({
                repoRoot: project.workspaceRoot,
                baseRef: "HEAD",
                worktreeName: `hub-${nowMs.toString(36)}`,
              });
              worktreePath = TrimmedNonEmptyString.make(forked.worktreePath);
              branch = GitRefName.make(forked.branch);
            }

            const newThreadId = ThreadId.make(`hub-thr-${NodeCrypto.randomUUID()}`);
            yield* threadManagement.dispatch({
              type: "thread.create",
              commandId: CommandId.make(`hub-create-${NodeCrypto.randomUUID()}`),
              threadId: newThreadId,
              projectId: project.id,
              title: TrimmedNonEmptyString.make(titleRaw.slice(0, 120)),
              modelSelection,
              runtimeMode: "approval-required",
              interactionMode: "default",
              branch,
              worktreePath,
              createdBy: "user",
              creationSource: "web",
            });

            const sent = yield* threadManagement.sendToThread({
              projectId: project.id,
              commandId: CommandId.make(`hub-initmsg-${NodeCrypto.randomUUID()}`),
              threadId: newThreadId,
              messageId: MessageId.make(`hub-msg-${NodeCrypto.randomUUID()}`),
              text: message,
              attachments: [],
              mode: "auto",
              createdBy: "user",
              creationSource: "web",
            });

            respondOk(
              {
                threadId: newThreadId,
                projectId: project.id,
                title: titleRaw,
                runId: sent.run.id,
                workspaceMode,
              },
              0,
              `launched (${workspaceMode})`,
            );
          }).pipe(
            Effect.catch((cause) => Effect.sync(() => respondErr("internal", String(cause)))),
          );

        case "threads.interrupt":
          return Effect.gen(function* () {
            const threadIdRaw =
              typeof req.params.threadId === "string" ? req.params.threadId.trim() : "";
            if (!threadIdRaw) {
              respondErr("bad_request", "Missing threadId");
              return;
            }
            const threadId = ThreadId.make(threadIdRaw);
            const projection = yield* threadManagement.getThreadProjection(threadId);
            const interrupted = yield* threadManagement.interruptThread({
              projectId: projection.thread.projectId,
              commandId: CommandId.make(`hub-int-${NodeCrypto.randomUUID()}`),
              threadId,
              reason: "Stopped from Backchat Control Hub",
            });
            respondOk({ threadId, status: interrupted.type }, 0, interrupted.type);
          }).pipe(
            Effect.catch((cause) => Effect.sync(() => respondErr("internal", String(cause)))),
          );

        case "pendingRequests.respond":
          return Effect.gen(function* () {
            const threadIdRaw =
              typeof req.params.threadId === "string" ? req.params.threadId.trim() : "";
            const requestIdRaw =
              typeof req.params.requestId === "string" ? req.params.requestId.trim() : "";
            const answer = typeof req.params.answer === "string" ? req.params.answer.trim() : "";
            if (!threadIdRaw || !requestIdRaw || !answer) {
              respondErr("bad_request", "Missing threadId, requestId, or answer");
              return;
            }
            const threadId = ThreadId.make(threadIdRaw);
            const requestId = RuntimeRequestId.make(requestIdRaw);
            const records = yield* threadManagement.getThreadRecords(threadId, ["runtimeRequests"]);
            const target = records.runtimeRequests.find((r) => r.id === requestId);
            if (!target) {
              respondErr("not_found", `Pending request '${requestIdRaw}' not found`);
              return;
            }
            if (target.kind === "user_input") {
              yield* threadManagement.dispatch({
                type: "runtime-request.respond",
                commandId: CommandId.make(`hub-req-${NodeCrypto.randomUUID()}`),
                threadId,
                requestId,
                answers: { default: answer },
              });
            } else {
              const decision = approvalDecisionFromAnswer(answer);
              yield* threadManagement.dispatch({
                type: "runtime-request.respond",
                commandId: CommandId.make(`hub-req-${NodeCrypto.randomUUID()}`),
                threadId,
                requestId,
                decision,
                feedback: answer,
              });
            }
            respondOk({ answered: true, requestId }, 0, `answered ${target.kind}`);
          }).pipe(
            Effect.catch((cause) => Effect.sync(() => respondErr("internal", String(cause)))),
          );
      }
    };

    yield* executeMethod(req.method).pipe(
      Effect.catchCause((cause) => Effect.sync(() => respondErr("internal", Cause.pretty(cause)))),
    );
  });

  // Process inbound signals from the outbound Control Hub WebSocket
  const signalFiber = yield* Effect.forkScoped(
    Effect.forever(
      Queue.take(signalQueue).pipe(
        Effect.flatMap((signal) =>
          Effect.gen(function* () {
            switch (signal.kind) {
              case "opened": {
                const maboxAvailable = Option.isSome(maboxOption)
                  ? yield* maboxOption.value.status().pipe(
                      Effect.map((st) => st.available && st.artifactsReady),
                      Effect.orElseSucceed(() => false),
                    )
                  : false;
                sendFrame({
                  v: CONTROL_HUB_PROTOCOL_VERSION,
                  t: "node.hello",
                  node: {
                    nodeId,
                    label: currentConfig.nodeLabel,
                    platform,
                    egressLevel: currentConfig.egressLevel,
                    accessMode: currentConfig.accessMode,
                    dlpEnabled: currentConfig.dlpEnabled,
                    maboxAvailable,
                  },
                });
                return;
              }
              case "error": {
                status = "error";
                lastError = signal.detail;
                return;
              }
              case "closed": {
                if (currentConfig.enabled) {
                  status = "connecting";
                  lastError = signal.reason;
                  scheduleReconnect();
                } else {
                  status = "disabled";
                  hubName = null;
                }
                return;
              }
              case "frame": {
                const frame = signal.frame;
                if (frame.t === "hub.welcome") {
                  status = "connected";
                  hubName = frame.hubName;
                  lastConnectedAtMs = yield* Clock.currentTimeMillis;
                  lastError = null;
                  return;
                }
                if (frame.t === "ping") {
                  sendFrame({ v: CONTROL_HUB_PROTOCOL_VERSION, t: "pong", ts: frame.ts });
                  return;
                }
                if (frame.t === "hub.kick") {
                  currentConfig = { ...currentConfig, enabled: false };
                  savePersistedConfig(configPath, currentConfig);
                  teardownSocket(frame.reason);
                  status = "disabled";
                  hubName = null;
                  lastError = `Disconnected by Hub: ${frame.reason}`;
                  return;
                }
                if (frame.t === "hub.rpc.req") {
                  yield* Effect.forkScoped(handleHubRpc(frame).pipe(Effect.ignore));
                }
              }
            }
          }),
        ),
        Effect.ignore,
      ),
    ),
  );

  const pushDomainEvent = Effect.fn("ControlHubAgent.pushDomainEvent")(function* (
    event: OrchestrationV2DomainEvent,
  ) {
    if (status !== "connected" || !activeSocket) return;
    if (event.type !== "run.updated" && event.type !== "runtime-request.updated") return;

    const workspaceRoots = yield* getWorkspaceRoots();
    const scrub = (raw: string) =>
      scrubOutboundText(raw, {
        dlpEnabled: currentConfig.dlpEnabled,
        stripBinary: true,
        scrubPaths: true,
        workspaceRoots,
        maxChars: 240,
      });

    const shell = yield* orchestrator
      .getThreadShell(event.threadId)
      .pipe(Effect.orElseSucceed(() => null));
    const cleanTitle = scrub(shell?.title ?? event.threadId);

    if (
      event.type === "run.updated" &&
      (event.payload.status === "completed" || event.payload.status === "failed")
    ) {
      const nowMs = yield* Clock.currentTimeMillis;
      const summary = scrub(event.payload.status === "completed" ? "Run completed" : "Run failed");
      const hubEvent: ControlHubNodeEvent = {
        eventType: event.payload.status === "completed" ? "thread.completed" : "thread.failed",
        nodeId,
        nodeLabel: currentConfig.nodeLabel,
        threadId: event.threadId,
        threadTitle: cleanTitle.text,
        summary: summary.text,
        timestampMs: nowMs,
      };
      sendFrame(
        { v: CONTROL_HUB_PROTOCOL_VERSION, t: "node.event", event: hubEvent },
        {
          direction: "outbound-event",
          method: hubEvent.eventType,
          redactionCount: cleanTitle.redactionCount + summary.redactionCount,
          blocked: false,
          detail: cleanTitle.text,
        },
      );
      return;
    }

    if (
      event.type === "runtime-request.updated" &&
      (event.payload.status === "pending" || event.payload.status === "resolved")
    ) {
      const nowMs = yield* Clock.currentTimeMillis;
      const summary = scrub(
        event.payload.status === "pending"
          ? `Waiting for ${event.payload.kind} response`
          : `Resolved ${event.payload.kind} request`,
      );
      const hubEvent: ControlHubNodeEvent = {
        eventType:
          event.payload.status === "pending"
            ? "pending_request.created"
            : "pending_request.resolved",
        nodeId,
        nodeLabel: currentConfig.nodeLabel,
        threadId: event.threadId,
        threadTitle: cleanTitle.text,
        summary: summary.text,
        requestId: event.payload.id,
        options: event.payload.kind === "user_input" ? [] : ["Approve", "Decline"],
        timestampMs: nowMs,
      };
      sendFrame(
        { v: CONTROL_HUB_PROTOCOL_VERSION, t: "node.event", event: hubEvent },
        {
          direction: "outbound-event",
          method: hubEvent.eventType,
          redactionCount: cleanTitle.redactionCount + summary.redactionCount,
          blocked: false,
          detail: `${event.payload.kind} (${event.payload.id})`,
        },
      );
    }
  });

  const eventFiber = yield* Effect.forkScoped(
    orchestrator.streamDomainEvents.pipe(
      Stream.runForEach((event) => pushDomainEvent(event).pipe(Effect.ignore)),
      Effect.ignore,
    ),
  );

  yield* Effect.addFinalizer(() =>
    Effect.gen(function* () {
      closed = true;
      teardownSocket("Server shutting down");
      yield* Fiber.interrupt(signalFiber);
      yield* Fiber.interrupt(eventFiber);
    }),
  );

  if (currentConfig.enabled && currentConfig.hubUrl.trim().length > 0) {
    yield* Effect.forkScoped(
      Effect.sleep(Duration.millis(500)).pipe(Effect.tap(() => Effect.sync(connectNow))),
    );
  }

  return ControlHubAgent.of({
    getState: Effect.fn("ControlHubAgent.getState")(function* () {
      return yield* Effect.sync(buildState);
    }),
    updateConfig: Effect.fn("ControlHubAgent.updateConfig")(function* (input) {
      return yield* Effect.try({
        try: () => {
          const nextHubUrl =
            input.hubUrl !== undefined ? input.hubUrl.trim() : currentConfig.hubUrl;
          const nextEnabled = input.enabled !== undefined ? input.enabled : currentConfig.enabled;
          if (nextEnabled && !normalizeControlHubWsUrl(nextHubUrl, "node")) {
            throw new Error(
              "Enter a valid Control Hub URL (https://… or wss://…) before enabling.",
            );
          }
          currentConfig = {
            enabled: nextEnabled,
            hubUrl: nextHubUrl,
            nodeLabel:
              input.nodeLabel !== undefined && input.nodeLabel.trim().length > 0
                ? input.nodeLabel.trim()
                : currentConfig.nodeLabel,
            hubToken: input.hubToken !== undefined ? input.hubToken.trim() : currentConfig.hubToken,
            egressLevel: input.egressLevel ?? currentConfig.egressLevel,
            accessMode: input.accessMode ?? currentConfig.accessMode,
            dlpEnabled: input.dlpEnabled ?? currentConfig.dlpEnabled,
          };
          savePersistedConfig(configPath, currentConfig);
          reconnectAttempt = 0;
          connectNow();
          return buildState();
        },
        catch: (cause) =>
          new ControlHubRpcError({
            operation: "updateConfig",
            detail: cause instanceof Error ? cause.message : String(cause),
            cause,
          }),
      });
    }),
    pair: Effect.fn("ControlHubAgent.pair")(function* (input) {
      const nextHubUrl = input.hubUrl.trim();
      const httpBase = toConsoleHttpUrl(nextHubUrl);
      if (!httpBase || !normalizeControlHubWsUrl(nextHubUrl, "node")) {
        return yield* new ControlHubRpcError({
          operation: "pair",
          detail: "Enter a valid Control Hub URL (https://… or wss://…) before pairing.",
        });
      }
      const code = input.pairingCode.trim();
      if (!code) {
        return yield* new ControlHubRpcError({
          operation: "pair",
          detail: "Enter a single-use pairing code generated in the Control Hub Console.",
        });
      }
      const nextLabel =
        input.nodeLabel !== undefined && input.nodeLabel.trim().length > 0
          ? input.nodeLabel.trim()
          : currentConfig.nodeLabel;

      const redeemUrl = `${httpBase.replace(/\/+$/u, "")}/api/pair/redeem`;
      const redeemed = yield* Effect.tryPromise({
        try: () =>
          redeemHubPairingCode({
            redeemUrl,
            code,
            nodeId,
            label: nextLabel,
            platform,
          }),
        catch: (cause) =>
          new ControlHubRpcError({
            operation: "pair",
            detail: cause instanceof Error ? cause.message : String(cause),
            cause,
          }),
      });

      currentConfig = {
        enabled: true,
        hubUrl: nextHubUrl,
        nodeLabel: nextLabel,
        hubToken: redeemed.nodeToken,
        egressLevel: input.egressLevel ?? currentConfig.egressLevel,
        accessMode: input.accessMode ?? currentConfig.accessMode,
        dlpEnabled: input.dlpEnabled ?? currentConfig.dlpEnabled,
      };
      savePersistedConfig(configPath, currentConfig);
      hubName = redeemed.hubName ?? hubName;
      reconnectAttempt = 0;
      connectNow();
      return buildState();
    }),
    disconnect: Effect.fn("ControlHubAgent.disconnect")(function* () {
      return yield* Effect.sync(() => {
        currentConfig = { ...currentConfig, enabled: false };
        savePersistedConfig(configPath, currentConfig);
        teardownSocket("User disconnected");
        status = "disabled";
        hubName = null;
        lastError = null;
        return buildState();
      });
    }),
    clearAudit: Effect.fn("ControlHubAgent.clearAudit")(function* () {
      return yield* Effect.sync(() => {
        recentAudit.length = 0;
        return buildState();
      });
    }),
  });
});

export const layer = Layer.effect(ControlHubAgent, make);
