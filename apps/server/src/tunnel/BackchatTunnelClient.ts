// oxlint-disable effecttsgo/node-builtin-import, effecttsgo/global-timers, effecttsgo/global-date, effecttsgo/global-random -- Outbound WebSocket tunnel client manages Node sockets, jittered backoff, and reconnect timers directly.
import * as NodeCrypto from "node:crypto";
import * as NodeHttp from "node:http";
import * as NodeNet from "node:net";
import * as NodeZlib from "node:zlib";
import * as NodeWS from "@effect/platform-node/NodeWS";
import { WebSocket as UndiciWebSocket } from "undici";
import { deriveEd25519PublicKey, encodeBase64Url } from "@t3tools/shared/e2eeChannel";
import { SOCKET_E2EE_QUERY_PARAM } from "@t3tools/shared/e2eeSocket";

import {
  deriveWebhookEncryptionPublicKey,
  signBackchatNodePopHeaders,
  unsealWebhookEnvelope,
} from "./BackchatE2eeIdentity.ts";
import {
  CLIENT_TUNNEL_CAPABILITIES,
  COMPRESS_MAX_RATIO,
  COMPRESS_MIN_BYTES,
  decodeBinaryFrame,
  decodeWsTextBatch,
  encodeBinaryFrame,
  encodeWsTextBatch,
  FRAME_HTTP_REQ_BODY,
  FRAME_HTTP_RES_BODY,
  FRAME_WS_BIN,
  FRAME_WS_TXT,
  FRAME_WS_TXT_BATCH,
  isCompressibleContentType,
  parseControlMessage,
  sanitizeLocalRequestPath,
  sanitizeWebSocketCloseCode,
  SEALED_WEBHOOK_HEADER,
  SEALED_WEBHOOK_METHOD_HEADER,
  TUNNEL_CHUNK_BYTES,
  TUNNEL_LANES,
  type TunnelControlMessage,
  type TunnelHeaderEntry,
  type TunnelLane,
} from "./BackchatTunnelProtocol.ts";

export type { TunnelLane };

const HEARTBEAT_INTERVAL_MS = 20_000;
const PONG_TIMEOUT_MS = 10_000;
const DEFAULT_MAX_MISSED_PONGS = 2;
const WATCHDOG_INTERVAL_MS = 5_000;
const WATCHDOG_JUMP_THRESHOLD_MS = 15_000;
const WAKE_PROBE_TIMEOUT_MS = 4_000;
const INITIAL_RECONNECT_DELAY_MS = 500;
const MAX_RECONNECT_DELAY_MS = 15_000;
const BACKPRESSURE_HIGH_WATER_BYTES = 512 * 1024;
const BACKPRESSURE_LOW_WATER_BYTES = 128 * 1024;
const BACKPRESSURE_POLL_INTERVAL_MS = 20;
const HTTP_RES_COALESCE_MS = 16;
const WS_BATCH_FLUSH_MS = 16;
const WS_BATCH_MAX_BYTES = 16 * 1024;
const WS_BATCH_MAX_MESSAGES = 32;
const REVOKED_CLOSE_CODE = 4003;
const REPLACED_CLOSE_CODE = 4001;
const REPLACED_MIN_RECONNECT_DELAY_MS = 5_000;
const MAX_SEALED_WEBHOOK_ENVELOPE_BYTES = 2 * 1024 * 1024;

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder();

const HOP_BY_HOP_REQUEST_HEADERS = new Set([
  "accept-encoding",
  "connection",
  "keep-alive",
  "proxy-authenticate",
  "proxy-authorization",
  "proxy-connection",
  "te",
  "trailer",
  "transfer-encoding",
  "upgrade",
]);

const HOP_BY_HOP_RESPONSE_HEADERS = new Set([
  "connection",
  "keep-alive",
  "proxy-authenticate",
  "proxy-authorization",
  "proxy-connection",
  "te",
  "trailer",
  "transfer-encoding",
  "upgrade",
]);

const WS_DISALLOWED_CUSTOM_HEADERS = new Set([
  ...HOP_BY_HOP_REQUEST_HEADERS,
  "host",
  "sec-websocket-key",
  "sec-websocket-version",
  "sec-websocket-extensions",
  "sec-websocket-accept",
  "sec-websocket-protocol",
]);

export interface BackchatTunnelLogger {
  readonly info: (message: string, meta?: Record<string, unknown>) => void;
  readonly warn: (message: string, meta?: Record<string, unknown>) => void;
}

export interface BackchatTunnelSecurityAlert {
  readonly code: "takeover_blocked" | "session_replaced";
  readonly message: string;
  readonly at: number;
}

export interface BackchatTunnelNodeSecurityState {
  readonly popBound: boolean;
  readonly webhookSealed: boolean;
}

export interface BackchatTunnelMetrics {
  readonly connected: boolean;
  readonly activeLanes: ReadonlyArray<TunnelLane>;
  readonly rttMs: number | null;
  readonly reconnectCount: number;
  readonly bytesIn: number;
  readonly bytesOut: number;
  readonly rawBytesIn: number;
  readonly rawBytesOut: number;
  readonly savedBytes: number;
  readonly lastConnectedAt: number | null;
  readonly lastPongAt: number | null;
  readonly lastSecurityAlert: BackchatTunnelSecurityAlert | null;
}

export interface BackchatP2pPunchSignal {
  readonly sessionId: string;
  readonly candidates: ReadonlyArray<unknown>;
  readonly clientCertSha256?: string;
}

export interface BackchatTunnelClientOptions {
  readonly relayUrl: string;
  readonly slug: string;
  readonly publicUrl: string;
  readonly nodeToken: string;
  readonly environmentId: string;
  readonly localPort: number;
  readonly localHost?: "127.0.0.1" | "::1";
  readonly dualLane?: boolean;
  readonly strictE2eeOnly?: boolean;
  readonly allowPlaintextWebhooks?: boolean;
  readonly identityPrivateKey?: Uint8Array;
  readonly identityPublicKeyBase64Url?: string;
  readonly webhookEncPublicKeyBase64Url?: string;
  readonly instanceId?: string;
  readonly onConnectionChange?: (connected: boolean) => void;
  readonly onP2pPunch?: (signal: BackchatP2pPunchSignal) => void;
  readonly onSecurityAlert?: (alert: BackchatTunnelSecurityAlert) => void;
  readonly onNodeSecurity?: (state: BackchatTunnelNodeSecurityState) => void;
  readonly logger?: BackchatTunnelLogger;
  readonly heartbeatIntervalMs?: number;
  readonly pongTimeoutMs?: number;
  readonly maxMissedPongs?: number;
  readonly watchdogIntervalMs?: number;
  readonly initialReconnectDelayMs?: number;
  readonly wsBatchFlushMs?: number;
}

interface LaneState {
  readonly lane: TunnelLane;
  ws: UndiciWebSocket | null;
  connected: boolean;
  hasConnectedOnce: boolean;
  reconnectDelayMs: number;
  reconnectTimer: ReturnType<typeof setTimeout> | null;
  heartbeatTimer: ReturnType<typeof setInterval> | null;
  pongTimeoutTimer: ReturnType<typeof setTimeout> | null;
  heartbeatCount: number;
  missedPongs: number;
  pendingPingSentAt: number | null;
  pongDeadlineAt: number | null;
  lastPongAt: number | null;
  rttMs: number | null;
}

interface ActiveHttpRequest {
  readonly lane: TunnelLane;
  readonly req: NodeHttp.ClientRequest;
}

interface PendingSealedWebhook {
  readonly lane: TunnelLane;
  readonly safePath: string;
  readonly originalMethod: string;
  readonly chunks: Array<Uint8Array>;
  bufferedBytes: number;
}

interface ActiveHttpResponse {
  readonly lane: TunnelLane;
  readonly res: NodeHttp.IncomingMessage;
}

interface HttpBackpressureTimer {
  readonly lane: TunnelLane;
  readonly timer: ReturnType<typeof setInterval>;
}

interface ActiveLocalWs {
  readonly lane: TunnelLane;
  readonly ws: NodeWS.WebSocket;
  readonly isE2ee: boolean;
  opened: boolean;
  textBatch: Array<Uint8Array>;
  textBatchBytes: number;
  textBatchTimer: ReturnType<typeof setTimeout> | null;
}

interface HttpResponseBuffer {
  readonly lane: TunnelLane;
  readonly compressible: boolean;
  chunks: Array<Uint8Array>;
  bufferedBytes: number;
  flushTimer: ReturnType<typeof setTimeout> | null;
}

function buildConnectWsUrl(
  relayUrl: string,
  pathname: "/api/v1/stream" | "/api/tunnel/connect" = "/api/v1/stream",
): string {
  const url = new URL(relayUrl);
  url.protocol = url.protocol === "http:" ? "ws:" : "wss:";
  url.pathname = pathname;
  url.search = "";
  url.hash = "";
  return url.toString();
}

function isNullBodyStatus(status: number): boolean {
  return status === 101 || status === 204 || status === 205 || status === 304;
}

function collectRawHeaders(rawHeaders: ReadonlyArray<string>): Array<TunnelHeaderEntry> {
  const out: Array<TunnelHeaderEntry> = [];
  for (let i = 0; i + 1 < rawHeaders.length; i += 2) {
    const name = rawHeaders[i]?.toLowerCase() ?? "";
    const value = rawHeaders[i + 1] ?? "";
    if (!name || HOP_BY_HOP_RESPONSE_HEADERS.has(name)) {
      continue;
    }
    out.push([name, value]);
  }
  return out;
}

function toNodeHttpHeaders(
  entries: ReadonlyArray<TunnelHeaderEntry>,
  publicHost: string,
): Record<string, string | Array<string>> {
  const headers: Record<string, string | Array<string>> = {};
  for (const [rawName, value] of entries) {
    const name = rawName.toLowerCase();
    if (HOP_BY_HOP_REQUEST_HEADERS.has(name) || name === "host") {
      continue;
    }
    const existing = headers[name];
    if (existing === undefined) {
      headers[name] = value;
    } else if (Array.isArray(existing)) {
      existing.push(value);
    } else {
      headers[name] = [existing, value];
    }
  }
  headers.host = publicHost;
  headers["x-forwarded-proto"] = "https";
  headers["x-forwarded-host"] = publicHost;
  return headers;
}

function toLocalWsHeaders(
  entries: ReadonlyArray<TunnelHeaderEntry>,
  publicHost: string,
): Record<string, string> {
  const headers: Record<string, string> = {};
  for (const [rawName, value] of entries) {
    const name = rawName.toLowerCase();
    if (WS_DISALLOWED_CUSTOM_HEADERS.has(name)) {
      continue;
    }
    headers[name] = headers[name] ? `${headers[name]}, ${value}` : value;
  }
  headers["x-forwarded-proto"] = "https";
  headers["x-forwarded-host"] = publicHost;
  return headers;
}

function toUint8ArraySync(data: unknown): Uint8Array | null {
  if (Array.isArray(data)) {
    const buffers: Array<Buffer> = [];
    for (const part of data) {
      if (Buffer.isBuffer(part)) {
        buffers.push(part);
      } else if (part instanceof Uint8Array) {
        buffers.push(Buffer.from(part.buffer, part.byteOffset, part.byteLength));
      } else if (part instanceof ArrayBuffer) {
        buffers.push(Buffer.from(part));
      }
    }
    return buffers.length > 0 ? Buffer.concat(buffers) : new Uint8Array(0);
  }
  if (data instanceof Uint8Array) {
    return data;
  }
  if (data instanceof ArrayBuffer) {
    return new Uint8Array(data);
  }
  if (ArrayBuffer.isView(data)) {
    return new Uint8Array(data.buffer, data.byteOffset, data.byteLength);
  }
  return null;
}

function rawWsDataToText(data: unknown): string {
  if (typeof data === "string") {
    return data;
  }
  const bytes = toUint8ArraySync(data);
  return bytes ? textDecoder.decode(bytes) : "";
}

function headerToString(value: string | ReadonlyArray<string> | undefined): string | undefined {
  if (value === undefined) {
    return undefined;
  }
  return typeof value === "string" ? value : value.join(", ");
}

function concatUint8Arrays(chunks: ReadonlyArray<Uint8Array>, totalBytes: number): Uint8Array {
  if (chunks.length === 1) {
    return chunks[0]!;
  }
  const out = new Uint8Array(totalBytes);
  let offset = 0;
  for (const chunk of chunks) {
    out.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return out;
}

function maybeCompressPayload(
  payload: Uint8Array,
  compressible: boolean,
): { readonly bytes: Uint8Array; readonly compressed: boolean } {
  if (!compressible || payload.byteLength < COMPRESS_MIN_BYTES) {
    return { bytes: payload, compressed: false };
  }
  try {
    const deflated = NodeZlib.deflateRawSync(payload, { level: 3 });
    if (deflated.byteLength < payload.byteLength * COMPRESS_MAX_RATIO) {
      return { bytes: deflated, compressed: true };
    }
  } catch {
    // Fall back to uncompressed payload if deflate fails unexpectedly.
  }
  return { bytes: payload, compressed: false };
}

const STRICT_E2EE_ALLOWED_HTTP_PREFIXES = [
  "/.well-known/t3/environment",
  "/api/e2ee/",
  "/api/tunnel/e2ee/",
  "/api/tunnel/p2p/",
  "/healthz",
] as const;

const STRICT_E2EE_FORBIDDEN_WS_QUERY_PARAMS = new Set([
  "token",
  "ticket",
  "wsticket",
  "dpop",
  "authorization",
  "access_token",
]);

const STRICT_E2EE_FORBIDDEN_WS_HEADERS = new Set(["authorization", "dpop"]);

function validateStrictE2eeWsUpgrade(
  safePath: string,
  headers: ReadonlyArray<TunnelHeaderEntry>,
): string | null {
  let parsed: URL;
  try {
    parsed = new URL(safePath, "http://127.0.0.1");
  } catch {
    return "e2ee_required: invalid WebSocket path under strict E2EE mode";
  }
  if (parsed.pathname !== "/ws") {
    return "e2ee_required: non-E2EE WebSocket path blocked under strict E2EE mode";
  }
  const e2eeValues = parsed.searchParams.getAll(SOCKET_E2EE_QUERY_PARAM);
  if (e2eeValues.length === 0 || e2eeValues.some((value) => value !== "1")) {
    return "e2ee_required: WebSocket upgrade must set e2ee=1 under strict E2EE mode";
  }
  for (const [key] of parsed.searchParams.entries()) {
    if (STRICT_E2EE_FORBIDDEN_WS_QUERY_PARAMS.has(key.toLowerCase())) {
      return "e2ee_required: plaintext credential query parameters are forbidden under strict E2EE mode";
    }
  }
  for (const [rawName] of headers) {
    if (STRICT_E2EE_FORBIDDEN_WS_HEADERS.has(rawName.toLowerCase())) {
      return "e2ee_required: plaintext authorization headers are forbidden on WebSocket upgrades under strict E2EE mode";
    }
  }
  return null;
}

function isE2eeWsPath(safePath: string): boolean {
  try {
    const parsed = new URL(safePath, "http://127.0.0.1");
    if (parsed.pathname !== "/ws") {
      return false;
    }
    const e2eeValues = parsed.searchParams.getAll(SOCKET_E2EE_QUERY_PARAM);
    return e2eeValues.length > 0 && e2eeValues.every((value) => value === "1");
  } catch {
    return false;
  }
}

function isPathAllowedUnderStrictE2ee(safePath: string, allowPlaintextWebhooks: boolean): boolean {
  const pathname = (safePath.split("?")[0] ?? safePath).toLowerCase();
  if (allowPlaintextWebhooks && (pathname === "/api/hooks" || pathname.startsWith("/api/hooks/"))) {
    return true;
  }
  return STRICT_E2EE_ALLOWED_HTTP_PREFIXES.some((prefix) => pathname.startsWith(prefix));
}

function parseP2pPunchSignal(raw: string): BackchatP2pPunchSignal | null {
  try {
    const parsed = JSON.parse(raw) as Record<string, unknown>;
    if (
      parsed.t !== "p2p_punch" ||
      typeof parsed.sessionId !== "string" ||
      !Array.isArray(parsed.candidates)
    ) {
      return null;
    }
    return {
      sessionId: parsed.sessionId,
      candidates: parsed.candidates,
      ...(typeof parsed.clientCertSha256 === "string"
        ? { clientCertSha256: parsed.clientCertSha256 }
        : {}),
    };
  } catch {
    return null;
  }
}

export class BackchatTunnelClient {
  private readonly relayWsUrl: string;
  private readonly legacyRelayWsUrl: string;
  private readonly instanceId: string;
  private readonly identityPubKeyBase64Url: string | null;
  private readonly webhookEncPubKeyBase64Url: string | null;
  private useLegacyConnectPath = false;
  private hasEverConnected = false;
  private readonly publicHost: string;
  private readonly localHost: "127.0.0.1" | "::1";
  private readonly options: BackchatTunnelClientOptions;
  private readonly heartbeatIntervalMs: number;
  private readonly pongTimeoutMs: number;
  private readonly maxMissedPongs: number;
  private readonly watchdogIntervalMs: number;
  private readonly initialReconnectDelayMs: number;
  private readonly wsBatchFlushMs: number;
  private readonly configuredLanes: ReadonlyArray<TunnelLane>;
  private readonly lanes = new Map<TunnelLane, LaneState>();

  private stopped = false;
  private revoked = false;
  private connected = false;
  private reconnectCount = 0;
  private bytesIn = 0;
  private bytesOut = 0;
  private rawBytesIn = 0;
  private rawBytesOut = 0;
  private lastConnectedAt: number | null = null;
  private lastPongAt: number | null = null;
  private lastSecurityAlert: BackchatTunnelSecurityAlert | null = null;
  private lastWatchdogTick = Date.now();
  private watchdogTimer: ReturnType<typeof setInterval> | null = null;

  private readonly activeHttp = new Map<number, ActiveHttpRequest>();
  private readonly pendingSealedWebhooks = new Map<number, PendingSealedWebhook>();
  private readonly activeHttpResponses = new Map<number, ActiveHttpResponse>();
  private readonly httpResponseBuffers = new Map<number, HttpResponseBuffer>();
  private readonly httpBackpressureTimers = new Map<number, HttpBackpressureTimer>();
  private readonly cancelledHttpIds = new Set<number>();
  private readonly activeWs = new Map<number, ActiveLocalWs>();

  constructor(options: BackchatTunnelClientOptions) {
    this.options = options;
    this.instanceId = options.instanceId?.trim() || NodeCrypto.randomUUID();
    this.identityPubKeyBase64Url =
      options.identityPublicKeyBase64Url?.trim() ||
      (options.identityPrivateKey
        ? encodeBase64Url(deriveEd25519PublicKey(options.identityPrivateKey))
        : null);
    this.webhookEncPubKeyBase64Url =
      options.webhookEncPublicKeyBase64Url?.trim() ||
      (options.identityPrivateKey
        ? deriveWebhookEncryptionPublicKey(options.identityPrivateKey).publicKeyBase64Url
        : null);
    this.relayWsUrl = buildConnectWsUrl(options.relayUrl, "/api/v1/stream");
    this.legacyRelayWsUrl = buildConnectWsUrl(options.relayUrl, "/api/tunnel/connect");
    this.publicHost = new URL(options.publicUrl).host.toLowerCase();
    this.localHost = options.localHost ?? "127.0.0.1";
    this.heartbeatIntervalMs = options.heartbeatIntervalMs ?? HEARTBEAT_INTERVAL_MS;
    this.pongTimeoutMs = options.pongTimeoutMs ?? PONG_TIMEOUT_MS;
    this.maxMissedPongs = Math.max(1, options.maxMissedPongs ?? DEFAULT_MAX_MISSED_PONGS);
    this.watchdogIntervalMs = options.watchdogIntervalMs ?? WATCHDOG_INTERVAL_MS;
    this.initialReconnectDelayMs = options.initialReconnectDelayMs ?? INITIAL_RECONNECT_DELAY_MS;
    this.wsBatchFlushMs = options.wsBatchFlushMs ?? WS_BATCH_FLUSH_MS;
    this.configuredLanes = options.dualLane === false ? ["interactive"] : TUNNEL_LANES;
    for (const lane of this.configuredLanes) {
      this.lanes.set(lane, {
        lane,
        ws: null,
        connected: false,
        hasConnectedOnce: false,
        reconnectDelayMs: this.initialReconnectDelayMs,
        reconnectTimer: null,
        heartbeatTimer: null,
        pongTimeoutTimer: null,
        heartbeatCount: 0,
        missedPongs: 0,
        pendingPingSentAt: null,
        pongDeadlineAt: null,
        lastPongAt: null,
        rttMs: null,
      });
    }
  }

  isConnected(): boolean {
    return this.connected;
  }

  private getPreferredRttMs(): number | null {
    const interactiveRtt = this.lanes.get("interactive")?.rttMs ?? null;
    if (interactiveRtt !== null) {
      return interactiveRtt;
    }
    const bulkRtt = this.lanes.get("bulk")?.rttMs ?? null;
    if (bulkRtt !== null) {
      return bulkRtt;
    }
    return null;
  }

  getMetrics(): BackchatTunnelMetrics {
    const savedBytes = Math.max(
      0,
      this.rawBytesIn + this.rawBytesOut - (this.bytesIn + this.bytesOut),
    );
    const activeLanes: Array<TunnelLane> = [];
    for (const lane of this.configuredLanes) {
      if (this.lanes.get(lane)?.connected) {
        activeLanes.push(lane);
      }
    }
    return {
      connected: this.connected,
      activeLanes,
      rttMs: this.getPreferredRttMs(),
      reconnectCount: this.reconnectCount,
      bytesIn: this.bytesIn,
      bytesOut: this.bytesOut,
      rawBytesIn: this.rawBytesIn,
      rawBytesOut: this.rawBytesOut,
      savedBytes,
      lastConnectedAt: this.lastConnectedAt,
      lastPongAt: this.lastPongAt,
      lastSecurityAlert: this.lastSecurityAlert,
    };
  }

  start(): void {
    this.stopped = false;
    this.revoked = false;
    this.startWatchdog();
    for (const laneState of this.lanes.values()) {
      laneState.reconnectDelayMs = this.initialReconnectDelayMs;
      this.connectLane(laneState);
    }
  }

  stop(): void {
    this.stopped = true;
    this.clearAllTimers();
    this.cleanupAllActiveStreams();
    for (const laneState of this.lanes.values()) {
      laneState.connected = false;
      const ws = laneState.ws;
      laneState.ws = null;
      if (ws) {
        try {
          ws.close(1000, "Server shutting down");
        } catch {}
      }
    }
    this.setConnected(false);
  }

  private setConnected(next: boolean): void {
    if (this.connected === next) {
      return;
    }
    this.connected = next;
    try {
      this.options.onConnectionChange?.(next);
    } catch {}
  }

  private updateAggregateConnected(): void {
    let anyConnected = false;
    for (const laneState of this.lanes.values()) {
      if (laneState.connected) {
        anyConnected = true;
        break;
      }
    }
    this.setConnected(anyConnected);
  }

  private clearLaneTimers(laneState: LaneState): void {
    if (laneState.reconnectTimer !== null) {
      clearTimeout(laneState.reconnectTimer);
      laneState.reconnectTimer = null;
    }
    if (laneState.heartbeatTimer !== null) {
      clearInterval(laneState.heartbeatTimer);
      laneState.heartbeatTimer = null;
    }
    if (laneState.pongTimeoutTimer !== null) {
      clearTimeout(laneState.pongTimeoutTimer);
      laneState.pongTimeoutTimer = null;
    }
    laneState.pendingPingSentAt = null;
    laneState.pongDeadlineAt = null;
    laneState.missedPongs = 0;
  }

  private clearAllTimers(): void {
    for (const laneState of this.lanes.values()) {
      this.clearLaneTimers(laneState);
    }
    if (this.watchdogTimer !== null) {
      clearInterval(this.watchdogTimer);
      this.watchdogTimer = null;
    }
  }

  private startWatchdog(): void {
    if (this.watchdogTimer !== null) {
      return;
    }
    this.lastWatchdogTick = Date.now();
    this.watchdogTimer = setInterval(() => {
      const now = Date.now();
      const elapsed = now - this.lastWatchdogTick;
      this.lastWatchdogTick = now;
      if (elapsed <= WATCHDOG_JUMP_THRESHOLD_MS) {
        return;
      }
      this.options.logger?.info("Backchat tunnel detected system wake-up; probing connections", {
        elapsedMs: elapsed,
      });
      for (const laneState of this.lanes.values()) {
        if (laneState.ws && laneState.ws.readyState === UndiciWebSocket.OPEN) {
          this.sendPing(laneState, true, WAKE_PROBE_TIMEOUT_MS);
        } else if (!this.stopped && !this.revoked) {
          laneState.reconnectDelayMs = this.initialReconnectDelayMs;
          if (laneState.reconnectTimer !== null) {
            clearTimeout(laneState.reconnectTimer);
            laneState.reconnectTimer = null;
          }
          this.connectLane(laneState);
        }
      }
    }, this.watchdogIntervalMs);
  }

  private sendPing(laneState: LaneState, withTimestamp: boolean, timeoutMs: number): void {
    const ws = laneState.ws;
    if (!ws || ws.readyState !== UndiciWebSocket.OPEN) {
      return;
    }
    const now = Date.now();
    const nextDeadline = now + timeoutMs;
    if (laneState.pendingPingSentAt === null) {
      laneState.pendingPingSentAt = now;
    }
    if (withTimestamp) {
      const measuredRtt = laneState.rttMs ?? this.getPreferredRttMs();
      this.sendControl(laneState.lane, {
        t: "ping",
        ts: now,
        ...(measuredRtt !== null ? { rttMs: measuredRtt } : {}),
      });
    } else {
      this.sendControl(laneState.lane, { t: "ping" });
    }

    if (laneState.pongDeadlineAt === null || nextDeadline < laneState.pongDeadlineAt) {
      laneState.pongDeadlineAt = nextDeadline;
      if (laneState.pongTimeoutTimer !== null) {
        clearTimeout(laneState.pongTimeoutTimer);
      }
      const waitMs = Math.max(0, nextDeadline - now);
      laneState.pongTimeoutTimer = setTimeout(() => {
        laneState.pongTimeoutTimer = null;
        laneState.pongDeadlineAt = null;
        if (laneState.pendingPingSentAt === null || laneState.ws !== ws) {
          return;
        }
        laneState.missedPongs += 1;
        if (laneState.missedPongs < this.maxMissedPongs) {
          laneState.pendingPingSentAt = null;
          this.sendPing(laneState, true, Math.min(timeoutMs, 5_000));
          return;
        }
        this.handleZombieSocket(laneState, ws, "Pong timeout");
      }, waitMs);
    }
  }

  private handleZombieSocket(laneState: LaneState, ws: UndiciWebSocket, reason: string): void {
    if (laneState.ws !== ws) {
      return;
    }
    laneState.ws = null;
    laneState.connected = false;
    this.clearLaneTimers(laneState);
    this.updateAggregateConnected();
    this.cleanupLaneStreams(laneState.lane);
    this.options.logger?.warn("Backchat tunnel dead socket detected; forcing reconnect", {
      slug: this.options.slug,
      lane: laneState.lane,
      reason,
    });
    try {
      ws.close(1000, reason);
    } catch {}
    if (!this.stopped && !this.revoked) {
      this.scheduleReconnect(laneState);
    }
  }

  private handleRevocation(sourceLane: TunnelLane, reason: string): void {
    this.revoked = true;
    this.clearAllTimers();
    this.cleanupAllActiveStreams();
    for (const laneState of this.lanes.values()) {
      laneState.connected = false;
      const ws = laneState.ws;
      laneState.ws = null;
      if (ws) {
        try {
          ws.close(1000, "Tunnel revoked");
        } catch {}
      }
    }
    this.setConnected(false);
    this.options.logger?.warn("Backchat tunnel revoked by relay; not reconnecting", {
      slug: this.options.slug,
      lane: sourceLane,
      reason,
    });
  }

  private clearBackpressureTimer(id: number): void {
    const entry = this.httpBackpressureTimers.get(id);
    if (entry !== undefined) {
      clearInterval(entry.timer);
      this.httpBackpressureTimers.delete(id);
    }
  }

  private clearHttpResponseBuffer(id: number): void {
    const buf = this.httpResponseBuffers.get(id);
    if (buf) {
      if (buf.flushTimer !== null) {
        clearTimeout(buf.flushTimer);
        buf.flushTimer = null;
      }
      buf.chunks = [];
      buf.bufferedBytes = 0;
      this.httpResponseBuffers.delete(id);
    }
  }

  private flushHttpResponseBuffer(id: number, drainAll: boolean): void {
    const buf = this.httpResponseBuffers.get(id);
    if (!buf || buf.bufferedBytes === 0) {
      if (buf && drainAll && buf.flushTimer !== null) {
        clearTimeout(buf.flushTimer);
        buf.flushTimer = null;
      }
      return;
    }

    if (drainAll) {
      if (buf.flushTimer !== null) {
        clearTimeout(buf.flushTimer);
        buf.flushTimer = null;
      }
      const combined = concatUint8Arrays(buf.chunks, buf.bufferedBytes);
      buf.chunks = [];
      buf.bufferedBytes = 0;
      for (let offset = 0; offset < combined.byteLength; offset += TUNNEL_CHUNK_BYTES) {
        const slice = combined.subarray(
          offset,
          Math.min(offset + TUNNEL_CHUNK_BYTES, combined.byteLength),
        );
        const { bytes, compressed } = maybeCompressPayload(slice, buf.compressible);
        this.sendBinary(buf.lane, FRAME_HTTP_RES_BODY, id, bytes, compressed, slice.byteLength);
      }
      return;
    }

    if (buf.bufferedBytes < TUNNEL_CHUNK_BYTES) {
      return;
    }

    const combined = concatUint8Arrays(buf.chunks, buf.bufferedBytes);
    buf.chunks = [];
    buf.bufferedBytes = 0;

    let offset = 0;
    while (offset + TUNNEL_CHUNK_BYTES <= combined.byteLength) {
      const slice = combined.subarray(offset, offset + TUNNEL_CHUNK_BYTES);
      const { bytes, compressed } = maybeCompressPayload(slice, buf.compressible);
      this.sendBinary(buf.lane, FRAME_HTTP_RES_BODY, id, bytes, compressed, slice.byteLength);
      offset += TUNNEL_CHUNK_BYTES;
    }

    if (offset < combined.byteLength) {
      const remainder = combined.subarray(offset);
      buf.chunks = [remainder];
      buf.bufferedBytes = remainder.byteLength;
    } else if (buf.flushTimer !== null) {
      clearTimeout(buf.flushTimer);
      buf.flushTimer = null;
    }
  }

  private clearWsTextBatch(entry: ActiveLocalWs): void {
    if (entry.textBatchTimer !== null) {
      clearTimeout(entry.textBatchTimer);
      entry.textBatchTimer = null;
    }
    entry.textBatch = [];
    entry.textBatchBytes = 0;
  }

  private flushWsTextBatch(streamId: number, entry: ActiveLocalWs): void {
    if (entry.textBatchTimer !== null) {
      clearTimeout(entry.textBatchTimer);
      entry.textBatchTimer = null;
    }
    if (entry.textBatch.length === 0) {
      return;
    }
    const messages = entry.textBatch;
    entry.textBatch = [];
    entry.textBatchBytes = 0;

    if (messages.length === 1) {
      const single = messages[0]!;
      const { bytes, compressed } = maybeCompressPayload(single, true);
      this.sendBinary(entry.lane, FRAME_WS_TXT, streamId, bytes, compressed, single.byteLength);
      return;
    }

    const packed = encodeWsTextBatch(messages);
    const { bytes, compressed } = maybeCompressPayload(packed, true);
    this.sendBinary(entry.lane, FRAME_WS_TXT_BATCH, streamId, bytes, compressed, packed.byteLength);
  }

  private enqueueWsText(streamId: number, entry: ActiveLocalWs, text: string): void {
    const encoded = textEncoder.encode(text);
    entry.textBatch.push(encoded);
    entry.textBatchBytes += encoded.byteLength;

    if (
      this.wsBatchFlushMs <= 0 ||
      entry.textBatchBytes >= WS_BATCH_MAX_BYTES ||
      entry.textBatch.length >= WS_BATCH_MAX_MESSAGES
    ) {
      this.flushWsTextBatch(streamId, entry);
      return;
    }

    if (entry.textBatchTimer === null) {
      entry.textBatchTimer = setTimeout(() => {
        entry.textBatchTimer = null;
        if (this.activeWs.get(streamId) === entry) {
          this.flushWsTextBatch(streamId, entry);
        }
      }, this.wsBatchFlushMs);
    }
  }

  private cancelHttpStream(id: number): void {
    this.cancelledHttpIds.add(id);
    this.clearHttpResponseBuffer(id);
    this.clearBackpressureTimer(id);
    const activeRes = this.activeHttpResponses.get(id);
    if (activeRes) {
      this.activeHttpResponses.delete(id);
      try {
        activeRes.res.destroy();
      } catch {}
    }
    this.pendingSealedWebhooks.delete(id);
    const activeReq = this.activeHttp.get(id);
    if (activeReq) {
      this.activeHttp.delete(id);
      try {
        activeReq.req.destroy();
      } catch {}
    }
  }

  private scheduleBackpressureResume(
    id: number,
    lane: TunnelLane,
    localRes: NodeHttp.IncomingMessage,
  ): void {
    if (this.httpBackpressureTimers.has(id)) {
      return;
    }
    const timer = setInterval(() => {
      const ws = this.lanes.get(lane)?.ws ?? null;
      if (
        localRes.destroyed ||
        this.cancelledHttpIds.has(id) ||
        this.activeHttpResponses.get(id)?.res !== localRes
      ) {
        this.clearBackpressureTimer(id);
        return;
      }
      if (!ws || ws.readyState !== UndiciWebSocket.OPEN) {
        this.clearBackpressureTimer(id);
        if (!localRes.destroyed) {
          localRes.resume();
        }
        return;
      }
      if (ws.bufferedAmount < BACKPRESSURE_LOW_WATER_BYTES) {
        this.clearBackpressureTimer(id);
        if (!localRes.destroyed) {
          localRes.resume();
        }
      }
    }, BACKPRESSURE_POLL_INTERVAL_MS);
    this.httpBackpressureTimers.set(id, { lane, timer });
  }

  private cleanupLaneStreams(lane: TunnelLane): void {
    for (const [id, buf] of this.httpResponseBuffers) {
      if (buf.lane !== lane) {
        continue;
      }
      if (buf.flushTimer !== null) {
        clearTimeout(buf.flushTimer);
        buf.flushTimer = null;
      }
      buf.chunks = [];
      buf.bufferedBytes = 0;
      this.httpResponseBuffers.delete(id);
    }
    for (const [id, entry] of this.httpBackpressureTimers) {
      if (entry.lane !== lane) {
        continue;
      }
      clearInterval(entry.timer);
      this.httpBackpressureTimers.delete(id);
    }
    for (const [id, entry] of this.activeHttpResponses) {
      if (entry.lane !== lane) {
        continue;
      }
      this.activeHttpResponses.delete(id);
      this.cancelledHttpIds.delete(id);
      try {
        entry.res.destroy();
      } catch {}
    }
    for (const [id, entry] of this.pendingSealedWebhooks) {
      if (entry.lane !== lane) {
        continue;
      }
      this.pendingSealedWebhooks.delete(id);
      this.cancelledHttpIds.delete(id);
    }
    for (const [id, entry] of this.activeHttp) {
      if (entry.lane !== lane) {
        continue;
      }
      this.activeHttp.delete(id);
      this.cancelledHttpIds.delete(id);
      try {
        entry.req.destroy();
      } catch {}
    }
    for (const [id, entry] of this.activeWs) {
      if (entry.lane !== lane) {
        continue;
      }
      this.activeWs.delete(id);
      this.clearWsTextBatch(entry);
      try {
        if (entry.opened) {
          entry.ws.close(1000, "Tunnel reconnecting");
        } else {
          entry.ws.terminate();
        }
      } catch {}
    }
  }

  private cleanupAllActiveStreams(): void {
    for (const lane of this.configuredLanes) {
      this.cleanupLaneStreams(lane);
    }
    this.cancelledHttpIds.clear();
  }

  private sendControl(lane: TunnelLane, message: TunnelControlMessage): void {
    const ws = this.lanes.get(lane)?.ws ?? null;
    if (!ws || ws.readyState !== UndiciWebSocket.OPEN) {
      return;
    }
    try {
      const encoded = JSON.stringify(message);
      ws.send(encoded);
      const byteLen = Buffer.byteLength(encoded, "utf8");
      this.bytesOut += byteLen;
      this.rawBytesOut += byteLen;
    } catch {}
  }

  private sendBinary(
    lane: TunnelLane,
    frameType: number,
    streamId: number,
    payload: Uint8Array,
    compressed = false,
    rawPayloadBytes = payload.byteLength,
  ): void {
    const ws = this.lanes.get(lane)?.ws ?? null;
    if (!ws || ws.readyState !== UndiciWebSocket.OPEN) {
      return;
    }
    try {
      const frame = encodeBinaryFrame(frameType, streamId, payload, compressed);
      ws.send(frame);
      this.bytesOut += frame.byteLength;
      this.rawBytesOut += 5 + rawPayloadBytes;
    } catch {}
  }

  private scheduleReconnect(laneState: LaneState): void {
    if (this.stopped || this.revoked || laneState.reconnectTimer !== null) {
      return;
    }
    const baseDelay = laneState.reconnectDelayMs;
    laneState.reconnectDelayMs = Math.min(MAX_RECONNECT_DELAY_MS, baseDelay * 2);
    const jitterFactor = 0.75 + Math.random() * 0.5;
    const delay = Math.max(25, Math.round(baseDelay * jitterFactor));
    laneState.reconnectTimer = setTimeout(() => {
      laneState.reconnectTimer = null;
      this.connectLane(laneState);
    }, delay);
  }

  private connectLane(laneState: LaneState): void {
    if (this.stopped || this.revoked) {
      return;
    }
    this.clearLaneTimers(laneState);
    if (laneState.ws) {
      const prev = laneState.ws;
      laneState.ws = null;
      laneState.connected = false;
      try {
        prev.close(1000, "Reconnecting");
      } catch {}
    }

    const connectUrl = this.useLegacyConnectPath ? this.legacyRelayWsUrl : this.relayWsUrl;
    const connectPathname = new URL(connectUrl).pathname;
    const headers: Record<string, string> = {
      authorization: `Bearer ${this.options.nodeToken}`,
      "x-backchat-slug": this.options.slug,
      "x-backchat-environment-id": this.options.environmentId,
      "x-backchat-caps": CLIENT_TUNNEL_CAPABILITIES,
      "x-backchat-lane": laneState.lane,
      "x-backchat-instance-id": this.instanceId,
    };
    if (this.options.identityPrivateKey) {
      if (this.identityPubKeyBase64Url) {
        headers["x-backchat-identity-pubkey"] = this.identityPubKeyBase64Url;
      }
      if (this.webhookEncPubKeyBase64Url) {
        headers["x-backchat-webhook-enc-pubkey"] = this.webhookEncPubKeyBase64Url;
      }
      Object.assign(
        headers,
        signBackchatNodePopHeaders({
          identityPrivateKey32: this.options.identityPrivateKey,
          method: "GET",
          path: connectPathname,
          slug: this.options.slug,
          environmentId: this.options.environmentId,
          instanceId: this.instanceId,
        }),
      );
    }
    const rttHint = laneState.rttMs ?? this.getPreferredRttMs();
    if (rttHint !== null) {
      headers["x-backchat-rtt-ms"] = String(rttHint);
    }

    const ws = new UndiciWebSocket(connectUrl, {
      headers,
    });
    ws.binaryType = "arraybuffer";
    laneState.ws = ws;

    ws.addEventListener("open", () => {
      if (laneState.ws !== ws) {
        return;
      }
      this.hasEverConnected = true;
      if (laneState.hasConnectedOnce) {
        this.reconnectCount += 1;
      }
      laneState.hasConnectedOnce = true;
      laneState.connected = true;
      this.lastConnectedAt = Date.now();
      laneState.reconnectDelayMs = this.initialReconnectDelayMs;
      laneState.heartbeatCount = 0;
      laneState.pendingPingSentAt = null;
      laneState.pongDeadlineAt = null;
      this.updateAggregateConnected();
      this.options.logger?.info("Backchat tunnel lane connected", {
        publicUrl: this.options.publicUrl,
        slug: this.options.slug,
        lane: laneState.lane,
      });

      this.sendPing(laneState, true, this.pongTimeoutMs);
      laneState.heartbeatTimer = setInterval(() => {
        laneState.heartbeatCount += 1;
        const includeTimestamp = laneState.heartbeatCount % 3 === 0;
        this.sendPing(laneState, includeTimestamp, this.pongTimeoutMs);
      }, this.heartbeatIntervalMs);
    });

    ws.addEventListener("message", (event) => {
      if (laneState.ws !== ws) {
        return;
      }
      this.handleRelayMessage(laneState, event.data);
    });

    ws.addEventListener("close", (event) => {
      if (laneState.ws !== ws) {
        return;
      }
      laneState.ws = null;
      laneState.connected = false;
      this.clearLaneTimers(laneState);

      if (event.code === REVOKED_CLOSE_CODE) {
        this.handleRevocation(laneState.lane, event.reason);
        return;
      }

      if (event.code === REPLACED_CLOSE_CODE) {
        const alert: BackchatTunnelSecurityAlert = {
          code: "session_replaced",
          message:
            event.reason ||
            "Tunnel session was replaced by another connection; check for duplicate processes or leaked credentials.",
          at: Date.now(),
        };
        this.recordSecurityAlert(alert);
        laneState.reconnectDelayMs = Math.max(
          laneState.reconnectDelayMs,
          REPLACED_MIN_RECONNECT_DELAY_MS,
        );
      }

      this.updateAggregateConnected();
      this.cleanupLaneStreams(laneState.lane);

      if (!this.stopped && !this.revoked) {
        // Fall back to the legacy path if an older relay rejects /api/v1/stream before ever connecting.
        if (!this.hasEverConnected && !this.useLegacyConnectPath) {
          this.useLegacyConnectPath = true;
        }
        this.options.logger?.warn("Backchat tunnel lane disconnected; scheduling reconnect", {
          lane: laneState.lane,
          code: event.code,
          reason: event.reason,
        });
        this.scheduleReconnect(laneState);
      }
    });

    ws.addEventListener("error", () => {
      if (laneState.ws !== ws) {
        return;
      }
      this.options.logger?.warn("Backchat tunnel lane socket error", {
        relayUrl: this.options.relayUrl,
        lane: laneState.lane,
      });
    });
  }

  private handleRelayMessage(laneState: LaneState, raw: unknown): void {
    const lane = laneState.lane;
    // Any inbound traffic proves the relay socket is alive; clear grace timeout so heavy asset
    // transfers do not trigger spurious pong-timeout disconnects.
    if (laneState.missedPongs > 0 || laneState.pongTimeoutTimer !== null) {
      laneState.missedPongs = 0;
      if (laneState.pongTimeoutTimer !== null) {
        clearTimeout(laneState.pongTimeoutTimer);
        laneState.pongTimeoutTimer = null;
      }
      laneState.pendingPingSentAt = null;
      laneState.pongDeadlineAt = null;
    }
    if (typeof raw !== "string") {
      const bytes = toUint8ArraySync(raw);
      if (!bytes) {
        return;
      }
      this.bytesIn += bytes.byteLength;
      const frame = decodeBinaryFrame(bytes);
      if (!frame) {
        this.rawBytesIn += bytes.byteLength;
        return;
      }
      let payload = frame.payload;
      if (frame.compressed) {
        try {
          payload = NodeZlib.inflateRawSync(frame.payload);
        } catch {
          this.rawBytesIn += bytes.byteLength;
          this.options.logger?.warn("Backchat tunnel failed to inflate compressed frame", {
            lane,
            frameType: frame.frameType,
            streamId: frame.streamId,
          });
          return;
        }
        this.rawBytesIn += 5 + payload.byteLength;
      } else {
        this.rawBytesIn += bytes.byteLength;
      }

      if (frame.frameType === FRAME_HTTP_REQ_BODY) {
        const pendingSealed = this.pendingSealedWebhooks.get(frame.streamId);
        if (pendingSealed) {
          pendingSealed.bufferedBytes += payload.byteLength;
          if (pendingSealed.bufferedBytes > MAX_SEALED_WEBHOOK_ENVELOPE_BYTES) {
            this.pendingSealedWebhooks.delete(frame.streamId);
            this.sendControl(lane, {
              t: "http_err",
              id: frame.streamId,
              status: 413,
              message: "Sealed webhook envelope exceeds maximum size",
            });
            return;
          }
          pendingSealed.chunks.push(payload);
          return;
        }
        const active = this.activeHttp.get(frame.streamId);
        if (active && !active.req.destroyed) {
          active.req.write(payload);
        }
        return;
      }
      if (frame.frameType === FRAME_WS_BIN) {
        const entry = this.activeWs.get(frame.streamId);
        if (entry && entry.ws.readyState === NodeWS.WebSocket.OPEN) {
          try {
            entry.ws.send(payload, { binary: true });
          } catch {}
        }
        return;
      }
      if (frame.frameType === FRAME_WS_TXT) {
        const entry = this.activeWs.get(frame.streamId);
        if (entry && entry.ws.readyState === NodeWS.WebSocket.OPEN) {
          try {
            entry.ws.send(textDecoder.decode(payload));
          } catch {}
        }
        return;
      }
      if (frame.frameType === FRAME_WS_TXT_BATCH) {
        const entry = this.activeWs.get(frame.streamId);
        if (entry && entry.ws.readyState === NodeWS.WebSocket.OPEN) {
          const messages = decodeWsTextBatch(payload);
          if (!messages) {
            return;
          }
          for (const msgBytes of messages) {
            if (entry.ws.readyState !== NodeWS.WebSocket.OPEN) {
              break;
            }
            try {
              entry.ws.send(textDecoder.decode(msgBytes));
            } catch {}
          }
        }
      }
      return;
    }

    const byteLen = Buffer.byteLength(raw, "utf8");
    this.bytesIn += byteLen;
    this.rawBytesIn += byteLen;
    const message = parseControlMessage(raw);
    if (!message) {
      const punch = parseP2pPunchSignal(raw);
      if (punch) {
        try {
          this.options.onP2pPunch?.(punch);
        } catch {}
      }
      return;
    }

    switch (message.t) {
      case "ping": {
        this.sendControl(
          lane,
          message.ts !== undefined ? { t: "pong", ts: message.ts } : { t: "pong" },
        );
        return;
      }
      case "pong": {
        laneState.pendingPingSentAt = null;
        laneState.pongDeadlineAt = null;
        if (laneState.pongTimeoutTimer !== null) {
          clearTimeout(laneState.pongTimeoutTimer);
          laneState.pongTimeoutTimer = null;
        }
        const now = Date.now();
        laneState.lastPongAt = now;
        this.lastPongAt = now;
        if (typeof message.ts === "number" && Number.isFinite(message.ts)) {
          laneState.rttMs = Math.max(0, Math.round(now - message.ts));
        }
        return;
      }
      case "security_alert": {
        this.recordSecurityAlert({
          code: message.code,
          message: message.message,
          at: message.at,
        });
        return;
      }
      case "node_security": {
        try {
          this.options.onNodeSecurity?.({
            popBound: message.popBound,
            webhookSealed: message.webhookSealed,
          });
        } catch {}
        return;
      }
      case "http_req": {
        this.handleHttpReq(lane, message);
        return;
      }
      case "http_req_end": {
        const pendingSealed = this.pendingSealedWebhooks.get(message.id);
        if (pendingSealed) {
          this.pendingSealedWebhooks.delete(message.id);
          this.finishSealedWebhookRequest(message.id, pendingSealed);
          return;
        }
        const active = this.activeHttp.get(message.id);
        if (active && !active.req.destroyed) {
          active.req.end();
        }
        return;
      }
      case "http_res_cancel": {
        this.cancelHttpStream(message.id);
        return;
      }
      case "http_err": {
        this.cancelHttpStream(message.id);
        return;
      }
      case "ws_open": {
        this.handleWsOpen(lane, message);
        return;
      }
      case "ws_txt": {
        const entry = this.activeWs.get(message.id);
        if (entry && entry.ws.readyState === NodeWS.WebSocket.OPEN) {
          try {
            entry.ws.send(message.data);
          } catch {}
        }
        return;
      }
      case "ws_close": {
        const entry = this.activeWs.get(message.id);
        if (!entry) {
          return;
        }
        this.activeWs.delete(message.id);
        this.clearWsTextBatch(entry);
        try {
          if (entry.opened) {
            entry.ws.close(
              sanitizeWebSocketCloseCode(message.code),
              (message.reason ?? "").slice(0, 120),
            );
          } else {
            entry.ws.terminate();
          }
        } catch {}
        return;
      }
      default:
        return;
    }
  }

  private recordSecurityAlert(alert: BackchatTunnelSecurityAlert): void {
    this.lastSecurityAlert = alert;
    this.options.logger?.warn("Backchat tunnel security alert", {
      slug: this.options.slug,
      code: alert.code,
      message: alert.message,
      at: alert.at,
    });
    try {
      this.options.onSecurityAlert?.(alert);
    } catch {}
  }

  private finishSealedWebhookRequest(id: number, pending: PendingSealedWebhook): void {
    if (!this.options.identityPrivateKey) {
      this.sendControl(pending.lane, {
        t: "http_err",
        id,
        status: 403,
        message: "sealed_webhook_identity_unavailable",
      });
      return;
    }
    const rawEnvelope = concatUint8Arrays(pending.chunks, pending.bufferedBytes);
    const envelopeJson = textDecoder.decode(rawEnvelope);
    const unsealed = unsealWebhookEnvelope({
      identityPrivateKey32: this.options.identityPrivateKey,
      slug: this.options.slug,
      method: pending.originalMethod,
      path: pending.safePath,
      envelopeJson,
    });
    if (!unsealed) {
      this.options.logger?.warn("Failed to decrypt sealed offline webhook envelope", {
        slug: this.options.slug,
        path: pending.safePath,
      });
      this.sendControl(pending.lane, {
        t: "http_err",
        id,
        status: 403,
        message: "sealed_webhook_decrypt_failed",
      });
      return;
    }
    this.dispatchLocalHttpRequest(
      pending.lane,
      {
        t: "http_req",
        id,
        method: pending.originalMethod,
        path: pending.safePath,
        headers: unsealed.headers,
        hasBody: false,
      },
      pending.safePath,
      unsealed.bodyBytes,
    );
  }

  private handleHttpReq(
    lane: TunnelLane,
    message: Extract<TunnelControlMessage, { readonly t: "http_req" }>,
  ): void {
    const safePath = sanitizeLocalRequestPath(message.path);
    if (!safePath) {
      this.sendControl(lane, {
        t: "http_err",
        id: message.id,
        status: 400,
        message: "Invalid request path",
      });
      return;
    }
    if (
      this.options.strictE2eeOnly &&
      !isPathAllowedUnderStrictE2ee(safePath, this.options.allowPlaintextWebhooks === true)
    ) {
      this.sendControl(lane, {
        t: "http_err",
        id: message.id,
        status: 403,
        message: "e2ee_required: plaintext HTTP API blocked under strict E2EE mode",
      });
      return;
    }

    let isSealedWebhook = false;
    let sealedMethod: string | null = null;
    for (const [rawName, value] of message.headers) {
      const lower = rawName.toLowerCase();
      if (lower === SEALED_WEBHOOK_HEADER && value.trim() === "1") {
        isSealedWebhook = true;
      } else if (lower === SEALED_WEBHOOK_METHOD_HEADER && value.trim().length > 0) {
        sealedMethod = value.trim().toUpperCase();
      }
    }

    if (isSealedWebhook) {
      const pending: PendingSealedWebhook = {
        lane,
        safePath,
        originalMethod: sealedMethod ?? message.method.toUpperCase(),
        chunks: [],
        bufferedBytes: 0,
      };
      this.cancelledHttpIds.delete(message.id);
      if (!message.hasBody) {
        this.finishSealedWebhookRequest(message.id, pending);
        return;
      }
      this.pendingSealedWebhooks.set(message.id, pending);
      return;
    }

    this.dispatchLocalHttpRequest(lane, message, safePath);
  }

  private dispatchLocalHttpRequest(
    lane: TunnelLane,
    message: Extract<TunnelControlMessage, { readonly t: "http_req" }>,
    safePath: string,
    bufferedBody?: Uint8Array,
  ): void {
    this.cancelledHttpIds.delete(message.id);
    const method = message.method.toUpperCase();
    const headers = toNodeHttpHeaders(message.headers, this.publicHost);
    if (bufferedBody !== undefined) {
      delete headers["content-length"];
      if (bufferedBody.byteLength > 0 && method !== "GET" && method !== "HEAD") {
        headers["content-length"] = String(bufferedBody.byteLength);
      }
    }

    // Hardcoded loopback-only target prevents any SSRF outside this server's local listener.
    const localReq = NodeHttp.request(
      {
        host: this.localHost,
        port: this.options.localPort,
        method,
        path: safePath,
        headers,
      },
      (localRes) => {
        if (
          this.cancelledHttpIds.has(message.id) ||
          this.activeHttp.get(message.id)?.req !== localReq
        ) {
          this.cancelledHttpIds.delete(message.id);
          localRes.destroy();
          return;
        }

        const status = localRes.statusCode ?? 502;
        const responseHeaders = collectRawHeaders(localRes.rawHeaders);
        const hasBody = method !== "HEAD" && !isNullBodyStatus(status);
        this.sendControl(lane, {
          t: "http_res",
          id: message.id,
          status,
          headers: responseHeaders,
          hasBody,
        });

        if (!hasBody) {
          localRes.resume();
          if (this.activeHttp.get(message.id)?.req === localReq) {
            this.activeHttp.delete(message.id);
          }
          return;
        }

        this.activeHttpResponses.set(message.id, { lane, res: localRes });
        const compressible = isCompressibleContentType(
          headerToString(localRes.headers["content-type"]),
          headerToString(localRes.headers["content-encoding"]),
        );
        const responseBuffer: HttpResponseBuffer = {
          lane,
          compressible,
          chunks: [],
          bufferedBytes: 0,
          flushTimer: null,
        };
        this.httpResponseBuffers.set(message.id, responseBuffer);

        localRes.on("data", (chunk: Buffer | Uint8Array) => {
          if (
            this.cancelledHttpIds.has(message.id) ||
            this.activeHttpResponses.get(message.id)?.res !== localRes
          ) {
            return;
          }
          const bytes = chunk instanceof Uint8Array ? chunk : new Uint8Array(chunk);
          if (bytes.byteLength === 0) {
            return;
          }
          responseBuffer.chunks.push(bytes);
          responseBuffer.bufferedBytes += bytes.byteLength;

          if (responseBuffer.bufferedBytes >= TUNNEL_CHUNK_BYTES) {
            this.flushHttpResponseBuffer(message.id, false);
          }
          if (responseBuffer.bufferedBytes > 0 && responseBuffer.flushTimer === null) {
            responseBuffer.flushTimer = setTimeout(() => {
              responseBuffer.flushTimer = null;
              if (
                !this.cancelledHttpIds.has(message.id) &&
                this.activeHttpResponses.get(message.id)?.res === localRes
              ) {
                this.flushHttpResponseBuffer(message.id, true);
              }
            }, HTTP_RES_COALESCE_MS);
          }

          const ws = this.lanes.get(lane)?.ws ?? null;
          if (
            ws &&
            ws.readyState === UndiciWebSocket.OPEN &&
            ws.bufferedAmount > BACKPRESSURE_HIGH_WATER_BYTES &&
            !localRes.isPaused()
          ) {
            localRes.pause();
            this.scheduleBackpressureResume(message.id, lane, localRes);
          }
        });
        localRes.on("end", () => {
          if (this.activeHttpResponses.get(message.id)?.res !== localRes) {
            return;
          }
          if (!this.cancelledHttpIds.has(message.id)) {
            this.flushHttpResponseBuffer(message.id, true);
          }
          this.clearHttpResponseBuffer(message.id);
          this.clearBackpressureTimer(message.id);
          this.activeHttpResponses.delete(message.id);
          if (this.activeHttp.get(message.id)?.req === localReq) {
            this.activeHttp.delete(message.id);
          }
          if (this.cancelledHttpIds.delete(message.id)) {
            return;
          }
          this.sendControl(lane, { t: "http_res_end", id: message.id });
        });
        localRes.on("close", () => {
          if (this.activeHttpResponses.get(message.id)?.res !== localRes) {
            return;
          }
          this.clearHttpResponseBuffer(message.id);
          this.clearBackpressureTimer(message.id);
          this.activeHttpResponses.delete(message.id);
        });
        localRes.on("error", (error) => {
          if (this.activeHttpResponses.get(message.id)?.res !== localRes) {
            return;
          }
          if (!this.cancelledHttpIds.has(message.id)) {
            this.flushHttpResponseBuffer(message.id, true);
          }
          this.clearHttpResponseBuffer(message.id);
          this.clearBackpressureTimer(message.id);
          this.activeHttpResponses.delete(message.id);
          if (this.activeHttp.get(message.id)?.req === localReq) {
            this.activeHttp.delete(message.id);
          }
          if (this.cancelledHttpIds.delete(message.id)) {
            return;
          }
          this.sendControl(lane, {
            t: "http_err",
            id: message.id,
            status: 502,
            message: error.message || "Local response stream failed",
          });
        });
      },
    );

    localReq.on("error", (error) => {
      if (this.activeHttp.get(message.id)?.req !== localReq) {
        this.cancelledHttpIds.delete(message.id);
        return;
      }
      this.clearHttpResponseBuffer(message.id);
      this.clearBackpressureTimer(message.id);
      this.activeHttpResponses.delete(message.id);
      this.activeHttp.delete(message.id);
      if (this.cancelledHttpIds.delete(message.id)) {
        return;
      }
      this.sendControl(lane, {
        t: "http_err",
        id: message.id,
        status: 502,
        message: error.message || "Local upstream request failed",
      });
    });

    this.activeHttp.set(message.id, { lane, req: localReq });
    if (bufferedBody !== undefined) {
      if (bufferedBody.byteLength > 0 && method !== "GET" && method !== "HEAD") {
        localReq.end(bufferedBody);
      } else {
        localReq.end();
      }
    } else if (!message.hasBody) {
      localReq.end();
    }
  }

  private handleWsOpen(
    lane: TunnelLane,
    message: Extract<TunnelControlMessage, { readonly t: "ws_open" }>,
  ): void {
    const safePath = sanitizeLocalRequestPath(message.path);
    if (!safePath) {
      this.sendControl(lane, {
        t: "ws_reject",
        id: message.id,
        status: 400,
        message: "Invalid WebSocket path",
      });
      return;
    }
    if (this.options.strictE2eeOnly) {
      const violation = validateStrictE2eeWsUpgrade(safePath, message.headers);
      if (violation !== null) {
        this.sendControl(lane, {
          t: "ws_reject",
          id: message.id,
          status: 403,
          message: violation,
        });
        return;
      }
    }

    const headers = toLocalWsHeaders(message.headers, this.publicHost);
    const localHost = this.localHost;
    const localPort = this.options.localPort;

    // Bind NodeWS strictly to loopback while preserving public Host for DPoP and Origin checks,
    // and capture non-101 HTTP rejection status + headers (e.g. x-t3-tunnel-port-refused).
    const wsOptions = {
      headers,
      followRedirects: false,
      createConnection: () => NodeNet.connect({ host: localHost, port: localPort }),
    };
    const localWs =
      message.protocols && message.protocols.length > 0
        ? new NodeWS.WebSocket(
            `ws://${this.publicHost}${safePath}`,
            [...message.protocols],
            wsOptions,
          )
        : new NodeWS.WebSocket(`ws://${this.publicHost}${safePath}`, wsOptions);

    const entry: ActiveLocalWs = {
      lane,
      ws: localWs,
      isE2ee: isE2eeWsPath(safePath),
      opened: false,
      textBatch: [],
      textBatchBytes: 0,
      textBatchTimer: null,
    };
    this.activeWs.set(message.id, entry);

    localWs.on("open", () => {
      if (this.activeWs.get(message.id) !== entry) {
        return;
      }
      entry.opened = true;
      this.sendControl(lane, {
        t: "ws_opened",
        id: message.id,
        ...(localWs.protocol ? { protocol: localWs.protocol } : {}),
      });
    });

    localWs.on("unexpected-response", (_req, res) => {
      if (this.activeWs.get(message.id) !== entry) {
        res.resume();
        try {
          localWs.terminate();
        } catch {}
        return;
      }
      this.activeWs.delete(message.id);
      this.clearWsTextBatch(entry);

      const status =
        res.statusCode && res.statusCode >= 200 && res.statusCode <= 599 && res.statusCode !== 101
          ? res.statusCode
          : 502;
      const responseHeaders = collectRawHeaders(res.rawHeaders);
      const chunks: Array<Buffer> = [];
      let totalBytes = 0;
      const MAX_REJECT_BODY_BYTES = 8 * 1024;
      let sent = false;
      const finish = () => {
        if (sent) {
          return;
        }
        sent = true;
        const bodyText =
          chunks.length > 0 ? Buffer.concat(chunks, totalBytes).toString("utf8") : undefined;
        this.sendControl(lane, {
          t: "ws_reject",
          id: message.id,
          status,
          ...(bodyText ? { message: bodyText } : {}),
          ...(responseHeaders.length > 0 ? { headers: responseHeaders } : {}),
        });
        try {
          localWs.terminate();
        } catch {}
      };
      res.on("data", (chunk: Buffer | string) => {
        const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
        if (totalBytes < MAX_REJECT_BODY_BYTES) {
          const remaining = MAX_REJECT_BODY_BYTES - totalBytes;
          const slice = buf.byteLength > remaining ? buf.subarray(0, remaining) : buf;
          chunks.push(slice);
          totalBytes += slice.byteLength;
        }
      });
      res.on("end", finish);
      res.on("close", finish);
      res.on("error", finish);
    });

    localWs.on("message", (data, isBinary) => {
      if (this.activeWs.get(message.id) !== entry) {
        return;
      }
      if (!isBinary) {
        this.enqueueWsText(message.id, entry, rawWsDataToText(data));
        return;
      }
      const bytes = toUint8ArraySync(data);
      if (bytes) {
        this.flushWsTextBatch(message.id, entry);
        // E2EE binary frames are already ChaCha20-Poly1305 ciphertext; skip futile deflate CPU work.
        const { bytes: outBytes, compressed } = maybeCompressPayload(bytes, !entry.isE2ee);
        this.sendBinary(lane, FRAME_WS_BIN, message.id, outBytes, compressed, bytes.byteLength);
      }
    });

    localWs.on("close", (code, reasonBuf) => {
      const existed = this.activeWs.get(message.id) === entry;
      if (existed) {
        this.activeWs.delete(message.id);
      }
      if (existed && entry.opened) {
        this.flushWsTextBatch(message.id, entry);
      } else {
        this.clearWsTextBatch(entry);
      }
      if (!existed) {
        return;
      }
      const reason = Buffer.isBuffer(reasonBuf)
        ? reasonBuf.toString("utf8")
        : String(reasonBuf ?? "");
      if (!entry.opened) {
        this.sendControl(lane, {
          t: "ws_reject",
          id: message.id,
          status: 403,
          message: reason || "WebSocket upgrade closed",
        });
        return;
      }
      this.sendControl(lane, {
        t: "ws_close",
        id: message.id,
        code: sanitizeWebSocketCloseCode(code),
        reason,
      });
    });

    localWs.on("error", () => {
      if (!entry.opened && this.activeWs.get(message.id) === entry) {
        this.activeWs.delete(message.id);
        this.clearWsTextBatch(entry);
        this.sendControl(lane, {
          t: "ws_reject",
          id: message.id,
          status: 502,
          message: "Local WebSocket connection failed",
        });
      }
    });
  }
}
