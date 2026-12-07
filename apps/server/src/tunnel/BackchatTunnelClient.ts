// @effect-diagnostics nodeBuiltinImport:off globalTimers:off globalDate:off - Outbound WebSocket tunnel client manages Node sockets and reconnect timers directly.
import * as NodeHttp from "node:http";
import * as NodeNet from "node:net";
import { Client as UndiciClient, WebSocket as UndiciWebSocket } from "undici";

import {
  decodeBinaryFrame,
  encodeBinaryFrame,
  FRAME_HTTP_REQ_BODY,
  FRAME_HTTP_RES_BODY,
  FRAME_WS_BIN,
  parseControlMessage,
  sanitizeLocalRequestPath,
  sanitizeWebSocketCloseCode,
  TUNNEL_CHUNK_BYTES,
  type TunnelControlMessage,
  type TunnelHeaderEntry,
} from "./BackchatTunnelProtocol.ts";

const HEARTBEAT_INTERVAL_MS = 25_000;
const INITIAL_RECONNECT_DELAY_MS = 1_000;
const MAX_RECONNECT_DELAY_MS = 30_000;
const REVOKED_CLOSE_CODE = 4003;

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
}

interface ActiveLocalWs {
  readonly ws: UndiciWebSocket;
  readonly dispatcher: UndiciClient;
  opened: boolean;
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

export class BackchatTunnelClient {
  private readonly relayWsUrl: string;
  private readonly publicHost: string;
  private readonly localHost: "127.0.0.1" | "::1";
  private readonly options: BackchatTunnelClientOptions;

  private relayWs: UndiciWebSocket | null = null;
  private stopped = false;
  private revoked = false;
  private connected = false;
  private reconnectDelayMs = INITIAL_RECONNECT_DELAY_MS;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private heartbeatTimer: ReturnType<typeof setInterval> | null = null;

  private readonly activeHttp = new Map<number, NodeHttp.ClientRequest>();
  private readonly activeWs = new Map<number, ActiveLocalWs>();

  constructor(options: BackchatTunnelClientOptions) {
    this.options = options;
    this.relayWsUrl = buildConnectWsUrl(options.relayUrl);
    this.publicHost = new URL(options.publicUrl).host.toLowerCase();
    this.localHost = options.localHost ?? "127.0.0.1";
  }

  isConnected(): boolean {
    return this.connected;
  }

  start(): void {
    this.stopped = false;
    this.revoked = false;
    this.connect();
  }

  stop(): void {
    this.stopped = true;
    this.clearTimers();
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

  private clearTimers(): void {
    if (this.reconnectTimer !== null) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    if (this.heartbeatTimer !== null) {
      clearInterval(this.heartbeatTimer);
      this.heartbeatTimer = null;
    }
  }

  private cleanupActiveStreams(): void {
    for (const [id, req] of this.activeHttp) {
      try {
        req.destroy();
      } catch {}
      this.activeHttp.delete(id);
    }
    for (const [id, entry] of this.activeWs) {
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
      ws.send(JSON.stringify(message));
    } catch {}
  }

  private sendBinary(frameType: number, streamId: number, payload: Uint8Array): void {
    const ws = this.relayWs;
    if (!ws || ws.readyState !== UndiciWebSocket.OPEN) {
      return;
    }
    try {
      ws.send(encodeBinaryFrame(frameType, streamId, payload));
    } catch {}
  }

  private scheduleReconnect(): void {
    if (this.stopped || this.revoked || this.reconnectTimer !== null) {
      return;
    }
    const delay = this.reconnectDelayMs;
    this.reconnectDelayMs = Math.min(MAX_RECONNECT_DELAY_MS, delay * 2);
    this.reconnectTimer = setTimeout(() => {
      this.reconnectTimer = null;
      this.connect();
    }, delay);
  }

  private connect(): void {
    if (this.stopped || this.revoked) {
      return;
    }
    this.clearTimers();

    const ws = new UndiciWebSocket(this.relayWsUrl, {
      headers: {
        authorization: `Bearer ${this.options.nodeToken}`,
        "x-backchat-slug": this.options.slug,
        "x-backchat-environment-id": this.options.environmentId,
      },
    });
    ws.binaryType = "arraybuffer";
    this.relayWs = ws;

    ws.addEventListener("open", () => {
      if (this.relayWs !== ws) {
        return;
      }
      this.reconnectDelayMs = INITIAL_RECONNECT_DELAY_MS;
      this.setConnected(true);
      this.options.logger?.info("Backchat tunnel connected", {
        publicUrl: this.options.publicUrl,
        slug: this.options.slug,
      });
      this.heartbeatTimer = setInterval(() => {
        this.sendControl({ t: "ping", ts: Date.now() });
      }, HEARTBEAT_INTERVAL_MS);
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
      this.clearTimers();
      this.setConnected(false);
      this.cleanupActiveStreams();

      if (event.code === REVOKED_CLOSE_CODE) {
        this.revoked = true;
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
      const frame = decodeBinaryFrame(bytes);
      if (!frame) {
        return;
      }
      if (frame.frameType === FRAME_HTTP_REQ_BODY) {
        const req = this.activeHttp.get(frame.streamId);
        if (req && !req.destroyed) {
          req.write(frame.payload);
        }
        return;
      }
      if (frame.frameType === FRAME_WS_BIN) {
        const entry = this.activeWs.get(frame.streamId);
        if (entry && entry.ws.readyState === UndiciWebSocket.OPEN) {
          try {
            entry.ws.send(frame.payload);
          } catch {}
        }
      }
      return;
    }

    const message = parseControlMessage(raw);
    if (!message) {
      return;
    }

    switch (message.t) {
      case "ping": {
        this.sendControl({ t: "pong", ts: message.ts });
        return;
      }
      case "pong": {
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
      case "http_err": {
        const req = this.activeHttp.get(message.id);
        if (req) {
          this.activeHttp.delete(message.id);
          req.destroy();
        }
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

        localRes.on("data", (chunk: Buffer | Uint8Array) => {
          const bytes = chunk instanceof Uint8Array ? chunk : new Uint8Array(chunk);
          for (let offset = 0; offset < bytes.byteLength; offset += TUNNEL_CHUNK_BYTES) {
            const slice = bytes.subarray(
              offset,
              Math.min(offset + TUNNEL_CHUNK_BYTES, bytes.byteLength),
            );
            this.sendBinary(FRAME_HTTP_RES_BODY, message.id, slice);
          }
        });
        localRes.on("end", () => {
          this.activeHttp.delete(message.id);
          this.sendControl({ t: "http_res_end", id: message.id });
        });
        localRes.on("error", (error) => {
          this.activeHttp.delete(message.id);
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
      this.activeHttp.delete(message.id);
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

    const entry: ActiveLocalWs = { ws: localWs, dispatcher, opened: false };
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
        this.sendControl({ t: "ws_txt", id: message.id, data: event.data });
        return;
      }
      const bytes = toUint8ArraySync(event.data);
      if (bytes) {
        this.sendBinary(FRAME_WS_BIN, message.id, bytes);
      }
    });

    localWs.addEventListener("close", (event) => {
      const existed = this.activeWs.delete(message.id);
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
