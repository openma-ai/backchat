import {
  buildWorkerResponseHeaders,
  CAP_BIN_WS_TXT,
  CAP_DEFLATE_RAW,
  COMPRESS_MAX_RATIO,
  COMPRESS_MIN_BYTES,
  decodeBinaryFrame,
  decodeWsTextBatch,
  deflateRawWeb,
  encodeBinaryFrame,
  extractForwardedRequestHeaders,
  FRAME_HTTP_REQ_BODY,
  FRAME_HTTP_RES_BODY,
  FRAME_WS_BIN,
  FRAME_WS_TXT,
  FRAME_WS_TXT_BATCH,
  inflateRawWeb,
  isCompressibleContentType,
  isNullBodyStatus,
  MAX_TUNNEL_BODY_BYTES,
  parseControlMessage,
  parseTunnelCapabilities,
  randomBase64Url,
  sanitizeWebSocketCloseCode,
  TUNNEL_CHUNK_BYTES,
  type TunnelControlMessage,
  type TunnelHeaderEntry,
} from "./protocol.ts";

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder();

const HTTP_HEADER_TIMEOUT_MS = 120_000;
const WS_OPEN_TIMEOUT_MS = 15_000;
const WS_READY_STATE_OPEN = 1;

export const HOST_RECONNECT_GRACE_MS = 2_500;
export const HOST_RECENT_DISCONNECT_WINDOW_MS = 15_000;

const MAX_HELD_WEBHOOKS = 50;
const MAX_HELD_WEBHOOK_BODY_BYTES = 256 * 1024;
const HELD_WEBHOOK_TTL_MS = 24 * 60 * 60 * 1000;
const MAX_WEBHOOK_REPLAY_ATTEMPTS = 3;

interface HostWsAttachment {
  readonly role: "host";
  readonly connectedAt: number;
  readonly colo: string | null;
  readonly caps?: ReadonlyArray<string>;
}

interface ClientWsAttachment {
  readonly role: "client";
  readonly streamId: number;
}

type TunnelWsAttachment = HostWsAttachment | ClientWsAttachment;

type HeldWebhookRow = {
  readonly id: string;
  readonly method: string;
  readonly path: string;
  readonly headers_json: string;
  readonly body_b64: string;
  readonly created_at: number;
};

type HeldWebhookMetaRow = {
  readonly id: string;
  readonly method: string;
  readonly path: string;
  readonly created_at: number;
  readonly body_b64_len: number;
};

interface PendingHttpStream {
  readonly id: number;
  readonly method: string;
  resolved: boolean;
  transportError: boolean;
  resolveResponse: (response: Response) => void;
  rejectResponse: (error: Error) => void;
  bodyController: ReadableStreamDefaultController<Uint8Array> | null;
  timeoutId: ReturnType<typeof setTimeout>;
}

interface PendingWsUpgrade {
  readonly id: number;
  resolve: (response: Response) => void;
  timeoutId: ReturnType<typeof setTimeout>;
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

function parseRequestedProtocols(headerValue: string | null): Array<string> {
  if (!headerValue) {
    return [];
  }
  return headerValue
    .split(",")
    .map((entry) => entry.trim())
    .filter((entry) => entry.length > 0);
}

function isSocketOpen(ws: WebSocket | null | undefined): ws is WebSocket {
  return ws !== null && ws !== undefined && ws.readyState === WS_READY_STATE_OPEN;
}

function writeWsAttachment(ws: WebSocket, attachment: TunnelWsAttachment): void {
  const attachable = ws as WebSocket & { serializeAttachment?: (value: unknown) => void };
  if (typeof attachable.serializeAttachment === "function") {
    try {
      attachable.serializeAttachment(attachment);
    } catch {}
  }
}

function readWsAttachment(ws: WebSocket): TunnelWsAttachment | null {
  const attachable = ws as WebSocket & { deserializeAttachment?: () => unknown };
  if (typeof attachable.deserializeAttachment !== "function") {
    return null;
  }
  try {
    const raw = attachable.deserializeAttachment();
    if (typeof raw !== "object" || raw === null || !("role" in raw)) {
      return null;
    }
    const candidate = raw as Record<string, unknown>;
    if (candidate.role === "host" && typeof candidate.connectedAt === "number") {
      const caps = Array.isArray(candidate.caps)
        ? candidate.caps.filter((entry): entry is string => typeof entry === "string")
        : [];
      return {
        role: "host",
        connectedAt: candidate.connectedAt,
        colo: typeof candidate.colo === "string" ? candidate.colo : null,
        caps,
      };
    }
    if (candidate.role === "client" && typeof candidate.streamId === "number") {
      return {
        role: "client",
        streamId: candidate.streamId,
      };
    }
    return null;
  } catch {
    return null;
  }
}

function bytesToBase64(bytes: Uint8Array): string {
  if (bytes.byteLength === 0) {
    return "";
  }
  let binary = "";
  const chunkSize = 8192;
  for (let offset = 0; offset < bytes.byteLength; offset += chunkSize) {
    const slice = bytes.subarray(offset, Math.min(offset + chunkSize, bytes.byteLength));
    binary += String.fromCharCode(...slice);
  }
  return btoa(binary);
}

function base64ToBytes(b64: string): Uint8Array {
  if (b64.length === 0) {
    return new Uint8Array(0);
  }
  const binary = atob(b64);
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    out[i] = binary.charCodeAt(i);
  }
  return out;
}

function isWebhookHoldPath(pathname: string): boolean {
  return (
    pathname === "/api/webhooks" ||
    pathname.startsWith("/api/webhooks/") ||
    pathname === "/hooks" ||
    pathname.startsWith("/hooks/")
  );
}

function parseNonNegativeNumber(raw: string | null): number | null {
  if (!raw) {
    return null;
  }
  const parsed = Number(raw.trim());
  if (!Number.isFinite(parsed) || parsed < 0) {
    return null;
  }
  return Math.round(parsed);
}

export class TunnelNodeDO {
  private readonly ctx: DurableObjectState | null;
  private readonly sql: SqlStorage | null;

  private hostSocket: WebSocket | null = null;
  private hostConnectedAt: number | null = null;
  private hostCaps = new Set<string>();
  private lastDisconnectedAt: number | null = null;
  private colo: string | null = null;
  private rttMs: number | null = null;
  private hasConnectedOnce = false;
  private reconnectCount = 0;
  private totalRequests = 0;
  private rawBytesIn = 0;
  private wireBytesIn = 0;
  private rawBytesOut = 0;
  private wireBytesOut = 0;
  private revoked = false;
  private replayingWebhooks = false;

  private nextStreamId = 1;
  private readonly pendingHttp = new Map<number, PendingHttpStream>();
  private readonly pendingWs = new Map<number, PendingWsUpgrade>();
  private readonly activeWs = new Map<number, WebSocket>();
  private readonly streamQueues = new Map<number, Promise<void>>();
  private readonly clientStreamQueues = new Map<number, Promise<void>>();
  private readonly hostConnectWaiters = new Set<(connected: boolean) => void>();
  private readonly webhookReplayAttempts = new Map<string, number>();

  constructor(ctx?: DurableObjectState, _env?: unknown) {
    this.ctx = ctx ?? null;
    this.sql = ctx?.storage?.sql ?? null;

    if (
      this.ctx &&
      typeof this.ctx.setWebSocketAutoResponse === "function" &&
      typeof WebSocketRequestResponsePair === "function"
    ) {
      this.ctx.setWebSocketAutoResponse(
        new WebSocketRequestResponsePair('{"t":"ping"}', '{"t":"pong"}'),
      );
    }

    if (this.sql) {
      this.initWebhookSchema();
    }
  }

  private initWebhookSchema(): void {
    if (!this.sql) {
      return;
    }
    this.sql.exec(`
      CREATE TABLE IF NOT EXISTS held_webhooks (
        id TEXT PRIMARY KEY,
        method TEXT NOT NULL,
        path TEXT NOT NULL,
        headers_json TEXT NOT NULL,
        body_b64 TEXT NOT NULL,
        created_at INTEGER NOT NULL
      );
      CREATE INDEX IF NOT EXISTS idx_held_webhooks_created_at ON held_webhooks(created_at);
    `);
  }

  private applyHostAttachment(attachment: HostWsAttachment): void {
    this.hostConnectedAt = attachment.connectedAt;
    if (attachment.colo !== null) {
      this.colo = attachment.colo;
    }
    this.hostCaps = new Set(attachment.caps ?? []);
  }

  private hasHostCap(cap: string): boolean {
    this.getHostSocket();
    return this.hostCaps.has(cap);
  }

  private enqueueStreamWork(
    streamId: number,
    needsAsync: boolean,
    fn: () => void | Promise<void>,
  ): void {
    const existing = this.streamQueues.get(streamId);
    if (!existing && !needsAsync) {
      fn();
      return;
    }
    const run = async () => {
      if (existing) {
        await existing;
      }
      await fn();
    };
    const next = run().catch(() => {});
    this.streamQueues.set(streamId, next);
    void next.finally(() => {
      if (this.streamQueues.get(streamId) === next) {
        this.streamQueues.delete(streamId);
      }
    });
    if (this.ctx && typeof this.ctx.waitUntil === "function") {
      this.ctx.waitUntil(next);
    }
  }

  private enqueueClientStreamWork(
    streamId: number,
    needsAsync: boolean,
    fn: () => void | Promise<void>,
  ): void {
    const existing = this.clientStreamQueues.get(streamId);
    if (!existing && !needsAsync) {
      fn();
      return;
    }
    const run = async () => {
      if (existing) {
        await existing;
      }
      await fn();
    };
    const next = run().catch(() => {});
    this.clientStreamQueues.set(streamId, next);
    void next.finally(() => {
      if (this.clientStreamQueues.get(streamId) === next) {
        this.clientStreamQueues.delete(streamId);
      }
    });
    if (this.ctx && typeof this.ctx.waitUntil === "function") {
      this.ctx.waitUntil(next);
    }
  }

  private getHostSocket(): WebSocket | null {
    if (isSocketOpen(this.hostSocket)) {
      return this.hostSocket;
    }
    if (this.hostSocket !== null) {
      this.hostSocket = null;
    }
    if (this.ctx && typeof this.ctx.getWebSockets === "function") {
      const sockets = this.ctx.getWebSockets("host");
      for (let i = sockets.length - 1; i >= 0; i -= 1) {
        const candidate = sockets[i];
        if (isSocketOpen(candidate)) {
          this.hostSocket = candidate;
          this.hasConnectedOnce = true;
          const attachment = readWsAttachment(candidate);
          if (attachment?.role === "host") {
            this.applyHostAttachment(attachment);
          }
          return candidate;
        }
      }
    }
    return null;
  }

  private syncClientSocketsFromHibernation(): void {
    for (const [id, ws] of this.activeWs) {
      if (!isSocketOpen(ws)) {
        this.activeWs.delete(id);
      }
    }
    if (this.ctx && typeof this.ctx.getWebSockets === "function") {
      for (const ws of this.ctx.getWebSockets("client")) {
        if (!isSocketOpen(ws)) {
          continue;
        }
        const attachment = readWsAttachment(ws);
        if (attachment?.role === "client") {
          this.activeWs.set(attachment.streamId, ws);
          if (attachment.streamId >= this.nextStreamId) {
            this.nextStreamId = attachment.streamId >= 0x7fffffff ? 1 : attachment.streamId + 1;
          }
        }
      }
    }
  }

  private getClientSocket(streamId: number): WebSocket | null {
    const cached = this.activeWs.get(streamId);
    if (isSocketOpen(cached)) {
      return cached;
    }
    if (cached !== undefined) {
      this.activeWs.delete(streamId);
    }
    if (this.ctx && typeof this.ctx.getWebSockets === "function") {
      for (const ws of this.ctx.getWebSockets("client")) {
        if (!isSocketOpen(ws)) {
          continue;
        }
        const attachment = readWsAttachment(ws);
        if (attachment?.role === "client") {
          this.activeWs.set(attachment.streamId, ws);
          if (attachment.streamId === streamId) {
            return ws;
          }
        }
      }
    }
    return null;
  }

  private resolveSocketRole(
    ws: WebSocket,
  ): { role: "host" } | { role: "client"; streamId: number } | null {
    const attachment = readWsAttachment(ws);
    if (attachment?.role === "host") {
      return { role: "host" };
    }
    if (attachment?.role === "client") {
      return { role: "client", streamId: attachment.streamId };
    }
    if (this.hostSocket === ws) {
      return { role: "host" };
    }
    if (this.ctx && typeof this.ctx.getWebSockets === "function") {
      if (this.ctx.getWebSockets("host").includes(ws)) {
        return { role: "host" };
      }
    }
    for (const [streamId, candidate] of this.activeWs) {
      if (candidate === ws) {
        return { role: "client", streamId };
      }
    }
    return null;
  }

  webSocketMessage(ws: WebSocket, message: string | ArrayBuffer): void {
    const resolved = this.resolveSocketRole(ws);
    if (!resolved) {
      return;
    }
    if (resolved.role === "host") {
      if (this.hostSocket === null && isSocketOpen(ws)) {
        this.hostSocket = ws;
        this.hasConnectedOnce = true;
        const attachment = readWsAttachment(ws);
        if (attachment?.role === "host") {
          this.applyHostAttachment(attachment);
        }
      }
      this.onHostMessage(ws, message);
      return;
    }
    this.activeWs.set(resolved.streamId, ws);
    this.onClientWsMessage(resolved.streamId, message);
  }

  webSocketClose(ws: WebSocket, code: number, reason: string, _wasClean: boolean): void {
    const resolved = this.resolveSocketRole(ws);
    if (!resolved) {
      return;
    }
    if (resolved.role === "host") {
      if (this.hostSocket === ws || this.getHostSocket() === ws) {
        this.teardownHost(code || 1000, reason || "Host tunnel disconnected", 503, {
          markDisconnected: true,
          alreadyClosedSocket: ws,
        });
      }
      return;
    }
    this.activeWs.delete(resolved.streamId);
    this.enqueueClientStreamWork(resolved.streamId, false, () => {
      this.sendControl({
        t: "ws_close",
        id: resolved.streamId,
        code: sanitizeWebSocketCloseCode(code),
        reason,
      });
    });
  }

  webSocketError(ws: WebSocket, _error: unknown): void {
    const resolved = this.resolveSocketRole(ws);
    if (!resolved) {
      return;
    }
    if (resolved.role === "host") {
      if (this.hostSocket === ws || this.getHostSocket() === ws) {
        this.teardownHost(1011, "Host tunnel error", 502, { markDisconnected: true });
      }
      return;
    }
    this.activeWs.delete(resolved.streamId);
    this.enqueueClientStreamWork(resolved.streamId, false, () => {
      this.sendControl({
        t: "ws_close",
        id: resolved.streamId,
        code: 1011,
        reason: "Client WS error",
      });
    });
  }

  private onClientWsMessage(streamId: number, data: string | ArrayBuffer): void {
    if (typeof data === "string") {
      if (!this.hasHostCap(CAP_BIN_WS_TXT)) {
        this.enqueueClientStreamWork(streamId, false, () => {
          this.sendControl({ t: "ws_txt", id: streamId, data });
        });
        return;
      }
      const bytes = textEncoder.encode(data);
      if (this.hasHostCap(CAP_DEFLATE_RAW) && bytes.byteLength >= COMPRESS_MIN_BYTES) {
        this.enqueueClientStreamWork(streamId, true, async () => {
          try {
            const deflated = await deflateRawWeb(bytes);
            if (deflated.byteLength < bytes.byteLength * COMPRESS_MAX_RATIO) {
              this.sendBinary(FRAME_WS_TXT, streamId, deflated, true, bytes.byteLength);
              return;
            }
          } catch {}
          this.sendBinary(FRAME_WS_TXT, streamId, bytes, false, bytes.byteLength);
        });
        return;
      }
      this.enqueueClientStreamWork(streamId, false, () => {
        this.sendBinary(FRAME_WS_TXT, streamId, bytes, false, bytes.byteLength);
      });
      return;
    }
    const binary = new Uint8Array(data);
    this.enqueueClientStreamWork(streamId, false, () => {
      this.sendBinary(FRAME_WS_BIN, streamId, binary, false, binary.byteLength);
    });
  }

  private resolveHostConnectWaiters(connected: boolean): void {
    if (this.hostConnectWaiters.size === 0) {
      return;
    }
    const waiters = Array.from(this.hostConnectWaiters);
    this.hostConnectWaiters.clear();
    for (const resolve of waiters) {
      resolve(connected);
    }
  }

  private waitForHostReconnect(): Promise<boolean> {
    if (this.getHostSocket() !== null) {
      return Promise.resolve(true);
    }
    if (this.revoked || this.lastDisconnectedAt === null) {
      return Promise.resolve(false);
    }
    if (Date.now() - this.lastDisconnectedAt > HOST_RECENT_DISCONNECT_WINDOW_MS) {
      return Promise.resolve(false);
    }
    return new Promise<boolean>((resolve) => {
      let settled = false;
      const onResult = (connected: boolean) => {
        if (settled) {
          return;
        }
        settled = true;
        clearTimeout(timer);
        this.hostConnectWaiters.delete(onResult);
        resolve(connected);
      };
      const timer = setTimeout(() => {
        onResult(this.getHostSocket() !== null);
      }, HOST_RECONNECT_GRACE_MS);
      this.hostConnectWaiters.add(onResult);
    });
  }

  private pruneExpiredWebhooks(now = Date.now()): void {
    if (!this.sql) {
      return;
    }
    this.sql.exec("DELETE FROM held_webhooks WHERE created_at < ?", now - HELD_WEBHOOK_TTL_MS);
  }

  private getHeldWebhookCount(): number {
    if (!this.sql) {
      return 0;
    }
    this.pruneExpiredWebhooks();
    const row = this.sql
      .exec<{ readonly count: number }>("SELECT COUNT(*) AS count FROM held_webhooks")
      .toArray()[0];
    return row?.count ?? 0;
  }

  private shouldHoldOfflineWebhook(request: Request, url: URL): boolean {
    if (!this.sql || this.revoked) {
      return false;
    }
    if (request.headers.get("upgrade")?.toLowerCase() === "websocket") {
      return false;
    }
    const method = request.method.toUpperCase();
    if (method !== "POST" && method !== "PUT" && method !== "PATCH") {
      return false;
    }
    return (
      isWebhookHoldPath(url.pathname) ||
      request.headers.get("x-backchat-hold-offline")?.trim() === "1"
    );
  }

  private async holdOfflineWebhook(
    request: Request,
    url: URL,
    publicHost: string,
  ): Promise<Response> {
    if (!this.sql) {
      return jsonResponse(
        {
          error: "tunnel_offline",
          message: "Target machine tunnel is currently offline.",
        },
        503,
      );
    }

    const now = Date.now();
    this.pruneExpiredWebhooks(now);

    const existingCount = this.getHeldWebhookCount();
    if (existingCount >= MAX_HELD_WEBHOOKS) {
      return jsonResponse(
        {
          error: "webhook_queue_full",
          message: "Offline webhook queue is full.",
          heldCount: existingCount,
        },
        503,
      );
    }

    const contentLengthHeader = request.headers.get("content-length");
    if (contentLengthHeader) {
      const declaredBytes = Number.parseInt(contentLengthHeader, 10);
      if (Number.isFinite(declaredBytes) && declaredBytes > MAX_HELD_WEBHOOK_BODY_BYTES) {
        return jsonResponse({ error: "payload_too_large" }, 413);
      }
    }

    let bodyBytes: Uint8Array = new Uint8Array(0);
    if (request.body) {
      const reader = request.body.getReader();
      const chunks: Array<Uint8Array> = [];
      let totalBytes = 0;
      while (true) {
        const { done, value } = await reader.read();
        if (done) {
          break;
        }
        if (!value || value.byteLength === 0) {
          continue;
        }
        totalBytes += value.byteLength;
        if (totalBytes > MAX_HELD_WEBHOOK_BODY_BYTES) {
          await reader.cancel();
          return jsonResponse({ error: "payload_too_large" }, 413);
        }
        chunks.push(value);
      }
      if (totalBytes > 0) {
        bodyBytes = new Uint8Array(totalBytes);
        let offset = 0;
        for (const chunk of chunks) {
          bodyBytes.set(chunk, offset);
          offset += chunk.byteLength;
        }
      }
    }

    const id = `wh_${randomBase64Url(12)}`;
    const method = request.method.toUpperCase();
    const path = `${url.pathname}${url.search}`;
    const headers = extractForwardedRequestHeaders(request, publicHost);
    const bodyB64 = bytesToBase64(bodyBytes);

    this.sql.exec(
      "INSERT INTO held_webhooks (id, method, path, headers_json, body_b64, created_at) VALUES (?, ?, ?, ?, ?, ?)",
      id,
      method,
      path,
      JSON.stringify(headers),
      bodyB64,
      now,
    );

    const heldCount = this.getHeldWebhookCount();
    return jsonResponse({ queued: true, id, heldCount }, 202);
  }

  private async replayHeldWebhooks(): Promise<void> {
    if (!this.sql || this.replayingWebhooks) {
      return;
    }
    this.replayingWebhooks = true;
    try {
      this.pruneExpiredWebhooks();
      const rows = this.sql
        .exec<HeldWebhookRow>(
          "SELECT id, method, path, headers_json, body_b64, created_at FROM held_webhooks ORDER BY created_at ASC",
        )
        .toArray();

      for (const row of rows) {
        if (!this.getHostSocket()) {
          break;
        }
        let headers: Array<TunnelHeaderEntry> = [];
        try {
          const parsed: unknown = JSON.parse(row.headers_json);
          if (Array.isArray(parsed)) {
            headers = parsed as Array<TunnelHeaderEntry>;
          }
        } catch {}

        const bodyBytes = base64ToBytes(row.body_b64);
        const outcome = await this.dispatchBufferedHttp(row.method, row.path, headers, bodyBytes);

        if (!outcome.transportError && outcome.status >= 200 && outcome.status < 500) {
          this.sql.exec("DELETE FROM held_webhooks WHERE id = ?", row.id);
          this.webhookReplayAttempts.delete(row.id);
        } else {
          const attempts = (this.webhookReplayAttempts.get(row.id) ?? 0) + 1;
          if (attempts >= MAX_WEBHOOK_REPLAY_ATTEMPTS) {
            this.sql.exec("DELETE FROM held_webhooks WHERE id = ?", row.id);
            this.webhookReplayAttempts.delete(row.id);
          } else {
            this.webhookReplayAttempts.set(row.id, attempts);
          }
          if (!this.getHostSocket()) {
            break;
          }
        }
      }
    } finally {
      this.replayingWebhooks = false;
    }
  }

  private async dispatchBufferedHttp(
    method: string,
    path: string,
    headers: ReadonlyArray<TunnelHeaderEntry>,
    bodyBytes: Uint8Array,
  ): Promise<{ readonly status: number; readonly transportError: boolean }> {
    const id = this.allocateStreamId();
    const hasBody = method !== "GET" && method !== "HEAD" && bodyBytes.byteLength > 0;
    const streamBox: { value: PendingHttpStream | null } = { value: null };

    const responsePromise = new Promise<Response>((resolve, reject) => {
      const timeoutId = setTimeout(() => {
        const pending = this.pendingHttp.get(id);
        if (!pending || pending.resolved) {
          return;
        }
        pending.resolved = true;
        pending.transportError = true;
        this.pendingHttp.delete(id);
        this.sendControl({ t: "http_err", id, status: 504, message: "Gateway timeout" });
        resolve(jsonResponse({ error: "gateway_timeout" }, 504));
      }, HTTP_HEADER_TIMEOUT_MS);

      const stream: PendingHttpStream = {
        id,
        method,
        resolved: false,
        transportError: false,
        resolveResponse: resolve,
        rejectResponse: reject,
        bodyController: null,
        timeoutId,
      };
      streamBox.value = stream;
      this.pendingHttp.set(id, stream);
    });

    if (!this.sendControl({ t: "http_req", id, method, path, headers, hasBody })) {
      const stream = this.pendingHttp.get(id);
      if (stream) {
        clearTimeout(stream.timeoutId);
        this.pendingHttp.delete(id);
      }
      return { status: 503, transportError: true };
    }

    if (hasBody) {
      let contentType: string | null = null;
      let contentEncoding: string | null = null;
      for (const [name, value] of headers) {
        const lower = name.toLowerCase();
        if (lower === "content-type" && contentType === null) {
          contentType = value;
        } else if (lower === "content-encoding" && contentEncoding === null) {
          contentEncoding = value;
        }
      }
      const canCompress =
        this.hasHostCap(CAP_DEFLATE_RAW) && isCompressibleContentType(contentType, contentEncoding);

      for (let offset = 0; offset < bodyBytes.byteLength; offset += TUNNEL_CHUNK_BYTES) {
        const slice = bodyBytes.subarray(
          offset,
          Math.min(offset + TUNNEL_CHUNK_BYTES, bodyBytes.byteLength),
        );
        let sentOk: boolean;
        if (canCompress && slice.byteLength >= COMPRESS_MIN_BYTES) {
          let deflated: Uint8Array | null = null;
          try {
            deflated = await deflateRawWeb(slice);
          } catch {
            deflated = null;
          }
          if (deflated && deflated.byteLength < slice.byteLength * COMPRESS_MAX_RATIO) {
            sentOk = this.sendBinary(FRAME_HTTP_REQ_BODY, id, deflated, true, slice.byteLength);
          } else {
            sentOk = this.sendBinary(FRAME_HTTP_REQ_BODY, id, slice, false, slice.byteLength);
          }
        } else {
          sentOk = this.sendBinary(FRAME_HTTP_REQ_BODY, id, slice, false, slice.byteLength);
        }
        if (!sentOk) {
          const stream = this.pendingHttp.get(id);
          if (stream) {
            clearTimeout(stream.timeoutId);
            this.pendingHttp.delete(id);
          }
          return { status: 502, transportError: true };
        }
      }
      this.sendControl({ t: "http_req_end", id });
    }

    try {
      const response = await responsePromise;
      const transportError = streamBox.value?.transportError ?? false;
      if (response.body) {
        try {
          const reader = response.body.getReader();
          while (true) {
            const { done } = await reader.read();
            if (done) {
              break;
            }
          }
        } catch {
          // Body stream interrupted after headers were already received.
        }
      }
      return { status: response.status, transportError };
    } catch {
      return { status: 502, transportError: true };
    }
  }

  private handleListHeldWebhooks(): Response {
    if (!this.sql) {
      return jsonResponse({ count: 0, webhooks: [] });
    }
    this.pruneExpiredWebhooks();
    const rows = this.sql
      .exec<HeldWebhookMetaRow>(
        "SELECT id, method, path, created_at, length(body_b64) AS body_b64_len FROM held_webhooks ORDER BY created_at ASC",
      )
      .toArray();
    return jsonResponse({
      count: rows.length,
      webhooks: rows.map((row) => ({
        id: row.id,
        method: row.method,
        path: row.path,
        createdAt: new Date(row.created_at).toISOString(),
        approximateBodyBytes: Math.floor((row.body_b64_len * 3) / 4),
      })),
    });
  }

  private handleClearHeldWebhooks(): Response {
    if (!this.sql) {
      return jsonResponse({ ok: true, cleared: 0 });
    }
    const count = this.getHeldWebhookCount();
    this.sql.exec("DELETE FROM held_webhooks");
    this.webhookReplayAttempts.clear();
    return jsonResponse({ ok: true, cleared: count });
  }

  async fetch(request: Request): Promise<Response> {
    const url = new URL(request.url);

    if (url.pathname === "/__tunnel/connect") {
      return this.handleHostConnect(request);
    }
    if (url.pathname === "/__tunnel/revoke" && request.method === "POST") {
      this.revoked = true;
      this.resolveHostConnectWaiters(false);
      this.teardownHost(4003, "Tunnel node revoked", 404, { markDisconnected: true });
      return jsonResponse({ ok: true });
    }
    if (url.pathname === "/__tunnel/status" && request.method === "GET") {
      const host = this.getHostSocket();
      this.syncClientSocketsFromHibernation();
      const savedBytes = Math.max(
        0,
        this.rawBytesIn + this.rawBytesOut - (this.wireBytesIn + this.wireBytesOut),
      );
      return jsonResponse({
        online: host !== null,
        connectedAt:
          this.hostConnectedAt === null ? null : new Date(this.hostConnectedAt).toISOString(),
        activeWebSockets: this.activeWs.size,
        pendingHttpRequests: this.pendingHttp.size,
        lastDisconnectedAt:
          this.lastDisconnectedAt === null ? null : new Date(this.lastDisconnectedAt).toISOString(),
        colo: this.colo,
        rttMs: this.rttMs,
        reconnectCount: this.reconnectCount,
        totalRequests: this.totalRequests,
        bytesIn: this.wireBytesIn,
        bytesOut: this.wireBytesOut,
        rawBytesIn: this.rawBytesIn,
        rawBytesOut: this.rawBytesOut,
        savedBytes,
        heldWebhooks: this.getHeldWebhookCount(),
      });
    }
    if (url.pathname === "/__tunnel/held-webhooks") {
      if (request.method === "GET") {
        return this.handleListHeldWebhooks();
      }
      if (request.method === "DELETE") {
        return this.handleClearHeldWebhooks();
      }
      return jsonResponse({ error: "method_not_allowed" }, 405);
    }

    if (request.method.toUpperCase() === "CONNECT") {
      return jsonResponse({ error: "method_not_allowed" }, 405);
    }

    const publicHost = request.headers.get("x-backchat-public-host") ?? url.host;
    let host = this.getHostSocket();
    if (!host) {
      const reconnected = await this.waitForHostReconnect();
      host = reconnected ? this.getHostSocket() : null;
    }

    if (!host) {
      if (this.shouldHoldOfflineWebhook(request, url)) {
        return this.holdOfflineWebhook(request, url, publicHost);
      }
      return jsonResponse(
        {
          error: "tunnel_offline",
          message: "Target machine tunnel is currently offline.",
        },
        503,
      );
    }

    this.totalRequests += 1;
    if (request.headers.get("upgrade")?.toLowerCase() === "websocket") {
      return this.handleClientWebSocket(request, url, publicHost);
    }
    return this.handleClientHttp(request, url, publicHost);
  }

  private allocateStreamId(): number {
    this.syncClientSocketsFromHibernation();
    let attempts = 0;
    while (attempts < 1024) {
      const id = this.nextStreamId;
      this.nextStreamId = this.nextStreamId >= 0x7fffffff ? 1 : this.nextStreamId + 1;
      if (!this.pendingHttp.has(id) && !this.pendingWs.has(id) && !this.activeWs.has(id)) {
        return id;
      }
      attempts += 1;
    }
    throw new Error("Exhausted concurrent tunnel stream IDs");
  }

  private sendControl(message: TunnelControlMessage): boolean {
    const host = this.getHostSocket();
    if (!host) {
      return false;
    }
    try {
      const encoded = JSON.stringify(message);
      host.send(encoded);
      this.wireBytesIn += encoded.length;
      this.rawBytesIn += encoded.length;
      return true;
    } catch {
      return false;
    }
  }

  private sendBinary(
    frameType: number,
    streamId: number,
    payload: Uint8Array,
    compressed = false,
    rawByteLength = payload.byteLength,
  ): boolean {
    const host = this.getHostSocket();
    if (!host) {
      return false;
    }
    try {
      host.send(encodeBinaryFrame(frameType, streamId, payload, compressed));
      this.wireBytesIn += payload.byteLength;
      this.rawBytesIn += rawByteLength;
      return true;
    } catch {
      return false;
    }
  }

  private handleHostConnect(request: Request): Response {
    if (request.headers.get("upgrade")?.toLowerCase() !== "websocket") {
      return jsonResponse({ error: "websocket_upgrade_required" }, 426);
    }

    const hadPriorConnection =
      this.hasConnectedOnce || this.getHostSocket() !== null || this.lastDisconnectedAt !== null;
    if (hadPriorConnection) {
      this.reconnectCount += 1;
    }
    this.hasConnectedOnce = true;
    this.revoked = false;

    this.teardownHost(4001, "Replaced by newer tunnel connection", 503, {
      markDisconnected: false,
    });

    const pair = new WebSocketPair();
    const client = pair[0];
    const server = pair[1];
    const now = Date.now();

    const cfColo = (request as Request & { cf?: { colo?: string } }).cf?.colo;
    const headerColo = request.headers.get("x-backchat-colo")?.trim();
    this.colo =
      (headerColo && headerColo.length > 0 ? headerColo : null) ??
      (typeof cfColo === "string" && cfColo.length > 0 ? cfColo : null) ??
      this.colo;

    const reportedRtt = parseNonNegativeNumber(request.headers.get("x-backchat-rtt-ms"));
    if (reportedRtt !== null) {
      this.rttMs = reportedRtt;
    }

    const caps = parseTunnelCapabilities(request.headers.get("x-backchat-caps"));
    this.hostCaps = caps;
    const hostAttachment: HostWsAttachment = {
      role: "host",
      connectedAt: now,
      colo: this.colo,
      caps: Array.from(caps),
    };

    this.hostSocket = server;
    this.hostConnectedAt = now;

    if (this.ctx && typeof this.ctx.acceptWebSocket === "function") {
      this.ctx.acceptWebSocket(server, ["host"]);
      writeWsAttachment(server, hostAttachment);
    } else {
      server.accept();
      writeWsAttachment(server, hostAttachment);
      server.addEventListener("message", (event) => {
        this.webSocketMessage(server, event.data as string | ArrayBuffer);
      });
      server.addEventListener("close", (event) => {
        const closeEvent = event as CloseEvent;
        this.webSocketClose(
          server,
          typeof closeEvent.code === "number" ? closeEvent.code : 1000,
          typeof closeEvent.reason === "string" ? closeEvent.reason : "Host tunnel disconnected",
          Boolean(closeEvent.wasClean),
        );
      });
      server.addEventListener("error", (event) => {
        this.webSocketError(server, event);
      });
    }

    this.resolveHostConnectWaiters(true);

    if (this.sql) {
      const replayPromise = this.replayHeldWebhooks();
      if (this.ctx && typeof this.ctx.waitUntil === "function") {
        this.ctx.waitUntil(replayPromise);
      } else {
        void replayPromise;
      }
    }

    return new Response(null, {
      status: 101,
      webSocket: client,
    });
  }

  private teardownHost(
    closeCode: number,
    reason: string,
    httpStatus: number,
    options: { readonly markDisconnected: boolean; readonly alreadyClosedSocket?: WebSocket } = {
      markDisconnected: true,
    },
  ): void {
    const existing = this.hostSocket ?? this.getHostSocket();
    this.hostSocket = null;
    this.hostConnectedAt = null;
    this.hostCaps.clear();
    this.streamQueues.clear();
    this.clientStreamQueues.clear();
    if (options.markDisconnected) {
      this.lastDisconnectedAt = Date.now();
    }
    if (existing && existing !== options.alreadyClosedSocket) {
      try {
        existing.close(sanitizeWebSocketCloseCode(closeCode), reason);
      } catch {}
    }

    for (const [id, stream] of this.pendingHttp) {
      clearTimeout(stream.timeoutId);
      stream.transportError = true;
      if (!stream.resolved) {
        stream.resolved = true;
        stream.resolveResponse(
          jsonResponse({ error: "tunnel_disconnected", message: reason }, httpStatus),
        );
      } else if (stream.bodyController) {
        try {
          stream.bodyController.error(new Error(reason));
        } catch {}
      }
      this.pendingHttp.delete(id);
    }

    for (const [id, pending] of this.pendingWs) {
      clearTimeout(pending.timeoutId);
      pending.resolve(jsonResponse({ error: "tunnel_disconnected", message: reason }, httpStatus));
      this.pendingWs.delete(id);
    }

    this.syncClientSocketsFromHibernation();
    for (const [id, ws] of this.activeWs) {
      try {
        ws.close(1001, reason.slice(0, 120));
      } catch {}
      this.activeWs.delete(id);
    }
  }

  private onHostMessage(source: WebSocket, raw: string | ArrayBuffer): void {
    if (this.getHostSocket() !== source) {
      return;
    }

    if (typeof raw !== "string") {
      const frame = decodeBinaryFrame(raw);
      if (!frame) {
        return;
      }
      this.wireBytesOut += frame.payload.byteLength;

      const dispatchBinaryPayload = (payload: Uint8Array): void => {
        if (frame.frameType === FRAME_HTTP_RES_BODY) {
          const stream = this.pendingHttp.get(frame.streamId);
          if (stream?.bodyController) {
            try {
              stream.bodyController.enqueue(payload);
            } catch {}
          }
          return;
        }
        if (frame.frameType === FRAME_WS_BIN) {
          const clientWs = this.getClientSocket(frame.streamId);
          if (clientWs) {
            try {
              clientWs.send(payload);
            } catch {}
          }
          return;
        }
        if (frame.frameType === FRAME_WS_TXT) {
          const clientWs = this.getClientSocket(frame.streamId);
          if (clientWs) {
            try {
              clientWs.send(textDecoder.decode(payload));
            } catch {}
          }
          return;
        }
        if (frame.frameType === FRAME_WS_TXT_BATCH) {
          const batch = decodeWsTextBatch(payload);
          if (!batch) {
            return;
          }
          const clientWs = this.getClientSocket(frame.streamId);
          if (!clientWs) {
            return;
          }
          for (const msgBytes of batch) {
            try {
              clientWs.send(textDecoder.decode(msgBytes));
            } catch {
              break;
            }
          }
        }
      };

      if (!frame.compressed) {
        this.rawBytesOut += frame.payload.byteLength;
        this.enqueueStreamWork(frame.streamId, false, () => {
          dispatchBinaryPayload(frame.payload);
        });
        return;
      }

      this.enqueueStreamWork(frame.streamId, true, async () => {
        try {
          const inflated = await inflateRawWeb(frame.payload);
          this.rawBytesOut += inflated.byteLength;
          dispatchBinaryPayload(inflated);
        } catch (error) {
          if (frame.frameType === FRAME_HTTP_RES_BODY) {
            const stream = this.pendingHttp.get(frame.streamId);
            if (stream) {
              clearTimeout(stream.timeoutId);
              stream.transportError = true;
              this.pendingHttp.delete(frame.streamId);
              this.sendControl({ t: "http_res_cancel", id: frame.streamId });
              if (stream.bodyController) {
                try {
                  stream.bodyController.error(
                    error instanceof Error ? error : new Error("Failed to decompress tunnel frame"),
                  );
                } catch {}
              }
            }
          }
        }
      });
      return;
    }

    this.wireBytesOut += raw.length;
    this.rawBytesOut += raw.length;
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
        if (typeof message.ts === "number" && Number.isFinite(message.ts)) {
          const sample = Date.now() - message.ts;
          if (sample >= 0 && sample < 60_000) {
            this.rttMs = Math.round(sample);
          }
        }
        return;
      }
      case "http_res": {
        this.enqueueStreamWork(message.id, false, () => {
          const stream = this.pendingHttp.get(message.id);
          if (!stream || stream.resolved) {
            return;
          }
          clearTimeout(stream.timeoutId);
          stream.resolved = true;
          const headers = buildWorkerResponseHeaders(message.headers);
          const noBody =
            !message.hasBody || stream.method === "HEAD" || isNullBodyStatus(message.status);

          if (noBody) {
            this.pendingHttp.delete(message.id);
            stream.resolveResponse(new Response(null, { status: message.status, headers }));
            return;
          }

          const body = new ReadableStream<Uint8Array>({
            start: (controller) => {
              stream.bodyController = controller;
            },
            cancel: () => {
              this.pendingHttp.delete(message.id);
              this.sendControl({
                t: "http_res_cancel",
                id: message.id,
              });
            },
          });
          stream.resolveResponse(new Response(body, { status: message.status, headers }));
        });
        return;
      }
      case "http_res_end": {
        this.enqueueStreamWork(message.id, false, () => {
          const stream = this.pendingHttp.get(message.id);
          if (!stream) {
            return;
          }
          clearTimeout(stream.timeoutId);
          this.pendingHttp.delete(message.id);
          if (stream.bodyController) {
            try {
              stream.bodyController.close();
            } catch {}
          }
        });
        return;
      }
      case "http_err": {
        this.enqueueStreamWork(message.id, false, () => {
          const stream = this.pendingHttp.get(message.id);
          if (!stream) {
            return;
          }
          clearTimeout(stream.timeoutId);
          stream.transportError = true;
          this.pendingHttp.delete(message.id);
          if (!stream.resolved) {
            stream.resolved = true;
            stream.resolveResponse(
              jsonResponse(
                { error: "tunnel_upstream_error", message: message.message },
                message.status ?? 502,
              ),
            );
          } else if (stream.bodyController) {
            try {
              stream.bodyController.error(new Error(message.message));
            } catch {}
          }
        });
        return;
      }
      case "ws_opened": {
        this.enqueueStreamWork(message.id, false, () => {
          const pending = this.pendingWs.get(message.id);
          if (!pending) {
            this.sendControl({
              t: "ws_close",
              id: message.id,
              code: 1000,
              reason: "Stale upgrade",
            });
            return;
          }
          clearTimeout(pending.timeoutId);
          this.pendingWs.delete(message.id);

          const pair = new WebSocketPair();
          const client = pair[0];
          const server = pair[1];
          this.activeWs.set(message.id, server);

          if (this.ctx && typeof this.ctx.acceptWebSocket === "function") {
            this.ctx.acceptWebSocket(server, ["client", String(message.id)]);
            writeWsAttachment(server, { role: "client", streamId: message.id });
          } else {
            server.accept();
            writeWsAttachment(server, { role: "client", streamId: message.id });
            server.addEventListener("message", (event) => {
              this.webSocketMessage(server, event.data as string | ArrayBuffer);
            });
            server.addEventListener("close", (event) => {
              const closeEvent = event as CloseEvent;
              this.webSocketClose(
                server,
                typeof closeEvent.code === "number" ? closeEvent.code : 1000,
                typeof closeEvent.reason === "string" ? closeEvent.reason : "",
                Boolean(closeEvent.wasClean),
              );
            });
            server.addEventListener("error", (event) => {
              this.webSocketError(server, event);
            });
          }

          const headers = buildWorkerResponseHeaders(message.headers ?? []);
          if (message.protocol) {
            headers.set("sec-websocket-protocol", message.protocol);
          }
          pending.resolve(
            new Response(null, {
              status: 101,
              webSocket: client,
              headers,
            }),
          );
        });
        return;
      }
      case "ws_reject": {
        this.enqueueStreamWork(message.id, false, () => {
          const pending = this.pendingWs.get(message.id);
          if (!pending) {
            return;
          }
          clearTimeout(pending.timeoutId);
          this.pendingWs.delete(message.id);
          pending.resolve(
            new Response(message.message ?? "WebSocket upgrade rejected", {
              status: message.status || 403,
            }),
          );
        });
        return;
      }
      case "ws_txt": {
        this.enqueueStreamWork(message.id, false, () => {
          const clientWs = this.getClientSocket(message.id);
          if (clientWs) {
            try {
              clientWs.send(message.data);
            } catch {}
          }
        });
        return;
      }
      case "ws_close": {
        this.enqueueStreamWork(message.id, false, () => {
          const clientWs = this.getClientSocket(message.id);
          if (!clientWs) {
            return;
          }
          this.activeWs.delete(message.id);
          try {
            clientWs.close(
              sanitizeWebSocketCloseCode(message.code),
              (message.reason ?? "").slice(0, 120),
            );
          } catch {}
        });
        return;
      }
      default:
        return;
    }
  }

  private async handleClientHttp(
    request: Request,
    url: URL,
    publicHost: string,
  ): Promise<Response> {
    const method = request.method.toUpperCase();
    const contentLengthHeader = request.headers.get("content-length");
    if (contentLengthHeader) {
      const declaredBytes = Number.parseInt(contentLengthHeader, 10);
      if (Number.isFinite(declaredBytes) && declaredBytes > MAX_TUNNEL_BODY_BYTES) {
        return jsonResponse({ error: "payload_too_large" }, 413);
      }
    }

    const id = this.allocateStreamId();
    const path = `${url.pathname}${url.search}`;
    const headers = extractForwardedRequestHeaders(request, publicHost);
    const hasBody = method !== "GET" && method !== "HEAD" && request.body !== null;

    const onRequestAbort = () => {
      const pending = this.pendingHttp.get(id);
      if (!pending) {
        return;
      }
      clearTimeout(pending.timeoutId);
      this.pendingHttp.delete(id);
      this.sendControl({ t: "http_res_cancel", id });
      if (!pending.resolved) {
        pending.resolved = true;
        pending.resolveResponse(jsonResponse({ error: "client_aborted" }, 499));
      } else if (pending.bodyController) {
        try {
          pending.bodyController.error(new Error("Client aborted request"));
        } catch {}
      }
    };
    request.signal?.addEventListener("abort", onRequestAbort, { once: true });

    const responsePromise = new Promise<Response>((resolve, reject) => {
      const timeoutId = setTimeout(() => {
        const pending = this.pendingHttp.get(id);
        if (!pending || pending.resolved) {
          return;
        }
        pending.resolved = true;
        pending.transportError = true;
        this.pendingHttp.delete(id);
        this.sendControl({ t: "http_err", id, status: 504, message: "Gateway timeout" });
        resolve(jsonResponse({ error: "gateway_timeout" }, 504));
      }, HTTP_HEADER_TIMEOUT_MS);

      this.pendingHttp.set(id, {
        id,
        method,
        resolved: false,
        transportError: false,
        resolveResponse: resolve,
        rejectResponse: reject,
        bodyController: null,
        timeoutId,
      });
    });

    if (!this.sendControl({ t: "http_req", id, method, path, headers, hasBody })) {
      const stream = this.pendingHttp.get(id);
      if (stream) {
        clearTimeout(stream.timeoutId);
        this.pendingHttp.delete(id);
      }
      return jsonResponse({ error: "tunnel_offline" }, 503);
    }

    if (hasBody && request.body) {
      const canCompressReqBody =
        this.hasHostCap(CAP_DEFLATE_RAW) &&
        isCompressibleContentType(
          request.headers.get("content-type"),
          request.headers.get("content-encoding"),
        );
      const reader = request.body.getReader();
      let totalBytes = 0;
      try {
        while (true) {
          const { done, value } = await reader.read();
          if (done) {
            break;
          }
          if (!value || value.byteLength === 0) {
            continue;
          }
          totalBytes += value.byteLength;
          if (totalBytes > MAX_TUNNEL_BODY_BYTES) {
            await reader.cancel();
            const stream = this.pendingHttp.get(id);
            if (stream) {
              clearTimeout(stream.timeoutId);
              this.pendingHttp.delete(id);
            }
            this.sendControl({ t: "http_err", id, status: 413, message: "Payload too large" });
            return jsonResponse({ error: "payload_too_large" }, 413);
          }
          for (let offset = 0; offset < value.byteLength; offset += TUNNEL_CHUNK_BYTES) {
            const slice = value.subarray(
              offset,
              Math.min(offset + TUNNEL_CHUNK_BYTES, value.byteLength),
            );
            let sentOk: boolean;
            if (canCompressReqBody && slice.byteLength >= COMPRESS_MIN_BYTES) {
              let deflated: Uint8Array | null = null;
              try {
                deflated = await deflateRawWeb(slice);
              } catch {
                deflated = null;
              }
              if (deflated && deflated.byteLength < slice.byteLength * COMPRESS_MAX_RATIO) {
                sentOk = this.sendBinary(FRAME_HTTP_REQ_BODY, id, deflated, true, slice.byteLength);
              } else {
                sentOk = this.sendBinary(FRAME_HTTP_REQ_BODY, id, slice, false, slice.byteLength);
              }
            } else {
              sentOk = this.sendBinary(FRAME_HTTP_REQ_BODY, id, slice, false, slice.byteLength);
            }
            if (!sentOk) {
              throw new Error("Host tunnel closed during request upload");
            }
          }
        }
        this.sendControl({ t: "http_req_end", id });
      } catch {
        const stream = this.pendingHttp.get(id);
        if (stream && !stream.resolved) {
          clearTimeout(stream.timeoutId);
          this.pendingHttp.delete(id);
          return jsonResponse({ error: "tunnel_disconnected" }, 502);
        }
      }
    }

    return responsePromise;
  }

  private async handleClientWebSocket(
    request: Request,
    url: URL,
    publicHost: string,
  ): Promise<Response> {
    const id = this.allocateStreamId();
    const path = `${url.pathname}${url.search}`;
    const headers = extractForwardedRequestHeaders(request, publicHost);
    const protocols = parseRequestedProtocols(request.headers.get("sec-websocket-protocol"));

    const upgradePromise = new Promise<Response>((resolve) => {
      const timeoutId = setTimeout(() => {
        if (!this.pendingWs.delete(id)) {
          return;
        }
        this.sendControl({ t: "ws_close", id, code: 1001, reason: "Upgrade timed out" });
        resolve(jsonResponse({ error: "websocket_upgrade_timeout" }, 504));
      }, WS_OPEN_TIMEOUT_MS);

      this.pendingWs.set(id, { id, resolve, timeoutId });
    });

    const sent = this.sendControl({
      t: "ws_open",
      id,
      path,
      headers,
      ...(protocols.length > 0 ? { protocols } : {}),
    });
    if (!sent) {
      const pending = this.pendingWs.get(id);
      if (pending) {
        clearTimeout(pending.timeoutId);
        this.pendingWs.delete(id);
      }
      return jsonResponse({ error: "tunnel_offline" }, 503);
    }

    return upgradePromise;
  }
}
