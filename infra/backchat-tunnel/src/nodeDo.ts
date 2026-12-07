import {
  buildWorkerResponseHeaders,
  decodeBinaryFrame,
  encodeBinaryFrame,
  extractForwardedRequestHeaders,
  FRAME_HTTP_REQ_BODY,
  FRAME_HTTP_RES_BODY,
  FRAME_WS_BIN,
  isNullBodyStatus,
  MAX_TUNNEL_BODY_BYTES,
  parseControlMessage,
  sanitizeWebSocketCloseCode,
  TUNNEL_CHUNK_BYTES,
  type TunnelControlMessage,
} from "./protocol.ts";

const HTTP_HEADER_TIMEOUT_MS = 120_000;
const WS_OPEN_TIMEOUT_MS = 15_000;

interface PendingHttpStream {
  readonly id: number;
  readonly method: string;
  resolved: boolean;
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

export class TunnelNodeDO {
  private hostSocket: WebSocket | null = null;
  private hostConnectedAt: number | null = null;
  private nextStreamId = 1;
  private readonly pendingHttp = new Map<number, PendingHttpStream>();
  private readonly pendingWs = new Map<number, PendingWsUpgrade>();
  private readonly activeWs = new Map<number, WebSocket>();

  async fetch(request: Request): Promise<Response> {
    const url = new URL(request.url);

    if (url.pathname === "/__tunnel/connect") {
      return this.handleHostConnect(request);
    }
    if (url.pathname === "/__tunnel/revoke" && request.method === "POST") {
      this.teardownHost(4003, "Tunnel node revoked", 404);
      return jsonResponse({ ok: true });
    }
    if (url.pathname === "/__tunnel/status" && request.method === "GET") {
      return jsonResponse({
        online: this.hostSocket !== null && this.hostSocket.readyState === WebSocket.OPEN,
        connectedAt:
          this.hostConnectedAt === null ? null : new Date(this.hostConnectedAt).toISOString(),
        activeWebSockets: this.activeWs.size,
        pendingHttpRequests: this.pendingHttp.size,
      });
    }

    if (request.method.toUpperCase() === "CONNECT") {
      return jsonResponse({ error: "method_not_allowed" }, 405);
    }

    if (!this.hostSocket || this.hostSocket.readyState !== WebSocket.OPEN) {
      return jsonResponse(
        {
          error: "tunnel_offline",
          message: "Target machine tunnel is currently offline.",
        },
        503,
      );
    }

    const publicHost = request.headers.get("x-backchat-public-host") ?? url.host;
    if (request.headers.get("upgrade")?.toLowerCase() === "websocket") {
      return this.handleClientWebSocket(request, url, publicHost);
    }
    return this.handleClientHttp(request, url, publicHost);
  }

  private allocateStreamId(): number {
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
    if (!this.hostSocket || this.hostSocket.readyState !== WebSocket.OPEN) {
      return false;
    }
    try {
      this.hostSocket.send(JSON.stringify(message));
      return true;
    } catch {
      return false;
    }
  }

  private sendBinary(frameType: number, streamId: number, payload: Uint8Array): boolean {
    if (!this.hostSocket || this.hostSocket.readyState !== WebSocket.OPEN) {
      return false;
    }
    try {
      this.hostSocket.send(encodeBinaryFrame(frameType, streamId, payload));
      return true;
    } catch {
      return false;
    }
  }

  private handleHostConnect(request: Request): Response {
    if (request.headers.get("upgrade")?.toLowerCase() !== "websocket") {
      return jsonResponse({ error: "websocket_upgrade_required" }, 426);
    }

    this.teardownHost(4001, "Replaced by newer tunnel connection", 503);

    const pair = new WebSocketPair();
    const client = pair[0];
    const server = pair[1];
    server.accept();

    this.hostSocket = server;
    this.hostConnectedAt = Date.now();

    server.addEventListener("message", (event) => {
      this.onHostMessage(server, event.data);
    });
    server.addEventListener("close", () => {
      if (this.hostSocket === server) {
        this.teardownHost(1000, "Host tunnel disconnected", 503);
      }
    });
    server.addEventListener("error", () => {
      if (this.hostSocket === server) {
        this.teardownHost(1011, "Host tunnel error", 502);
      }
    });

    return new Response(null, {
      status: 101,
      webSocket: client,
    });
  }

  private teardownHost(closeCode: number, reason: string, httpStatus: number): void {
    const existing = this.hostSocket;
    this.hostSocket = null;
    this.hostConnectedAt = null;
    if (existing) {
      try {
        existing.close(sanitizeWebSocketCloseCode(closeCode), reason);
      } catch {}
    }

    for (const [id, stream] of this.pendingHttp) {
      clearTimeout(stream.timeoutId);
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

    for (const [id, ws] of this.activeWs) {
      try {
        ws.close(1001, reason.slice(0, 120));
      } catch {}
      this.activeWs.delete(id);
    }
  }

  private onHostMessage(source: WebSocket, raw: string | ArrayBuffer): void {
    if (this.hostSocket !== source) {
      return;
    }

    if (typeof raw !== "string") {
      const frame = decodeBinaryFrame(raw);
      if (!frame) {
        return;
      }
      if (frame.frameType === FRAME_HTTP_RES_BODY) {
        const stream = this.pendingHttp.get(frame.streamId);
        if (stream?.bodyController) {
          try {
            stream.bodyController.enqueue(frame.payload);
          } catch {}
        }
        return;
      }
      if (frame.frameType === FRAME_WS_BIN) {
        const clientWs = this.activeWs.get(frame.streamId);
        if (clientWs && clientWs.readyState === WebSocket.OPEN) {
          try {
            clientWs.send(frame.payload);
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
      case "http_res": {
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
              t: "http_err",
              id: message.id,
              message: "Client cancelled response stream",
            });
          },
        });
        stream.resolveResponse(new Response(body, { status: message.status, headers }));
        return;
      }
      case "http_res_end": {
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
        return;
      }
      case "http_err": {
        const stream = this.pendingHttp.get(message.id);
        if (!stream) {
          return;
        }
        clearTimeout(stream.timeoutId);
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
        return;
      }
      case "ws_opened": {
        const pending = this.pendingWs.get(message.id);
        if (!pending) {
          this.sendControl({ t: "ws_close", id: message.id, code: 1000, reason: "Stale upgrade" });
          return;
        }
        clearTimeout(pending.timeoutId);
        this.pendingWs.delete(message.id);

        const pair = new WebSocketPair();
        const client = pair[0];
        const server = pair[1];
        server.accept();
        this.activeWs.set(message.id, server);

        server.addEventListener("message", (event) => {
          if (typeof event.data === "string") {
            this.sendControl({ t: "ws_txt", id: message.id, data: event.data });
          } else {
            this.sendBinary(FRAME_WS_BIN, message.id, new Uint8Array(event.data));
          }
        });
        server.addEventListener("close", (event) => {
          this.activeWs.delete(message.id);
          this.sendControl({
            t: "ws_close",
            id: message.id,
            code: sanitizeWebSocketCloseCode(event.code),
            reason: event.reason,
          });
        });
        server.addEventListener("error", () => {
          this.activeWs.delete(message.id);
          this.sendControl({
            t: "ws_close",
            id: message.id,
            code: 1011,
            reason: "Client WS error",
          });
        });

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
        return;
      }
      case "ws_reject": {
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
        return;
      }
      case "ws_txt": {
        const clientWs = this.activeWs.get(message.id);
        if (clientWs && clientWs.readyState === WebSocket.OPEN) {
          try {
            clientWs.send(message.data);
          } catch {}
        }
        return;
      }
      case "ws_close": {
        const clientWs = this.activeWs.get(message.id);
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

    const responsePromise = new Promise<Response>((resolve, reject) => {
      const timeoutId = setTimeout(() => {
        const pending = this.pendingHttp.get(id);
        if (!pending || pending.resolved) {
          return;
        }
        pending.resolved = true;
        this.pendingHttp.delete(id);
        this.sendControl({ t: "http_err", id, status: 504, message: "Gateway timeout" });
        resolve(jsonResponse({ error: "gateway_timeout" }, 504));
      }, HTTP_HEADER_TIMEOUT_MS);

      this.pendingHttp.set(id, {
        id,
        method,
        resolved: false,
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
            if (!this.sendBinary(FRAME_HTTP_REQ_BODY, id, slice)) {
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
