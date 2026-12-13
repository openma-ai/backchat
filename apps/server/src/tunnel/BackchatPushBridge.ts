// oxlint-disable effecttsgo/global-timers, effecttsgo/global-date -- Tracks relay push backoff timestamps and AbortController timeouts outside Effect.
import type { AgentAwarenessThread } from "../orchestration-v2/ProjectionStore.ts";
import {
  isListedThreadLineage,
  type EnvironmentId,
  type OrchestrationV2DomainEvent,
  type OrchestrationV2TurnItem,
  type Project,
  type ThreadId,
} from "@t3tools/contracts";
import type {
  RelayAgentActivityAggregateState,
  RelayAgentActivityState,
  RelayDeviceRegistrationRequest,
  RelayLiveActivityRegistrationRequest,
} from "@t3tools/contracts/relay";
import {
  type SubagentRequestAwareness,
  projectThreadAwarenessV2,
  turnItemCanChangeUserWait,
} from "@t3tools/shared/agentAwareness";
import { makeDrainableWorker } from "@t3tools/shared/DrainableWorker";
import { turnItemUpdateCanEndBackgroundWork } from "@t3tools/shared/orchestrationV2PendingBackgroundWork";
import * as Cause from "effect/Cause";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";

import * as ServerConfig from "../config.ts";
import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import * as ThreadManagement from "../orchestration-v2/ThreadManagementService.ts";
import { isSnoozed } from "../orchestration-v2/ThreadSettlementService.ts";
import * as ProjectService from "../project/ProjectService.ts";
import { forkParked } from "../serverActivation.ts";
import {
  getOrCreateBackchatE2eeIdentity,
  signBackchatNodePopHeaders,
} from "./BackchatE2eeIdentity.ts";
import {
  readPersistedTunnelConfig,
  type PersistedBackchatTunnelConfig,
} from "./BackchatTunnelState.ts";

const DEFAULT_BRIDGE_TIMEOUT_MS = 10_000;
const RELAY_AGENT_ACTIVITY_DETAIL_MAX_LENGTH = 160;
const REDACTED_RELAY_AGENT_FAILURE_DETAIL = "The agent run failed.";

export interface BackchatPushFetchOptions {
  readonly fetchFn?: typeof fetch;
  readonly timeoutMs?: number;
}

export interface BackchatPushForwardResult {
  readonly ok: boolean;
  readonly configured: boolean;
  readonly status: number;
  readonly data?: unknown;
  readonly error?: string;
}

export interface BackchatPushSnapshotResult {
  readonly ok: boolean;
  readonly configured: boolean;
  readonly status: number;
  readonly aggregate: RelayAgentActivityAggregateState | null;
  readonly data?: unknown;
  readonly error?: string;
}

export interface BackchatPublishAgentActivityPayload {
  readonly environmentId: string;
  readonly threadId: string;
  readonly state: RelayAgentActivityState | null;
  readonly alertTrigger?: "force" | "suppress";
}

export interface BackchatPushPublishResult {
  readonly ok: boolean;
  readonly configured: boolean;
  readonly skipped?: boolean;
  readonly status?: number;
  readonly data?: unknown;
  readonly error?: string;
}

class BackchatPushBridgeRequestError extends Schema.TaggedError<BackchatPushBridgeRequestError>()(
  "BackchatPushBridgeRequestError",
  {
    operation: Schema.String,
    cause: Schema.Defect(),
  },
) {}

function backchatPushAuthHeaders(
  stateDir: string,
  config: PersistedBackchatTunnelConfig,
  method: string,
  path: string,
  includeJsonContentType = false,
): Record<string, string> {
  let popHeaders: Record<string, string> = {};
  try {
    const identity = getOrCreateBackchatE2eeIdentity(stateDir);
    popHeaders = signBackchatNodePopHeaders({
      identityPrivateKey32: identity.privateKey,
      method,
      path,
      slug: config.slug,
      environmentId: config.environmentId,
    });
  } catch {
    // Best-effort for test fixtures without writable stateDir.
  }
  return {
    authorization: `Bearer ${config.nodeToken}`,
    "x-backchat-slug": config.slug,
    "x-backchat-environment-id": config.environmentId,
    accept: "application/json",
    ...(includeJsonContentType ? { "content-type": "application/json" } : {}),
    ...popHeaders,
  };
}

function tunnelConfigIdentity(config: PersistedBackchatTunnelConfig): string {
  return `${config.relayUrl}|${config.slug}|${config.environmentId}`;
}

async function fetchJsonWithTimeout(
  url: string,
  init: RequestInit,
  options?: BackchatPushFetchOptions,
): Promise<Response> {
  const fetchFn = options?.fetchFn ?? fetch;
  const timeoutMs = options?.timeoutMs ?? DEFAULT_BRIDGE_TIMEOUT_MS;
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  try {
    return await fetchFn(url, { ...init, signal: controller.signal });
  } finally {
    clearTimeout(timer);
  }
}

async function parseOptionalJson(response: Response): Promise<unknown> {
  const text = await response.text().catch(() => "");
  if (text.trim().length === 0) {
    return null;
  }
  try {
    return JSON.parse(text) as unknown;
  } catch {
    return { raw: text };
  }
}

export async function forwardPushDeviceRegistration(
  stateDir: string,
  payload: RelayDeviceRegistrationRequest,
  options?: BackchatPushFetchOptions,
): Promise<BackchatPushForwardResult> {
  const config = readPersistedTunnelConfig(stateDir);
  if (!config) {
    return {
      ok: false,
      configured: false,
      status: 503,
      error: "tunnel_not_configured",
    };
  }
  pushSkipUntilByNode.delete(pushNodeBackoffKey(config));
  try {
    const response = await fetchJsonWithTimeout(
      `${config.relayUrl}/api/push/devices`,
      {
        method: "POST",
        headers: backchatPushAuthHeaders(stateDir, config, "POST", "/api/push/devices", true),
        body: JSON.stringify(payload),
      },
      options,
    );
    const data = await parseOptionalJson(response);
    if (response.ok) {
      pushSkipUntilByNode.delete(pushNodeBackoffKey(config));
    }
    return {
      ok: response.ok,
      configured: true,
      status: response.status,
      data,
      ...(!response.ok ? { error: `relay_http_${response.status}` } : {}),
    };
  } catch (error) {
    return {
      ok: false,
      configured: true,
      status: 502,
      error: error instanceof Error ? error.message : String(error),
    };
  }
}

export async function forwardPushDeviceUnregistration(
  stateDir: string,
  deviceId: string,
  options?: BackchatPushFetchOptions,
): Promise<BackchatPushForwardResult> {
  const config = readPersistedTunnelConfig(stateDir);
  if (!config) {
    return {
      ok: false,
      configured: false,
      status: 503,
      error: "tunnel_not_configured",
    };
  }
  try {
    const response = await fetchJsonWithTimeout(
      `${config.relayUrl}/api/push/devices/${encodeURIComponent(deviceId)}`,
      {
        method: "DELETE",
        headers: backchatPushAuthHeaders(
          stateDir,
          config,
          "DELETE",
          `/api/push/devices/${encodeURIComponent(deviceId)}`,
          false,
        ),
      },
      options,
    );
    const data = await parseOptionalJson(response);
    return {
      ok: response.ok,
      configured: true,
      status: response.status,
      data,
      ...(!response.ok ? { error: `relay_http_${response.status}` } : {}),
    };
  } catch (error) {
    return {
      ok: false,
      configured: true,
      status: 502,
      error: error instanceof Error ? error.message : String(error),
    };
  }
}

export async function forwardLiveActivityRegistration(
  stateDir: string,
  payload: RelayLiveActivityRegistrationRequest,
  options?: BackchatPushFetchOptions,
): Promise<BackchatPushForwardResult> {
  const config = readPersistedTunnelConfig(stateDir);
  if (!config) {
    return {
      ok: false,
      configured: false,
      status: 503,
      error: "tunnel_not_configured",
    };
  }
  try {
    const response = await fetchJsonWithTimeout(
      `${config.relayUrl}/api/push/live-activities`,
      {
        method: "POST",
        headers: backchatPushAuthHeaders(
          stateDir,
          config,
          "POST",
          "/api/push/live-activities",
          true,
        ),
        body: JSON.stringify(payload),
      },
      options,
    );
    const data = await parseOptionalJson(response);
    if (response.ok) {
      pushSkipUntilByNode.delete(pushNodeBackoffKey(config));
    }
    return {
      ok: response.ok,
      configured: true,
      status: response.status,
      data,
      ...(!response.ok ? { error: `relay_http_${response.status}` } : {}),
    };
  } catch (error) {
    return {
      ok: false,
      configured: true,
      status: 502,
      error: error instanceof Error ? error.message : String(error),
    };
  }
}

export async function fetchBackchatPushSnapshot(
  stateDir: string,
  options?: BackchatPushFetchOptions,
): Promise<BackchatPushSnapshotResult> {
  const config = readPersistedTunnelConfig(stateDir);
  if (!config) {
    return {
      ok: false,
      configured: false,
      status: 503,
      aggregate: null,
      error: "tunnel_not_configured",
    };
  }
  try {
    const response = await fetchJsonWithTimeout(
      `${config.relayUrl}/api/push/snapshot`,
      {
        method: "GET",
        headers: backchatPushAuthHeaders(stateDir, config, "GET", "/api/push/snapshot", false),
      },
      options,
    );
    const data = (await parseOptionalJson(response)) as {
      aggregate?: RelayAgentActivityAggregateState | null;
    } | null;
    return {
      ok: response.ok,
      configured: true,
      status: response.status,
      aggregate: response.ok ? (data?.aggregate ?? null) : null,
      data,
      ...(!response.ok ? { error: `relay_http_${response.status}` } : {}),
    };
  } catch (error) {
    return {
      ok: false,
      configured: true,
      status: 502,
      aggregate: null,
      error: error instanceof Error ? error.message : String(error),
    };
  }
}

const APNS_UNCONFIGURED_BACKOFF_MS = 60 * 60_000;
const NO_DEVICES_BACKOFF_MS = 15 * 60_000;
const pushSkipUntilByNode = new Map<string, number>();

function pushNodeBackoffKey(
  config: Pick<PersistedBackchatTunnelConfig, "relayUrl" | "slug">,
): string {
  return `${config.relayUrl}::${config.slug}`;
}

export async function publishBackchatAgentActivity(
  stateDir: string,
  payload: BackchatPublishAgentActivityPayload,
  options?: BackchatPushFetchOptions,
): Promise<BackchatPushPublishResult> {
  const config = readPersistedTunnelConfig(stateDir);
  if (!config) {
    return {
      ok: true,
      configured: false,
      skipped: true,
    };
  }
  const backoffKey = pushNodeBackoffKey(config);
  const backoffUntil = pushSkipUntilByNode.get(backoffKey) ?? 0;
  if (backoffUntil > Date.now()) {
    return {
      ok: true,
      configured: false,
      skipped: true,
    };
  }
  try {
    const response = await fetchJsonWithTimeout(
      `${config.relayUrl}/api/push/publish`,
      {
        method: "POST",
        headers: backchatPushAuthHeaders(stateDir, config, "POST", "/api/push/publish", true),
        body: JSON.stringify({
          slug: config.slug,
          environmentId: payload.environmentId,
          threadId: payload.threadId,
          state: payload.state,
          ...(payload.alertTrigger !== undefined ? { alertTrigger: payload.alertTrigger } : {}),
        }),
      },
      options,
    );
    const data = await parseOptionalJson(response);
    if (response.ok && typeof data === "object" && data !== null) {
      const summary = data as { apnsConfigured?: unknown; registeredDevices?: unknown };
      if (summary.apnsConfigured === false) {
        pushSkipUntilByNode.set(backoffKey, Date.now() + APNS_UNCONFIGURED_BACKOFF_MS);
      } else if (summary.registeredDevices === 0) {
        pushSkipUntilByNode.set(backoffKey, Date.now() + NO_DEVICES_BACKOFF_MS);
      } else {
        pushSkipUntilByNode.delete(backoffKey);
      }
    } else if (response.ok) {
      pushSkipUntilByNode.delete(backoffKey);
    }
    return {
      ok: response.ok,
      configured: true,
      status: response.status,
      data,
      ...(!response.ok ? { error: `relay_http_${response.status}` } : {}),
    };
  } catch (error) {
    return {
      ok: false,
      configured: true,
      error: error instanceof Error ? error.message : String(error),
    };
  }
}

function isTurnItemPayload(
  payload: unknown,
): payload is Pick<OrchestrationV2TurnItem, "type" | "status"> {
  return (
    typeof payload === "object" && payload !== null && "type" in payload && "status" in payload
  );
}

export function shouldPublishBackchatAwarenessEvent(
  event: Pick<OrchestrationV2DomainEvent, "type"> & { readonly payload?: unknown },
): boolean {
  if (
    event.type === "thread.created" &&
    typeof event.payload === "object" &&
    event.payload !== null &&
    "historyOrigin" in event.payload &&
    event.payload.historyOrigin === "v1_import"
  ) {
    return false;
  }
  switch (event.type) {
    case "thread.created":
    case "thread.archived":
    case "thread.unarchived":
    case "thread.deleted":
    case "thread.metadata-updated":
    case "thread.pull-request-link-updated":
    case "thread.pull-request-synced":
    case "thread.issue-synced":
    case "thread.settled":
    case "thread.model-selection-updated":
    case "thread.provider-switched":
    case "run.created":
    case "run.updated":
    case "runtime-request.updated":
    case "subagent.updated":
    case "provider-thread.updated":
      return true;
    case "thread.unsettled":
    case "thread.guest-share-updated":
    case "thread.snoozed":
    case "thread.unsnoozed":
    case "thread.auto-settle-set":
    case "thread.pinned":
    case "thread.unpinned":
    case "thread.pin-reordered":
    case "thread.active-reordered":
    case "thread.tags-updated":
    case "thread.tool-overrides-updated":
    case "thread.visited":
    case "thread.visit-recorded":
    case "thread.marked-unread":
    case "thread.runtime-mode-updated":
    case "thread.interaction-mode-updated":
    case "run.background-work-cancelled":
    case "run.output-submitted":
    case "run-attempt.created":
    case "run-attempt.updated":
    case "node.updated":
    case "provider-session.attached":
    case "provider-session.updated":
    case "provider-session.detached":
    case "provider-turn.updated":
    case "turn-item.updated":
      return (
        isTurnItemPayload(event.payload) &&
        (turnItemUpdateCanEndBackgroundWork(event.payload) ||
          turnItemCanChangeUserWait(event.payload))
      );
    case "message.updated":
    case "plan.updated":
    case "checkpoint-scope.created":
    case "checkpoint.captured":
    case "checkpoint.rollback-requested":
    case "context-handoff.updated":
    case "context-transfer.created":
    case "context-transfer.updated":
      return false;
  }
}

export function backchatPushPublishIdentity(
  state: RelayAgentActivityState | null,
  subagentRequest: SubagentRequestAwareness | null = null,
): string {
  if (state === null) {
    return "null";
  }
  const { updatedAt: _updatedAt, ...meaningfulState } = state;
  return JSON.stringify(
    subagentRequest === null ? meaningfulState : [meaningfulState, subagentRequest.requestId],
  );
}

const CLEARED_PUBLISH_IDENTITY = backchatPushPublishIdentity(null);

function hasLivePublishedState(
  publishedStateByThread: ReadonlyMap<ThreadId, string>,
  threadId: ThreadId,
): boolean {
  const identity = publishedStateByThread.get(threadId);
  return identity !== undefined && identity !== CLEARED_PUBLISH_IDENTITY;
}

function sanitizeRelayAgentActivityState(
  state: RelayAgentActivityState | null,
): RelayAgentActivityState | null {
  if (state === null) {
    return null;
  }
  const { detail: _detail, ...rest } = state;
  const detail = (state.phase === "failed" ? REDACTED_RELAY_AGENT_FAILURE_DETAIL : state.detail)
    ?.trim()
    .slice(0, RELAY_AGENT_ACTIVITY_DETAIL_MAX_LENGTH)
    .trim();
  return detail ? { ...rest, detail } : rest;
}

function snoozedCompletion(
  thread: AgentAwarenessThread,
  state: { readonly phase: string } | null,
): boolean {
  if (state?.phase !== "completed" || thread.latestRunCompletedAt == null) return false;
  const completedAt = DateTime.toEpochMillis(thread.latestRunCompletedAt);
  if (thread.snoozedAt != null && completedAt < DateTime.toEpochMillis(thread.snoozedAt)) {
    return false;
  }
  return isSnoozed(thread, completedAt);
}

function terminalWorkSinceStart(thread: AgentAwarenessThread, startedAt: number): boolean {
  return (
    thread.latestRunCompletedAt != null &&
    DateTime.toEpochMillis(thread.latestRunCompletedAt) > startedAt
  );
}

export function createBackchatPushPublisher(options?: BackchatPushFetchOptions) {
  const publishedIdentityByThread = new Map<string, string>();
  let lastTunnelKey: string | null = null;

  return {
    publishIfChanged: async (
      stateDir: string,
      input: {
        readonly environmentId: string;
        readonly threadId: string;
        readonly state: RelayAgentActivityState | null;
        readonly subagentRequest?: SubagentRequestAwareness | null;
      },
    ): Promise<BackchatPushPublishResult> => {
      const config = readPersistedTunnelConfig(stateDir);
      if (!config) {
        publishedIdentityByThread.clear();
        lastTunnelKey = null;
        return { ok: true, configured: false, skipped: true };
      }

      const nextTunnelKey = tunnelConfigIdentity(config);
      if (lastTunnelKey !== nextTunnelKey) {
        publishedIdentityByThread.clear();
        lastTunnelKey = nextTunnelKey;
      }

      const sanitizedState = sanitizeRelayAgentActivityState(input.state);
      const nextIdentity = backchatPushPublishIdentity(
        sanitizedState,
        input.subagentRequest ?? null,
      );
      if (publishedIdentityByThread.get(input.threadId) === nextIdentity) {
        return { ok: true, configured: true, skipped: true };
      }

      const result = await publishBackchatAgentActivity(
        stateDir,
        {
          environmentId: input.environmentId,
          threadId: input.threadId,
          state: sanitizedState,
        },
        options,
      );
      if (result.ok && result.configured) {
        publishedIdentityByThread.set(input.threadId, nextIdentity);
      }
      return result;
    },
    reset: () => {
      publishedIdentityByThread.clear();
      lastTunnelKey = null;
    },
  };
}

export const layer = Layer.effectDiscard(
  Effect.gen(function* () {
    const config = yield* ServerConfig.ServerConfig;
    const serverEnvironment = yield* ServerEnvironment.ServerEnvironmentIdentity;
    const threads = yield* ThreadManagement.ThreadManagementService;
    const projects = yield* ProjectService.ProjectService;
    const startedAt = (yield* DateTime.now).epochMilliseconds;

    const publishedStateByThreadRef = yield* Ref.make(new Map<ThreadId, string>());
    let activeTunnelKey: string | null = null;

    const readAwarenessThread = (threadId: ThreadId) =>
      threads
        .getAgentAwarenessSnapshot(threadId)
        .pipe(Effect.map((snapshot) => snapshot.threads[0] ?? null));

    const publishThread = Effect.fn("BackchatPushBridge.publishThread")(function* (
      threadId: ThreadId,
    ) {
      const persisted = readPersistedTunnelConfig(config.stateDir);
      const environmentId = yield* serverEnvironment.getEnvironmentId;

      if (!persisted || persisted.environmentId !== environmentId) {
        if (activeTunnelKey !== null) {
          activeTunnelKey = null;
          yield* Ref.set(publishedStateByThreadRef, new Map());
        }
        return;
      }

      const nextKey = tunnelConfigIdentity(persisted);
      if (activeTunnelKey !== nextKey) {
        activeTunnelKey = nextKey;
        yield* Ref.set(publishedStateByThreadRef, new Map());
      }

      const threadShell = yield* readAwarenessThread(threadId);
      const publishedStateByThread = yield* Ref.get(publishedStateByThreadRef);
      if (
        threadShell !== null &&
        !isListedThreadLineage(threadShell.lineage) &&
        !hasLivePublishedState(publishedStateByThread, threadId)
      ) {
        return;
      }

      const thread =
        threadShell === null || threadShell.archivedAt !== null
          ? Option.none<AgentAwarenessThread>()
          : Option.some(threadShell);
      const project = Option.isSome(thread)
        ? yield* projects.getById(thread.value.projectId)
        : Option.none<Project>();

      const projected: RelayAgentActivityState | null =
        Option.isSome(thread) && Option.isSome(project)
          ? (() => {
              const raw = projectThreadAwarenessV2({
                environmentId: environmentId as EnvironmentId,
                project: project.value,
                thread: thread.value,
              });
              return snoozedCompletion(thread.value, raw)
                ? null
                : sanitizeRelayAgentActivityState(raw);
            })()
          : null;

      if (
        (projected?.phase === "completed" || projected?.phase === "failed") &&
        !hasLivePublishedState(publishedStateByThread, threadId)
      ) {
        if (Option.isNone(thread) || !terminalWorkSinceStart(thread.value, startedAt)) {
          return;
        }
      }

      const nextIdentity = backchatPushPublishIdentity(projected);
      if (publishedStateByThread.get(threadId) === nextIdentity) {
        return;
      }
      if (projected === null && !hasLivePublishedState(publishedStateByThread, threadId)) {
        // Avoid sending unnecessary tombstones for threads that were never published as live.
        yield* Ref.update(publishedStateByThreadRef, (map) =>
          new Map(map).set(threadId, nextIdentity),
        );
        return;
      }

      const result = yield* Effect.tryPromise({
        try: () =>
          publishBackchatAgentActivity(config.stateDir, {
            environmentId,
            threadId,
            state: projected,
          }),
        catch: (cause) =>
          new BackchatPushBridgeRequestError({
            operation: "publish-agent-activity",
            cause,
          }),
      });

      if (result.ok && result.configured) {
        yield* Ref.update(publishedStateByThreadRef, (map) =>
          new Map(map).set(threadId, nextIdentity),
        );
      } else if (!result.ok) {
        yield* Effect.logWarning("backchat push bridge publish failed", {
          threadId,
          status: result.status ?? null,
          error: result.error ?? "unknown",
        });
      }
    });

    const queued = new Set<ThreadId>();
    const worker = yield* makeDrainableWorker((threadId: ThreadId) =>
      Effect.sync(() => queued.delete(threadId)).pipe(
        Effect.andThen(
          publishThread(threadId).pipe(
            Effect.catchCause((cause) => {
              if (Cause.hasInterruptsOnly(cause)) return Effect.void;
              return Effect.logWarning("backchat push bridge thread publish failed", {
                threadId,
                cause: Cause.pretty(cause),
              });
            }),
          ),
        ),
      ),
    );

    const enqueueThread = (threadId: ThreadId) =>
      Effect.suspend(() => {
        if (queued.has(threadId)) return Effect.void;
        queued.add(threadId);
        return worker.enqueue(threadId);
      }).pipe(Effect.uninterruptible);

    // One-shot startup catch-up for already-active threads when tunnel is configured at boot.
    yield* forkParked(
      Effect.sleep("1 second").pipe(
        Effect.andThen(
          Effect.gen(function* () {
            const environmentId = yield* serverEnvironment.getEnvironmentId;
            const persisted = readPersistedTunnelConfig(config.stateDir);
            if (!persisted || persisted.environmentId !== environmentId) {
              return;
            }
            const [projectSnapshot, activitySnapshot] = yield* Effect.all([
              projects.snapshot,
              threads.getAgentAwarenessSnapshot(),
            ]);
            const projectById = new Map(projectSnapshot.projects.map((p) => [p.id, p]));
            for (const thread of activitySnapshot.threads) {
              const project = projectById.get(thread.projectId);
              if (!project) continue;
              const projected = projectThreadAwarenessV2({
                environmentId,
                project,
                thread,
              });
              if (
                projected !== null &&
                projected.phase !== "completed" &&
                projected.phase !== "failed"
              ) {
                yield* enqueueThread(thread.id);
              }
            }
          }).pipe(
            Effect.catchCause((cause) => {
              if (Cause.hasInterruptsOnly(cause)) return Effect.void;
              return Effect.logWarning("backchat push bridge startup catch-up failed", {
                cause: Cause.pretty(cause),
              });
            }),
          ),
        ),
      ),
    );

    yield* forkParked(
      Stream.runForEach(threads.streamDomainEvents, (event) => {
        if (!shouldPublishBackchatAwarenessEvent(event)) {
          return Effect.void;
        }
        return enqueueThread(event.threadId);
      }),
    );
  }),
);
