import {
  AuthAccessTokenType,
  AuthEnvironmentBootstrapTokenType,
  AuthStandardClientScopes,
  AuthTokenExchangeGrantType,
  authScopeResponse,
  ORCHESTRATION_PROTOCOL_VERSION,
  PAIRING_CODE_ALPHABET,
  PAIRING_CODE_LENGTH,
  type EnvironmentId,
  type ExecutionEnvironmentDescriptor,
} from "@t3tools/contracts";

import { buildShareablePairingUrl } from "../connection/sharePairingLink";
import type { MobileLocalRuntimeController } from "./mobileLocalRuntimeController";

export const DEFAULT_MOBILE_TUNNEL_RELAY_URL = "https://api.backchat.openma.ai";

const FRAME_HTTP_REQ_BODY = 0x01;
const FRAME_HTTP_RES_BODY = 0x02;
const PAIR_CODE_TTL_MS = 15 * 60 * 1_000;
const SESSION_TTL_MS = 12 * 60 * 60 * 1_000;
const WS_TICKET_TTL_MS = 60 * 1_000;
const SESSION_COOKIE_NAME = "t3_mobile_session";
const MAX_HTTP_BODY_BYTES = 8 * 1024 * 1024;
const HTTP_CHUNK_BYTES = 48 * 1024;

const enc = new TextEncoder();
const dec = new TextDecoder();

export type MobileTunnelHeaderEntry = readonly [name: string, value: string];

export interface MobileTunneledHttpRequest {
  readonly method: string;
  readonly path: string;
  readonly headers: ReadonlyArray<MobileTunnelHeaderEntry>;
  readonly bodyBytes: Uint8Array;
}

export interface MobileTunneledHttpResponse {
  readonly status: number;
  readonly headers: ReadonlyArray<MobileTunnelHeaderEntry>;
  readonly bodyBytes: Uint8Array;
}

export interface MobileTunnelHostSnapshot {
  readonly enabled: boolean;
  readonly status: "idle" | "registering" | "connecting" | "connected" | "error";
  readonly relayUrl: string;
  readonly publicUrl: string | null;
  readonly slug: string | null;
  readonly environmentId: string;
  readonly label: string;
  readonly pairCode: string | null;
  readonly pairUrl: string | null;
  readonly pairExpiresAtMs: number | null;
  readonly activeSessions: number;
  readonly connectedWsClients: number;
  readonly handledRequests: number;
  readonly lastError: string | null;
}

interface ActivePairCode {
  readonly code: string;
  readonly expiresAtMs: number;
  consumed: boolean;
}

interface PairedSession {
  readonly token: string;
  readonly sessionId: string;
  readonly issuedAtMs: number;
  readonly expiresAtMs: number;
  readonly clientLabel: string;
}

interface IssuedWsTicket {
  readonly ticket: string;
  readonly sessionId: string;
  readonly expiresAtMs: number;
}

interface PendingInboundHttp {
  readonly id: number;
  readonly method: string;
  readonly path: string;
  readonly headers: ReadonlyArray<MobileTunnelHeaderEntry>;
  readonly chunks: Array<Uint8Array>;
  totalBytes: number;
}

export interface MobileWebSocketLike {
  readonly readyState: number;
  binaryType: string;
  send(data: string | ArrayBuffer | Uint8Array): void;
  close(code?: number, reason?: string): void;
  addEventListener(type: "open", listener: () => void): void;
  addEventListener(type: "message", listener: (event: { readonly data: unknown }) => void): void;
  addEventListener(type: "error", listener: () => void): void;
  addEventListener(
    type: "close",
    listener: (event: { readonly code?: number; readonly reason?: string }) => void,
  ): void;
}

export type MobileWebSocketFactory = (
  url: string,
  headers: Record<string, string>,
) => MobileWebSocketLike;

type ReactNativeWebSocketCtor = new (
  url: string,
  protocols?: string | ReadonlyArray<string> | null,
  options?: { readonly headers?: Record<string, string> },
) => MobileWebSocketLike;

function defaultWebSocketFactory(
  url: string,
  headers: Record<string, string>,
): MobileWebSocketLike {
  const Ctor = globalThis.WebSocket as unknown as ReactNativeWebSocketCtor;
  return new Ctor(url, null, { headers });
}

function randomBytes(length: number): Uint8Array {
  const out = new Uint8Array(length);
  if (globalThis.crypto && typeof globalThis.crypto.getRandomValues === "function") {
    globalThis.crypto.getRandomValues(out);
    return out;
  }
  for (let i = 0; i < length; i += 1) {
    out[i] = Math.floor(Math.random() * 256);
  }
  return out;
}

export function generateMobilePairCode(): string {
  const bytes = randomBytes(PAIRING_CODE_LENGTH);
  let code = "";
  for (const b of bytes) {
    code += PAIRING_CODE_ALPHABET[b % PAIRING_CODE_ALPHABET.length]!;
  }
  return code;
}

function randomBase64Url(numBytes: number): string {
  const bytes = randomBytes(numBytes);
  let bin = "";
  for (const b of bytes) bin += String.fromCharCode(b);
  return globalThis.btoa(bin).replaceAll("+", "-").replaceAll("/", "_").replaceAll("=", "");
}

export function formatPairCodeDisplay(code: string): string {
  const clean = code.trim().toUpperCase();
  if (clean.length === 12) {
    return `${clean.slice(0, 4)}-${clean.slice(4, 8)}-${clean.slice(8, 12)}`;
  }
  return clean;
}

export function encodeTunnelBinaryFrame(
  frameType: number,
  streamId: number,
  payload: Uint8Array,
): Uint8Array {
  const out = new Uint8Array(5 + payload.byteLength);
  out[0] = frameType & 0x7f;
  const view = new DataView(out.buffer, out.byteOffset, out.byteLength);
  view.setUint32(1, streamId >>> 0, false);
  out.set(payload, 5);
  return out;
}

export function decodeTunnelBinaryFrame(
  bytes: Uint8Array,
): { readonly frameType: number; readonly streamId: number; readonly payload: Uint8Array } | null {
  if (bytes.byteLength < 5) return null;
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  return {
    frameType: bytes[0]! & 0x7f,
    streamId: view.getUint32(1, false),
    payload: bytes.subarray(5),
  };
}

function concatBytes(chunks: ReadonlyArray<Uint8Array>, totalBytes: number): Uint8Array {
  if (chunks.length === 0) return new Uint8Array(0);
  if (chunks.length === 1) return chunks[0]!;
  const out = new Uint8Array(totalBytes);
  let offset = 0;
  for (const chunk of chunks) {
    out.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return out;
}

function getHeader(headers: ReadonlyArray<MobileTunnelHeaderEntry>, name: string): string | null {
  const needle = name.toLowerCase();
  for (const [k, v] of headers) {
    if (k.toLowerCase() === needle) return v;
  }
  return null;
}

function extractCookie(cookieHeader: string | null, name: string): string | null {
  if (!cookieHeader) return null;
  for (const part of cookieHeader.split(";")) {
    const idx = part.indexOf("=");
    if (idx < 0) continue;
    if (part.slice(0, idx).trim() === name) {
      return part.slice(idx + 1).trim() || null;
    }
  }
  return null;
}

function jsonResponse(
  status: number,
  body: unknown,
  extraHeaders: ReadonlyArray<MobileTunnelHeaderEntry> = [],
): MobileTunneledHttpResponse {
  return {
    status,
    headers: [
      ["content-type", "application/json; charset=utf-8"],
      ["cache-control", "no-store"],
      ["access-control-allow-origin", "*"],
      ["access-control-allow-headers", "authorization, content-type, dpop"],
      ["access-control-allow-methods", "GET, POST, OPTIONS"],
      ...extraHeaders,
    ],
    bodyBytes: enc.encode(JSON.stringify(body)),
  };
}

function buildPairLandingHtml(label: string): string {
  const safeLabel = label.replaceAll("<", "&lt;").replaceAll(">", "&gt;");
  // oxlint-disable-next-line t3code/no-untranslated-copy -- lightweight standalone HTML served over the device tunnel for direct browser QR scans
  return `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width,initial-scale=1" />
  <title>${safeLabel} · Mabox Mobile Sandbox</title>
  <style>
    body{font-family:-apple-system,system-ui,sans-serif;background:#090b10;color:#e5e7eb;margin:0;padding:20px}
    .card{max-width:680px;margin:0 auto;background:#111622;border:1px solid #263044;border-radius:14px;padding:18px}
    h1{font-size:18px;margin:0 0 8px}
    p{font-size:13px;color:#9ca3af;margin:0 0 12px}
    button{background:#2563eb;color:#fff;border:0;border-radius:8px;padding:8px 12px;font-size:13px;cursor:pointer;margin-right:8px}
    pre{background:#090b10;border:1px solid #1f2937;border-radius:8px;padding:12px;font-size:12px;overflow:auto;white-space:pre-wrap}
  </style>
</head>
<body>
  <div class="card">
    <h1>${safeLabel}</h1>
    <p>Paired directly to this iPhone/iPad on-device Mabox Rust Wasm sandbox via Backchat Tunnel.</p>
    <div style="margin-bottom:12px">
      <button id="btn-list">List Sandboxes</button>
      <button id="btn-fork">O(1) CoW Fork</button>
      <button id="btn-tar">Export Upper Tar</button>
    </div>
    <pre id="out">Exchanging one-time pair code…</pre>
  </div>
  <script>
  (async () => {
    const out = document.getElementById("out");
    const hash = new URLSearchParams(location.hash.replace(/^#/, ""));
    const token = hash.get("token") || new URLSearchParams(location.search).get("token") || "";
    let bearer = sessionStorage.getItem("mabox_mobile_bearer") || "";
    if (token) {
      history.replaceState(null, "", location.pathname);
      const body = new URLSearchParams({
        grant_type: "${AuthTokenExchangeGrantType}",
        subject_token: token,
        subject_token_type: "${AuthEnvironmentBootstrapTokenType}",
        requested_token_type: "${AuthAccessTokenType}"
      });
      const res = await fetch("/oauth/token", {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body
      });
      const data = await res.json();
      if (!res.ok) { out.textContent = "Pair failed: " + JSON.stringify(data, null, 2); return; }
      bearer = data.access_token;
      sessionStorage.setItem("mabox_mobile_bearer", bearer);
    }
    if (!bearer) { out.textContent = "Missing pair code. Scan the QR code from Backchat Mobile."; return; }
    async function rpc(method, params = {}) {
      const r = await fetch("/v1/mabox/rpc", {
        method: "POST",
        headers: { "content-type": "application/json", authorization: "Bearer " + bearer },
        body: JSON.stringify({ sandboxId: "sb-main", method, params })
      });
      return r.json();
    }
    out.textContent = JSON.stringify(await rpc("sandbox/list"), null, 2);
    document.getElementById("btn-list").onclick = async () => { out.textContent = JSON.stringify(await rpc("sandbox/list"), null, 2); };
    document.getElementById("btn-fork").onclick = async () => { out.textContent = JSON.stringify(await rpc("sandbox/fork"), null, 2); };
    document.getElementById("btn-tar").onclick = async () => { out.textContent = JSON.stringify(await rpc("fs/export_upper_tar"), null, 2); };
  })();
  </script>
</body>
</html>`;
}

export interface MobileTunnelHostOptions {
  readonly controller: MobileLocalRuntimeController;
  readonly environmentId?: string;
  readonly label?: string;
  readonly platformOs?: "darwin" | "linux";
  readonly relayUrl?: string;
  readonly fetchImpl?: typeof fetch;
  readonly webSocketFactory?: MobileWebSocketFactory;
  readonly now?: () => number;
}

/**
 * Exposes this iPhone/iPad/Android device's local Mabox Wasm sandbox through
 * Backchat Tunnel (`https://bc-<slug>.openma.ai`) with canonical one-time
 * pair codes and QR links (`https://bc-<slug>.openma.ai/pair#token=CODE`).
 */
export class MobileTunnelHost {
  private readonly controller: MobileLocalRuntimeController;
  private readonly environmentId: string;
  private readonly label: string;
  private readonly platformOs: "darwin" | "linux";
  private readonly fetchImpl: typeof fetch;
  private readonly webSocketFactory: MobileWebSocketFactory;
  private readonly now: () => number;
  private readonly instanceId = `mob-${randomBase64Url(6)}`;

  private enabled = false;
  private status: MobileTunnelHostSnapshot["status"] = "idle";
  private relayUrl: string;
  private publicUrl: string | null = null;
  private slug: string | null = null;
  private nodeToken: string | null = null;
  private activePair: ActivePairCode | null = null;
  private readonly sessions = new Map<string, PairedSession>();
  private readonly wsTickets = new Map<string, IssuedWsTicket>();
  private readonly pendingHttp = new Map<number, PendingInboundHttp>();
  private readonly activeWs = new Set<number>();
  private handledRequests = 0;
  private lastError: string | null = null;
  private ws: MobileWebSocketLike | null = null;
  private reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  private readonly listeners = new Set<(snapshot: MobileTunnelHostSnapshot) => void>();
  private cachedSnapshot: MobileTunnelHostSnapshot;

  constructor(options: MobileTunnelHostOptions) {
    this.controller = options.controller;
    this.environmentId = options.environmentId ?? `mobile-${randomBase64Url(6)}`;
    this.label = options.label ?? "Backchat Mobile (Mabox)";
    this.platformOs = options.platformOs ?? "darwin";
    this.relayUrl = (options.relayUrl ?? DEFAULT_MOBILE_TUNNEL_RELAY_URL).replace(/\/+$/, "");
    this.fetchImpl = options.fetchImpl ?? globalThis.fetch.bind(globalThis);
    this.webSocketFactory = options.webSocketFactory ?? defaultWebSocketFactory;
    this.now = options.now ?? (() => Date.now());
    this.cachedSnapshot = this.buildSnapshot();
  }

  private buildSnapshot(): MobileTunnelHostSnapshot {
    const validPair =
      this.activePair && !this.activePair.consumed && this.activePair.expiresAtMs > this.now()
        ? this.activePair
        : null;
    const pairCode = validPair?.code ?? null;
    const pairUrl =
      pairCode && this.publicUrl ? buildShareablePairingUrl(this.publicUrl, pairCode) : null;
    return {
      enabled: this.enabled,
      status: this.status,
      relayUrl: this.relayUrl,
      publicUrl: this.publicUrl,
      slug: this.slug,
      environmentId: this.environmentId,
      label: this.label,
      pairCode,
      pairUrl,
      pairExpiresAtMs: validPair?.expiresAtMs ?? null,
      activeSessions: this.sessions.size,
      connectedWsClients: this.activeWs.size,
      handledRequests: this.handledRequests,
      lastError: this.lastError,
    };
  }

  getSnapshot(): MobileTunnelHostSnapshot {
    return this.cachedSnapshot;
  }

  subscribe(listener: (snapshot: MobileTunnelHostSnapshot) => void): () => void {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  private notify(): void {
    this.cachedSnapshot = this.buildSnapshot();
    for (const listener of this.listeners) {
      listener(this.cachedSnapshot);
    }
  }

  mintNewPairCode(): string {
    const code = generateMobilePairCode();
    this.activePair = {
      code,
      expiresAtMs: this.now() + PAIR_CODE_TTL_MS,
      consumed: false,
    };
    this.notify();
    return code;
  }

  revokeAllSessions(): void {
    this.sessions.clear();
    this.wsTickets.clear();
    this.activePair = null;
    for (const streamId of this.activeWs) {
      this.sendControl({ t: "ws_close", id: streamId, code: 4001, reason: "Session revoked" });
    }
    this.activeWs.clear();
    this.notify();
  }

  async start(options?: { readonly relayUrl?: string; readonly joinCode?: string }): Promise<void> {
    if (options?.relayUrl?.trim()) {
      this.relayUrl = options.relayUrl.trim().replace(/\/+$/, "");
    }
    this.enabled = true;
    this.lastError = null;
    this.status = "registering";
    this.notify();

    if (!this.slug || !this.nodeToken || !this.publicUrl) {
      const joinCode = options?.joinCode?.trim() ?? "";
      const init: RequestInit = {
        method: "POST",
        headers: {
          "content-type": "application/json",
          accept: "application/json",
        },
        body: JSON.stringify({
          ...(joinCode ? { joinCode } : {}),
          environmentId: this.environmentId,
          label: this.label,
        }),
      };
      try {
        let resp = await this.fetchImpl(`${this.relayUrl}/api/v1/devices/register`, init);
        if (resp.status === 404) {
          resp = await this.fetchImpl(`${this.relayUrl}/api/nodes/register`, init);
        }
        const data = (await resp.json().catch(() => ({}))) as {
          slug?: string;
          publicUrl?: string;
          nodeToken?: string;
          message?: string;
          error?: string;
        };
        if (!resp.ok || !data.slug || !data.publicUrl || !data.nodeToken) {
          this.status = "error";
          this.enabled = false;
          this.lastError = `Relay register failed (${resp.status}): ${data.message ?? data.error ?? resp.statusText}`;
          this.notify();
          return;
        }
        this.slug = data.slug.trim().toLowerCase();
        this.publicUrl = new URL(data.publicUrl).origin;
        this.nodeToken = data.nodeToken.trim();
      } catch (error: unknown) {
        this.status = "error";
        this.enabled = false;
        this.lastError = String(error);
        this.notify();
        return;
      }
    }

    if (!this.activePair || this.activePair.consumed || this.activePair.expiresAtMs <= this.now()) {
      this.mintNewPairCode();
    }
    this.connectWebSocket();
  }

  stop(): void {
    this.enabled = false;
    this.status = "idle";
    if (this.reconnectTimer) {
      clearTimeout(this.reconnectTimer);
      this.reconnectTimer = null;
    }
    if (this.ws) {
      try {
        this.ws.close(1000, "Stopped by user");
      } catch {}
      this.ws = null;
    }
    this.pendingHttp.clear();
    this.activeWs.clear();
    this.notify();
  }

  private connectWebSocket(): void {
    if (!this.enabled || !this.slug || !this.nodeToken) return;
    this.status = "connecting";
    this.notify();

    const wsBase = this.relayUrl.replace(/^http/i, "ws");
    const connectUrl = `${wsBase}/api/v1/stream`;
    const ws = this.webSocketFactory(connectUrl, {
      authorization: `Bearer ${this.nodeToken}`,
      "x-backchat-slug": this.slug,
      "x-backchat-environment-id": this.environmentId,
      "x-backchat-caps": "",
      "x-backchat-lane": "interactive",
      "x-backchat-instance-id": this.instanceId,
    });
    ws.binaryType = "arraybuffer";
    this.ws = ws;

    ws.addEventListener("open", () => {
      if (this.ws !== ws) return;
      this.status = "connected";
      this.lastError = null;
      this.notify();
    });

    ws.addEventListener("message", (event) => {
      if (this.ws !== ws) return;
      void this.handleRelayMessage(event.data);
    });

    ws.addEventListener("error", () => {
      if (this.ws !== ws) return;
      this.lastError = "Tunnel WebSocket error";
      this.notify();
    });

    ws.addEventListener("close", (ev) => {
      if (this.ws !== ws) return;
      this.ws = null;
      this.activeWs.clear();
      this.pendingHttp.clear();
      if (!this.enabled) {
        this.status = "idle";
        this.notify();
        return;
      }
      this.status = "connecting";
      this.lastError = ev.reason || `Tunnel closed (${ev.code ?? 0}); reconnecting…`;
      this.notify();
      this.reconnectTimer = setTimeout(() => {
        this.reconnectTimer = null;
        this.connectWebSocket();
      }, 2_500);
    });
  }

  private sendControl(payload: Record<string, unknown>): void {
    if (!this.ws || this.ws.readyState !== 1) return;
    try {
      this.ws.send(JSON.stringify(payload));
    } catch {}
  }

  private async handleRelayMessage(raw: unknown): Promise<void> {
    if (typeof raw === "string") {
      let msg: Record<string, unknown>;
      try {
        msg = JSON.parse(raw) as Record<string, unknown>;
      } catch {
        return;
      }
      const kind = msg.t;
      if (kind === "ping") {
        this.sendControl({ t: "pong", ...(typeof msg.ts === "number" ? { ts: msg.ts } : {}) });
        return;
      }
      if (kind === "http_req") {
        const id = Number(msg.id);
        const entry: PendingInboundHttp = {
          id,
          method: String(msg.method ?? "GET").toUpperCase(),
          path: String(msg.path ?? "/"),
          headers: Array.isArray(msg.headers) ? (msg.headers as MobileTunnelHeaderEntry[]) : [],
          chunks: [],
          totalBytes: 0,
        };
        if (msg.hasBody) {
          this.pendingHttp.set(id, entry);
        } else {
          await this.dispatchPendingHttp(entry);
        }
        return;
      }
      if (kind === "http_req_end") {
        const id = Number(msg.id);
        const entry = this.pendingHttp.get(id);
        this.pendingHttp.delete(id);
        if (entry) await this.dispatchPendingHttp(entry);
        return;
      }
      if (kind === "ws_open") {
        const id = Number(msg.id);
        const path = String(msg.path ?? "/ws");
        const headers = Array.isArray(msg.headers)
          ? (msg.headers as MobileTunnelHeaderEntry[])
          : [];
        if (!this.authorizeWebSocketUpgrade(path, headers)) {
          // oxlint-disable-next-line t3code/no-untranslated-copy -- wire-level tunnel protocol HTTP rejection reason
          this.sendControl({ t: "ws_reject", id, status: 401, message: "Unauthorized" });
          return;
        }
        this.activeWs.add(id);
        this.sendControl({ t: "ws_opened", id, headers: [] });
        this.notify();
        return;
      }
      if (kind === "ws_txt") {
        const id = Number(msg.id);
        if (!this.activeWs.has(id)) return;
        await this.handleTunneledWsText(id, String(msg.data ?? ""));
        return;
      }
      if (kind === "ws_close") {
        this.activeWs.delete(Number(msg.id));
        this.notify();
      }
      return;
    }

    const bytes =
      raw instanceof Uint8Array
        ? raw
        : raw instanceof ArrayBuffer
          ? new Uint8Array(raw)
          : ArrayBuffer.isView(raw)
            ? new Uint8Array(raw.buffer, raw.byteOffset, raw.byteLength)
            : null;
    if (!bytes) return;
    const frame = decodeTunnelBinaryFrame(bytes);
    if (!frame || frame.frameType !== FRAME_HTTP_REQ_BODY) return;
    const entry = this.pendingHttp.get(frame.streamId);
    if (!entry) return;
    entry.totalBytes += frame.payload.byteLength;
    if (entry.totalBytes > MAX_HTTP_BODY_BYTES) {
      this.pendingHttp.delete(frame.streamId);
      this.sendControl({
        t: "http_err",
        id: frame.streamId,
        status: 413,
        // oxlint-disable-next-line t3code/no-untranslated-copy -- wire-level tunnel protocol HTTP error reason
        message: "Request body too large",
      });
      return;
    }
    entry.chunks.push(frame.payload.slice());
  }

  private async dispatchPendingHttp(entry: PendingInboundHttp): Promise<void> {
    try {
      const response = await this.handleTunneledHttpRequest({
        method: entry.method,
        path: entry.path,
        headers: entry.headers,
        bodyBytes: concatBytes(entry.chunks, entry.totalBytes),
      });
      this.sendControl({
        t: "http_res",
        id: entry.id,
        status: response.status,
        headers: response.headers,
        hasBody: response.bodyBytes.byteLength > 0,
      });
      if (response.bodyBytes.byteLength > 0 && this.ws && this.ws.readyState === 1) {
        for (let off = 0; off < response.bodyBytes.byteLength; off += HTTP_CHUNK_BYTES) {
          const slice = response.bodyBytes.subarray(
            off,
            Math.min(response.bodyBytes.byteLength, off + HTTP_CHUNK_BYTES),
          );
          this.ws.send(encodeTunnelBinaryFrame(FRAME_HTTP_RES_BODY, entry.id, slice));
        }
      }
      this.sendControl({ t: "http_res_end", id: entry.id });
    } catch (error: unknown) {
      this.sendControl({
        t: "http_err",
        id: entry.id,
        status: 500,
        message: String(error),
      });
    }
  }

  private authenticateRequest(
    headers: ReadonlyArray<MobileTunnelHeaderEntry>,
  ): PairedSession | null {
    const authHeader = getHeader(headers, "authorization");
    let token: string | null = null;
    if (authHeader && /^bearer\s+/i.test(authHeader)) {
      token = authHeader.replace(/^bearer\s+/i, "").trim();
    } else {
      token = extractCookie(getHeader(headers, "cookie"), SESSION_COOKIE_NAME);
    }
    if (!token) return null;
    const session = this.sessions.get(token);
    if (!session) return null;
    if (session.expiresAtMs <= this.now()) {
      this.sessions.delete(token);
      return null;
    }
    return session;
  }

  private authorizeWebSocketUpgrade(
    path: string,
    headers: ReadonlyArray<MobileTunnelHeaderEntry>,
  ): boolean {
    if (this.authenticateRequest(headers) !== null) return true;
    try {
      const parsed = new URL(path, "https://mobile.local");
      const ticketVal = parsed.searchParams.get("ticket")?.trim() ?? "";
      if (!ticketVal) return false;
      const ticket = this.wsTickets.get(ticketVal);
      if (!ticket) return false;
      this.wsTickets.delete(ticketVal);
      return ticket.expiresAtMs > this.now();
    } catch {
      return false;
    }
  }

  private consumePairCode(presented: string, clientLabel: string): PairedSession | null {
    const normalized = presented.trim().replaceAll("-", "").toUpperCase();
    if (!this.activePair || this.activePair.consumed) return null;
    if (this.activePair.expiresAtMs <= this.now()) return null;
    if (normalized !== this.activePair.code) return null;

    this.activePair.consumed = true;
    const nowMs = this.now();
    const session: PairedSession = {
      token: `mbs_${randomBase64Url(24)}`,
      sessionId: `sess-${randomBase64Url(8)}`,
      issuedAtMs: nowMs,
      expiresAtMs: nowMs + SESSION_TTL_MS,
      clientLabel,
    };
    this.sessions.set(session.token, session);
    this.notify();
    return session;
  }

  private buildEnvironmentDescriptor(): ExecutionEnvironmentDescriptor {
    return {
      environmentId: this.environmentId as EnvironmentId,
      label: this.label,
      platform: {
        os: this.platformOs,
        arch: "arm64",
      },
      serverVersion: "0.1.32-mobile-mabox",
      orchestrationProtocolVersion: ORCHESTRATION_PROTOCOL_VERSION,
      alwaysOn: false,
      capabilities: {
        repositoryIdentity: false,
        connectionProbe: true,
      },
    };
  }

  private buildAuthDescriptor() {
    return {
      policy: "remote-reachable" as const,
      bootstrapMethods: ["one-time-token"] as const,
      sessionMethods: ["bearer-access-token", "browser-session-cookie"] as const,
      sessionCookieName: SESSION_COOKIE_NAME,
    };
  }

  async handleTunneledHttpRequest(
    request: MobileTunneledHttpRequest,
  ): Promise<MobileTunneledHttpResponse> {
    this.handledRequests += 1;
    const parsedUrl = new URL(request.path, "https://mobile.local");
    const pathname = parsedUrl.pathname;

    if (request.method === "OPTIONS") {
      return {
        status: 204,
        headers: [
          ["access-control-allow-origin", "*"],
          ["access-control-allow-headers", "authorization, content-type, dpop"],
          ["access-control-allow-methods", "GET, POST, OPTIONS"],
        ],
        bodyBytes: new Uint8Array(0),
      };
    }

    if (request.method === "GET" && pathname === "/healthz") {
      return jsonResponse(200, {
        ok: true,
        runtime: "mabox-mobile-wasm",
        ready: this.controller.getSnapshot().ready,
      });
    }

    if (request.method === "GET" && pathname === "/.well-known/t3/environment") {
      return jsonResponse(200, this.buildEnvironmentDescriptor());
    }

    if (request.method === "GET" && (pathname === "/pair" || pathname === "/")) {
      return {
        status: 200,
        headers: [
          ["content-type", "text/html; charset=utf-8"],
          ["cache-control", "no-store"],
        ],
        bodyBytes: enc.encode(buildPairLandingHtml(this.label)),
      };
    }

    if (request.method === "POST" && pathname === "/oauth/token") {
      const form = new URLSearchParams(dec.decode(request.bodyBytes));
      const grantType = form.get("grant_type") ?? "";
      const subjectToken = form.get("subject_token") ?? "";
      const subjectTokenType = form.get("subject_token_type") ?? "";
      const requestedTokenType = form.get("requested_token_type") ?? "";
      if (
        grantType !== AuthTokenExchangeGrantType ||
        subjectTokenType !== AuthEnvironmentBootstrapTokenType ||
        requestedTokenType !== AuthAccessTokenType
      ) {
        return jsonResponse(400, { code: "invalid_request", reason: "unsupported_grant" });
      }
      const session = this.consumePairCode(
        subjectToken,
        form.get("client_label") ?? "Remote Backchat Client",
      );
      if (!session) {
        return jsonResponse(401, { code: "auth_invalid", reason: "invalid_credential" });
      }
      return jsonResponse(200, {
        access_token: session.token,
        issued_token_type: AuthAccessTokenType,
        token_type: "Bearer",
        expires_in: Math.floor(SESSION_TTL_MS / 1_000),
        scope: AuthStandardClientScopes.join(" "),
      });
    }

    if (request.method === "POST" && pathname === "/api/auth/session/browser") {
      const payload = JSON.parse(dec.decode(request.bodyBytes) || "{}") as {
        readonly credential?: string;
      };
      const session = this.consumePairCode(payload.credential ?? "", "Browser Session");
      if (!session) {
        return jsonResponse(401, { code: "auth_invalid", reason: "invalid_credential" });
      }
      const expiresIso = new Date(session.expiresAtMs).toISOString();
      return jsonResponse(
        200,
        {
          authenticated: true,
          ...authScopeResponse(AuthStandardClientScopes),
          sessionMethod: "browser-session-cookie",
          expiresAt: expiresIso,
        },
        [
          [
            "set-cookie",
            `${SESSION_COOKIE_NAME}=${session.token}; Path=/; HttpOnly; SameSite=Lax; Secure`,
          ],
        ],
      );
    }

    if (request.method === "GET" && pathname === "/api/auth/session") {
      const session = this.authenticateRequest(request.headers);
      if (!session) {
        return jsonResponse(200, {
          authenticated: false,
          auth: this.buildAuthDescriptor(),
        });
      }
      return jsonResponse(200, {
        authenticated: true,
        auth: this.buildAuthDescriptor(),
        ...authScopeResponse(AuthStandardClientScopes),
        sessionMethod: "bearer-access-token",
        sessionId: session.sessionId,
        expiresAt: new Date(session.expiresAtMs).toISOString(),
      });
    }

    if (
      request.method === "POST" &&
      (pathname === "/api/auth/websocket-ticket" ||
        pathname === "/api/auth/websocket-ticket/rpc" ||
        pathname === "/api/auth/websocket-ticket/media")
    ) {
      const session = this.authenticateRequest(request.headers);
      if (!session) {
        return jsonResponse(401, { code: "auth_invalid", reason: "missing_credential" });
      }
      const ticket = `wst_${randomBase64Url(18)}`;
      const expiresAtMs = this.now() + WS_TICKET_TTL_MS;
      this.wsTickets.set(ticket, { ticket, sessionId: session.sessionId, expiresAtMs });
      return jsonResponse(200, {
        ticket,
        expiresAt: new Date(expiresAtMs).toISOString(),
      });
    }

    if (request.method === "POST" && pathname === "/v1/mabox/rpc") {
      const session = this.authenticateRequest(request.headers);
      if (!session) {
        return jsonResponse(401, { code: "auth_invalid", reason: "missing_credential" });
      }
      const payload = JSON.parse(dec.decode(request.bodyBytes) || "{}") as {
        readonly sandboxId?: string;
        readonly method?: string;
        readonly params?: Record<string, unknown>;
      };
      const result = await this.dispatchSandboxRpc(
        payload.sandboxId ?? "sb-main",
        payload.method ?? "",
        payload.params ?? {},
      );
      return jsonResponse(200, { ok: true, result });
    }

    return jsonResponse(404, { code: "not_found", path: pathname });
  }

  private async dispatchSandboxRpc(
    sandboxId: string,
    method: string,
    params: Record<string, unknown>,
  ): Promise<unknown> {
    switch (method) {
      case "sandbox/list":
        return { sandboxes: await this.controller.listSandboxes() };
      case "fs/list":
        return { entries: await this.controller.listDir(sandboxId, String(params.path ?? "/")) };
      case "fs/read":
        return { text: await this.controller.readText(sandboxId, String(params.path ?? "/")) };
      case "fs/write":
        await this.controller.writeText(
          sandboxId,
          String(params.path ?? "/note.txt"),
          String(params.text ?? ""),
        );
        return { ok: true };
      case "fs/grep":
        return {
          matches: await this.controller.grep(
            sandboxId,
            String(params.path ?? "/"),
            String(params.pattern ?? ""),
          ),
        };
      case "sandbox/fork":
        return {
          sandbox: await this.controller.forkSandbox(
            sandboxId,
            typeof params.name === "string" ? params.name : undefined,
          ),
        };
      case "fs/export_upper_tar":
        return this.controller.exportUpperTar(sandboxId);
      default:
        throw new Error(`Unsupported mobile sandbox RPC: ${method}`);
    }
  }

  private async handleTunneledWsText(streamId: number, data: string): Promise<void> {
    let parsed: {
      readonly id?: unknown;
      readonly method?: string;
      readonly params?: Record<string, unknown>;
    };
    try {
      parsed = JSON.parse(data) as {
        readonly id?: unknown;
        readonly method?: string;
        readonly params?: Record<string, unknown>;
      };
    } catch {
      return;
    }
    if (parsed.method === "mabox.rpc") {
      try {
        const res = await this.dispatchSandboxRpc(
          String(parsed.params?.sandboxId ?? "sb-main"),
          String(parsed.params?.method ?? ""),
          (parsed.params?.params as Record<string, unknown> | undefined) ?? {},
        );
        this.sendControl({
          t: "ws_txt",
          id: streamId,
          data: JSON.stringify({ id: parsed.id, ok: true, result: res }),
        });
      } catch (error: unknown) {
        this.sendControl({
          t: "ws_txt",
          id: streamId,
          data: JSON.stringify({ id: parsed.id, ok: false, detail: String(error) }),
        });
      }
      return;
    }
    if (parsed.id !== undefined) {
      this.sendControl({
        t: "ws_txt",
        id: streamId,
        data: JSON.stringify({
          id: parsed.id,
          ok: true,
          result: { environment: this.buildEnvironmentDescriptor() },
        }),
      });
    }
  }
}
