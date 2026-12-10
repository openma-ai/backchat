import { isValidSlug, sha256Hex } from "./protocol.ts";

export const DEFAULT_APNS_BUNDLE_ID = "ai.openma.backchat";
export const LIVE_ACTIVITY_NAME = "AgentActivity";
export const LIVE_ACTIVITY_ATTRIBUTES_TYPE = "LiveActivityAttributes";

export const MAX_SUMMARY_TEXT_LENGTH = 120;
const MAX_STATUS_TEXT_LENGTH = 40;
const MAX_DEEP_LINK_LENGTH = 512;
export const MAX_ACTIVITY_ROWS = 5;
export const MAX_LIVE_ACTIVITY_PAYLOAD_BYTES = 4096;
const MIN_FITTED_TEXT_LENGTH = 8;

const APNS_JWT_CACHE_TTL_SECONDS = 50 * 60;
const STALE_AFTER_SECONDS = 10 * 60;
const DISMISS_AFTER_SECONDS = 5 * 60;
const CONTENTLESS_DISMISS_AFTER_SECONDS = 15;
const RUNNING_AGENT_ACTIVITY_ROW_TTL_MS = 2 * 60 * 60 * 1_000;
const WAITING_AGENT_ACTIVITY_ROW_TTL_MS = 24 * 60 * 60 * 1_000;
export const TERMINAL_AGENT_ACTIVITY_DISPLAY_TTL_MS = 15 * 60 * 1_000;
const TERMINAL_NOTIFICATION_FRESHNESS_MS = 2 * 60 * 1_000;

const PERMANENT_APNS_TOKEN_REASONS = new Set([
  "BadDeviceToken",
  "DeviceTokenNotForTopic",
  "Unregistered",
]);

export interface ApnsEnvConfig {
  readonly APNS_KEY_ID?: string;
  readonly APNS_TEAM_ID?: string;
  readonly APNS_PRIVATE_KEY?: string;
  readonly APNS_BUNDLE_ID?: string;
}

export type PushAgentAwarenessPhase =
  | "starting"
  | "running"
  | "waiting_for_approval"
  | "waiting_for_input"
  | "completed"
  | "failed"
  | "stale";

export type PushApsEnvironment = "sandbox" | "production";

export interface PushAgentAwarenessPreferences {
  readonly liveActivitiesEnabled: boolean;
  readonly notificationsEnabled: boolean;
  readonly notifyOnApproval: boolean;
  readonly notifyOnInput: boolean;
  readonly notifyOnCompletion: boolean;
  readonly notifyOnFailure: boolean;
}

export interface PushAgentActivityState {
  readonly environmentId: string;
  readonly threadId: string;
  readonly projectTitle: string;
  readonly threadTitle: string;
  readonly phase: PushAgentAwarenessPhase;
  readonly headline: string;
  readonly detail?: string;
  readonly modelTitle: string;
  readonly updatedAt: string;
  readonly deepLink: string;
}

export interface PushAgentActivityAggregateRow {
  readonly environmentId: string;
  readonly threadId: string;
  readonly projectTitle: string;
  readonly threadTitle: string;
  readonly modelTitle: string;
  readonly phase: PushAgentAwarenessPhase;
  readonly status: string;
  readonly updatedAt: string;
  readonly deepLink: string;
}

export interface PushAgentActivityAggregateState {
  readonly title: string;
  readonly subtitle: string;
  readonly activeCount: number;
  readonly updatedAt: string;
  readonly activities: ReadonlyArray<PushAgentActivityAggregateRow>;
}

export interface PushAlertPayload {
  readonly title: string;
  readonly body: string;
  readonly environmentId: string;
  readonly threadId: string;
  readonly deepLink: string;
  readonly phase: PushAgentAwarenessPhase;
  readonly updatedAt: string;
}

export interface PushLiveActivityAlert {
  readonly title: string;
  readonly body: string;
}

export type PushLiveActivityEvent = "start" | "update" | "end";

export interface ApnsLiveActivityRequest {
  readonly token: string;
  readonly event: PushLiveActivityEvent;
  readonly priority: "5" | "10";
  readonly payload: {
    readonly aps: Record<string, unknown>;
  };
}

export interface ApnsAlertPushRequest {
  readonly token: string;
  readonly priority: "10";
  readonly payload: {
    readonly aps: {
      readonly alert: {
        readonly title: string;
        readonly body: string;
      };
      readonly sound: "default";
      readonly "thread-id": string;
    };
    readonly body: {
      readonly environmentId: string;
      readonly threadId: string;
      readonly deepLink: string;
    };
  };
}

export interface ApnsDeliveryResult {
  readonly ok: boolean;
  readonly status: number;
  readonly reason?: string;
  readonly apnsId: string | null;
  readonly invalidToken: boolean;
}

export interface PushPublishSummary {
  readonly ok: boolean;
  readonly apnsConfigured: boolean;
  readonly registeredDevices?: number;
  readonly alertsSent: number;
  readonly liveActivitiesSent: number;
  readonly prunedTokens: number;
  readonly aggregate: PushAgentActivityAggregateState | null;
}

export interface PushStatsSummary {
  readonly apnsConfigured: boolean;
  readonly totalDevices: number;
  readonly totalLiveActivities: number;
  readonly bySlug: Record<string, { readonly devices: number; readonly liveActivities: number }>;
}

type PushDeviceRow = {
  readonly slug: string;
  readonly device_id: string;
  readonly label: string | null;
  readonly platform: string;
  readonly bundle_id: string | null;
  readonly aps_environment: string | null;
  readonly push_token: string | null;
  readonly push_to_start_token: string | null;
  readonly prefs_json: string;
  readonly updated_at: number;
};

type PushLiveActivityRow = {
  readonly slug: string;
  readonly device_id: string;
  readonly activity_push_token: string;
  readonly updated_at: number;
};

type PushActivityRow = {
  readonly slug: string;
  readonly environment_id: string;
  readonly thread_id: string;
  readonly state_json: string;
  readonly phase: string;
  readonly updated_at: number;
};

const DEFAULT_PREFERENCES: PushAgentAwarenessPreferences = {
  liveActivitiesEnabled: true,
  notificationsEnabled: true,
  notifyOnApproval: true,
  notifyOnInput: true,
  notifyOnCompletion: true,
  notifyOnFailure: true,
};

interface CachedApnsJwt {
  readonly token: string;
  readonly issuedAtEpochSeconds: number;
}

const apnsJwtCache = new Map<string, CachedApnsJwt>();
const importedSigningKeyCache = new Map<string, CryptoKey>();

export function clearApnsJwtCache(): void {
  apnsJwtCache.clear();
  importedSigningKeyCache.clear();
}

export function isApnsConfigured(env: ApnsEnvConfig): boolean {
  return Boolean(
    env.APNS_KEY_ID?.trim() && env.APNS_TEAM_ID?.trim() && env.APNS_PRIVATE_KEY?.trim(),
  );
}

function base64UrlEncodeBytes(bytes: Uint8Array): string {
  let binary = "";
  for (const byte of bytes) {
    binary += String.fromCharCode(byte);
  }
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
}

function base64UrlEncodeJson(value: unknown): string {
  return base64UrlEncodeBytes(new TextEncoder().encode(JSON.stringify(value)));
}

function decodePemToPkcs8Bytes(privateKeyPem: string): Uint8Array {
  const normalized = privateKeyPem.replace(/\\n/g, "\n");
  const stripped = normalized
    .replace(/-----BEGIN [^-]+-----/g, "")
    .replace(/-----END [^-]+-----/g, "")
    .replace(/\s+/g, "");
  if (stripped.length === 0) {
    throw new Error("APNs private key PEM is empty.");
  }
  const binary = atob(stripped);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
}

function normalizeEcdsaSignatureToRaw64(signature: Uint8Array): Uint8Array {
  if (signature.byteLength === 64) {
    return signature;
  }
  // Fallback DER SEQUENCE { INTEGER r, INTEGER s } -> IEEE P1363 raw 64-byte r||s
  if (signature.byteLength > 8 && signature[0] === 0x30) {
    let offset = 2;
    if ((signature[1] ?? 0) & 0x80) {
      const lengthBytes = (signature[1] ?? 0) & 0x7f;
      offset = 2 + lengthBytes;
    }
    if (signature[offset] !== 0x02) {
      return signature;
    }
    const rLen = signature[offset + 1] ?? 0;
    const rStart = offset + 2;
    const rBytes = signature.subarray(rStart, rStart + rLen);
    const sTagOffset = rStart + rLen;
    if (signature[sTagOffset] !== 0x02) {
      return signature;
    }
    const sLen = signature[sTagOffset + 1] ?? 0;
    const sStart = sTagOffset + 2;
    const sBytes = signature.subarray(sStart, sStart + sLen);

    const out = new Uint8Array(64);
    const copyPadded32 = (src: Uint8Array, dstOffset: number) => {
      let start = 0;
      while (start < src.length && src[start] === 0 && src.length - start > 32) {
        start += 1;
      }
      const trimmed = src.subarray(start);
      out.set(trimmed, dstOffset + (32 - trimmed.length));
    };
    copyPadded32(rBytes, 0);
    copyPadded32(sBytes, 32);
    return out;
  }
  return signature;
}

async function importApnsSigningKey(privateKeyPem: string, keyHash: string): Promise<CryptoKey> {
  const cached = importedSigningKeyCache.get(keyHash);
  if (cached) {
    return cached;
  }
  const derBytes = decodePemToPkcs8Bytes(privateKeyPem);
  const key = await crypto.subtle.importKey(
    "pkcs8",
    derBytes.buffer as ArrayBuffer,
    { name: "ECDSA", namedCurve: "P-256" },
    false,
    ["sign"],
  );
  importedSigningKeyCache.set(keyHash, key);
  return key;
}

export async function signApnsJwt(input: {
  readonly keyId: string;
  readonly teamId: string;
  readonly privateKeyPem: string;
  readonly nowEpochSeconds?: number;
}): Promise<string> {
  const keyId = input.keyId.trim();
  const teamId = input.teamId.trim();
  const privateKeyPem = input.privateKeyPem.trim();
  if (!keyId || !teamId || !privateKeyPem) {
    throw new Error("APNs keyId, teamId, and privateKeyPem are required.");
  }

  const nowEpochSeconds =
    input.nowEpochSeconds !== undefined
      ? Math.floor(input.nowEpochSeconds)
      : Math.floor(Date.now() / 1_000);
  const keyHash = (await sha256Hex(privateKeyPem)).slice(0, 16);
  const cacheKey = `${keyId}:${teamId}:${keyHash}`;

  const cached = apnsJwtCache.get(cacheKey);
  if (
    cached &&
    nowEpochSeconds >= cached.issuedAtEpochSeconds &&
    nowEpochSeconds - cached.issuedAtEpochSeconds < APNS_JWT_CACHE_TTL_SECONDS
  ) {
    return cached.token;
  }

  const header = base64UrlEncodeJson({ alg: "ES256", kid: keyId });
  const payload = base64UrlEncodeJson({ iss: teamId, iat: nowEpochSeconds });
  const signingInput = `${header}.${payload}`;
  const signingKey = await importApnsSigningKey(privateKeyPem, keyHash);
  const rawSignature = await crypto.subtle.sign(
    { name: "ECDSA", hash: "SHA-256" },
    signingKey,
    new TextEncoder().encode(signingInput),
  );
  const signatureBytes = normalizeEcdsaSignatureToRaw64(new Uint8Array(rawSignature));
  const token = `${signingInput}.${base64UrlEncodeBytes(signatureBytes)}`;

  apnsJwtCache.set(cacheKey, { token, issuedAtEpochSeconds: nowEpochSeconds });
  return token;
}

export function initPushSchema(sql: SqlStorage): void {
  sql.exec(`
    CREATE TABLE IF NOT EXISTS push_devices (
      slug TEXT NOT NULL,
      device_id TEXT NOT NULL,
      label TEXT,
      platform TEXT NOT NULL DEFAULT 'ios',
      bundle_id TEXT,
      aps_environment TEXT,
      push_token TEXT,
      push_to_start_token TEXT,
      prefs_json TEXT NOT NULL,
      updated_at INTEGER NOT NULL,
      PRIMARY KEY (slug, device_id)
    );
    CREATE TABLE IF NOT EXISTS push_live_activities (
      slug TEXT NOT NULL,
      device_id TEXT NOT NULL,
      activity_push_token TEXT NOT NULL,
      updated_at INTEGER NOT NULL,
      PRIMARY KEY (slug, device_id, activity_push_token)
    );
    CREATE TABLE IF NOT EXISTS push_activities (
      slug TEXT NOT NULL,
      environment_id TEXT NOT NULL,
      thread_id TEXT NOT NULL,
      state_json TEXT NOT NULL,
      phase TEXT NOT NULL,
      updated_at INTEGER NOT NULL,
      PRIMARY KEY (slug, environment_id, thread_id)
    );
    CREATE INDEX IF NOT EXISTS idx_push_devices_slug ON push_devices(slug);
    CREATE INDEX IF NOT EXISTS idx_push_live_activities_slug ON push_live_activities(slug);
    CREATE INDEX IF NOT EXISTS idx_push_activities_slug ON push_activities(slug);
  `);
}

export function truncateText(value: string, maxLength: number): string {
  const trimmed = value.trim();
  if (trimmed.length <= maxLength) {
    return trimmed;
  }
  if (maxLength <= 3) {
    return trimmed.slice(0, Math.max(0, maxLength));
  }
  return (
    trimmed
      .slice(0, maxLength - 3)
      .replace(/[\uD800-\uDBFF]$/, "")
      .trimEnd() + "..."
  );
}

function sanitizeDeepLink(value: string): string {
  const trimmed = value.trim();
  if (!trimmed.startsWith("/") || trimmed.startsWith("//")) {
    return "/";
  }
  return truncateText(trimmed, MAX_DEEP_LINK_LENGTH);
}

export function isTerminalPhase(phase: PushAgentAwarenessPhase): boolean {
  return phase === "completed" || phase === "failed";
}

function isAttentionPhase(phase: PushAgentAwarenessPhase): boolean {
  return phase === "waiting_for_approval" || phase === "waiting_for_input";
}

export function statusForPhase(phase: PushAgentAwarenessPhase): string {
  switch (phase) {
    case "waiting_for_approval":
      return "Approval";
    case "waiting_for_input":
      return "Input";
    case "completed":
      return "Done";
    case "failed":
      return "Failed";
    case "starting":
      return "Connecting";
    case "running":
      return "Working";
    case "stale":
      return "Waiting";
  }
}

export function activityPhasePriority(phase: PushAgentAwarenessPhase): number {
  if (phase === "waiting_for_approval" || phase === "waiting_for_input") return 0;
  if (phase === "failed") return 1;
  if (phase === "starting" || phase === "running") return 2;
  return 3;
}

function parseIsoMs(iso: string): number {
  const ms = Date.parse(iso);
  return Number.isFinite(ms) ? ms : Number.NaN;
}

export function isExpiredAgentActivityState(state: PushAgentActivityState, nowMs: number): boolean {
  const updatedAtMs = parseIsoMs(state.updatedAt);
  if (!Number.isFinite(updatedAtMs)) {
    return true;
  }
  const ttlMs =
    state.phase === "running" || state.phase === "starting"
      ? RUNNING_AGENT_ACTIVITY_ROW_TTL_MS
      : WAITING_AGENT_ACTIVITY_ROW_TTL_MS;
  return nowMs > updatedAtMs + ttlMs;
}

function isRecentTerminalState(state: PushAgentActivityState, nowMs: number): boolean {
  if (!isTerminalPhase(state.phase)) {
    return false;
  }
  const updatedAtMs = parseIsoMs(state.updatedAt);
  if (!Number.isFinite(updatedAtMs)) {
    return false;
  }
  return nowMs - updatedAtMs <= TERMINAL_AGENT_ACTIVITY_DISPLAY_TTL_MS;
}

function isFreshTerminalNotification(updatedAt: string, nowMs: number): boolean {
  const updatedAtMs = parseIsoMs(updatedAt);
  return Number.isFinite(updatedAtMs) && nowMs - updatedAtMs <= TERMINAL_NOTIFICATION_FRESHNESS_MS;
}

function sanitizeAggregateRow(row: PushAgentActivityAggregateRow): PushAgentActivityAggregateRow {
  return {
    ...row,
    projectTitle: truncateText(row.projectTitle, MAX_SUMMARY_TEXT_LENGTH),
    threadTitle: truncateText(row.threadTitle, MAX_SUMMARY_TEXT_LENGTH),
    modelTitle: truncateText(row.modelTitle, MAX_SUMMARY_TEXT_LENGTH),
    status: truncateText(row.status, MAX_STATUS_TEXT_LENGTH),
    deepLink: sanitizeDeepLink(row.deepLink),
  };
}

export function sanitizeAggregateState(
  aggregate: PushAgentActivityAggregateState,
): PushAgentActivityAggregateState {
  return {
    ...aggregate,
    title: truncateText(aggregate.title, MAX_SUMMARY_TEXT_LENGTH),
    subtitle: truncateText(aggregate.subtitle, MAX_SUMMARY_TEXT_LENGTH),
    activities: aggregate.activities.slice(0, MAX_ACTIVITY_ROWS).map(sanitizeAggregateRow),
  };
}

function aggregateRowForState(state: PushAgentActivityState): PushAgentActivityAggregateRow {
  return {
    environmentId: state.environmentId,
    threadId: state.threadId,
    projectTitle: state.projectTitle,
    threadTitle: state.threadTitle,
    modelTitle: state.modelTitle,
    phase: state.phase,
    status: statusForPhase(state.phase),
    updatedAt: state.updatedAt,
    deepLink: state.deepLink,
  };
}

export function makeAggregateState(input: {
  readonly activeStates: ReadonlyArray<PushAgentActivityState>;
  readonly terminalState: PushAgentActivityState | null;
  readonly nowMs: number;
}): PushAgentActivityAggregateState | null {
  const activeStates = input.activeStates.filter(
    (state) => !isTerminalPhase(state.phase) && !isExpiredAgentActivityState(state, input.nowMs),
  );
  if (activeStates.length === 0) {
    if (input.terminalState !== null) {
      return sanitizeAggregateState({
        title: "Backchat",
        subtitle:
          input.terminalState.phase === "failed" ? "Agent work failed" : "Agent work completed",
        activeCount: 0,
        updatedAt: input.terminalState.updatedAt,
        activities: [aggregateRowForState(input.terminalState)],
      });
    }
    const recentTerminal = input.activeStates
      .filter((state) => isRecentTerminalState(state, input.nowMs))
      .sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));
    const newest = recentTerminal[0];
    if (!newest) {
      return null;
    }
    return sanitizeAggregateState({
      title: "Backchat",
      subtitle: newest.phase === "failed" ? "Agent work failed" : "Agent work completed",
      activeCount: 0,
      updatedAt: newest.updatedAt,
      activities: recentTerminal.slice(0, MAX_ACTIVITY_ROWS).map(aggregateRowForState),
    });
  }

  const recentTerminalStates = input.activeStates
    .filter((state) => isRecentTerminalState(state, input.nowMs))
    .sort((a, b) => b.updatedAt.localeCompare(a.updatedAt));

  const sortedActive = [...activeStates].sort(
    (a, b) => activityPhasePriority(a.phase) - activityPhasePriority(b.phase),
  );
  const displayedStates = [
    ...sortedActive.slice(0, MAX_ACTIVITY_ROWS),
    ...recentTerminalStates,
  ].slice(0, MAX_ACTIVITY_ROWS);

  const allVisible = [...activeStates, ...recentTerminalStates];
  const updatedAt = allVisible.reduce((latest, state) =>
    state.updatedAt.localeCompare(latest.updatedAt) > 0 ? state : latest,
  ).updatedAt;

  return sanitizeAggregateState({
    title: "Backchat",
    subtitle: "Agent work in progress",
    activeCount: activeStates.length,
    updatedAt,
    activities: displayedStates.map(aggregateRowForState),
  });
}

function contentState(state: PushAgentActivityAggregateState): {
  readonly name: string;
  readonly props: string;
} {
  return {
    name: LIVE_ACTIVITY_NAME,
    props: JSON.stringify(state),
  };
}

function liveActivityAlertDict(alert: PushLiveActivityAlert) {
  return {
    alert: {
      title: alert.title,
      body: alert.body,
      sound: "default",
    },
  };
}

export type MakeLiveActivityRequestInput =
  | {
      readonly token: string;
      readonly event: "start";
      readonly state: PushAgentActivityAggregateState;
      readonly nowEpochSeconds: number;
      readonly alert?: PushLiveActivityAlert | null;
    }
  | {
      readonly token: string;
      readonly event: "update";
      readonly state: PushAgentActivityAggregateState;
      readonly nowEpochSeconds: number;
      readonly alert?: PushLiveActivityAlert | null;
    }
  | {
      readonly token: string;
      readonly event: "end";
      readonly state: PushAgentActivityAggregateState | null;
      readonly nowEpochSeconds: number;
      readonly alert?: PushLiveActivityAlert | null;
    };

function buildRawLiveActivityRequest(input: MakeLiveActivityRequestInput): ApnsLiveActivityRequest {
  const timestamp = Math.floor(input.nowEpochSeconds);
  if (input.event === "end") {
    return {
      token: input.token,
      event: "end",
      priority: "10",
      payload: {
        aps: {
          timestamp,
          event: "end",
          ...(input.state ? { "content-state": contentState(input.state) } : {}),
          ...(input.alert ? liveActivityAlertDict(input.alert) : {}),
          "dismissal-date":
            timestamp + (input.state ? DISMISS_AFTER_SECONDS : CONTENTLESS_DISMISS_AFTER_SECONDS),
        },
      },
    };
  }

  if (input.event === "start") {
    return {
      token: input.token,
      event: "start",
      priority: "10",
      payload: {
        aps: {
          timestamp,
          event: "start",
          "attributes-type": LIVE_ACTIVITY_ATTRIBUTES_TYPE,
          attributes: {},
          "content-state": contentState(input.state),
          ...(input.alert ? liveActivityAlertDict(input.alert) : {}),
          "stale-date": timestamp + STALE_AFTER_SECONDS,
        },
      },
    };
  }

  return {
    token: input.token,
    event: "update",
    priority: input.alert ? "10" : "5",
    payload: {
      aps: {
        timestamp,
        event: "update",
        ...(input.alert ? liveActivityAlertDict(input.alert) : {}),
        "content-state": contentState(input.state),
        "stale-date": timestamp + STALE_AFTER_SECONDS,
      },
    },
  };
}

function fitsLiveActivityPayloadLimit(request: ApnsLiveActivityRequest): boolean {
  return (
    new TextEncoder().encode(JSON.stringify(request.payload)).byteLength <=
    MAX_LIVE_ACTIVITY_PAYLOAD_BYTES
  );
}

export function buildLiveActivityRequest(
  input: MakeLiveActivityRequestInput,
): ApnsLiveActivityRequest {
  let request = buildRawLiveActivityRequest(input);
  const state = input.state;
  if (state === null) {
    return request;
  }

  const fit = (maxTextLength: number, rowCount: number): ApnsLiveActivityRequest => {
    const fittedState: PushAgentActivityAggregateState = {
      ...state,
      title: truncateText(state.title, maxTextLength),
      subtitle: truncateText(state.subtitle, maxTextLength),
      activities: state.activities.slice(0, rowCount).map((row) => ({
        ...row,
        projectTitle: truncateText(row.projectTitle, maxTextLength),
        threadTitle: truncateText(row.threadTitle, maxTextLength),
        modelTitle: truncateText(row.modelTitle, maxTextLength),
      })),
    };
    const fittedAlert = input.alert
      ? {
          title: truncateText(input.alert.title, maxTextLength),
          body: truncateText(input.alert.body, maxTextLength),
        }
      : null;

    if (input.event === "end") {
      return buildRawLiveActivityRequest({
        ...input,
        state: fittedState,
        alert: fittedAlert,
      });
    }
    if (input.event === "start") {
      return buildRawLiveActivityRequest({
        ...input,
        state: fittedState,
        alert: fittedAlert,
      });
    }
    return buildRawLiveActivityRequest({
      ...input,
      state: fittedState,
      alert: fittedAlert,
    });
  };

  let rowCount = state.activities.length;
  let maxTextLength = MAX_SUMMARY_TEXT_LENGTH;
  while (
    !fitsLiveActivityPayloadLimit(request) &&
    (rowCount > 0 || maxTextLength > MIN_FITTED_TEXT_LENGTH)
  ) {
    if (maxTextLength > MIN_FITTED_TEXT_LENGTH) {
      maxTextLength = Math.max(MIN_FITTED_TEXT_LENGTH, Math.floor(maxTextLength * 0.8));
    } else {
      rowCount -= 1;
      maxTextLength = MAX_SUMMARY_TEXT_LENGTH;
    }
    request = fit(maxTextLength, rowCount);
  }
  return request;
}

export function buildAlertPushRequest(input: {
  readonly token: string;
  readonly notification: PushAlertPayload;
}): ApnsAlertPushRequest {
  const title = truncateText(input.notification.title, MAX_SUMMARY_TEXT_LENGTH);
  const body = truncateText(input.notification.body, MAX_SUMMARY_TEXT_LENGTH);
  const deepLink = sanitizeDeepLink(input.notification.deepLink);
  const threadGroupId =
    input.notification.threadId.length > 0
      ? `${input.notification.environmentId}/${input.notification.threadId}`
      : "backchat-agent-alerts";

  return {
    token: input.token,
    priority: "10",
    payload: {
      aps: {
        alert: { title, body },
        sound: "default",
        "thread-id": threadGroupId,
      },
      // Expo iOS exposes userInfo.body as notification.content.data for remote pushes.
      body: {
        environmentId: input.notification.environmentId,
        threadId: input.notification.threadId,
        deepLink,
      },
    },
  };
}

export function alertAllowedForPhase(
  preferences: PushAgentAwarenessPreferences,
  phase: PushAgentAwarenessPhase,
): boolean {
  switch (phase) {
    case "waiting_for_approval":
      return preferences.notifyOnApproval;
    case "waiting_for_input":
      return preferences.notifyOnInput;
    case "completed":
      return preferences.notifyOnCompletion;
    case "failed":
      return preferences.notifyOnFailure;
    default:
      return false;
  }
}

export function buildAlertForState(state: PushAgentActivityState): PushAlertPayload {
  const row = sanitizeAggregateRow(aggregateRowForState(state));
  return {
    title: row.threadTitle,
    body: `${row.status}: ${row.projectTitle}`,
    environmentId: row.environmentId,
    threadId: row.threadId,
    deepLink: row.deepLink,
    phase: row.phase,
    updatedAt: row.updatedAt,
  };
}

function apnsHostForEnvironment(apsEnvironment: PushApsEnvironment): string {
  return apsEnvironment === "sandbox"
    ? "https://api.sandbox.push.apple.com"
    : "https://api.push.apple.com";
}

function parseApnsReason(responseText: string): string | undefined {
  const trimmed = responseText.trim();
  if (trimmed.length === 0) {
    return undefined;
  }
  try {
    const parsed = JSON.parse(trimmed) as { reason?: unknown };
    return typeof parsed.reason === "string" ? parsed.reason : trimmed;
  } catch {
    return trimmed;
  }
}

function isPermanentApnsTokenFailure(status: number, reason: string | undefined): boolean {
  if (status === 410) {
    return true;
  }
  return reason !== undefined && PERMANENT_APNS_TOKEN_REASONS.has(reason);
}

async function sendApnsRequest(input: {
  readonly token: string;
  readonly pushType: "alert" | "liveactivity";
  readonly topic: string;
  readonly priority: "5" | "10";
  readonly apsEnvironment: PushApsEnvironment;
  readonly payload: unknown;
  readonly jwt: string;
  readonly fetchFn: typeof fetch;
}): Promise<ApnsDeliveryResult> {
  const host = apnsHostForEnvironment(input.apsEnvironment);
  try {
    const response = await input.fetchFn(`${host}/3/device/${input.token}`, {
      method: "POST",
      headers: {
        authorization: `bearer ${input.jwt}`,
        "apns-priority": input.priority,
        "apns-push-type": input.pushType,
        "apns-topic": input.topic,
        "content-type": "application/json",
      },
      body: JSON.stringify(input.payload),
    });
    const text = await response.text().catch(() => "");
    const reason = parseApnsReason(text);
    const ok = response.status >= 200 && response.status < 300;
    return {
      ok,
      status: response.status,
      ...(reason !== undefined ? { reason } : {}),
      apnsId: response.headers.get("apns-id"),
      invalidToken: !ok && isPermanentApnsTokenFailure(response.status, reason),
    };
  } catch (error) {
    return {
      ok: false,
      status: 0,
      reason: error instanceof Error ? error.message : String(error),
      apnsId: null,
      invalidToken: false,
    };
  }
}

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      "content-type": "application/json; charset=utf-8",
      "cache-control": "no-store",
    },
  });
}

function parsePreferences(raw: unknown): PushAgentAwarenessPreferences {
  if (typeof raw !== "object" || raw === null) {
    return { ...DEFAULT_PREFERENCES };
  }
  const candidate = raw as Record<string, unknown>;
  return {
    liveActivitiesEnabled:
      typeof candidate.liveActivitiesEnabled === "boolean"
        ? candidate.liveActivitiesEnabled
        : DEFAULT_PREFERENCES.liveActivitiesEnabled,
    notificationsEnabled:
      typeof candidate.notificationsEnabled === "boolean"
        ? candidate.notificationsEnabled
        : DEFAULT_PREFERENCES.notificationsEnabled,
    notifyOnApproval:
      typeof candidate.notifyOnApproval === "boolean"
        ? candidate.notifyOnApproval
        : DEFAULT_PREFERENCES.notifyOnApproval,
    notifyOnInput:
      typeof candidate.notifyOnInput === "boolean"
        ? candidate.notifyOnInput
        : DEFAULT_PREFERENCES.notifyOnInput,
    notifyOnCompletion:
      typeof candidate.notifyOnCompletion === "boolean"
        ? candidate.notifyOnCompletion
        : DEFAULT_PREFERENCES.notifyOnCompletion,
    notifyOnFailure:
      typeof candidate.notifyOnFailure === "boolean"
        ? candidate.notifyOnFailure
        : DEFAULT_PREFERENCES.notifyOnFailure,
  };
}

function parsePreferencesJson(raw: string): PushAgentAwarenessPreferences {
  try {
    return parsePreferences(JSON.parse(raw));
  } catch {
    return { ...DEFAULT_PREFERENCES };
  }
}

function normalizeOptionalString(value: unknown, maxLength = 512): string | null | undefined {
  if (value === undefined) {
    return undefined;
  }
  if (value === null) {
    return null;
  }
  if (typeof value !== "string") {
    return undefined;
  }
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed.slice(0, maxLength) : null;
}

function normalizeApsEnvironment(value: unknown): PushApsEnvironment | undefined {
  if (value === "sandbox" || value === "production") {
    return value;
  }
  return undefined;
}

function isValidPhase(value: unknown): value is PushAgentAwarenessPhase {
  return (
    value === "starting" ||
    value === "running" ||
    value === "waiting_for_approval" ||
    value === "waiting_for_input" ||
    value === "completed" ||
    value === "failed" ||
    value === "stale"
  );
}

function parseActivityState(raw: unknown): PushAgentActivityState | null {
  if (typeof raw !== "object" || raw === null) {
    return null;
  }
  const candidate = raw as Record<string, unknown>;
  if (
    typeof candidate.environmentId !== "string" ||
    typeof candidate.threadId !== "string" ||
    typeof candidate.projectTitle !== "string" ||
    typeof candidate.threadTitle !== "string" ||
    !isValidPhase(candidate.phase) ||
    typeof candidate.headline !== "string" ||
    typeof candidate.modelTitle !== "string" ||
    typeof candidate.updatedAt !== "string" ||
    typeof candidate.deepLink !== "string"
  ) {
    return null;
  }
  return {
    environmentId: candidate.environmentId.trim(),
    threadId: candidate.threadId.trim(),
    projectTitle: candidate.projectTitle,
    threadTitle: candidate.threadTitle,
    phase: candidate.phase,
    headline: candidate.headline,
    ...(typeof candidate.detail === "string" && candidate.detail.trim().length > 0
      ? { detail: candidate.detail.trim() }
      : {}),
    modelTitle: candidate.modelTitle,
    updatedAt: candidate.updatedAt,
    deepLink: candidate.deepLink,
  };
}

function normalizeSlugParam(value: unknown): string | null {
  if (typeof value !== "string") {
    return null;
  }
  const normalized = value.trim().toLowerCase();
  return isValidSlug(normalized) ? normalized : null;
}

function loadActivityStatesForSlug(
  sql: SqlStorage,
  slug: string,
  nowMs: number,
): Array<PushAgentActivityState> {
  const rows = sql
    .exec<PushActivityRow>(
      "SELECT slug, environment_id, thread_id, state_json, phase, updated_at FROM push_activities WHERE slug = ?",
      slug,
    )
    .toArray();

  const states: Array<PushAgentActivityState> = [];
  for (const row of rows) {
    let parsed: PushAgentActivityState | null = null;
    try {
      parsed = parseActivityState(JSON.parse(row.state_json));
    } catch {
      parsed = null;
    }
    if (!parsed) {
      sql.exec(
        "DELETE FROM push_activities WHERE slug = ? AND environment_id = ? AND thread_id = ?",
        slug,
        row.environment_id,
        row.thread_id,
      );
      continue;
    }
    const staleTerminal = isTerminalPhase(parsed.phase) && !isRecentTerminalState(parsed, nowMs);
    const staleActive =
      !isTerminalPhase(parsed.phase) && isExpiredAgentActivityState(parsed, nowMs);
    if (staleTerminal || staleActive) {
      sql.exec(
        "DELETE FROM push_activities WHERE slug = ? AND environment_id = ? AND thread_id = ?",
        slug,
        row.environment_id,
        row.thread_id,
      );
      continue;
    }
    states.push(parsed);
  }
  return states;
}

function shouldSendAlertTransition(input: {
  readonly previousPhase: PushAgentAwarenessPhase | null;
  readonly nextState: PushAgentActivityState | null;
  readonly nowMs: number;
  readonly alertTrigger?: unknown;
}): boolean {
  const { nextState, previousPhase, nowMs, alertTrigger } = input;
  if (!nextState) {
    return false;
  }
  if (alertTrigger === "suppress" || alertTrigger === false) {
    return false;
  }
  if (isAttentionPhase(nextState.phase)) {
    return alertTrigger === "force" || previousPhase !== nextState.phase;
  }
  if (isTerminalPhase(nextState.phase)) {
    if (!isFreshTerminalNotification(nextState.updatedAt, nowMs)) {
      return false;
    }
    return (
      alertTrigger === "force" || (previousPhase !== "completed" && previousPhase !== "failed")
    );
  }
  return false;
}

export async function handlePushInternalRequest(
  request: Request,
  sql: SqlStorage,
  env: ApnsEnvConfig,
  fetchFn: typeof fetch = fetch,
): Promise<Response> {
  const url = new URL(request.url);
  const { pathname } = url;

  if (request.method === "POST" && pathname === "/internal/push/devices") {
    let body: Record<string, unknown>;
    try {
      body = (await request.json()) as Record<string, unknown>;
    } catch {
      return jsonResponse({ error: "invalid_json" }, 400);
    }

    const slug = normalizeSlugParam(body.slug);
    const deviceId = typeof body.deviceId === "string" ? body.deviceId.trim().slice(0, 200) : "";
    if (!slug || !deviceId) {
      return jsonResponse({ error: "slug_and_device_id_required" }, 400);
    }

    const existing = sql
      .exec<PushDeviceRow>(
        "SELECT slug, device_id, label, platform, bundle_id, aps_environment, push_token, push_to_start_token, prefs_json, updated_at FROM push_devices WHERE slug = ? AND device_id = ?",
        slug,
        deviceId,
      )
      .toArray()[0];

    const label = normalizeOptionalString(body.label, 120) ?? existing?.label ?? null;
    const platform =
      body.platform === "android" || body.platform === "ios"
        ? body.platform
        : (existing?.platform ?? "ios");
    const bundleId =
      normalizeOptionalString(body.bundleId, 200) ??
      existing?.bundle_id ??
      env.APNS_BUNDLE_ID?.trim() ??
      DEFAULT_APNS_BUNDLE_ID;
    const apsEnvironment =
      normalizeApsEnvironment(body.apsEnvironment) ??
      normalizeApsEnvironment(existing?.aps_environment) ??
      "production";

    const incomingPushToken = normalizeOptionalString(body.pushToken, 512);
    const pushToken =
      incomingPushToken === undefined ? (existing?.push_token ?? null) : incomingPushToken;

    const incomingPushToStartToken = normalizeOptionalString(body.pushToStartToken, 512);
    const pushToStartToken =
      incomingPushToStartToken === undefined
        ? (existing?.push_to_start_token ?? null)
        : incomingPushToStartToken;

    const preferences =
      body.preferences !== undefined
        ? parsePreferences(body.preferences)
        : existing
          ? parsePreferencesJson(existing.prefs_json)
          : { ...DEFAULT_PREFERENCES };

    const now = Date.now();
    sql.exec(
      `INSERT INTO push_devices (
        slug, device_id, label, platform, bundle_id, aps_environment,
        push_token, push_to_start_token, prefs_json, updated_at
      ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
      ON CONFLICT(slug, device_id) DO UPDATE SET
        label = excluded.label,
        platform = excluded.platform,
        bundle_id = excluded.bundle_id,
        aps_environment = excluded.aps_environment,
        push_token = excluded.push_token,
        push_to_start_token = excluded.push_to_start_token,
        prefs_json = excluded.prefs_json,
        updated_at = excluded.updated_at`,
      slug,
      deviceId,
      label,
      platform,
      bundleId,
      apsEnvironment,
      pushToken,
      pushToStartToken,
      JSON.stringify(preferences),
      now,
    );

    return jsonResponse({ ok: true, slug, deviceId });
  }

  if (request.method === "DELETE" && pathname.startsWith("/internal/push/devices/")) {
    const rest = pathname.slice("/internal/push/devices/".length);
    const slashIdx = rest.indexOf("/");
    if (slashIdx <= 0) {
      return jsonResponse({ error: "invalid_device_path" }, 400);
    }
    const slug = normalizeSlugParam(decodeURIComponent(rest.slice(0, slashIdx)));
    const deviceId = decodeURIComponent(rest.slice(slashIdx + 1)).trim();
    if (!slug || !deviceId) {
      return jsonResponse({ error: "slug_and_device_id_required" }, 400);
    }

    sql.exec("DELETE FROM push_devices WHERE slug = ? AND device_id = ?", slug, deviceId);
    sql.exec("DELETE FROM push_live_activities WHERE slug = ? AND device_id = ?", slug, deviceId);
    return jsonResponse({ ok: true, slug, deviceId });
  }

  if (request.method === "POST" && pathname === "/internal/push/live-activities") {
    let body: Record<string, unknown>;
    try {
      body = (await request.json()) as Record<string, unknown>;
    } catch {
      return jsonResponse({ error: "invalid_json" }, 400);
    }

    const slug = normalizeSlugParam(body.slug);
    const deviceId = typeof body.deviceId === "string" ? body.deviceId.trim().slice(0, 200) : "";
    const activityPushToken =
      typeof body.activityPushToken === "string" ? body.activityPushToken.trim().slice(0, 512) : "";
    if (!slug || !deviceId || !activityPushToken) {
      return jsonResponse({ error: "slug_device_id_and_token_required" }, 400);
    }

    const now = Date.now();
    // Ensure one device doesn't accumulate stale tokens for the same activity push token.
    sql.exec(
      "DELETE FROM push_live_activities WHERE activity_push_token = ? AND NOT (slug = ? AND device_id = ?)",
      activityPushToken,
      slug,
      deviceId,
    );
    sql.exec(
      `INSERT INTO push_live_activities (slug, device_id, activity_push_token, updated_at)
       VALUES (?, ?, ?, ?)
       ON CONFLICT(slug, device_id, activity_push_token) DO UPDATE SET updated_at = excluded.updated_at`,
      slug,
      deviceId,
      activityPushToken,
      now,
    );

    return jsonResponse({ ok: true, slug, deviceId });
  }

  if (request.method === "POST" && pathname === "/internal/push/publish") {
    let body: Record<string, unknown>;
    try {
      body = (await request.json()) as Record<string, unknown>;
    } catch {
      return jsonResponse({ error: "invalid_json" }, 400);
    }

    const slug = normalizeSlugParam(body.slug);
    const environmentId = typeof body.environmentId === "string" ? body.environmentId.trim() : "";
    const threadId = typeof body.threadId === "string" ? body.threadId.trim() : "";
    if (!slug || !environmentId || !threadId) {
      return jsonResponse({ error: "slug_environment_id_and_thread_id_required" }, 400);
    }

    const nextState = body.state === null ? null : parseActivityState(body.state);
    if (body.state !== null && nextState === null) {
      return jsonResponse({ error: "invalid_activity_state" }, 400);
    }

    const nowMs = Date.now();
    const nowEpochSeconds = Math.floor(nowMs / 1_000);

    const existingRow = sql
      .exec<Pick<PushActivityRow, "phase">>(
        "SELECT phase FROM push_activities WHERE slug = ? AND environment_id = ? AND thread_id = ?",
        slug,
        environmentId,
        threadId,
      )
      .toArray()[0];
    const previousPhase: PushAgentAwarenessPhase | null =
      existingRow && isValidPhase(existingRow.phase) ? existingRow.phase : null;

    if (nextState === null) {
      sql.exec(
        "DELETE FROM push_activities WHERE slug = ? AND environment_id = ? AND thread_id = ?",
        slug,
        environmentId,
        threadId,
      );
    } else {
      sql.exec(
        `INSERT INTO push_activities (slug, environment_id, thread_id, state_json, phase, updated_at)
         VALUES (?, ?, ?, ?, ?, ?)
         ON CONFLICT(slug, environment_id, thread_id) DO UPDATE SET
           state_json = excluded.state_json,
           phase = excluded.phase,
           updated_at = excluded.updated_at`,
        slug,
        environmentId,
        threadId,
        JSON.stringify(nextState),
        nextState.phase,
        nowMs,
      );
    }

    const allStates = loadActivityStatesForSlug(sql, slug, nowMs);
    const terminalState = nextState !== null && isTerminalPhase(nextState.phase) ? nextState : null;
    const aggregate = makeAggregateState({
      activeStates: allStates,
      terminalState,
      nowMs,
    });

    const apnsConfigured = isApnsConfigured(env);
    let alertsSent = 0;
    let liveActivitiesSent = 0;
    let prunedTokens = 0;

    if (!apnsConfigured) {
      const summary: PushPublishSummary = {
        ok: true,
        apnsConfigured: false,
        registeredDevices: 0,
        alertsSent: 0,
        liveActivitiesSent: 0,
        prunedTokens: 0,
        aggregate,
      };
      return jsonResponse(summary);
    }

    const devices = sql
      .exec<PushDeviceRow>(
        "SELECT slug, device_id, label, platform, bundle_id, aps_environment, push_token, push_to_start_token, prefs_json, updated_at FROM push_devices WHERE slug = ?",
        slug,
      )
      .toArray();

    if (devices.length === 0) {
      const summary: PushPublishSummary = {
        ok: true,
        apnsConfigured: true,
        registeredDevices: 0,
        alertsSent: 0,
        liveActivitiesSent: 0,
        prunedTokens: 0,
        aggregate,
      };
      return jsonResponse(summary);
    }

    const jwt = await signApnsJwt({
      keyId: env.APNS_KEY_ID!,
      teamId: env.APNS_TEAM_ID!,
      privateKeyPem: env.APNS_PRIVATE_KEY!,
      nowEpochSeconds,
    });

    const defaultBundleId = env.APNS_BUNDLE_ID?.trim() || DEFAULT_APNS_BUNDLE_ID;
    const canAlertTransition = shouldSendAlertTransition({
      previousPhase,
      nextState,
      nowMs,
      alertTrigger: body.alertTrigger,
    });
    const alertPayload = canAlertTransition && nextState ? buildAlertForState(nextState) : null;

    for (const device of devices) {
      if (device.platform !== "ios") {
        continue;
      }
      const prefs = parsePreferencesJson(device.prefs_json);
      const bundleId = device.bundle_id?.trim() || defaultBundleId;
      const apsEnvironment: PushApsEnvironment =
        device.aps_environment === "sandbox" ? "sandbox" : "production";

      // 1. Standard APNs Alert Notification
      if (
        device.push_token &&
        prefs.notificationsEnabled &&
        alertPayload !== null &&
        alertAllowedForPhase(prefs, alertPayload.phase)
      ) {
        const alertReq = buildAlertPushRequest({
          token: device.push_token,
          notification: alertPayload,
        });
        const delivery = await sendApnsRequest({
          token: alertReq.token,
          pushType: "alert",
          topic: bundleId,
          priority: alertReq.priority,
          apsEnvironment,
          payload: alertReq.payload,
          jwt,
          fetchFn,
        });
        if (delivery.ok) {
          alertsSent += 1;
        } else if (delivery.invalidToken) {
          sql.exec(
            "UPDATE push_devices SET push_token = NULL, updated_at = ? WHERE slug = ? AND device_id = ? AND push_token = ?",
            nowMs,
            slug,
            device.device_id,
            device.push_token,
          );
          prunedTokens += 1;
        }
      }

      // 2. iOS Dynamic Island Live Activity Updates / End / Push-to-Start
      if (prefs.liveActivitiesEnabled) {
        const liveActivities = sql
          .exec<PushLiveActivityRow>(
            "SELECT slug, device_id, activity_push_token, updated_at FROM push_live_activities WHERE slug = ? AND device_id = ?",
            slug,
            device.device_id,
          )
          .toArray();

        const liveActivityAlert: PushLiveActivityAlert | null =
          alertPayload !== null && alertAllowedForPhase(prefs, alertPayload.phase)
            ? { title: alertPayload.title, body: alertPayload.body }
            : null;

        if (liveActivities.length > 0) {
          const isActive = aggregate !== null && aggregate.activeCount > 0;
          for (const activity of liveActivities) {
            const laReq = isActive
              ? buildLiveActivityRequest({
                  token: activity.activity_push_token,
                  event: "update",
                  state: aggregate,
                  nowEpochSeconds,
                  alert: liveActivityAlert,
                })
              : buildLiveActivityRequest({
                  token: activity.activity_push_token,
                  event: "end",
                  state: aggregate,
                  nowEpochSeconds,
                  alert: liveActivityAlert,
                });

            const delivery = await sendApnsRequest({
              token: laReq.token,
              pushType: "liveactivity",
              topic: `${bundleId}.push-type.liveactivity`,
              priority: laReq.priority,
              apsEnvironment,
              payload: laReq.payload,
              jwt,
              fetchFn,
            });
            if (delivery.ok) {
              liveActivitiesSent += 1;
              if (!isActive) {
                sql.exec(
                  "DELETE FROM push_live_activities WHERE slug = ? AND device_id = ? AND activity_push_token = ?",
                  slug,
                  device.device_id,
                  activity.activity_push_token,
                );
              }
            } else if (delivery.invalidToken) {
              sql.exec(
                "DELETE FROM push_live_activities WHERE slug = ? AND device_id = ? AND activity_push_token = ?",
                slug,
                device.device_id,
                activity.activity_push_token,
              );
              prunedTokens += 1;
            }
          }
        } else if (device.push_to_start_token && aggregate !== null && aggregate.activeCount > 0) {
          const startReq = buildLiveActivityRequest({
            token: device.push_to_start_token,
            event: "start",
            state: aggregate,
            nowEpochSeconds,
            alert: liveActivityAlert,
          });
          const delivery = await sendApnsRequest({
            token: startReq.token,
            pushType: "liveactivity",
            topic: `${bundleId}.push-type.liveactivity`,
            priority: startReq.priority,
            apsEnvironment,
            payload: startReq.payload,
            jwt,
            fetchFn,
          });
          if (delivery.ok) {
            liveActivitiesSent += 1;
          } else if (delivery.invalidToken) {
            sql.exec(
              "UPDATE push_devices SET push_to_start_token = NULL, updated_at = ? WHERE slug = ? AND device_id = ? AND push_to_start_token = ?",
              nowMs,
              slug,
              device.device_id,
              device.push_to_start_token,
            );
            prunedTokens += 1;
          }
        }
      }
    }

    const summary: PushPublishSummary = {
      ok: true,
      apnsConfigured: true,
      registeredDevices: devices.length,
      alertsSent,
      liveActivitiesSent,
      prunedTokens,
      aggregate,
    };
    return jsonResponse(summary);
  }

  if (request.method === "GET" && pathname.startsWith("/internal/push/snapshot/")) {
    const rawSlug = decodeURIComponent(pathname.slice("/internal/push/snapshot/".length));
    const slug = normalizeSlugParam(rawSlug);
    if (!slug) {
      return jsonResponse({ error: "invalid_slug" }, 400);
    }
    const nowMs = Date.now();
    const activities = loadActivityStatesForSlug(sql, slug, nowMs);
    const aggregate = makeAggregateState({
      activeStates: activities,
      terminalState: null,
      nowMs,
    });
    const deviceCountRow = sql
      .exec<{ readonly count: number }>(
        "SELECT COUNT(*) AS count FROM push_devices WHERE slug = ?",
        slug,
      )
      .toArray()[0];

    return jsonResponse({
      ok: true,
      slug,
      aggregate,
      activities,
      deviceCount: deviceCountRow?.count ?? 0,
      apnsConfigured: isApnsConfigured(env),
    });
  }

  if (request.method === "GET" && pathname === "/internal/push/stats") {
    const deviceRows = sql
      .exec<{ readonly slug: string; readonly count: number }>(
        "SELECT slug, COUNT(*) AS count FROM push_devices GROUP BY slug",
      )
      .toArray();
    const laRows = sql
      .exec<{ readonly slug: string; readonly count: number }>(
        "SELECT slug, COUNT(*) AS count FROM push_live_activities GROUP BY slug",
      )
      .toArray();

    const bySlug: Record<string, { devices: number; liveActivities: number }> = {};
    let totalDevices = 0;
    let totalLiveActivities = 0;

    for (const row of deviceRows) {
      totalDevices += row.count;
      bySlug[row.slug] = {
        devices: row.count,
        liveActivities: bySlug[row.slug]?.liveActivities ?? 0,
      };
    }
    for (const row of laRows) {
      totalLiveActivities += row.count;
      bySlug[row.slug] = {
        devices: bySlug[row.slug]?.devices ?? 0,
        liveActivities: row.count,
      };
    }

    const stats: PushStatsSummary = {
      apnsConfigured: isApnsConfigured(env),
      totalDevices,
      totalLiveActivities,
      bySlug,
    };
    return jsonResponse(stats);
  }

  return jsonResponse({ error: "not_found" }, 404);
}
