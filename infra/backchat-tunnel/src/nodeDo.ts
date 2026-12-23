import { handleP2pInternalRequest, P2pSignalingStore } from "./p2p.ts";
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
  maybeHandleEdgeCorsPreflight,
  parseControlMessage,
  parseTunnelCapabilities,
  parseTunnelLane,
  randomBase64Url,
  sanitizeWebSocketCloseCode,
  SEALED_WEBHOOK_CONTENT_TYPE,
  SEALED_WEBHOOK_HEADER,
  SEALED_WEBHOOK_METHOD_HEADER,
  sealWebhookEnvelope,
  selectPreferredLaneForHttp,
  TUNNEL_CHUNK_BYTES,
  TUNNEL_LANES,
  type TunnelControlMessage,
  type TunnelHeaderEntry,
  type TunnelLane,
} from "./protocol.ts";

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder();

const HTTP_HEADER_TIMEOUT_MS = 120_000;
const WS_OPEN_TIMEOUT_MS = 15_000;
const WS_READY_STATE_OPEN = 1;

export const HOST_RECONNECT_GRACE_MS = 4_000;
export const HOST_RECENT_DISCONNECT_WINDOW_MS = 15_000;

export const RESUMABLE_WS_TTL_MS = 60_000;
export const RESUMABLE_WS_MAX_BYTES = 64 * 1024;
export const RESUMABLE_WS_MAX_FRAMES = 256;
const RESUME_ID_RE = /^[A-Za-z0-9_-]{8,96}$/;

const MAX_HELD_WEBHOOKS = 50;
const MAX_HELD_WEBHOOK_BODY_BYTES = 1024 * 1024;
const HELD_WEBHOOK_TTL_MS = 24 * 60 * 60 * 1000;
const MAX_WEBHOOK_REPLAY_ATTEMPTS = 3;

interface HostWsAttachment {
  readonly role: "host";
  readonly lane?: TunnelLane;
  readonly connectedAt: number;
  readonly colo: string | null;
  readonly caps?: ReadonlyArray<string>;
  readonly rttMs?: number | null;
  readonly reconnectCount?: number;
  readonly instanceId?: string | null;
  readonly clientIpHash?: string | null;
}

interface ClientWsAttachment {
  readonly role: "client";
  readonly streamId: number;
  readonly lane?: TunnelLane;
  readonly resumeId?: string;
}

type TunnelWsAttachment = HostWsAttachment | ClientWsAttachment;

interface ResumableWsFrame {
  readonly seq: number;
  readonly kind: "text" | "bin";
  readonly data: string | Uint8Array;
  readonly byteLength: number;
}

interface ResumableWsSession {
  readonly sessionId: string;
  readonly streamId: number;
  readonly protocol?: string;
  clientWs: WebSocket | null;
  nextSeq: number;
  oldestSeq: number;
  readonly buffer: Array<ResumableWsFrame>;
  bufferedBytes: number;
  detachTimer: ReturnType<typeof setTimeout> | null;
}

type HeldWebhookRow = {
  readonly id: string;
  readonly method: string;
  readonly path: string;
  readonly headers_json: string;
  readonly body_b64: string;
  readonly sealed_envelope: string | null;
  readonly created_at: number;
};

type HeldWebhookMetaRow = {
  readonly id: string;
  readonly method: string;
  readonly path: string;
  readonly created_at: number;
  readonly body_b64_len: number;
};

const WARM_BOOTSTRAP_MAX_BYTES = 64 * 1024;
const WARM_BOOTSTRAP_TTL_MS = 120_000;
const WELL_KNOWN_ENV_PATH = "/.well-known/t3/environment";
const WELL_KNOWN_ENV_CACHE_MAX_BYTES = 32 * 1024;
const WELL_KNOWN_ENV_CACHE_TTL_MS = 60_000;

interface WarmBootstrapEntry {
  readonly seq: number;
  readonly contentType: string;
  readonly encoding: string | null;
  readonly encrypted: boolean;
  readonly body: Uint8Array;
  readonly updatedAt: number;
}

interface WellKnownEnvCacheEntry {
  readonly body: ArrayBuffer;
  readonly headers: ReadonlyArray<TunnelHeaderEntry>;
  readonly cachedAt: number;
  readonly hostGeneration: number;
}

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
  readonly lane: TunnelLane;
  readonly resumeId?: string;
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
      const rttMs =
        typeof candidate.rttMs === "number" &&
        Number.isFinite(candidate.rttMs) &&
        candidate.rttMs >= 0 &&
        candidate.rttMs < 60_000
          ? Math.round(candidate.rttMs)
          : null;
      const reconnectCount =
        typeof candidate.reconnectCount === "number" &&
        Number.isFinite(candidate.reconnectCount) &&
        candidate.reconnectCount >= 0
          ? Math.floor(candidate.reconnectCount)
          : undefined;
      return {
        role: "host",
        lane: parseTunnelLane(typeof candidate.lane === "string" ? candidate.lane : undefined),
        connectedAt: candidate.connectedAt,
        colo: typeof candidate.colo === "string" ? candidate.colo : null,
        caps,
        ...(rttMs !== null ? { rttMs } : {}),
        ...(reconnectCount !== undefined ? { reconnectCount } : {}),
      };
    }
    if (candidate.role === "client" && typeof candidate.streamId === "number") {
      return {
        role: "client",
        streamId: candidate.streamId,
        lane: parseTunnelLane(typeof candidate.lane === "string" ? candidate.lane : undefined),
        ...(typeof candidate.resumeId === "string" && candidate.resumeId.length > 0
          ? { resumeId: candidate.resumeId }
          : {}),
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
    pathname === "/api/hooks" ||
    pathname.startsWith("/api/hooks/") ||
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

  private readonly hostSockets = new Map<TunnelLane, WebSocket>();
  private readonly hostConnectedAtByLane = new Map<TunnelLane, number>();
  private readonly hostCapsByLane = new Map<TunnelLane, Set<string>>();
  private readonly hostInstanceIdByLane = new Map<TunnelLane, string>();
  private readonly hostClientIpHashByLane = new Map<TunnelLane, string>();
  private readonly hasConnectedLaneOnce = new Set<TunnelLane>();
  private lastDisconnectedAt: number | null = null;
  private takeoverRejectCount = 0;
  private lastTakeoverAttemptAt: number | null = null;
  private nodeSlug: string | null = null;
  private webhookEncPubKey: string | null = null;
  private colo: string | null = null;
  private rttMs: number | null = null;
  private reconnectCount = 0;
  private totalRequests = 0;
  private rawBytesIn = 0;
  private wireBytesIn = 0;
  private rawBytesOut = 0;
  private wireBytesOut = 0;
  private revoked = false;
  private replayingWebhooks = false;

  private nextStreamId = 1;
  private readonly streamLane = new Map<number, TunnelLane>();
  private readonly pendingHttp = new Map<number, PendingHttpStream>();
  private readonly pendingWs = new Map<number, PendingWsUpgrade>();
  private readonly activeWs = new Map<number, WebSocket>();
  private readonly resumableSessions = new Map<string, ResumableWsSession>();
  private readonly resumableByStreamId = new Map<number, ResumableWsSession>();
  private readonly streamQueues = new Map<number, Promise<void>>();
  private readonly clientStreamQueues = new Map<number, Promise<void>>();
  private readonly p2pStore = new P2pSignalingStore();
  private warmBootstrap: WarmBootstrapEntry | null = null;
  private wellKnownEnvCache: WellKnownEnvCacheEntry | null = null;
  private hostGeneration = 0;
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
        sealed_envelope TEXT,
        created_at INTEGER NOT NULL
      );
      CREATE INDEX IF NOT EXISTS idx_held_webhooks_created_at ON held_webhooks(created_at);
      CREATE TABLE IF NOT EXISTS node_meta (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
      );
    `);
    try {
      this.sql.exec("ALTER TABLE held_webhooks ADD COLUMN sealed_envelope TEXT");
    } catch {
      // Column already exists on fresh or already-migrated DO SQLite instances.
    }
    this.loadPersistedNodeMeta();
  }

  private loadPersistedNodeMeta(): void {
    if (!this.sql) {
      return;
    }
    const rows = this.sql
      .exec<{ readonly key: string; readonly value: string }>("SELECT key, value FROM node_meta")
      .toArray();
    for (const row of rows) {
      if (row.key === "slug" && row.value.length > 0) {
        this.nodeSlug = row.value;
      } else if (row.key === "webhook_enc_pub_key" && row.value.length > 0) {
        this.webhookEncPubKey = row.value;
      }
    }
  }

  private persistNodeMeta(key: "slug" | "webhook_enc_pub_key", value: string): void {
    const trimmed = value.trim();
    if (trimmed.length === 0) {
      return;
    }
    if (key === "slug") {
      if (this.nodeSlug === trimmed) {
        return;
      }
      this.nodeSlug = trimmed;
    } else {
      if (this.webhookEncPubKey === trimmed) {
        return;
      }
      this.webhookEncPubKey = trimmed;
    }
    if (!this.sql) {
      return;
    }
    this.sql.exec(
      "INSERT INTO node_meta (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
      key,
      trimmed,
    );
  }

  private applyHostAttachment(lane: TunnelLane, attachment: HostWsAttachment): void {
    this.hostConnectedAtByLane.set(lane, attachment.connectedAt);
    if (attachment.colo !== null) {
      this.colo = attachment.colo;
    }
    if (typeof attachment.rttMs === "number" && Number.isFinite(attachment.rttMs)) {
      this.rttMs = attachment.rttMs;
    }
    if (
      typeof attachment.reconnectCount === "number" &&
      Number.isFinite(attachment.reconnectCount) &&
      attachment.reconnectCount > this.reconnectCount
    ) {
      this.reconnectCount = attachment.reconnectCount;
    }
    this.hostCapsByLane.set(lane, new Set(attachment.caps ?? []));
    if (typeof attachment.instanceId === "string" && attachment.instanceId.length > 0) {
      this.hostInstanceIdByLane.set(lane, attachment.instanceId);
    }
    if (typeof attachment.clientIpHash === "string" && attachment.clientIpHash.length > 0) {
      this.hostClientIpHashByLane.set(lane, attachment.clientIpHash);
    }
  }

  private persistHostAttachment(lane: TunnelLane, ws: WebSocket): void {
    const connectedAt = this.hostConnectedAtByLane.get(lane) ?? Date.now();
    const caps = Array.from(this.hostCapsByLane.get(lane) ?? []);
    const instanceId = this.hostInstanceIdByLane.get(lane) ?? null;
    const clientIpHash = this.hostClientIpHashByLane.get(lane) ?? null;
    writeWsAttachment(ws, {
      role: "host",
      lane,
      connectedAt,
      colo: this.colo,
      caps,
      ...(this.rttMs !== null ? { rttMs: this.rttMs } : {}),
      reconnectCount: this.reconnectCount,
      ...(instanceId !== null ? { instanceId } : {}),
      ...(clientIpHash !== null ? { clientIpHash } : {}),
    });
  }

  private hasHostCap(cap: string, lane?: TunnelLane): boolean {
    this.syncHostSocketsFromHibernation();
    if (lane !== undefined) {
      return this.hostCapsByLane.get(lane)?.has(cap) ?? false;
    }
    const target = this.getHostSocket();
    if (!target) {
      return false;
    }
    return this.hostCapsByLane.get(target.lane)?.has(cap) ?? false;
  }

  private getLatestHostConnectedAt(): number | null {
    let latest: number | null = null;
    for (const lane of this.hostSockets.keys()) {
      const ts = this.hostConnectedAtByLane.get(lane);
      if (typeof ts === "number" && (latest === null || ts > latest)) {
        latest = ts;
      }
    }
    return latest;
  }

  private getOpenLanes(): Array<TunnelLane> {
    this.syncHostSocketsFromHibernation();
    return Array.from(this.hostSockets.keys()).sort();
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

  private syncHostSocketsFromHibernation(): void {
    for (const [lane, ws] of this.hostSockets) {
      if (!isSocketOpen(ws)) {
        this.hostSockets.delete(lane);
        this.hostCapsByLane.delete(lane);
        this.hostConnectedAtByLane.delete(lane);
      }
    }
    if (this.ctx && typeof this.ctx.getWebSockets === "function") {
      const sockets = this.ctx.getWebSockets("host");
      for (let i = sockets.length - 1; i >= 0; i -= 1) {
        const candidate = sockets[i];
        if (!isSocketOpen(candidate)) {
          continue;
        }
        const attachment = readWsAttachment(candidate);
        const lane: TunnelLane =
          attachment?.role === "host" ? parseTunnelLane(attachment.lane) : "interactive";
        if (!this.hostSockets.has(lane)) {
          this.hostSockets.set(lane, candidate);
          this.hasConnectedLaneOnce.add(lane);
          if (attachment?.role === "host") {
            this.applyHostAttachment(lane, attachment);
          }
        }
      }
    }
  }

  private getHostSocket(
    preferredLane: TunnelLane = "interactive",
  ): { readonly socket: WebSocket; readonly lane: TunnelLane } | null {
    this.syncHostSocketsFromHibernation();
    const preferred = this.hostSockets.get(preferredLane);
    if (isSocketOpen(preferred)) {
      return { socket: preferred, lane: preferredLane };
    }
    // 0ms failover: transparently fall back to whichever other lane is open.
    for (const lane of TUNNEL_LANES) {
      if (lane === preferredLane) {
        continue;
      }
      const fallback = this.hostSockets.get(lane);
      if (isSocketOpen(fallback)) {
        return { socket: fallback, lane };
      }
    }
    return null;
  }

  private getHostSocketForStream(
    streamId: number,
  ): { readonly socket: WebSocket; readonly lane: TunnelLane } | null {
    this.syncHostSocketsFromHibernation();
    const boundLane = this.streamLane.get(streamId);
    if (boundLane !== undefined) {
      const socket = this.hostSockets.get(boundLane);
      return isSocketOpen(socket) ? { socket, lane: boundLane } : null;
    }
    const clientWs = this.getClientSocket(streamId);
    if (clientWs) {
      const attachment = readWsAttachment(clientWs);
      if (attachment?.role === "client") {
        const recoveredLane = parseTunnelLane(attachment.lane);
        this.streamLane.set(streamId, recoveredLane);
        const socket = this.hostSockets.get(recoveredLane);
        return isSocketOpen(socket) ? { socket, lane: recoveredLane } : null;
      }
    }
    return this.getHostSocket("interactive");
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
          if (!this.streamLane.has(attachment.streamId)) {
            this.streamLane.set(attachment.streamId, parseTunnelLane(attachment.lane));
          }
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
          if (!this.streamLane.has(attachment.streamId)) {
            this.streamLane.set(attachment.streamId, parseTunnelLane(attachment.lane));
          }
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
  ):
    | { readonly role: "host"; readonly lane: TunnelLane }
    | { readonly role: "client"; readonly streamId: number; readonly lane?: TunnelLane }
    | null {
    const attachment = readWsAttachment(ws);
    if (attachment?.role === "host") {
      return { role: "host", lane: parseTunnelLane(attachment.lane) };
    }
    if (attachment?.role === "client") {
      return {
        role: "client",
        streamId: attachment.streamId,
        lane: parseTunnelLane(attachment.lane),
      };
    }
    for (const [lane, candidate] of this.hostSockets) {
      if (candidate === ws) {
        return { role: "host", lane };
      }
    }
    if (this.ctx && typeof this.ctx.getWebSockets === "function") {
      if (this.ctx.getWebSockets("lane:bulk").includes(ws)) {
        return { role: "host", lane: "bulk" };
      }
      if (this.ctx.getWebSockets("lane:interactive").includes(ws)) {
        return { role: "host", lane: "interactive" };
      }
      if (this.ctx.getWebSockets("host").includes(ws)) {
        return { role: "host", lane: "interactive" };
      }
    }
    for (const [streamId, candidate] of this.activeWs) {
      if (candidate === ws) {
        return { role: "client", streamId };
      }
    }
    for (const session of this.resumableSessions.values()) {
      if (session.clientWs === ws) {
        return { role: "client", streamId: session.streamId };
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
      if (!this.hostSockets.has(resolved.lane) && isSocketOpen(ws)) {
        this.hostSockets.set(resolved.lane, ws);
        this.hasConnectedLaneOnce.add(resolved.lane);
        const attachment = readWsAttachment(ws);
        if (attachment?.role === "host") {
          this.applyHostAttachment(resolved.lane, attachment);
        }
      }
      this.onHostMessage(ws, resolved.lane, message);
      return;
    }
    const session = this.resumableByStreamId.get(resolved.streamId);
    if (session && session.clientWs !== ws) {
      return;
    }
    this.activeWs.set(resolved.streamId, ws);
    if (!this.streamLane.has(resolved.streamId)) {
      this.streamLane.set(resolved.streamId, resolved.lane ?? "interactive");
    }
    this.onClientWsMessage(resolved.streamId, message);
  }

  webSocketClose(ws: WebSocket, code: number, reason: string, _wasClean: boolean): void {
    const resolved = this.resolveSocketRole(ws);
    if (!resolved) {
      return;
    }
    if (resolved.role === "host") {
      this.onHostSocketClosed(
        resolved.lane,
        ws,
        code || 1000,
        reason || "Host tunnel disconnected",
        503,
        true,
      );
      return;
    }
    this.onClientWebSocketClosed(resolved.streamId, ws, code, reason, false);
  }

  webSocketError(ws: WebSocket, _error: unknown): void {
    const resolved = this.resolveSocketRole(ws);
    if (!resolved) {
      return;
    }
    if (resolved.role === "host") {
      this.onHostSocketClosed(resolved.lane, ws, 1011, "Host tunnel error", 502, false);
      return;
    }
    this.onClientWebSocketClosed(resolved.streamId, ws, 1011, "Client WS error", true);
  }

  private onHostSocketClosed(
    lane: TunnelLane,
    socket: WebSocket,
    closeCode: number,
    reason: string,
    httpStatus: number,
    alreadyClosed: boolean,
  ): void {
    const current = this.hostSockets.get(lane);
    if (current === socket) {
      this.teardownHostLane(lane, closeCode, reason, httpStatus, {
        markDisconnected: true,
        ...(alreadyClosed ? { alreadyClosedSocket: socket } : {}),
      });
      return;
    }
    if (current === undefined) {
      this.syncHostSocketsFromHibernation();
      if (!this.hostSockets.has(lane)) {
        this.teardownHostLane(lane, closeCode, reason, httpStatus, {
          markDisconnected: true,
          ...(alreadyClosed ? { alreadyClosedSocket: socket } : {}),
        });
      }
    }
  }

  private onClientWebSocketClosed(
    streamId: number,
    ws: WebSocket,
    code: number,
    reason: string,
    isError: boolean,
  ): void {
    const session = this.resumableByStreamId.get(streamId);
    if (session) {
      // Ignore close/error events from a superseded socket (Make-Before-Break handover)
      // or duplicate close/error events after detachment.
      if (session.clientWs !== ws) {
        return;
      }
      const isExplicitClose = !isError && code === 1000 && reason === "client_close";
      if (!isExplicitClose) {
        session.clientWs = null;
        if (this.activeWs.get(streamId) === ws) {
          this.activeWs.delete(streamId);
        }
        if (session.detachTimer !== null) {
          clearTimeout(session.detachTimer);
        }
        session.detachTimer = setTimeout(() => {
          this.expireResumableSession(session.sessionId);
        }, RESUMABLE_WS_TTL_MS);
        return;
      }
      this.cleanupResumableSession(session.sessionId, {
        notifyHost: true,
        closeCode: 1000,
        closeReason: reason,
        skipCloseClientWs: true,
      });
      return;
    }

    if (this.activeWs.get(streamId) === ws) {
      this.activeWs.delete(streamId);
    }
    const target = this.getHostSocketForStream(streamId);
    this.enqueueClientStreamWork(streamId, false, () => {
      if (target) {
        this.sendControlOnLane(target.lane, {
          t: "ws_close",
          id: streamId,
          code: isError ? 1011 : sanitizeWebSocketCloseCode(code),
          reason: isError ? "Client WS error" : reason,
        });
      }
      this.streamLane.delete(streamId);
    });
  }

  private bufferResumableFrame(
    session: ResumableWsSession,
    kind: "text" | "bin",
    data: string | Uint8Array,
    byteLength: number,
  ): void {
    const seq = session.nextSeq;
    session.nextSeq += 1;
    const storedData = kind === "bin" && data instanceof Uint8Array ? new Uint8Array(data) : data;
    session.buffer.push({
      seq,
      kind,
      data: storedData,
      byteLength,
    });
    session.bufferedBytes += byteLength;

    let evicted = false;
    while (
      session.buffer.length > 0 &&
      (session.bufferedBytes > RESUMABLE_WS_MAX_BYTES ||
        session.buffer.length > RESUMABLE_WS_MAX_FRAMES)
    ) {
      const removed = session.buffer.shift()!;
      session.bufferedBytes -= removed.byteLength;
      evicted = true;
    }

    if (evicted) {
      session.oldestSeq = session.buffer.length > 0 ? session.buffer[0]!.seq : session.nextSeq;
    }
  }

  private deliverHostWsText(streamId: number, text: string, byteLength?: number): void {
    const session = this.resumableByStreamId.get(streamId);
    if (session) {
      const size = byteLength ?? textEncoder.encode(text).byteLength;
      this.bufferResumableFrame(session, "text", text, size);
      if (isSocketOpen(session.clientWs)) {
        try {
          session.clientWs.send(text);
        } catch {}
      }
      return;
    }
    const clientWs = this.getClientSocket(streamId);
    if (clientWs) {
      try {
        clientWs.send(text);
      } catch {}
    }
  }

  private deliverHostWsBinary(streamId: number, payload: Uint8Array): void {
    const session = this.resumableByStreamId.get(streamId);
    if (session) {
      this.bufferResumableFrame(session, "bin", payload, payload.byteLength);
      if (isSocketOpen(session.clientWs)) {
        try {
          session.clientWs.send(payload);
        } catch {}
      }
      return;
    }
    const clientWs = this.getClientSocket(streamId);
    if (clientWs) {
      try {
        clientWs.send(payload);
      } catch {}
    }
  }

  private cleanupResumableSession(
    sessionId: string,
    options: {
      readonly notifyHost: boolean;
      readonly closeCode?: number;
      readonly closeReason?: string;
      readonly skipCloseClientWs?: boolean;
    },
  ): void {
    const session = this.resumableSessions.get(sessionId);
    if (!session) {
      return;
    }
    if (session.detachTimer !== null) {
      clearTimeout(session.detachTimer);
      session.detachTimer = null;
    }
    this.resumableSessions.delete(sessionId);
    this.resumableByStreamId.delete(session.streamId);

    const clientWs = session.clientWs;
    session.clientWs = null;
    if (clientWs) {
      if (this.activeWs.get(session.streamId) === clientWs) {
        this.activeWs.delete(session.streamId);
      }
      if (!options.skipCloseClientWs && isSocketOpen(clientWs)) {
        try {
          clientWs.close(
            sanitizeWebSocketCloseCode(options.closeCode),
            (options.closeReason ?? "").slice(0, 120),
          );
        } catch {}
      }
    } else {
      this.activeWs.delete(session.streamId);
    }

    if (options.notifyHost) {
      const boundLane = this.streamLane.get(session.streamId);
      this.enqueueClientStreamWork(session.streamId, false, () => {
        if (boundLane !== undefined) {
          this.sendControlOnLane(boundLane, {
            t: "ws_close",
            id: session.streamId,
            code: sanitizeWebSocketCloseCode(options.closeCode ?? 1001),
            reason: options.closeReason ?? "Resumable session closed",
          });
        }
        this.streamLane.delete(session.streamId);
      });
    } else {
      this.streamLane.delete(session.streamId);
    }
  }

  private expireResumableSession(sessionId: string): void {
    this.cleanupResumableSession(sessionId, {
      notifyHost: true,
      closeCode: 1001,
      closeReason: "Resumable session expired",
    });
  }

  private onClientWsMessage(streamId: number, data: string | ArrayBuffer): void {
    const target = this.getHostSocketForStream(streamId);
    if (!target) {
      return;
    }
    const { lane } = target;
    if (typeof data === "string") {
      if (!this.hasHostCap(CAP_BIN_WS_TXT, lane)) {
        this.enqueueClientStreamWork(streamId, false, () => {
          this.sendControlOnLane(lane, { t: "ws_txt", id: streamId, data });
        });
        return;
      }
      const bytes = textEncoder.encode(data);
      if (this.hasHostCap(CAP_DEFLATE_RAW, lane) && bytes.byteLength >= COMPRESS_MIN_BYTES) {
        this.enqueueClientStreamWork(streamId, true, async () => {
          try {
            const deflated = await deflateRawWeb(bytes);
            if (deflated.byteLength < bytes.byteLength * COMPRESS_MAX_RATIO) {
              this.sendBinaryOnLane(lane, FRAME_WS_TXT, streamId, deflated, true, bytes.byteLength);
              return;
            }
          } catch {}
          this.sendBinaryOnLane(lane, FRAME_WS_TXT, streamId, bytes, false, bytes.byteLength);
        });
        return;
      }
      this.enqueueClientStreamWork(streamId, false, () => {
        this.sendBinaryOnLane(lane, FRAME_WS_TXT, streamId, bytes, false, bytes.byteLength);
      });
      return;
    }
    const binary = new Uint8Array(data);
    this.enqueueClientStreamWork(streamId, false, () => {
      this.sendBinaryOnLane(lane, FRAME_WS_BIN, streamId, binary, false, binary.byteLength);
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
    const isHookPath = isWebhookHoldPath(url.pathname);
    if (isHookPath) {
      return method === "GET" || method === "POST" || method === "PUT" || method === "PATCH";
    }
    if (method !== "POST" && method !== "PUT" && method !== "PATCH") {
      return false;
    }
    return request.headers.get("x-backchat-hold-offline")?.trim() === "1";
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

    const internalSlug = request.headers.get("x-backchat-internal-slug")?.trim() ?? "";
    const internalWebhookEncPubKey =
      request.headers.get("x-backchat-internal-webhook-enc-pubkey")?.trim() ?? "";
    if (internalSlug.length > 0) {
      this.persistNodeMeta("slug", internalSlug);
    }
    if (internalWebhookEncPubKey.length > 0) {
      this.persistNodeMeta("webhook_enc_pub_key", internalWebhookEncPubKey);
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

    const effectiveEncPubKey = this.webhookEncPubKey;
    const effectiveSlug = this.nodeSlug ?? publicHost;
    let sealedEnvelopeJson: string | null = null;
    if (effectiveEncPubKey) {
      const sealed = await sealWebhookEnvelope({
        recipientX25519PubKeyBase64Url: effectiveEncPubKey,
        slug: effectiveSlug,
        method,
        path,
        headers,
        bodyBytes,
      });
      if (!sealed) {
        return jsonResponse({ error: "webhook_seal_failed" }, 500);
      }
      sealedEnvelopeJson = JSON.stringify(sealed);
    }

    if (sealedEnvelopeJson !== null) {
      this.sql.exec(
        "INSERT INTO held_webhooks (id, method, path, headers_json, body_b64, sealed_envelope, created_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
        id,
        method,
        path,
        "[]",
        "",
        sealedEnvelopeJson,
        now,
      );
    } else {
      const bodyB64 = bytesToBase64(bodyBytes);
      this.sql.exec(
        "INSERT INTO held_webhooks (id, method, path, headers_json, body_b64, sealed_envelope, created_at) VALUES (?, ?, ?, ?, ?, NULL, ?)",
        id,
        method,
        path,
        JSON.stringify(headers),
        bodyB64,
        now,
      );
    }

    const heldCount = this.getHeldWebhookCount();
    return jsonResponse({ queued: true, id, heldCount, sealed: sealedEnvelopeJson !== null }, 202);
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
          "SELECT id, method, path, headers_json, body_b64, sealed_envelope, created_at FROM held_webhooks ORDER BY created_at ASC",
        )
        .toArray();

      for (const row of rows) {
        if (!this.getHostSocket()) {
          break;
        }
        let outcome: { readonly status: number; readonly transportError: boolean };
        if (row.sealed_envelope !== null && row.sealed_envelope.length > 0) {
          const envelopeBytes = textEncoder.encode(row.sealed_envelope);
          const sealedHeaders: Array<TunnelHeaderEntry> = [
            [SEALED_WEBHOOK_HEADER, "1"],
            [SEALED_WEBHOOK_METHOD_HEADER, row.method],
            ["content-type", SEALED_WEBHOOK_CONTENT_TYPE],
            ["content-length", String(envelopeBytes.byteLength)],
          ];
          outcome = await this.dispatchBufferedHttp("POST", row.path, sealedHeaders, envelopeBytes);
        } else {
          let headers: Array<TunnelHeaderEntry> = [];
          try {
            const parsed: unknown = JSON.parse(row.headers_json);
            if (Array.isArray(parsed)) {
              headers = parsed as Array<TunnelHeaderEntry>;
            }
          } catch {}

          const bodyBytes = base64ToBytes(row.body_b64);
          outcome = await this.dispatchBufferedHttp(row.method, row.path, headers, bodyBytes);
        }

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
    const pathname = path.split("?")[0] ?? path;
    const target = this.getHostSocket(selectPreferredLaneForHttp(method, pathname));
    if (!target) {
      return { status: 503, transportError: true };
    }
    const { lane } = target;
    const id = this.allocateStreamId();
    this.streamLane.set(id, lane);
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
        this.sendControlOnLane(lane, {
          t: "http_err",
          id,
          status: 504,
          message: "Gateway timeout",
        });
        this.streamLane.delete(id);
        console.warn(
          JSON.stringify({
            event: "tunnel_timeout",
            kind: "http",
            slug: this.nodeSlug,
            lane,
            method,
            path: pathname,
          }),
        );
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

    if (!this.sendControlOnLane(lane, { t: "http_req", id, method, path, headers, hasBody })) {
      const stream = this.pendingHttp.get(id);
      if (stream) {
        clearTimeout(stream.timeoutId);
        this.pendingHttp.delete(id);
      }
      this.streamLane.delete(id);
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
        this.hasHostCap(CAP_DEFLATE_RAW, lane) &&
        isCompressibleContentType(contentType, contentEncoding);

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
            sentOk = this.sendBinaryOnLane(
              lane,
              FRAME_HTTP_REQ_BODY,
              id,
              deflated,
              true,
              slice.byteLength,
            );
          } else {
            sentOk = this.sendBinaryOnLane(
              lane,
              FRAME_HTTP_REQ_BODY,
              id,
              slice,
              false,
              slice.byteLength,
            );
          }
        } else {
          sentOk = this.sendBinaryOnLane(
            lane,
            FRAME_HTTP_REQ_BODY,
            id,
            slice,
            false,
            slice.byteLength,
          );
        }
        if (!sentOk) {
          const stream = this.pendingHttp.get(id);
          if (stream) {
            clearTimeout(stream.timeoutId);
            this.pendingHttp.delete(id);
          }
          this.streamLane.delete(id);
          return { status: 502, transportError: true };
        }
      }
      this.sendControlOnLane(lane, { t: "http_req_end", id });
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
      this.hostGeneration += 1;
      this.p2pStore.clearHostAdvertisement();
      this.warmBootstrap = null;
      this.wellKnownEnvCache = null;
      this.resolveHostConnectWaiters(false);
      this.teardownAllHostLanes(4003, "Tunnel node revoked", 404, { markDisconnected: true });
      if (this.sql) {
        this.sql.exec("DELETE FROM held_webhooks");
      }
      this.webhookReplayAttempts.clear();
      return jsonResponse({ ok: true });
    }
    if (url.pathname === "/__tunnel/warm-bootstrap") {
      if (request.method === "PUT") {
        const raw = new Uint8Array(await request.arrayBuffer());
        if (raw.byteLength === 0 || raw.byteLength > WARM_BOOTSTRAP_MAX_BYTES) {
          return jsonResponse({ error: "warm_bootstrap_size_invalid" }, 413);
        }
        const encrypted = request.headers.get("x-backchat-warm-encrypted") === "1";
        if (!encrypted) {
          return jsonResponse({ error: "warm_bootstrap_must_be_encrypted" }, 400);
        }
        const seqHeader = Number(request.headers.get("x-backchat-warm-seq") ?? "0");
        const seq = Number.isInteger(seqHeader) && seqHeader >= 0 ? seqHeader : 0;
        this.warmBootstrap = {
          seq,
          contentType: request.headers.get("content-type") ?? "application/octet-stream",
          encoding: request.headers.get("content-encoding"),
          encrypted: true,
          body: raw,
          updatedAt: Date.now(),
        };
        return jsonResponse({ ok: true, seq, bytes: raw.byteLength });
      }
      if (request.method === "DELETE") {
        this.warmBootstrap = null;
        return jsonResponse({ ok: true });
      }
      return jsonResponse({ error: "method_not_allowed" }, 405);
    }
    if (url.pathname === "/__backchat/warm-bootstrap" && request.method === "GET") {
      const hasAuth =
        Boolean(request.headers.get("authorization")) || Boolean(request.headers.get("cookie"));
      if (!hasAuth) {
        return jsonResponse({ error: "unauthorized" }, 401);
      }
      const entry = this.warmBootstrap;
      if (!entry || !entry.encrypted || Date.now() - entry.updatedAt > WARM_BOOTSTRAP_TTL_MS) {
        this.warmBootstrap = null;
        return new Response(null, { status: 204, headers: { "cache-control": "no-store" } });
      }
      const headers = new Headers({
        "content-type": entry.contentType,
        "cache-control": "no-store",
        "x-backchat-warm-seq": String(entry.seq),
        "x-backchat-warm-encrypted": "1",
        "x-backchat-warm-age-ms": String(Math.max(0, Date.now() - entry.updatedAt)),
      });
      if (entry.encoding) {
        headers.set("content-encoding", entry.encoding);
      }
      return new Response(new Uint8Array(entry.body), { status: 200, headers });
    }
    if (url.pathname.startsWith("/__tunnel/p2p/")) {
      return handleP2pInternalRequest(request, this.p2pStore, (signal) => {
        const target = this.getHostSocket("interactive");
        if (!target) {
          return false;
        }
        try {
          target.socket.send(JSON.stringify(signal));
          return true;
        } catch {
          return false;
        }
      });
    }
    if (url.pathname === "/__tunnel/status" && request.method === "GET") {
      const lanes = this.getOpenLanes();
      this.syncClientSocketsFromHibernation();
      const connectedAt = this.getLatestHostConnectedAt();
      const savedBytes = Math.max(
        0,
        this.rawBytesIn + this.rawBytesOut - (this.wireBytesIn + this.wireBytesOut),
      );
      return jsonResponse({
        online: lanes.length > 0,
        lanes,
        resumableSessions: this.resumableSessions.size,
        connectedAt: connectedAt === null ? null : new Date(connectedAt).toISOString(),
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
        takeoverRejectCount: this.takeoverRejectCount,
        lastTakeoverAttemptAt:
          this.lastTakeoverAttemptAt === null
            ? null
            : new Date(this.lastTakeoverAttemptAt).toISOString(),
        webhookSealed: this.webhookEncPubKey !== null,
        p2p: this.p2pStore.getStats(),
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

    const edgePreflight = maybeHandleEdgeCorsPreflight(request, url.pathname);
    if (edgePreflight) {
      return edgePreflight;
    }

    const publicHost = request.headers.get("x-backchat-public-host") ?? url.host;
    const isWsUpgrade = request.headers.get("upgrade")?.toLowerCase() === "websocket";
    const preferredLane: TunnelLane = isWsUpgrade
      ? "interactive"
      : selectPreferredLaneForHttp(
          request.method,
          url.pathname,
          request.headers.get("x-backchat-lane"),
        );
    let target = this.getHostSocket(preferredLane);
    let waitMs = 0;
    if (!target) {
      const waitStartedAt = Date.now();
      const reconnected = await this.waitForHostReconnect();
      waitMs = Date.now() - waitStartedAt;
      target = reconnected ? this.getHostSocket(preferredLane) : null;
    }

    if (!target) {
      if (this.shouldHoldOfflineWebhook(request, url)) {
        return this.holdOfflineWebhook(request, url, publicHost);
      }
      console.warn(
        JSON.stringify({
          event: "tunnel_offline",
          slug: this.nodeSlug,
          method: request.method.toUpperCase(),
          path: url.pathname,
          isWsUpgrade,
          preferredLane,
          waitMs,
          revoked: this.revoked,
        }),
      );
      return jsonResponse(
        {
          error: "tunnel_offline",
          message: "Target machine tunnel is currently offline.",
        },
        503,
      );
    }

    this.totalRequests += 1;
    if (isWsUpgrade) {
      return this.handleClientWebSocket(request, url, publicHost, target.lane);
    }

    const method = request.method.toUpperCase();
    const isWellKnownEnvCandidate =
      (method === "GET" || method === "HEAD") &&
      url.pathname === WELL_KNOWN_ENV_PATH &&
      url.search === "" &&
      !request.headers.has("range");

    if (isWellKnownEnvCandidate) {
      const bypassCache =
        request.headers.get("cache-control")?.toLowerCase().includes("no-cache") ?? false;
      const cached = this.wellKnownEnvCache;
      if (
        !bypassCache &&
        cached &&
        cached.hostGeneration === this.hostGeneration &&
        Date.now() - cached.cachedAt <= WELL_KNOWN_ENV_CACHE_TTL_MS
      ) {
        const hitHeaders = new Headers();
        for (const [name, value] of cached.headers) {
          hitHeaders.append(name, value);
        }
        hitHeaders.set("x-backchat-env-cache", "HIT");
        hitHeaders.set("x-backchat-env-age-ms", String(Math.max(0, Date.now() - cached.cachedAt)));
        if (method === "HEAD") {
          hitHeaders.set("content-length", String(cached.body.byteLength));
        }
        return new Response(method === "HEAD" ? null : cached.body, {
          status: 200,
          headers: hitHeaders,
        });
      }

      const expectedGeneration = this.hostGeneration;
      const response = await this.handleClientHttp(request, url, publicHost, target.lane);
      if (method === "GET" && response.status === 200 && response.body) {
        const contentType = response.headers.get("content-type")?.toLowerCase() ?? "";
        const acao = response.headers.get("access-control-allow-origin");
        const vary = response.headers.get("vary")?.toLowerCase() ?? "";
        const cacheControl = response.headers.get("cache-control")?.toLowerCase() ?? "";
        const cacheable =
          contentType.includes("application/json") &&
          !response.headers.has("set-cookie") &&
          !cacheControl.includes("private") &&
          (!acao || acao === "*") &&
          !vary.includes("origin");

        if (cacheable) {
          const cachedHeaders: Array<TunnelHeaderEntry> = [];
          for (const headerName of [
            "content-type",
            "access-control-allow-origin",
            "vary",
            "etag",
            "cache-control",
          ]) {
            const val = response.headers.get(headerName);
            if (val !== null) {
              cachedHeaders.push([headerName, val]);
            }
          }
          const cacheClone = response.clone();
          const populate = (async () => {
            try {
              const buf = await cacheClone.arrayBuffer();
              if (
                buf.byteLength === 0 ||
                buf.byteLength > WELL_KNOWN_ENV_CACHE_MAX_BYTES ||
                this.hostGeneration !== expectedGeneration ||
                !this.getHostSocket()
              ) {
                return;
              }
              this.wellKnownEnvCache = {
                body: buf,
                headers: cachedHeaders,
                cachedAt: Date.now(),
                hostGeneration: expectedGeneration,
              };
            } catch {
              // Ignore aborted/errored response streams when warming descriptor cache.
            }
          })();
          if (this.ctx && typeof this.ctx.waitUntil === "function") {
            this.ctx.waitUntil(populate);
          } else {
            void populate;
          }
          try {
            response.headers.set("x-backchat-env-cache", "MISS");
          } catch {}
        }
      }
      return response;
    }

    return this.handleClientHttp(request, url, publicHost, target.lane);
  }

  private allocateStreamId(): number {
    this.syncClientSocketsFromHibernation();
    let attempts = 0;
    while (attempts < 1024) {
      const id = this.nextStreamId;
      this.nextStreamId = this.nextStreamId >= 0x7fffffff ? 1 : this.nextStreamId + 1;
      if (
        !this.pendingHttp.has(id) &&
        !this.pendingWs.has(id) &&
        !this.activeWs.has(id) &&
        !this.resumableByStreamId.has(id) &&
        !this.streamLane.has(id)
      ) {
        return id;
      }
      attempts += 1;
    }
    throw new Error("Exhausted concurrent tunnel stream IDs");
  }

  private sendControlOnLane(lane: TunnelLane, message: TunnelControlMessage): boolean {
    this.syncHostSocketsFromHibernation();
    const host = this.hostSockets.get(lane);
    if (!isSocketOpen(host)) {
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

  private sendBinaryOnLane(
    lane: TunnelLane,
    frameType: number,
    streamId: number,
    payload: Uint8Array,
    compressed = false,
    rawByteLength = payload.byteLength,
  ): boolean {
    this.syncHostSocketsFromHibernation();
    const host = this.hostSockets.get(lane);
    if (!isSocketOpen(host)) {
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

  private acceptClientSocket(
    server: WebSocket,
    streamId: number,
    lane: TunnelLane,
    resumeId?: string,
  ): void {
    const attachment: ClientWsAttachment = {
      role: "client",
      streamId,
      lane,
      ...(resumeId ? { resumeId } : {}),
    };
    if (this.ctx && typeof this.ctx.acceptWebSocket === "function") {
      this.ctx.acceptWebSocket(server, ["client", String(streamId)]);
      writeWsAttachment(server, attachment);
    } else {
      server.accept();
      writeWsAttachment(server, attachment);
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
  }

  private handleHostConnect(request: Request): Response {
    if (request.headers.get("upgrade")?.toLowerCase() !== "websocket") {
      return jsonResponse({ error: "websocket_upgrade_required" }, 426);
    }

    const lane = parseTunnelLane(request.headers.get("x-backchat-lane"));
    this.syncHostSocketsFromHibernation();

    const internalSlug = request.headers.get("x-backchat-internal-slug")?.trim() ?? "";
    const internalWebhookEncPubKey =
      request.headers.get("x-backchat-internal-webhook-enc-pubkey")?.trim() ?? "";
    const internalPopBound = request.headers.get("x-backchat-internal-pop-bound") === "1";
    const reportSecurityState = request.headers.get("x-backchat-internal-report-security") === "1";
    if (internalSlug.length > 0) {
      this.persistNodeMeta("slug", internalSlug);
    }
    if (internalWebhookEncPubKey.length > 0) {
      this.persistNodeMeta("webhook_enc_pub_key", internalWebhookEncPubKey);
    }

    const incomingInstanceId = request.headers.get("x-backchat-instance-id")?.trim() ?? "";
    const incomingClientIpHash =
      request.headers.get("x-backchat-internal-client-ip-hash")?.trim() ?? "";

    // Anti-hijack guard: if another host process from a different network currently holds an active
    // session, block silent takeover and alert the legitimate online host.
    if (incomingInstanceId.length > 0 && incomingClientIpHash.length > 0) {
      for (const activeLane of TUNNEL_LANES) {
        const activeSocket = this.hostSockets.get(activeLane);
        if (!isSocketOpen(activeSocket)) {
          continue;
        }
        const activeInstanceId = this.hostInstanceIdByLane.get(activeLane) ?? "";
        const activeIpHash = this.hostClientIpHashByLane.get(activeLane) ?? "";
        if (
          activeInstanceId.length > 0 &&
          activeIpHash.length > 0 &&
          activeInstanceId !== incomingInstanceId &&
          activeIpHash !== incomingClientIpHash
        ) {
          const alertAt = Date.now();
          this.takeoverRejectCount += 1;
          this.lastTakeoverAttemptAt = alertAt;
          this.sendControlOnLane(activeLane, {
            t: "security_alert",
            code: "takeover_blocked",
            message:
              "Blocked tunnel connection attempt from another network while this machine is online.",
            at: alertAt,
          });
          return jsonResponse(
            {
              error: "tunnel_session_conflict",
              message: "Another host session is currently active for this tunnel node.",
            },
            409,
          );
        }
      }
    }

    const hadPriorLaneConnection =
      this.hasConnectedLaneOnce.has(lane) ||
      this.hostSockets.has(lane) ||
      this.lastDisconnectedAt !== null;
    if (hadPriorLaneConnection) {
      this.reconnectCount += 1;
    }
    this.hasConnectedLaneOnce.add(lane);
    this.revoked = false;
    this.hostGeneration += 1;
    this.wellKnownEnvCache = null;

    // Tear down ONLY any previous host socket on THAT SAME lane.
    this.teardownHostLane(lane, 4001, "Replaced by newer tunnel connection", 503, {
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
    this.hostCapsByLane.set(lane, caps);
    this.hostConnectedAtByLane.set(lane, now);
    if (incomingInstanceId.length > 0) {
      this.hostInstanceIdByLane.set(lane, incomingInstanceId);
    } else {
      this.hostInstanceIdByLane.delete(lane);
    }
    if (incomingClientIpHash.length > 0) {
      this.hostClientIpHashByLane.set(lane, incomingClientIpHash);
    } else {
      this.hostClientIpHashByLane.delete(lane);
    }
    this.hostSockets.set(lane, server);

    const hostAttachment: HostWsAttachment = {
      role: "host",
      lane,
      connectedAt: now,
      colo: this.colo,
      caps: Array.from(caps),
      ...(this.rttMs !== null ? { rttMs: this.rttMs } : {}),
      reconnectCount: this.reconnectCount,
      ...(incomingInstanceId.length > 0 ? { instanceId: incomingInstanceId } : {}),
      ...(incomingClientIpHash.length > 0 ? { clientIpHash: incomingClientIpHash } : {}),
    };

    if (this.ctx && typeof this.ctx.acceptWebSocket === "function") {
      this.ctx.acceptWebSocket(server, ["host", `lane:${lane}`]);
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

    if (reportSecurityState) {
      this.sendControlOnLane(lane, {
        t: "node_security",
        popBound: internalPopBound,
        webhookSealed: this.webhookEncPubKey !== null,
      });
    }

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

  private teardownHostLane(
    lane: TunnelLane,
    closeCode: number,
    reason: string,
    httpStatus: number,
    options: { readonly markDisconnected: boolean; readonly alreadyClosedSocket?: WebSocket } = {
      markDisconnected: true,
    },
  ): void {
    const existing = this.hostSockets.get(lane);
    const connectedAt = this.hostConnectedAtByLane.get(lane) ?? null;
    this.hostSockets.delete(lane);
    this.hostConnectedAtByLane.delete(lane);
    this.hostCapsByLane.delete(lane);
    this.hostInstanceIdByLane.delete(lane);
    this.hostClientIpHashByLane.delete(lane);

    if (options.markDisconnected && this.hostSockets.size === 0) {
      this.lastDisconnectedAt = Date.now();
      this.hostGeneration += 1;
      this.wellKnownEnvCache = null;
    }
    if (existing && existing !== options.alreadyClosedSocket) {
      try {
        existing.close(sanitizeWebSocketCloseCode(closeCode), reason);
      } catch {}
    }

    let abortedPendingHttp = 0;
    for (const [id, stream] of this.pendingHttp) {
      if ((this.streamLane.get(id) ?? "interactive") !== lane) {
        continue;
      }
      abortedPendingHttp += 1;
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
      this.streamLane.delete(id);
      this.streamQueues.delete(id);
      this.clientStreamQueues.delete(id);
    }

    let abortedPendingWs = 0;
    for (const [id, pending] of this.pendingWs) {
      if (pending.lane !== lane) {
        continue;
      }
      abortedPendingWs += 1;
      clearTimeout(pending.timeoutId);
      pending.resolve(jsonResponse({ error: "tunnel_disconnected", message: reason }, httpStatus));
      this.pendingWs.delete(id);
      this.streamLane.delete(id);
      this.streamQueues.delete(id);
      this.clientStreamQueues.delete(id);
    }

    for (const session of Array.from(this.resumableSessions.values())) {
      if ((this.streamLane.get(session.streamId) ?? "interactive") !== lane) {
        continue;
      }
      const streamId = session.streamId;
      this.cleanupResumableSession(session.sessionId, {
        notifyHost: false,
        closeCode: 1001,
        closeReason: reason,
      });
      this.streamQueues.delete(streamId);
      this.clientStreamQueues.delete(streamId);
    }

    this.syncClientSocketsFromHibernation();
    let closedActiveWs = 0;
    for (const [id, ws] of this.activeWs) {
      if ((this.streamLane.get(id) ?? "interactive") !== lane) {
        continue;
      }
      closedActiveWs += 1;
      try {
        ws.close(1001, reason.slice(0, 120));
      } catch {}
      this.activeWs.delete(id);
      this.streamLane.delete(id);
      this.streamQueues.delete(id);
      this.clientStreamQueues.delete(id);
    }

    for (const [id, boundLane] of this.streamLane) {
      if (boundLane === lane) {
        this.streamLane.delete(id);
        this.streamQueues.delete(id);
        this.clientStreamQueues.delete(id);
      }
    }

    if (options.markDisconnected && (existing || connectedAt !== null)) {
      console.warn(
        JSON.stringify({
          event: "host_ws_closed",
          slug: this.nodeSlug,
          lane,
          code: closeCode,
          reason: reason.slice(0, 160),
          httpStatus,
          connectedMs: connectedAt === null ? null : Math.max(0, Date.now() - connectedAt),
          abortedPendingHttp,
          abortedPendingWs,
          closedActiveWs,
          remainingLanes: this.hostSockets.size,
        }),
      );
    }
  }

  private teardownAllHostLanes(
    closeCode: number,
    reason: string,
    httpStatus: number,
    options: { readonly markDisconnected: boolean } = { markDisconnected: true },
  ): void {
    this.syncHostSocketsFromHibernation();
    for (const lane of TUNNEL_LANES) {
      this.teardownHostLane(lane, closeCode, reason, httpStatus, options);
    }
    if (this.ctx && typeof this.ctx.getWebSockets === "function") {
      for (const ws of this.ctx.getWebSockets("host")) {
        try {
          ws.close(sanitizeWebSocketCloseCode(closeCode), reason);
        } catch {}
      }
    }
  }

  private onHostMessage(source: WebSocket, lane: TunnelLane, raw: string | ArrayBuffer): void {
    if (this.hostSockets.get(lane) !== source) {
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
          this.deliverHostWsBinary(frame.streamId, payload);
          return;
        }
        if (frame.frameType === FRAME_WS_TXT) {
          this.deliverHostWsText(frame.streamId, textDecoder.decode(payload), payload.byteLength);
          return;
        }
        if (frame.frameType === FRAME_WS_TXT_BATCH) {
          const batch = decodeWsTextBatch(payload);
          if (!batch) {
            return;
          }
          for (const msgBytes of batch) {
            this.deliverHostWsText(
              frame.streamId,
              textDecoder.decode(msgBytes),
              msgBytes.byteLength,
            );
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
              this.sendControlOnLane(lane, { t: "http_res_cancel", id: frame.streamId });
              this.streamLane.delete(frame.streamId);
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
        if (
          typeof message.rttMs === "number" &&
          Number.isFinite(message.rttMs) &&
          message.rttMs >= 0 &&
          message.rttMs < 60_000
        ) {
          this.rttMs = Math.round(message.rttMs);
          this.persistHostAttachment(lane, source);
        }
        this.sendControlOnLane(
          lane,
          message.ts !== undefined ? { t: "pong", ts: message.ts } : { t: "pong" },
        );
        return;
      }
      case "pong": {
        if (typeof message.ts === "number" && Number.isFinite(message.ts)) {
          const sample = Date.now() - message.ts;
          if (sample >= 0 && sample < 60_000) {
            this.rttMs = Math.round(sample);
            this.persistHostAttachment(lane, source);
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
            this.streamLane.delete(message.id);
            stream.resolveResponse(new Response(null, { status: message.status, headers }));
            return;
          }

          const body = new ReadableStream<Uint8Array>({
            start: (controller) => {
              stream.bodyController = controller;
            },
            cancel: () => {
              this.pendingHttp.delete(message.id);
              this.sendControlOnLane(lane, {
                t: "http_res_cancel",
                id: message.id,
              });
              this.streamLane.delete(message.id);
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
          this.streamLane.delete(message.id);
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
          this.streamLane.delete(message.id);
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
            this.sendControlOnLane(lane, {
              t: "ws_close",
              id: message.id,
              code: 1000,
              reason: "Stale upgrade",
            });
            this.streamLane.delete(message.id);
            return;
          }
          clearTimeout(pending.timeoutId);
          this.pendingWs.delete(message.id);

          const pair = new WebSocketPair();
          const client = pair[0];
          const server = pair[1];
          this.activeWs.set(message.id, server);
          this.acceptClientSocket(server, message.id, pending.lane, pending.resumeId);

          const headers = buildWorkerResponseHeaders(message.headers ?? []);
          if (message.protocol) {
            headers.set("sec-websocket-protocol", message.protocol);
          }

          if (pending.resumeId) {
            if (this.resumableSessions.has(pending.resumeId)) {
              this.cleanupResumableSession(pending.resumeId, {
                notifyHost: true,
                closeCode: 1001,
                closeReason: "Replaced by newer resumable session",
              });
            }
            const session: ResumableWsSession = {
              sessionId: pending.resumeId,
              streamId: message.id,
              ...(message.protocol ? { protocol: message.protocol } : {}),
              clientWs: server,
              nextSeq: 1,
              oldestSeq: 1,
              buffer: [],
              bufferedBytes: 0,
              detachTimer: null,
            };
            this.resumableSessions.set(pending.resumeId, session);
            this.resumableByStreamId.set(message.id, session);
            headers.set("x-backchat-resumed", "0");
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
          this.streamLane.delete(message.id);
          const headers =
            Array.isArray(message.headers) && message.headers.length > 0
              ? buildWorkerResponseHeaders(message.headers)
              : undefined;
          pending.resolve(
            new Response(message.message ?? "WebSocket upgrade rejected", {
              status: message.status || 403,
              ...(headers ? { headers } : {}),
            }),
          );
        });
        return;
      }
      case "ws_txt": {
        this.enqueueStreamWork(message.id, false, () => {
          this.deliverHostWsText(message.id, message.data);
        });
        return;
      }
      case "ws_close": {
        this.enqueueStreamWork(message.id, false, () => {
          const session = this.resumableByStreamId.get(message.id);
          if (session) {
            this.cleanupResumableSession(session.sessionId, {
              notifyHost: false,
              closeCode: message.code,
              closeReason: message.reason,
            });
            return;
          }
          const clientWs = this.getClientSocket(message.id);
          this.activeWs.delete(message.id);
          this.streamLane.delete(message.id);
          if (!clientWs) {
            return;
          }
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
    lane: TunnelLane,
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
    this.streamLane.set(id, lane);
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
      this.sendControlOnLane(lane, { t: "http_res_cancel", id });
      this.streamLane.delete(id);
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
        this.sendControlOnLane(lane, {
          t: "http_err",
          id,
          status: 504,
          message: "Gateway timeout",
        });
        this.streamLane.delete(id);
        console.warn(
          JSON.stringify({
            event: "tunnel_timeout",
            kind: "http",
            slug: this.nodeSlug,
            lane,
            method,
            path: url.pathname,
          }),
        );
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

    if (!this.sendControlOnLane(lane, { t: "http_req", id, method, path, headers, hasBody })) {
      const stream = this.pendingHttp.get(id);
      if (stream) {
        clearTimeout(stream.timeoutId);
        this.pendingHttp.delete(id);
      }
      this.streamLane.delete(id);
      return jsonResponse({ error: "tunnel_offline" }, 503);
    }

    if (hasBody && request.body) {
      const canCompressReqBody =
        this.hasHostCap(CAP_DEFLATE_RAW, lane) &&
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
            this.sendControlOnLane(lane, {
              t: "http_err",
              id,
              status: 413,
              message: "Payload too large",
            });
            this.streamLane.delete(id);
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
                sentOk = this.sendBinaryOnLane(
                  lane,
                  FRAME_HTTP_REQ_BODY,
                  id,
                  deflated,
                  true,
                  slice.byteLength,
                );
              } else {
                sentOk = this.sendBinaryOnLane(
                  lane,
                  FRAME_HTTP_REQ_BODY,
                  id,
                  slice,
                  false,
                  slice.byteLength,
                );
              }
            } else {
              sentOk = this.sendBinaryOnLane(
                lane,
                FRAME_HTTP_REQ_BODY,
                id,
                slice,
                false,
                slice.byteLength,
              );
            }
            if (!sentOk) {
              throw new Error("Host tunnel closed during request upload");
            }
          }
        }
        this.sendControlOnLane(lane, { t: "http_req_end", id });
      } catch {
        const stream = this.pendingHttp.get(id);
        if (stream && !stream.resolved) {
          clearTimeout(stream.timeoutId);
          this.pendingHttp.delete(id);
          this.streamLane.delete(id);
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
    lane: TunnelLane,
  ): Promise<Response> {
    const resumeIdRaw =
      url.searchParams.get("bc_resume")?.trim() ||
      request.headers.get("x-backchat-resume-id")?.trim() ||
      "";
    const resumeId = RESUME_ID_RE.test(resumeIdRaw) ? resumeIdRaw : null;

    const ackRaw =
      url.searchParams.get("bc_ack")?.trim() ||
      request.headers.get("x-backchat-resume-ack")?.trim() ||
      "";
    let ack: number | null = null;
    if (ackRaw.length > 0) {
      const parsed = Number(ackRaw);
      if (Number.isFinite(parsed) && parsed >= 0) {
        ack = Math.floor(parsed);
      }
    }

    // Strip bc_resume and bc_ack before forwarding path to Mac upstream.
    const upstreamUrl = new URL(url.toString());
    upstreamUrl.searchParams.delete("bc_resume");
    upstreamUrl.searchParams.delete("bc_ack");
    const path = `${upstreamUrl.pathname}${upstreamUrl.search}`;

    // Resume Fast Path
    if (resumeId !== null && this.resumableSessions.has(resumeId)) {
      const session = this.resumableSessions.get(resumeId)!;
      const boundLane = this.streamLane.get(session.streamId);
      this.syncHostSocketsFromHibernation();
      const hostAlive = boundLane !== undefined && isSocketOpen(this.hostSockets.get(boundLane));
      const canResume =
        ack !== null && hostAlive && ack >= session.oldestSeq - 1 && ack < session.nextSeq;

      if (canResume && boundLane !== undefined && ack !== null) {
        if (session.detachTimer !== null) {
          clearTimeout(session.detachTimer);
          session.detachTimer = null;
        }
        const oldClientWs = session.clientWs;
        const pair = new WebSocketPair();
        const client = pair[0];
        const server = pair[1];

        // Bind new socket before closing old socket so Make-Before-Break close event is ignored.
        session.clientWs = server;
        this.activeWs.set(session.streamId, server);
        this.acceptClientSocket(server, session.streamId, boundLane, resumeId);

        if (oldClientWs && oldClientWs !== server) {
          try {
            if (isSocketOpen(oldClientWs)) {
              oldClientWs.close(4001, "Resumed by newer client socket");
            }
          } catch {}
        }

        for (const frame of session.buffer) {
          if (frame.seq > ack) {
            try {
              server.send(frame.data);
            } catch {
              break;
            }
          }
        }

        const headers = new Headers({
          "x-backchat-resumed": "1",
          "x-backchat-resume-seq": String(session.nextSeq - 1),
        });
        if (session.protocol) {
          headers.set("sec-websocket-protocol", session.protocol);
        }
        return new Response(null, {
          status: 101,
          webSocket: client,
          headers,
        });
      }

      // Stale, overflowed, or fresh restart for same resumeId: tear down old session and open fresh.
      this.cleanupResumableSession(resumeId, {
        notifyHost: true,
        closeCode: 1001,
        closeReason: "Resumable session reset",
      });
    }

    const id = this.allocateStreamId();
    this.streamLane.set(id, lane);
    const headers = extractForwardedRequestHeaders(request, publicHost);
    const protocols = parseRequestedProtocols(request.headers.get("sec-websocket-protocol"));

    const upgradePromise = new Promise<Response>((resolve) => {
      const timeoutId = setTimeout(() => {
        if (!this.pendingWs.delete(id)) {
          return;
        }
        this.sendControlOnLane(lane, {
          t: "ws_close",
          id,
          code: 1001,
          reason: "Upgrade timed out",
        });
        this.streamLane.delete(id);
        console.warn(
          JSON.stringify({
            event: "tunnel_timeout",
            kind: "ws",
            slug: this.nodeSlug,
            lane,
            path: url.pathname,
          }),
        );
        resolve(jsonResponse({ error: "websocket_upgrade_timeout" }, 504));
      }, WS_OPEN_TIMEOUT_MS);

      this.pendingWs.set(id, {
        id,
        lane,
        ...(resumeId ? { resumeId } : {}),
        resolve,
        timeoutId,
      });
    });

    const sent = this.sendControlOnLane(lane, {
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
      this.streamLane.delete(id);
      return jsonResponse({ error: "tunnel_offline" }, 503);
    }

    return upgradePromise;
  }
}
