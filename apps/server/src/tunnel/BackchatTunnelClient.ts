// @effect-diagnostics nodeBuiltinImport:off globalTimers:off globalDate:off globalRandom:off - Outbound WebSocket tunnel client manages Node sockets, jittered backoff, and reconnect timers directly.
import * as NodeHttp from "node:http";
import * as NodeNet from "node:net";
import * as NodeZlib from "node:zlib";
import { Client as UndiciClient, WebSocket as UndiciWebSocket } from "undici";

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
  TUNNEL_CHUNK_BYTES,
  type TunnelControlMessage,
  type TunnelHeaderEntry,
} from "./BackchatTunnelProtocol.ts";

const HEARTBEAT_INTERVAL_MS = 20_000;
const PONG_TIMEOUT_MS = 10_000;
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

export interface BackchatTunnelMetrics {
  readonly connected: boolean;
  readonly rttMs: number | null;
  readonly reconnectCount: number;
  readonly bytesIn: number;
  readonly bytesOut: number;
  readonly rawBytesIn: number;
  readonly rawBytesOut: number;
  readonly savedBytes: number;
  readonly lastConnectedAt: number | null;
  readonly lastPongAt: number | null;
}

export interface BackchatTunnelClientOptions {
  readonly relayUrl: string;
  readonly slug: string;
  readonly publicUrl: string;
  readonly nodeToken: string;
  readonly environmentId: string;
  readonly localPort: number;
  readonly localHost?: "127.0.0.1" | "::1";
  readonly onConnectionChange?: (connected: boolean) => void;
  readonly logger?: BackchatTunnelLogger;
  readonly heartbeatIntervalMs?: number;
  readonly pongTimeoutMs?: number;
  readonly watchdogIntervalMs?: number;
  readonly initialReconnectDelayMs?: number;
  readonly wsBatchFlushMs?: number;
}

interface ActiveLocalWs {
  readonly ws: UndiciWebSocket;
  readonly dispatcher: UndiciClient;
  opened: boolean;
  textBatch: Array<Uint8Array>;
  textBatchBytes: number;
  textBatchTimer: ReturnType<typeof setTimeout> | null;
}

interface HttpResponseBuffer {
  readonly compressible: boolean;
  chunks: Array<Uint8Array>;
  bufferedBytes: number;
  flushTimer: ReturnType<typeof setTimeout> | null;
}

function buildConnectWsUrl(relayUrl: string): string {
  const url = new URL(relayUrl);
  url.protocol = url.protocol === "http:" ? "ws:" : "wss:";
  url.pathname = "/api/tunnel/connect";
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

export class BackchatTunnelClient {
  private readonly relayWsUrl: string;
  private readonly publicHost: string;
  private readonly localHost: "127.0.0.1" | "::1";
  private readonly options: BackchatTunnelClientOptions;
  private readonly heartbeatIntervalMs: number;
  private readonly pongTimeoutMs: number;
  private readonly watchdogIntervalMs: number;
  private readonly initialReconnectDelayMs: number;
  private readonly wsBatchFlushMs: number;

  private relayWs: UndiciWebSocket | null = null;
  private stopped = false;
  private revoked = false;
  private connected = false;
  private hasConnectedOnce = false;
  private reconnectCount = 0;
  private bytesIn = 0;
  private bytesOut = 0;
  private rawBytesIn = 0;
  private rawBytesOut = 0;
  private lastConnectedAt: number | null = null;
  private lastPongAt: number | null = null;
  private rttMs: number | null = null;
  private pendingPingAt: number | null = null;
  private pongDeadlineAt: number | null = null;
  private heartbeatCount = 0;
  private lastWatchdogTick = Date.now();

  private reconnectDelayMs: number;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private heartbeatTimer: ReturnType<typeof setInterval> | null = null;
  private pongTimeoutTimer: ReturnType<typeof setTimeout> | null = null;
  private watchdogTimer: ReturnType<typeof setInterval> | null = null;

  private readonly activeHttp = new Map<number, NodeHttp.ClientRequest>();
  private readonly activeHttpResponses = new Map<number, NodeHttp.IncomingMessage>();
  private readonly httpResponseBuffers = new Map<number, HttpResponseBuffer>();
  private readonly httpBackpressureTimers = new Map<number, ReturnType<typeof setInterval>>();
  private readonly cancelledHttpIds = new Set<number>();
  private readonly activeWs = new Map<number, ActiveLocalWs>();

  constructor(options: BackchatTunnelClientOptions) {
    this.options = options;
    this.relayWsUrl = buildConnectWsUrl(options.relayUrl);
    this.publicHost = new URL(options.publicUrl).host.toLowerCase();
    this.localHost = options.localHost ?? "127.0.0.1";
    this.heartbeatIntervalMs = options.heartbeatIntervalMs ?? HEARTBEAT_INTERVAL_MS;
    this.pongTimeoutMs = options.pongTimeoutMs ?? PONG_TIMEOUT_MS;
    this.watchdogIntervalMs = options.watchdogIntervalMs ?? WATCHDOG_INTERVAL_MS;
    this.initialReconnectDelayMs = options.initialReconnectDelayMs ?? INITIAL_RECONNECT_DELAY_MS;
    this.wsBatchFlushMs = options.wsBatchFlushMs ?? WS_BATCH_FLUSH_MS;
    this.reconnectDelayMs = this.initialReconnectDelayMs;
  }

  isConnected(): boolean {
    return this.connected;
  }

  getMetrics(): BackchatTunnelMetrics {
    const savedBytes = Math.max(
      0,
      this.rawBytesIn + this.rawBytesOut - (this.bytesIn + this.bytesOut),
    );
    return {
      connected: this.connected,
      rttMs: this.rttMs,
      reconnectCount: this.reconnectCount,
      bytesIn: this.bytesIn,
      bytesOut: this.bytesOut,
      rawBytesIn: this.rawBytesIn,
      rawBytesOut: this.rawBytesOut,
      savedBytes,
      lastConnectedAt: this.lastConnectedAt,
      lastPongAt: this.lastPongAt,
    };
  }

  start(): void {
    this.stopped = false;
    this.revoked = false;
    this.startWatchdog();
    this.connect();
  }

  stop(): void {
    this.stopped = true;
    this.clearAllTimers();
    this.setConnected(false);
    this.cleanupActiveStreams();
    const ws = this.relayWs;
    this.relayWs = null;
    if (ws) {
      try {
        ws.close(1000, "Server shutting down");
      } catch {}
    }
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

  private clearConnectionTimers(): void {
    if (this.reconnectTimer !== null) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    if (this.heartbeatTimer !== null) {
      clearInterval(this.heartbeatTimer);
      this.heartbeatTimer = null;
    }
    if (this.pongTimeoutTimer !== null) {
      clearTimeout(this.pongTimeoutTimer);
      this.pongTimeoutTimer = null;
    }
    this.pendingPingAt = null;
    this.pongDeadlineAt = null;
  }

  private clearAllTimers(): void {
    this.clearConnectionTimers();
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
      this.options.logger?.info("Backchat tunnel detected system wake-up; probing connection", {
        elapsedMs: elapsed,
      });
      if (this.relayWs && this.relayWs.readyState === UndiciWebSocket.OPEN) {
        this.sendPing(true, WAKE_PROBE_TIMEOUT_MS);
      } else if (!this.stopped && !this.revoked) {
        this.reconnectDelayMs = this.initialReconnectDelayMs;
        if (this.reconnectTimer !== null) {
          clearTimeout(this.reconnectTimer);
          this.reconnectTimer = null;
        }
        this.connect();
      }
    }, this.watchdogIntervalMs);
  }

  private sendPing(withTimestamp: boolean, timeoutMs: number): void {
    const ws = this.relayWs;
    if (!ws || ws.readyState !== UndiciWebSocket.OPEN) {
      return;
    }
    const now = Date.now();
    const nextDeadline = now + timeoutMs;
    if (this.pendingPingAt === null) {
      this.pendingPingAt = now;
    }
    if (withTimestamp) {
      this.sendControl({ t: "ping", ts: now });
    } else {
      this.sendControl({ t: "ping" });
    }

    if (this.pongDeadlineAt === null || nextDeadline < this.pongDeadlineAt) {
      this.pongDeadlineAt = nextDeadline;
      if (this.pongTimeoutTimer !== null) {
        clearTimeout(this.pongTimeoutTimer);
      }
      const waitMs = Math.max(0, nextDeadline - now);
      this.pongTimeoutTimer = setTimeout(() => {
        this.pongTimeoutTimer = null;
        this.pongDeadlineAt = null;
        if (this.pendingPingAt === null || this.relayWs !== ws) {
          return;
        }
        this.handleZombieSocket(ws, "Pong timeout");
      }, waitMs);
    }
  }

  private handleZombieSocket(ws: UndiciWebSocket, reason: string): void {
    if (this.relayWs !== ws) {
      return;
    }
    this.relayWs = null;
    this.clearConnectionTimers();
    this.setConnected(false);
    this.cleanupActiveStreams();
    this.options.logger?.warn("Backchat tunnel dead socket detected; forcing reconnect", {
      slug: this.options.slug,
      reason,
    });
    try {
      ws.close(1001, reason);
    } catch {}
    if (!this.stopped && !this.revoked) {
      this.scheduleReconnect();
    }
  }

  private clearBackpressureTimer(id: number): void {
    const timer = this.httpBackpressureTimers.get(id);
    if (timer !== undefined) {
      clearInterval(timer);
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
        this.sendBinary(FRAME_HTTP_RES_BODY, id, bytes, compressed, slice.byteLength);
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
      this.sendBinary(FRAME_HTTP_RES_BODY, id, bytes, compressed, slice.byteLength);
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
      this.sendBinary(FRAME_WS_TXT, streamId, bytes, compressed, single.byteLength);
      return;
    }

    const packed = encodeWsTextBatch(messages);
    const { bytes, compressed } = maybeCompressPayload(packed, true);
    this.sendBinary(FRAME_WS_TXT_BATCH, streamId, bytes, compressed, packed.byteLength);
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
        this.flushWsTextBatch(streamId, entry);
      }, this.wsBatchFlushMs);
    }
  }

  private cancelHttpStream(id: number): void {
    this.cancelledHttpIds.add(id);
    this.clearHttpResponseBuffer(id);
    this.clearBackpressureTimer(id);
    const res = this.activeHttpResponses.get(id);
    if (res) {
      this.activeHttpResponses.delete(id);
      try {
        res.destroy();
      } catch {}
    }
    const req = this.activeHttp.get(id);
    if (req) {
      this.activeHttp.delete(id);
      try {
        req.destroy();
      } catch {}
    }
  }

  private scheduleBackpressureResume(id: number, localRes: NodeHttp.IncomingMessage): void {
    if (this.httpBackpressureTimers.has(id)) {
      return;
    }
    const timer = setInterval(() => {
      const ws = this.relayWs;
      if (
        localRes.destroyed ||
        this.cancelledHttpIds.has(id) ||
        !this.activeHttpResponses.has(id)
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
    this.httpBackpressureTimers.set(id, timer);
  }

  private cleanupActiveStreams(): void {
    for (const [id, buf] of this.httpResponseBuffers) {
      if (buf.flushTimer !== null) {
        clearTimeout(buf.flushTimer);
        buf.flushTimer = null;
      }
      buf.chunks = [];
      buf.bufferedBytes = 0;
      this.httpResponseBuffers.delete(id);
    }
    for (const [id, timer] of this.httpBackpressureTimers) {
      clearInterval(timer);
      this.httpBackpressureTimers.delete(id);
    }
    for (const [id, res] of this.activeHttpResponses) {
      try {
        res.destroy();
      } catch {}
      this.activeHttpResponses.delete(id);
    }
    for (const [id, req] of this.activeHttp) {
      try {
        req.destroy();
      } catch {}
      this.activeHttp.delete(id);
    }
    this.cancelledHttpIds.clear();
    for (const [id, entry] of this.activeWs) {
      this.clearWsTextBatch(entry);
      try {
        entry.ws.close(1001, "Tunnel reconnecting");
      } catch {}
      void entry.dispatcher.close().catch(() => undefined);
      this.activeWs.delete(id);
    }
  }

  private sendControl(message: TunnelControlMessage): void {
    const ws = this.relayWs;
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
    frameType: number,
    streamId: number,
    payload: Uint8Array,
    compressed = false,
    rawPayloadBytes = payload.byteLength,
  ): void {
    const ws = this.relayWs;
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

  private scheduleReconnect(): void {
    if (this.stopped || this.revoked || this.reconnectTimer !== null) {
      return;
    }
    const baseDelay = this.reconnectDelayMs;
    this.reconnectDelayMs = Math.min(MAX_RECONNECT_DELAY_MS, baseDelay * 2);
    const jitterFactor = 0.75 + Math.random() * 0.5;
    const delay = Math.max(25, Math.round(baseDelay * jitterFactor));
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      this.connect();
    }, delay);
  }

  private connect(): void {
    if (this.stopped || this.revoked) {
      return;
    }
    this.clearConnectionTimers();

    const headers: Record<string, string> = {
      authorization: `Bearer ${this.options.nodeToken}`,
      "x-backchat-slug": this.options.slug,
      "x-backchat-environment-id": this.options.environmentId,
      "x-backchat-caps": CLIENT_TUNNEL_CAPABILITIES,
    };
    if (this.rttMs !== null) {
      headers["x-backchat-rtt-ms"] = String(this.rttMs);
    }

    const ws = new UndiciWebSocket(this.relayWsUrl, {
      headers,
    });
    ws.binaryType = "arraybuffer";
    this.relayWs = ws;

    ws.addEventListener("open", () => {
      if (this.relayWs !== ws) {
        return;
      }
      if (this.hasConnectedOnce) {
        this.reconnectCount += 1;
      }
      this.hasConnectedOnce = true;
      this.lastConnectedAt = Date.now();
      this.reconnectDelayMs = this.initialReconnectDelayMs;
      this.heartbeatCount = 0;
      this.pendingPingAt = null;
      this.setConnected(true);
      this.options.logger?.info("Backchat tunnel connected", {
        publicUrl: this.options.publicUrl,
        slug: this.options.slug,
      });

      this.sendPing(true, this.pongTimeoutMs);
      this.heartbeatTimer = setInterval(() => {
        this.heartbeatCount += 1;
        const includeTimestamp = this.heartbeatCount % 3 === 0;
        this.sendPing(includeTimestamp, this.pongTimeoutMs);
      }, this.heartbeatIntervalMs);
    });

    ws.addEventListener("message", (event) => {
      if (this.relayWs !== ws) {
        return;
      }
      this.handleRelayMessage(event.data);
    });

    ws.addEventListener("close", (event) => {
      if (this.relayWs !== ws) {
        return;
      }
      this.relayWs = null;
      this.clearConnectionTimers();
      this.setConnected(false);
      this.cleanupActiveStreams();

      if (event.code === REVOKED_CLOSE_CODE) {
        this.revoked = true;
        this.clearAllTimers();
        this.options.logger?.warn("Backchat tunnel revoked by relay; not reconnecting", {
          slug: this.options.slug,
          reason: event.reason,
        });
        return;
      }

      if (!this.stopped) {
        this.options.logger?.warn("Backchat tunnel disconnected; scheduling reconnect", {
          code: event.code,
          reason: event.reason,
        });
        this.scheduleReconnect();
      }
    });

    ws.addEventListener("error", () => {
      if (this.relayWs !== ws) {
        return;
      }
      this.options.logger?.warn("Backchat tunnel socket error", {
        relayUrl: this.options.relayUrl,
      });
    });
  }

  private handleRelayMessage(raw: unknown): void {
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
        const req = this.activeHttp.get(frame.streamId);
        if (req && !req.destroyed) {
          req.write(payload);
        }
        return;
      }
      if (frame.frameType === FRAME_WS_BIN) {
        const entry = this.activeWs.get(frame.streamId);
        if (entry && entry.ws.readyState === UndiciWebSocket.OPEN) {
          try {
            entry.ws.send(payload);
          } catch {}
        }
        return;
      }
      if (frame.frameType === FRAME_WS_TXT) {
        const entry = this.activeWs.get(frame.streamId);
        if (entry && entry.ws.readyState === UndiciWebSocket.OPEN) {
          try {
            entry.ws.send(textDecoder.decode(payload));
          } catch {}
        }
        return;
      }
      if (frame.frameType === FRAME_WS_TXT_BATCH) {
        const entry = this.activeWs.get(frame.streamId);
        if (entry && entry.ws.readyState === UndiciWebSocket.OPEN) {
          const messages = decodeWsTextBatch(payload);
          if (!messages) {
            return;
          }
          for (const msgBytes of messages) {
            if (entry.ws.readyState !== UndiciWebSocket.OPEN) {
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
      return;
    }

    switch (message.t) {
      case "ping": {
        this.sendControl(message.ts !== undefined ? { t: "pong", ts: message.ts } : { t: "pong" });
        return;
      }
      case "pong": {
        this.pendingPingAt = null;
        this.pongDeadlineAt = null;
        if (this.pongTimeoutTimer !== null) {
          clearTimeout(this.pongTimeoutTimer);
          this.pongTimeoutTimer = null;
        }
        const now = Date.now();
        this.lastPongAt = now;
        if (typeof message.ts === "number" && Number.isFinite(message.ts)) {
          this.rttMs = Math.max(0, Math.round(now - message.ts));
        }
        return;
      }
      case "http_req": {
        this.handleHttpReq(message);
        return;
      }
      case "http_req_end": {
        const req = this.activeHttp.get(message.id);
        if (req && !req.destroyed) {
          req.end();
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
        this.handleWsOpen(message);
        return;
      }
      case "ws_txt": {
        const entry = this.activeWs.get(message.id);
        if (entry && entry.ws.readyState === UndiciWebSocket.OPEN) {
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
          entry.ws.close(
            sanitizeWebSocketCloseCode(message.code),
            (message.reason ?? "").slice(0, 120),
          );
        } catch {}
        void entry.dispatcher.close().catch(() => undefined);
        return;
      }
      default:
        return;
    }
  }

  private handleHttpReq(message: Extract<TunnelControlMessage, { readonly t: "http_req" }>): void {
    const safePath = sanitizeLocalRequestPath(message.path);
    if (!safePath) {
      this.sendControl({
        t: "http_err",
        id: message.id,
        status: 400,
        message: "Invalid request path",
      });
      return;
    }

    this.cancelledHttpIds.delete(message.id);
    const method = message.method.toUpperCase();
    const headers = toNodeHttpHeaders(message.headers, this.publicHost);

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
        if (this.cancelledHttpIds.has(message.id)) {
          this.cancelledHttpIds.delete(message.id);
          localRes.destroy();
          return;
        }

        const status = localRes.statusCode ?? 502;
        const responseHeaders = collectRawHeaders(localRes.rawHeaders);
        const hasBody = method !== "HEAD" && !isNullBodyStatus(status);
        this.sendControl({
          t: "http_res",
          id: message.id,
          status,
          headers: responseHeaders,
          hasBody,
        });

        if (!hasBody) {
          localRes.resume();
          this.activeHttp.delete(message.id);
          return;
        }

        this.activeHttpResponses.set(message.id, localRes);
        const compressible = isCompressibleContentType(
          headerToString(localRes.headers["content-type"]),
          headerToString(localRes.headers["content-encoding"]),
        );
        const responseBuffer: HttpResponseBuffer = {
          compressible,
          chunks: [],
          bufferedBytes: 0,
          flushTimer: null,
        };
        this.httpResponseBuffers.set(message.id, responseBuffer);

        localRes.on("data", (chunk: Buffer | Uint8Array) => {
          if (this.cancelledHttpIds.has(message.id)) {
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
              if (!this.cancelledHttpIds.has(message.id)) {
                this.flushHttpResponseBuffer(message.id, true);
              }
            }, HTTP_RES_COALESCE_MS);
          }

          const ws = this.relayWs;
          if (
            ws &&
            ws.readyState === UndiciWebSocket.OPEN &&
            ws.bufferedAmount > BACKPRESSURE_HIGH_WATER_BYTES &&
            !localRes.isPaused()
          ) {
            localRes.pause();
            this.scheduleBackpressureResume(message.id, localRes);
          }
        });
        localRes.on("end", () => {
          if (!this.cancelledHttpIds.has(message.id)) {
            this.flushHttpResponseBuffer(message.id, true);
          }
          this.clearHttpResponseBuffer(message.id);
          this.clearBackpressureTimer(message.id);
          this.activeHttpResponses.delete(message.id);
          this.activeHttp.delete(message.id);
          if (this.cancelledHttpIds.delete(message.id)) {
            return;
          }
          this.sendControl({ t: "http_res_end", id: message.id });
        });
        localRes.on("close", () => {
          this.clearHttpResponseBuffer(message.id);
          this.clearBackpressureTimer(message.id);
          this.activeHttpResponses.delete(message.id);
        });
        localRes.on("error", (error) => {
          if (!this.cancelledHttpIds.has(message.id)) {
            this.flushHttpResponseBuffer(message.id, true);
          }
          this.clearHttpResponseBuffer(message.id);
          this.clearBackpressureTimer(message.id);
          this.activeHttpResponses.delete(message.id);
          this.activeHttp.delete(message.id);
          if (this.cancelledHttpIds.delete(message.id)) {
            return;
          }
          this.sendControl({
            t: "http_err",
            id: message.id,
            status: 502,
            message: error.message || "Local response stream failed",
          });
        });
      },
    );

    localReq.on("error", (error) => {
      this.clearHttpResponseBuffer(message.id);
      this.clearBackpressureTimer(message.id);
      this.activeHttpResponses.delete(message.id);
      this.activeHttp.delete(message.id);
      if (this.cancelledHttpIds.delete(message.id)) {
        return;
      }
      this.sendControl({
        t: "http_err",
        id: message.id,
        status: 502,
        message: error.message || "Local upstream request failed",
      });
    });

    this.activeHttp.set(message.id, localReq);
    if (!message.hasBody) {
      localReq.end();
    }
  }

  private handleWsOpen(message: Extract<TunnelControlMessage, { readonly t: "ws_open" }>): void {
    const safePath = sanitizeLocalRequestPath(message.path);
    if (!safePath) {
      this.sendControl({
        t: "ws_reject",
        id: message.id,
        status: 400,
        message: "Invalid WebSocket path",
      });
      return;
    }

    const headers = toLocalWsHeaders(message.headers, this.publicHost);
    const localHost = this.localHost;
    const localPort = this.options.localPort;

    // Bind undici Client strictly to loopback while preserving public Host for DPoP and Origin checks.
    const dispatcher = new UndiciClient(`http://${this.publicHost}`, {
      connect: (_opts, cb) => {
        const socket = NodeNet.connect({ host: localHost, port: localPort }, () => {
          cb(null, socket);
        });
        socket.on("error", (err) => {
          cb(err, null);
        });
      },
    });

    const localWs = new UndiciWebSocket(`ws://${this.publicHost}${safePath}`, {
      dispatcher,
      headers,
      ...(message.protocols && message.protocols.length > 0
        ? { protocols: [...message.protocols] }
        : {}),
    });
    localWs.binaryType = "arraybuffer";

    const entry: ActiveLocalWs = {
      ws: localWs,
      dispatcher,
      opened: false,
      textBatch: [],
      textBatchBytes: 0,
      textBatchTimer: null,
    };
    this.activeWs.set(message.id, entry);

    localWs.addEventListener("open", () => {
      entry.opened = true;
      this.sendControl({
        t: "ws_opened",
        id: message.id,
        ...(localWs.protocol ? { protocol: localWs.protocol } : {}),
      });
    });

    localWs.addEventListener("message", (event) => {
      if (typeof event.data === "string") {
        this.enqueueWsText(message.id, entry, event.data);
        return;
      }
      const bytes = toUint8ArraySync(event.data);
      if (bytes) {
        this.flushWsTextBatch(message.id, entry);
        const { bytes: outBytes, compressed } = maybeCompressPayload(bytes, true);
        this.sendBinary(FRAME_WS_BIN, message.id, outBytes, compressed, bytes.byteLength);
      }
    });

    localWs.addEventListener("close", (event) => {
      const existed = this.activeWs.delete(message.id);
      if (existed && entry.opened) {
        this.flushWsTextBatch(message.id, entry);
      } else {
        this.clearWsTextBatch(entry);
      }
      void dispatcher.close().catch(() => undefined);
      if (!existed) {
        return;
      }
      if (!entry.opened) {
        this.sendControl({
          t: "ws_reject",
          id: message.id,
          status: 403,
          message: event.reason || "WebSocket upgrade closed",
        });
        return;
      }
      this.sendControl({
        t: "ws_close",
        id: message.id,
        code: sanitizeWebSocketCloseCode(event.code),
        reason: event.reason,
      });
    });

    localWs.addEventListener("error", () => {
      if (!entry.opened && this.activeWs.delete(message.id)) {
        this.clearWsTextBatch(entry);
        void dispatcher.close().catch(() => undefined);
        this.sendControl({
          t: "ws_reject",
          id: message.id,
          status: 502,
          message: "Local WebSocket connection failed",
        });
      }
    });
  }
}
