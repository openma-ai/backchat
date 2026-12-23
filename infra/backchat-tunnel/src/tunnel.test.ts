import * as NodeSqlite from "node:sqlite";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";
import { renderAdminHtml } from "./adminHtml.ts";
import { RESUMABLE_WS_MAX_BYTES, RESUMABLE_WS_TTL_MS, TunnelNodeDO } from "./nodeDo.ts";
import {
  buildNodePopPayload,
  buildWorkerResponseHeaders,
  CAP_BIN_WS_TXT,
  CAP_DEFLATE_RAW,
  CAP_WS_TXT_BATCH,
  decodeBinaryFrame,
  decodeWsTextBatch,
  deflateRawWeb,
  deriveLocationHint,
  encodeBase64Url,
  encodeBinaryFrame,
  encodeWsTextBatch,
  extractForwardedRequestHeaders,
  FRAME_FLAG_DEFLATE_RAW,
  FRAME_HTTP_REQ_BODY,
  FRAME_HTTP_RES_BODY,
  FRAME_WS_BIN,
  FRAME_WS_TXT,
  FRAME_WS_TXT_BATCH,
  inflateRawWeb,
  isCompressibleContentType,
  parseControlMessage,
  parseTunnelCapabilities,
  parseTunnelLane,
  parseTunnelSlugFromHost,
  sanitizeWebSocketCloseCode,
  SEALED_WEBHOOK_HEADER,
  SEALED_WEBHOOK_METHOD_HEADER,
  selectPreferredLaneForHttp,
  timingSafeEqualStrings,
  TUNNEL_LANES,
  type TunnelControlMessage,
} from "./protocol.ts";
import { TunnelRegistryDO } from "./registryDo.ts";
import worker, { type TunnelWorkerEnv } from "./worker.ts";

class MockWebSocket {
  static readonly CONNECTING = 0;
  static readonly OPEN = 1;
  static readonly CLOSING = 2;
  static readonly CLOSED = 3;

  readyState = 1;
  peer: MockWebSocket | null = null;
  readonly sent: Array<string | Uint8Array> = [];
  private attachment: unknown = null;
  private accepted = false;
  private readonly pendingInbound: Array<string | ArrayBuffer> = [];
  private readonly listeners = new Map<string, Set<(event: unknown) => void>>();
  hibernationTarget: {
    getDO: () => {
      webSocketMessage?: (ws: WebSocket, message: string | ArrayBuffer) => void;
      webSocketClose?: (ws: WebSocket, code: number, reason: string, wasClean: boolean) => void;
    };
  } | null = null;

  accept(): void {
    this.accepted = true;
    while (this.pendingInbound.length > 0) {
      const next = this.pendingInbound.shift()!;
      this.emit("message", { data: next });
    }
  }

  serializeAttachment(value: unknown): void {
    this.attachment = structuredClone(value);
  }

  deserializeAttachment(): unknown {
    return this.attachment === null ? null : structuredClone(this.attachment);
  }

  addEventListener(type: string, listener: (event: unknown) => void): void {
    let set = this.listeners.get(type);
    if (!set) {
      set = new Set();
      this.listeners.set(type, set);
    }
    set.add(listener);
  }

  send(data: string | ArrayBuffer | Uint8Array): void {
    if (this.readyState !== 1) {
      throw new Error("Socket is not open");
    }
    const normalized =
      typeof data === "string"
        ? data
        : data instanceof Uint8Array
          ? new Uint8Array(data)
          : new Uint8Array(data);
    this.sent.push(normalized);
    const peer = this.peer;
    if (!peer || peer.readyState !== 1) {
      return;
    }
    const delivered: string | ArrayBuffer =
      typeof normalized === "string"
        ? normalized
        : normalized.buffer.slice(
            normalized.byteOffset,
            normalized.byteOffset + normalized.byteLength,
          );
    if (peer.hibernationTarget) {
      peer.hibernationTarget.getDO().webSocketMessage?.(peer as unknown as WebSocket, delivered);
      return;
    }
    if (peer.accepted) {
      peer.emit("message", { data: delivered });
    } else {
      peer.pendingInbound.push(delivered);
    }
  }

  close(code = 1000, reason = ""): void {
    if (this.readyState === 3) {
      return;
    }
    this.readyState = 3;
    const peer = this.peer;
    if (peer && peer.readyState !== 3) {
      peer.readyState = 3;
      if (peer.hibernationTarget) {
        peer.hibernationTarget
          .getDO()
          .webSocketClose?.(peer as unknown as WebSocket, code, reason, true);
      } else {
        peer.emit("close", { code, reason, wasClean: true });
      }
    }
  }

  private emit(type: string, event: unknown): void {
    for (const listener of this.listeners.get(type) ?? []) {
      listener(event);
    }
  }
}

class MockWebSocketRequestResponsePair {
  readonly request: string;
  readonly response: string;

  constructor(request: string, response: string) {
    this.request = request;
    this.response = response;
  }
}

function createMockSqlStorage() {
  const db = new NodeSqlite.DatabaseSync(":memory:");
  const sql = {
    exec<T = Record<string, unknown>>(query: string, ...bindings: Array<unknown>) {
      const trimmed = query.trim();
      if (bindings.length === 0 && trimmed.includes(";")) {
        db.exec(query);
        return { toArray: () => [] as Array<T> };
      }
      const stmt = db.prepare(query);
      const isSelect = /^\s*(SELECT|PRAGMA|WITH)\b/i.test(trimmed);
      const rows = isSelect
        ? (stmt.all(...(bindings as Array<NodeSqlite.SQLInputValue>)) as Array<T>)
        : (stmt.run(...(bindings as Array<NodeSqlite.SQLInputValue>)), [] as Array<T>);
      return {
        toArray: () => rows,
      };
    },
  };
  return { db, sql: sql as unknown as SqlStorage };
}

function createMockDoState(options?: { readonly withSql?: boolean }) {
  const { db, sql } = createMockSqlStorage();
  const sockets: Array<{ ws: MockWebSocket; tags: Array<string> }> = [];
  const waitUntilPromises: Array<Promise<unknown>> = [];
  let autoResponsePair: MockWebSocketRequestResponsePair | null = null;
  let currentDO: TunnelNodeDO | null = null;

  const ctx = {
    storage: options?.withSql === false ? {} : { sql },
    acceptWebSocket(ws: WebSocket, tags: Array<string> = []) {
      const mock = ws as unknown as MockWebSocket;
      mock.hibernationTarget = {
        getDO: () => currentDO as TunnelNodeDO,
      };
      sockets.push({ ws: mock, tags: [...tags] });
    },
    getWebSockets(tag?: string): Array<WebSocket> {
      return sockets
        .filter((entry) => entry.ws.readyState === 1 && (!tag || entry.tags.includes(tag)))
        .map((entry) => entry.ws as unknown as WebSocket);
    },
    setWebSocketAutoResponse(pair: MockWebSocketRequestResponsePair) {
      autoResponsePair = pair;
    },
    waitUntil(promise: Promise<unknown>) {
      waitUntilPromises.push(promise);
    },
  } as unknown as DurableObjectState;

  return {
    ctx,
    db,
    sql,
    setDO(instance: TunnelNodeDO) {
      currentDO = instance;
    },
    getAutoResponsePair: () => autoResponsePair,
    flushWaitUntil: async () => {
      await Promise.all(waitUntilPromises.splice(0, waitUntilPromises.length));
    },
  };
}

const originalResponse = globalThis.Response;
const originalWebSocketPair = (globalThis as Record<string, unknown>).WebSocketPair;
const originalWebSocketRequestResponsePair = (globalThis as Record<string, unknown>)
  .WebSocketRequestResponsePair;

function installCfGlobals() {
  class PatchedResponse extends originalResponse {
    override readonly webSocket: WebSocket | null = null;

    constructor(body?: BodyInit | null, init?: ResponseInit & { webSocket?: WebSocket | null }) {
      if (init?.status === 101) {
        // Node's Undici Response rejects status 101; represent CF 101 upgrade response directly.
        super(null, { status: 200, headers: init.headers });
        Object.defineProperty(this, "status", { value: 101, enumerable: true });
        this.webSocket = init.webSocket ?? null;
        return;
      }
      super(body, init);
    }
  }

  class MockWebSocketPair {
    readonly 0: MockWebSocket;
    readonly 1: MockWebSocket;

    constructor() {
      const client = new MockWebSocket();
      const server = new MockWebSocket();
      client.peer = server;
      server.peer = client;
      this[0] = client;
      this[1] = server;
    }
  }

  (globalThis as Record<string, unknown>).Response = PatchedResponse;
  (globalThis as Record<string, unknown>).WebSocketPair = MockWebSocketPair;
  (globalThis as Record<string, unknown>).WebSocketRequestResponsePair =
    MockWebSocketRequestResponsePair;
}

function restoreCfGlobals() {
  (globalThis as Record<string, unknown>).Response = originalResponse;
  if (originalWebSocketPair === undefined) {
    delete (globalThis as Record<string, unknown>).WebSocketPair;
  } else {
    (globalThis as Record<string, unknown>).WebSocketPair = originalWebSocketPair;
  }
  if (originalWebSocketRequestResponsePair === undefined) {
    delete (globalThis as Record<string, unknown>).WebSocketRequestResponsePair;
  } else {
    (globalThis as Record<string, unknown>).WebSocketRequestResponsePair =
      originalWebSocketRequestResponsePair;
  }
}

afterEach(() => {
  vi.useRealTimers();
  restoreCfGlobals();
});

describe("backchat-tunnel protocol", () => {
  it("round-trips binary frames with frame type, stream ID, and payload", () => {
    const payload = new Uint8Array([1, 2, 3, 250, 255]);
    const encoded = encodeBinaryFrame(FRAME_HTTP_RES_BODY, 0x01020304, payload);
    const decoded = decodeBinaryFrame(encoded);
    expect(decoded).not.toBeNull();
    expect(decoded?.frameType).toBe(FRAME_HTTP_RES_BODY);
    expect(decoded?.streamId).toBe(0x01020304);
    expect(Array.from(decoded?.payload ?? [])).toEqual([1, 2, 3, 250, 255]);

    const wsFrame = decodeBinaryFrame(encodeBinaryFrame(FRAME_WS_BIN, 7, new Uint8Array([9, 8])));
    expect(wsFrame?.frameType).toBe(FRAME_WS_BIN);
    expect(wsFrame?.compressed).toBe(false);
    expect(wsFrame?.streamId).toBe(7);
    expect(Array.from(wsFrame?.payload ?? [])).toEqual([9, 8]);

    expect(decodeBinaryFrame(new Uint8Array([FRAME_HTTP_REQ_BODY, 0, 0, 1]))).toBeNull();
    expect(decodeBinaryFrame(new Uint8Array([0x00, 0, 0, 0, 1]))).toBeNull();
    expect(decodeBinaryFrame(new Uint8Array([0x06, 0, 0, 0, 1]))).toBeNull();
  });

  it("round-trips FRAME_WS_TXT and FRAME_WS_TXT_BATCH and rejects malformed batches", () => {
    const encoder = new TextEncoder();
    const decoder = new TextDecoder();

    const singleBytes = encoder.encode('{"event":"delta","text":"你好"}');
    const singleEncoded = encodeBinaryFrame(FRAME_WS_TXT, 99, singleBytes);
    const singleDecoded = decodeBinaryFrame(singleEncoded);
    expect(singleDecoded).not.toBeNull();
    expect(singleDecoded?.frameType).toBe(FRAME_WS_TXT);
    expect(singleDecoded?.compressed).toBe(false);
    expect(singleDecoded?.streamId).toBe(99);
    expect(decoder.decode(singleDecoded?.payload)).toBe('{"event":"delta","text":"你好"}');

    const batchInputs = [
      encoder.encode("msg-1"),
      encoder.encode(""),
      encoder.encode('{"seq":3,"emoji":"🚀"}'),
    ];
    const packed = encodeWsTextBatch(batchInputs);
    const batchFrame = decodeBinaryFrame(encodeBinaryFrame(FRAME_WS_TXT_BATCH, 42, packed));
    expect(batchFrame?.frameType).toBe(FRAME_WS_TXT_BATCH);
    expect(batchFrame?.streamId).toBe(42);
    const unpacked = decodeWsTextBatch(batchFrame!.payload);
    expect(unpacked?.map((m) => decoder.decode(m))).toEqual([
      "msg-1",
      "",
      '{"seq":3,"emoji":"🚀"}',
    ]);

    // Truncated header (< 4 bytes remaining)
    expect(decodeWsTextBatch(new Uint8Array([0, 0, 1]))).toBeNull();
    // Truncated body (declared length 10, only 3 bytes follow)
    expect(decodeWsTextBatch(new Uint8Array([0, 0, 0, 10, 1, 2, 3]))).toBeNull();
    // Valid first item followed by truncated second item header
    expect(decodeWsTextBatch(new Uint8Array([0, 0, 0, 1, 65, 0, 0]))).toBeNull();
  });

  it("round-trips deflateRawWeb / inflateRawWeb with FRAME_FLAG_DEFLATE_RAW", async () => {
    const originalText = JSON.stringify({
      type: "stream_delta",
      payload: "backchat tunnel adaptive compression ".repeat(120),
    });
    const raw = new TextEncoder().encode(originalText);
    const deflated = await deflateRawWeb(raw);
    expect(deflated.byteLength).toBeLessThan(raw.byteLength * 0.2);

    const frameBytes = encodeBinaryFrame(FRAME_HTTP_RES_BODY, 1234, deflated, true);
    expect(frameBytes[0]).toBe(FRAME_HTTP_RES_BODY | FRAME_FLAG_DEFLATE_RAW);

    const decoded = decodeBinaryFrame(frameBytes);
    expect(decoded).not.toBeNull();
    expect(decoded?.frameType).toBe(FRAME_HTTP_RES_BODY);
    expect(decoded?.compressed).toBe(true);
    expect(decoded?.streamId).toBe(1234);

    const inflated = await inflateRawWeb(decoded!.payload);
    expect(new TextDecoder().decode(inflated)).toBe(originalText);
  });

  it("classifies compressible content types and parses capability headers", () => {
    // Non-compressible already-compressed media/archives/fonts/encodings
    expect(isCompressibleContentType("image/png")).toBe(false);
    expect(isCompressibleContentType("image/jpeg; charset=binary")).toBe(false);
    expect(isCompressibleContentType("video/mp4")).toBe(false);
    expect(isCompressibleContentType("audio/mpeg")).toBe(false);
    expect(isCompressibleContentType("font/woff")).toBe(false);
    expect(isCompressibleContentType("font/woff2")).toBe(false);
    expect(isCompressibleContentType("application/gzip")).toBe(false);
    expect(isCompressibleContentType("application/x-gzip")).toBe(false);
    expect(isCompressibleContentType("application/zip")).toBe(false);
    expect(isCompressibleContentType("application/zstd")).toBe(false);
    expect(isCompressibleContentType("application/br")).toBe(false);
    expect(isCompressibleContentType("application/pdf")).toBe(false);
    expect(isCompressibleContentType("application/json", "gzip")).toBe(false);
    expect(isCompressibleContentType("text/javascript", "br")).toBe(false);

    // Compressible types
    expect(isCompressibleContentType("application/json; charset=utf-8")).toBe(true);
    expect(isCompressibleContentType("application/json", "identity")).toBe(true);
    expect(isCompressibleContentType("application/javascript")).toBe(true);
    expect(isCompressibleContentType("text/css")).toBe(true);
    expect(isCompressibleContentType("text/plain")).toBe(true);
    expect(isCompressibleContentType("image/svg+xml")).toBe(true);
    expect(isCompressibleContentType("application/wasm")).toBe(true);
    expect(isCompressibleContentType(null)).toBe(true);

    const caps = parseTunnelCapabilities(" BIN-WS-TXT , ws-txt-batch, deflate-raw , ");
    expect(caps.has(CAP_BIN_WS_TXT)).toBe(true);
    expect(caps.has(CAP_WS_TXT_BATCH)).toBe(true);
    expect(caps.has(CAP_DEFLATE_RAW)).toBe(true);
    expect(parseTunnelCapabilities(null).size).toBe(0);
  });

  it("parses http_res_cancel and ping/pong with optional ts", () => {
    expect(parseControlMessage('{"t":"ping"}')).toEqual({ t: "ping" });
    expect(parseControlMessage('{"t":"pong"}')).toEqual({ t: "pong" });
    expect(parseControlMessage('{"t":"ping","ts":1700000000}')).toEqual({
      t: "ping",
      ts: 1700000000,
    });
    expect(parseControlMessage('{"t":"pong","ts":1700000001}')).toEqual({
      t: "pong",
      ts: 1700000001,
    });
    expect(parseControlMessage('{"t":"ping","ts":"bad"}')).toBeNull();
    expect(parseControlMessage('{"t":"http_res_cancel","id":42}')).toEqual({
      t: "http_res_cancel",
      id: 42,
    });
    expect(parseControlMessage('{"t":"http_res_cancel"}')).toBeNull();
  });

  it("derives valid Cloudflare DO location hints from request.cf metadata", () => {
    expect(deriveLocationHint({ continent: "AS", country: "JP", longitude: "139.69" })).toBe(
      "apac",
    );
    expect(deriveLocationHint({ continent: "NA", country: "US", longitude: -122.41 })).toBe("wnam");
    expect(deriveLocationHint({ continent: "NA", country: "US", longitude: "-74.00" })).toBe(
      "enam",
    );
    expect(deriveLocationHint({ continent: "EU", country: "DE", longitude: 8.68 })).toBe("weur");
    expect(deriveLocationHint({ continent: "EU", country: "PL", longitude: 21.01 })).toBe("eeur");
    expect(deriveLocationHint({ continent: "SA", country: "BR" })).toBe("sam");
    expect(deriveLocationHint({ continent: "OC", country: "AU" })).toBe("oc");
    expect(deriveLocationHint({ continent: "AF", country: "ZA" })).toBe("afr");
    expect(deriveLocationHint({ continent: "AS", country: "AE" })).toBe("me");
    expect(deriveLocationHint(null)).toBeUndefined();
    expect(deriveLocationHint({})).toBeUndefined();
  });

  it("parses valid first-level tunnel slugs and rejects nested or malformed hosts", () => {
    expect(parseTunnelSlugFromHost("bc-abcdef1234567890abcd.openma.dev", "openma.dev", "bc-")).toBe(
      "abcdef1234567890abcd",
    );
    expect(
      parseTunnelSlugFromHost("BC-ABCDEF1234567890ABCD.openma.dev:443", "openma.dev", "bc-"),
    ).toBe("abcdef1234567890abcd");
    expect(
      parseTunnelSlugFromHost("sub.bc-abcdef1234567890abcd.openma.dev", "openma.dev", "bc-"),
    ).toBeNull();
    expect(parseTunnelSlugFromHost("api.backchat.openma.dev", "openma.dev", "bc-")).toBeNull();
    expect(parseTunnelSlugFromHost("bc-short.openma.dev", "openma.dev", "bc-")).toBeNull();
    expect(
      parseTunnelSlugFromHost("bc-bad_char1234567890.openma.dev", "openma.dev", "bc-"),
    ).toBeNull();
  });

  it("extracts forwarded request headers safely and injects canonical TLS headers", () => {
    const req = new Request("https://bc-abcdef1234567890abcd.openma.dev/oauth/token", {
      method: "POST",
      headers: {
        authorization: "DPoP tok123",
        dpop: "proof-jwt",
        cookie: "t3_session=abc",
        origin: "https://bc-abcdef1234567890abcd.openma.dev",
        "cf-connecting-ip": "203.0.113.42",
        "x-forwarded-proto": "http",
        "x-forwarded-host": "spoofed.evil",
        "accept-encoding": "br, gzip",
        connection: "keep-alive, x-custom-hop",
        "x-custom-hop": "drop-me",
      },
    });
    const headers = extractForwardedRequestHeaders(req, "bc-abcdef1234567890abcd.openma.dev");
    const map = new Map(headers);
    expect(map.get("authorization")).toBe("DPoP tok123");
    expect(map.get("dpop")).toBe("proof-jwt");
    expect(map.get("cookie")).toBe("t3_session=abc");
    expect(map.get("host")).toBe("bc-abcdef1234567890abcd.openma.dev");
    expect(map.get("x-forwarded-proto")).toBe("https");
    expect(map.get("x-forwarded-host")).toBe("bc-abcdef1234567890abcd.openma.dev");
    expect(map.get("x-forwarded-for")).toBe("203.0.113.42");
    expect(map.has("accept-encoding")).toBe(false);
    expect(map.has("x-custom-hop")).toBe(false);
    expect(map.has("connection")).toBe(false);
  });

  it("preserves multiple Set-Cookie headers when building worker responses", () => {
    const headers = buildWorkerResponseHeaders([
      ["content-type", "application/json"],
      ["set-cookie", "a=1; Path=/; HttpOnly"],
      ["set-cookie", "b=2; Path=/; Secure"],
      ["transfer-encoding", "chunked"],
    ]);
    expect(headers.get("content-type")).toBe("application/json");
    expect(headers.get("transfer-encoding")).toBeNull();
    expect(headers.getSetCookie()).toEqual(["a=1; Path=/; HttpOnly", "b=2; Path=/; Secure"]);
  });

  it("sanitizes reserved WebSocket close codes", () => {
    expect(sanitizeWebSocketCloseCode(1000)).toBe(1000);
    expect(sanitizeWebSocketCloseCode(1008)).toBe(1008);
    expect(sanitizeWebSocketCloseCode(4003)).toBe(4003);
    expect(sanitizeWebSocketCloseCode(1005)).toBe(1000);
    expect(sanitizeWebSocketCloseCode(1006)).toBe(1000);
    expect(sanitizeWebSocketCloseCode(undefined)).toBe(1000);
  });

  it("compares secrets in constant time", async () => {
    expect(await timingSafeEqualStrings("secret-a", "secret-a")).toBe(true);
    expect(await timingSafeEqualStrings("secret-a", "secret-b")).toBe(false);
    expect(await timingSafeEqualStrings("short", "longer-secret")).toBe(false);
  });

  it("parses tunnel lanes and selects preferred HTTP lanes accurately", () => {
    expect(TUNNEL_LANES).toEqual(["interactive", "bulk"]);

    expect(parseTunnelLane(undefined)).toBe("interactive");
    expect(parseTunnelLane(null)).toBe("interactive");
    expect(parseTunnelLane("")).toBe("interactive");
    expect(parseTunnelLane("interactive")).toBe("interactive");
    expect(parseTunnelLane("unknown")).toBe("interactive");
    expect(parseTunnelLane("bulk")).toBe("bulk");
    expect(parseTunnelLane("  BULK  ")).toBe("bulk");

    expect(selectPreferredLaneForHttp("GET", "/assets/index-abc12345.js")).toBe("bulk");
    expect(selectPreferredLaneForHttp("HEAD", "/api/assets/logo.png")).toBe("bulk");
    expect(selectPreferredLaneForHttp("get", "/attachments/42/photo.jpg")).toBe("bulk");
    expect(selectPreferredLaneForHttp("GET", "/files/report.pdf")).toBe("bulk");
    expect(selectPreferredLaneForHttp("HEAD", "/download/archive.tar.gz")).toBe("bulk");

    // Mutating requests and interactive APIs always prefer interactive
    expect(selectPreferredLaneForHttp("POST", "/attachments/upload")).toBe("interactive");
    expect(selectPreferredLaneForHttp("PUT", "/files/doc.txt")).toBe("interactive");
    expect(selectPreferredLaneForHttp("DELETE", "/assets/old.js")).toBe("interactive");
    expect(selectPreferredLaneForHttp("GET", "/api/threads")).toBe("interactive");
    expect(selectPreferredLaneForHttp("GET", "/oauth/token")).toBe("interactive");
    expect(selectPreferredLaneForHttp("GET", "/ws")).toBe("interactive");
  });
});

describe("TunnelRegistryDO", () => {
  it("migrates legacy nodes table safely and persists locationHint across endpoints", async () => {
    const { db, sql } = createMockSqlStorage();
    // Simulate a pre-existing deployed SQLite schema without location_hint.
    db.exec(`
      CREATE TABLE nodes (
        slug TEXT PRIMARY KEY,
        environment_id TEXT NOT NULL,
        label TEXT,
        token_hash TEXT NOT NULL,
        created_at INTEGER NOT NULL,
        last_connected_at INTEGER,
        revoked_at INTEGER
      );
      INSERT INTO nodes (slug, environment_id, label, token_hash, created_at)
      VALUES ('legacy0123456789abcd', 'env-legacy', 'Legacy Mac', 'deadbeef', 1700000000000);
    `);

    const registry = new TunnelRegistryDO({ storage: { sql } } as unknown as DurableObjectState);

    // Legacy node survives migration with null locationHint.
    const legacyResolve = await (
      await registry.fetch(
        new Request("https://registry.internal/internal/resolve/legacy0123456789abcd"),
      )
    ).json();
    expect(legacyResolve).toEqual({
      active: true,
      environmentId: "env-legacy",
      locationHint: null,
    });

    // Enable open beta to register without invite code.
    await registry.fetch(
      new Request("https://registry.internal/internal/policy", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ openBeta: true }),
      }),
    );

    const regRes = await registry.fetch(
      new Request("https://registry.internal/internal/register", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          environmentId: "env-tokyo-mac",
          label: "Tokyo Mac",
          locationHint: "apac",
        }),
      }),
    );
    expect(regRes.status).toBe(201);
    const registered = (await regRes.json()) as {
      slug: string;
      nodeToken: string;
      locationHint: string | null;
    };
    expect(registered.locationHint).toBe("apac");

    const verifyRes = await registry.fetch(
      new Request("https://registry.internal/internal/verify-connect", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          slug: registered.slug,
          environmentId: "env-tokyo-mac",
          nodeToken: registered.nodeToken,
          locationHint: "wnam",
        }),
      }),
    );
    expect(verifyRes.status).toBe(200);
    const verified = (await verifyRes.json()) as { ok: boolean; locationHint: string | null };
    expect(verified.ok).toBe(true);
    expect(verified.locationHint).toBe("wnam");

    const resolveRes = await (
      await registry.fetch(
        new Request(`https://registry.internal/internal/resolve/${registered.slug}`),
      )
    ).json();
    expect(resolveRes).toEqual({
      active: true,
      environmentId: "env-tokyo-mac",
      locationHint: "wnam",
    });

    const listRes = (await (
      await registry.fetch(new Request("https://registry.internal/internal/nodes"))
    ).json()) as { nodes: Array<{ slug: string; locationHint: string | null }> };
    const listed = listRes.nodes.find((n) => n.slug === registered.slug);
    expect(listed?.locationHint).toBe("wnam");
  });
});

describe("TunnelNodeDO", () => {
  it("recovers host and client WebSockets after hibernation and configures auto-response", async () => {
    installCfGlobals();
    const state = createMockDoState();
    const do1 = new TunnelNodeDO(state.ctx);
    state.setDO(do1);

    // Verify ping/pong auto-response pair is configured for hibernation.
    const autoPair = state.getAutoResponsePair();
    expect(autoPair?.request).toBe('{"t":"ping"}');
    expect(autoPair?.response).toBe('{"t":"pong"}');

    // Connect host socket.
    const hostConnectRes = (await do1.fetch(
      new Request("https://node.internal/__tunnel/connect", {
        headers: {
          upgrade: "websocket",
          "x-backchat-colo": "SJC",
          "x-backchat-rtt-ms": "18",
        },
      }),
    )) as Response & { webSocket: MockWebSocket };
    expect(hostConnectRes.status).toBe(101);
    const hostClientWs = hostConnectRes.webSocket;
    hostClientWs.accept();

    const hostReceived: Array<TunnelControlMessage> = [];
    hostClientWs.addEventListener("message", (event) => {
      const data = (event as { data: string | ArrayBuffer }).data;
      if (typeof data === "string") {
        const parsed = parseControlMessage(data);
        if (parsed) {
          hostReceived.push(parsed);
          if (parsed.t === "ws_open") {
            hostClientWs.send(JSON.stringify({ t: "ws_opened", id: parsed.id, protocol: "t3" }));
          }
        }
      }
    });

    // Open a downstream client WebSocket.
    const clientUpgradeRes = (await do1.fetch(
      new Request("https://bc-test.openma.dev/ws", {
        headers: {
          upgrade: "websocket",
          "sec-websocket-protocol": "t3",
        },
      }),
    )) as Response & { webSocket: MockWebSocket };
    expect(clientUpgradeRes.status).toBe(101);
    const downstreamClientWs = clientUpgradeRes.webSocket;
    downstreamClientWs.accept();

    const downstreamReceived: Array<string> = [];
    downstreamClientWs.addEventListener("message", (event) => {
      const data = (event as { data: string | ArrayBuffer }).data;
      if (typeof data === "string") {
        downstreamReceived.push(data);
      }
    });

    // Simulate hibernation: construct a brand-new TunnelNodeDO instance sharing only ctx!
    const do2 = new TunnelNodeDO(state.ctx);
    state.setDO(do2);

    const status = (await (
      await do2.fetch(new Request("https://node.internal/__tunnel/status"))
    ).json()) as Record<string, unknown>;
    expect(status.online).toBe(true);
    expect(status.colo).toBe("SJC");
    expect(status.activeWebSockets).toBe(1);

    // Host sends ws_txt -> recovered hibernated client WS receives it.
    hostClientWs.send(JSON.stringify({ t: "ws_txt", id: 1, data: "hello-after-hibernation" }));
    expect(downstreamReceived).toEqual(["hello-after-hibernation"]);

    // Hibernated client WS sends message -> recovered host WS receives it.
    downstreamClientWs.send("reply-from-client");
    expect(hostReceived).toContainEqual({ t: "ws_txt", id: 1, data: "reply-from-client" });
  });

  it("holds client requests during the reconnect grace window and succeeds when host reconnects", async () => {
    installCfGlobals();
    const state = createMockDoState();
    const nodeDo = new TunnelNodeDO(state.ctx);
    state.setDO(nodeDo);

    // Connect host, then disconnect to enter recent-disconnect state.
    const firstConnect = (await nodeDo.fetch(
      new Request("https://node.internal/__tunnel/connect", {
        headers: { upgrade: "websocket", "x-backchat-colo": "NRT" },
      }),
    )) as Response & { webSocket: MockWebSocket };
    firstConnect.webSocket.accept();
    firstConnect.webSocket.close(1006, "Wi-Fi blip");

    // Issue a client HTTP request while host is briefly offline.
    const pendingClientRes = nodeDo.fetch(new Request("https://bc-test.openma.dev/ping-test"));

    // Reconnect host while request is waiting inside the 2.5s grace window.
    await Promise.resolve();
    const secondConnect = (await nodeDo.fetch(
      new Request("https://node.internal/__tunnel/connect", {
        headers: { upgrade: "websocket", "x-backchat-colo": "NRT" },
      }),
    )) as Response & { webSocket: MockWebSocket };
    const hostWs = secondConnect.webSocket;
    hostWs.addEventListener("message", (event) => {
      const data = (event as { data: string | ArrayBuffer }).data;
      if (typeof data !== "string") return;
      const msg = parseControlMessage(data);
      if (msg?.t === "http_req") {
        hostWs.send(
          JSON.stringify({
            t: "http_res",
            id: msg.id,
            status: 200,
            headers: [["content-type", "text/plain"]],
            hasBody: true,
          }),
        );
        hostWs.send(
          encodeBinaryFrame(FRAME_HTTP_RES_BODY, msg.id, new TextEncoder().encode("recovered!")),
        );
        hostWs.send(JSON.stringify({ t: "http_res_end", id: msg.id }));
      }
    });
    hostWs.accept();

    const response = await pendingClientRes;
    expect(response.status).toBe(200);
    expect(await response.text()).toBe("recovered!");

    const status = (await (
      await nodeDo.fetch(new Request("https://node.internal/__tunnel/status"))
    ).json()) as Record<string, unknown>;
    expect(status.reconnectCount).toBe(1);
    expect(status.totalRequests).toBe(1);
    expect(status.lastDisconnectedAt).not.toBeNull();
    expect(Number(status.bytesIn)).toBeGreaterThan(0);
    expect(Number(status.bytesOut)).toBeGreaterThan(0);

    // Revoking immediately rejects requests without waiting for grace window.
    await nodeDo.fetch(new Request("https://node.internal/__tunnel/revoke", { method: "POST" }));
    const afterRevoke = await nodeDo.fetch(new Request("https://bc-test.openma.dev/after-revoke"));
    expect(afterRevoke.status).toBe(503);
  });

  it("buffers offline webhooks in SQLite and replays them FIFO when host connects", async () => {
    installCfGlobals();
    const state = createMockDoState();
    const nodeDo = new TunnelNodeDO(state.ctx);
    state.setDO(nodeDo);

    // Host has never connected (offline with no grace wait).
    const r1 = await nodeDo.fetch(
      new Request("https://bc-test.openma.dev/api/webhooks/github", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ seq: 1 }),
      }),
    );
    expect(r1.status).toBe(202);
    expect(await r1.json()).toMatchObject({ queued: true, heldCount: 1 });

    const r2 = await nodeDo.fetch(
      new Request("https://bc-test.openma.dev/hooks/linear", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ seq: 2 }),
      }),
    );
    expect(r2.status).toBe(202);
    expect(await r2.json()).toMatchObject({ queued: true, heldCount: 2 });

    const r3 = await nodeDo.fetch(
      new Request("https://bc-test.openma.dev/custom/callback", {
        method: "PATCH",
        headers: {
          "content-type": "application/json",
          "x-backchat-hold-offline": "1",
        },
        body: JSON.stringify({ seq: 3 }),
      }),
    );
    expect(r3.status).toBe(202);
    expect(await r3.json()).toMatchObject({ queued: true, heldCount: 3 });

    // Non-webhook offline request still gets 503.
    const nonWebhook = await nodeDo.fetch(
      new Request("https://bc-test.openma.dev/api/threads", { method: "POST", body: "{}" }),
    );
    expect(nonWebhook.status).toBe(503);

    // Inspect held-webhooks endpoint and status telemetry.
    const heldBefore = (await (
      await nodeDo.fetch(new Request("https://node.internal/__tunnel/held-webhooks"))
    ).json()) as { count: number; webhooks: Array<{ path: string; method: string }> };
    expect(heldBefore.count).toBe(3);
    expect(heldBefore.webhooks.map((w) => w.path)).toEqual([
      "/api/webhooks/github",
      "/hooks/linear",
      "/custom/callback",
    ]);

    const statusBefore = (await (
      await nodeDo.fetch(new Request("https://node.internal/__tunnel/status"))
    ).json()) as { heldWebhooks: number };
    expect(statusBefore.heldWebhooks).toBe(3);

    // Connect host and verify FIFO replay.
    const replayed: Array<{ method: string; path: string; body: string }> = [];
    const bodyBuffers = new Map<number, Array<Uint8Array>>();
    const pendingMeta = new Map<number, { method: string; path: string }>();

    const connectRes = (await nodeDo.fetch(
      new Request("https://node.internal/__tunnel/connect", {
        headers: { upgrade: "websocket" },
      }),
    )) as Response & { webSocket: MockWebSocket };
    const hostWs = connectRes.webSocket;

    const handleHostInbound = (data: string | ArrayBuffer) => {
      if (typeof data !== "string") {
        const frame = decodeBinaryFrame(data);
        if (frame?.frameType === FRAME_HTTP_REQ_BODY) {
          const arr = bodyBuffers.get(frame.streamId) ?? [];
          arr.push(frame.payload);
          bodyBuffers.set(frame.streamId, arr);
        }
        return;
      }
      const msg = parseControlMessage(data);
      if (!msg) return;
      if (msg.t === "http_req") {
        pendingMeta.set(msg.id, { method: msg.method, path: msg.path });
      } else if (msg.t === "http_req_end") {
        const meta = pendingMeta.get(msg.id)!;
        const chunks = bodyBuffers.get(msg.id) ?? [];
        const body = Buffer.concat(chunks.map((c) => Buffer.from(c))).toString("utf8");
        replayed.push({ method: meta.method, path: meta.path, body });
        hostWs.send(
          JSON.stringify({
            t: "http_res",
            id: msg.id,
            status: 200,
            headers: [],
            hasBody: false,
          }),
        );
      }
    };

    hostWs.addEventListener("message", (event) => {
      handleHostInbound((event as { data: string | ArrayBuffer }).data);
    });
    hostWs.accept();

    await state.flushWaitUntil();

    expect(replayed).toEqual([
      { method: "POST", path: "/api/webhooks/github", body: JSON.stringify({ seq: 1 }) },
      { method: "POST", path: "/hooks/linear", body: JSON.stringify({ seq: 2 }) },
      { method: "PATCH", path: "/custom/callback", body: JSON.stringify({ seq: 3 }) },
    ]);

    const heldAfter = (await (
      await nodeDo.fetch(new Request("https://node.internal/__tunnel/held-webhooks"))
    ).json()) as { count: number };
    expect(heldAfter.count).toBe(0);

    // Verify DELETE /__tunnel/held-webhooks clears queued entries.
    hostWs.close(1000, "offline");
    // Age lastDisconnectedAt by revoking? No, use a fresh DO so it's offline without grace wait.
    const state2 = createMockDoState();
    const nodeDo2 = new TunnelNodeDO(state2.ctx);
    state2.setDO(nodeDo2);
    await nodeDo2.fetch(
      new Request("https://bc-test.openma.dev/api/webhooks/test", { method: "POST", body: "abc" }),
    );
    const delRes = (await (
      await nodeDo2.fetch(
        new Request("https://node.internal/__tunnel/held-webhooks", { method: "DELETE" }),
      )
    ).json()) as { ok: boolean; cleared: number };
    expect(delRes).toEqual({ ok: true, cleared: 1 });
  });

  it("propagates http_res_cancel to host when downstream cancels a streaming response", async () => {
    installCfGlobals();
    const state = createMockDoState();
    const nodeDo = new TunnelNodeDO(state.ctx);
    state.setDO(nodeDo);

    const connectRes = (await nodeDo.fetch(
      new Request("https://node.internal/__tunnel/connect", {
        headers: { upgrade: "websocket" },
      }),
    )) as Response & { webSocket: MockWebSocket };
    const hostWs = connectRes.webSocket;
    hostWs.accept();

    const receivedControls: Array<TunnelControlMessage> = [];
    hostWs.addEventListener("message", (event) => {
      const data = (event as { data: string | ArrayBuffer }).data;
      if (typeof data !== "string") return;
      const msg = parseControlMessage(data);
      if (!msg) return;
      receivedControls.push(msg);
      if (msg.t === "http_req") {
        hostWs.send(
          JSON.stringify({
            t: "http_res",
            id: msg.id,
            status: 200,
            headers: [["content-type", "text/event-stream"]],
            hasBody: true,
          }),
        );
        hostWs.send(
          encodeBinaryFrame(FRAME_HTTP_RES_BODY, msg.id, new TextEncoder().encode("chunk-1")),
        );
      }
    });

    const response = await nodeDo.fetch(new Request("https://bc-test.openma.dev/events"));
    expect(response.status).toBe(200);
    const reader = response.body!.getReader();
    const first = await reader.read();
    expect(new TextDecoder().decode(first.value)).toBe("chunk-1");

    await reader.cancel("client navigated away");
    expect(receivedControls).toContainEqual({ t: "http_res_cancel", id: 1 });
  });

  it("enforces strict per-stream FIFO ordering when compressed FRAME_HTTP_RES_BODY is followed synchronously by http_res_end and reports bandwidth savings", async () => {
    installCfGlobals();
    const state = createMockDoState();
    const nodeDo = new TunnelNodeDO(state.ctx);
    state.setDO(nodeDo);

    const connectRes = (await nodeDo.fetch(
      new Request("https://node.internal/__tunnel/connect", {
        headers: {
          upgrade: "websocket",
          "x-backchat-caps": "bin-ws-txt,ws-txt-batch,deflate-raw",
        },
      }),
    )) as Response & { webSocket: MockWebSocket };
    const hostWs = connectRes.webSocket;
    hostWs.accept();

    const largePart1 = `START:${"compressible-json-chunk-".repeat(600)}:MID`;
    const tailPart2 = ":TAIL_UNCOMPRESSED_END";
    const compressedPart1 = await deflateRawWeb(new TextEncoder().encode(largePart1));
    expect(compressedPart1.byteLength).toBeLessThan(largePart1.length * 0.15);

    hostWs.addEventListener("message", (event) => {
      const data = (event as { data: string | ArrayBuffer }).data;
      if (typeof data !== "string") return;
      const msg = parseControlMessage(data);
      if (msg?.t === "http_req") {
        // Send headers, then large compressed chunk, then uncompressed chunk, then http_res_end ALL synchronously!
        hostWs.send(
          JSON.stringify({
            t: "http_res",
            id: msg.id,
            status: 200,
            headers: [["content-type", "text/plain; charset=utf-8"]],
            hasBody: true,
          }),
        );
        hostWs.send(encodeBinaryFrame(FRAME_HTTP_RES_BODY, msg.id, compressedPart1, true));
        hostWs.send(
          encodeBinaryFrame(
            FRAME_HTTP_RES_BODY,
            msg.id,
            new TextEncoder().encode(tailPart2),
            false,
          ),
        );
        hostWs.send(JSON.stringify({ t: "http_res_end", id: msg.id }));
      }
    });

    const response = await nodeDo.fetch(new Request("https://bc-test.openma.dev/api/large"));
    expect(response.status).toBe(200);
    const bodyText = await response.text();
    expect(bodyText).toBe(largePart1 + tailPart2);

    const status = (await (
      await nodeDo.fetch(new Request("https://node.internal/__tunnel/status"))
    ).json()) as {
      bytesOut: number;
      rawBytesOut: number;
      savedBytes: number;
    };
    expect(status.rawBytesOut).toBeGreaterThan(status.bytesOut);
    expect(status.savedBytes).toBeGreaterThan(0);
  });

  it("unpacks FRAME_WS_TXT_BATCH into separate client WS messages, uses binary WS frames for capable hosts across hibernation, and preserves legacy fallback", async () => {
    installCfGlobals();

    // 1. Modern host advertising bin-ws-txt, ws-txt-batch, deflate-raw
    const state = createMockDoState();
    const do1 = new TunnelNodeDO(state.ctx);
    state.setDO(do1);

    const hostConnectRes = (await do1.fetch(
      new Request("https://node.internal/__tunnel/connect", {
        headers: {
          upgrade: "websocket",
          "x-backchat-caps": "bin-ws-txt,ws-txt-batch,deflate-raw",
        },
      }),
    )) as Response & { webSocket: MockWebSocket };
    const hostWs = hostConnectRes.webSocket;
    hostWs.accept();

    const hostReceivedBinary: Array<ReturnType<typeof decodeBinaryFrame>> = [];
    const hostReceivedControls: Array<TunnelControlMessage> = [];
    hostWs.addEventListener("message", (event) => {
      const data = (event as { data: string | ArrayBuffer }).data;
      if (typeof data === "string") {
        const msg = parseControlMessage(data);
        if (msg) {
          hostReceivedControls.push(msg);
          if (msg.t === "ws_open") {
            hostWs.send(JSON.stringify({ t: "ws_opened", id: msg.id, protocol: "t3" }));
          }
        }
      } else {
        hostReceivedBinary.push(decodeBinaryFrame(data));
      }
    });

    const clientUpgradeRes = (await do1.fetch(
      new Request("https://bc-test.openma.dev/ws", {
        headers: { upgrade: "websocket", "sec-websocket-protocol": "t3" },
      }),
    )) as Response & { webSocket: MockWebSocket };
    expect(clientUpgradeRes.status).toBe(101);
    const clientWs = clientUpgradeRes.webSocket;
    clientWs.accept();

    const clientMessages: Array<string> = [];
    clientWs.addEventListener("message", (event) => {
      const data = (event as { data: string | ArrayBuffer }).data;
      if (typeof data === "string") {
        clientMessages.push(data);
      }
    });

    // Simulate hibernation: caps must survive in host WS attachment!
    const do2 = new TunnelNodeDO(state.ctx);
    state.setDO(do2);

    const enc = new TextEncoder();
    const dec = new TextDecoder();

    // Host sends compressed FRAME_WS_TXT_BATCH followed synchronously by uncompressed FRAME_WS_TXT
    const batchPayload = encodeWsTextBatch([
      enc.encode('{"seq":1,"text":"' + "alpha ".repeat(120) + '"}'),
      enc.encode('{"seq":2,"text":"' + "beta ".repeat(120) + '"}'),
      enc.encode('{"seq":3,"text":"gamma"}'),
    ]);
    const compressedBatch = await deflateRawWeb(batchPayload);
    hostWs.send(encodeBinaryFrame(FRAME_WS_TXT_BATCH, 1, compressedBatch, true));
    hostWs.send(encodeBinaryFrame(FRAME_WS_TXT, 1, enc.encode('{"seq":4,"text":"delta"}'), false));
    await state.flushWaitUntil();

    expect(clientMessages).toEqual([
      '{"seq":1,"text":"' + "alpha ".repeat(120) + '"}',
      '{"seq":2,"text":"' + "beta ".repeat(120) + '"}',
      '{"seq":3,"text":"gamma"}',
      '{"seq":4,"text":"delta"}',
    ]);

    // Client sends large compressible text immediately followed by small text -> must arrive in FIFO order as FRAME_WS_TXT!
    const largeClientMsg = '{"client":"big","data":"' + "hello-world-".repeat(200) + '"}';
    const smallClientMsg = '{"client":"small"}';
    clientWs.send(largeClientMsg);
    clientWs.send(smallClientMsg);
    await state.flushWaitUntil();

    expect(hostReceivedBinary.length).toBe(2);
    expect(hostReceivedBinary[0]?.frameType).toBe(FRAME_WS_TXT);
    expect(hostReceivedBinary[0]?.compressed).toBe(true);
    expect(dec.decode(await inflateRawWeb(hostReceivedBinary[0]!.payload))).toBe(largeClientMsg);
    expect(hostReceivedBinary[1]?.frameType).toBe(FRAME_WS_TXT);
    expect(hostReceivedBinary[1]?.compressed).toBe(false);
    expect(dec.decode(hostReceivedBinary[1]!.payload)).toBe(smallClientMsg);
    expect(hostReceivedControls.some((m) => m.t === "ws_txt")).toBe(false);

    // 2. Legacy host (no x-backchat-caps header) still receives legacy { t: "ws_txt" }
    const legacyState = createMockDoState();
    const legacyDo = new TunnelNodeDO(legacyState.ctx);
    legacyState.setDO(legacyDo);

    const legacyConnectRes = (await legacyDo.fetch(
      new Request("https://node.internal/__tunnel/connect", {
        headers: { upgrade: "websocket" },
      }),
    )) as Response & { webSocket: MockWebSocket };
    const legacyHostWs = legacyConnectRes.webSocket;
    legacyHostWs.accept();

    const legacyControls: Array<TunnelControlMessage> = [];
    const legacyBinaries: Array<Uint8Array> = [];
    legacyHostWs.addEventListener("message", (event) => {
      const data = (event as { data: string | ArrayBuffer }).data;
      if (typeof data === "string") {
        const msg = parseControlMessage(data);
        if (msg) {
          legacyControls.push(msg);
          if (msg.t === "ws_open") {
            legacyHostWs.send(JSON.stringify({ t: "ws_opened", id: msg.id }));
          }
        }
      } else {
        legacyBinaries.push(new Uint8Array(data));
      }
    });

    const legacyClientRes = (await legacyDo.fetch(
      new Request("https://bc-test.openma.dev/ws", { headers: { upgrade: "websocket" } }),
    )) as Response & { webSocket: MockWebSocket };
    const legacyClientWs = legacyClientRes.webSocket;
    legacyClientWs.accept();
    legacyClientWs.send("legacy-hello");

    expect(legacyControls).toContainEqual({ t: "ws_txt", id: 1, data: "legacy-hello" });
    expect(legacyBinaries).toHaveLength(0);
  });

  it("compresses compressible client HTTP request bodies when host supports deflate-raw", async () => {
    installCfGlobals();
    const state = createMockDoState();
    const nodeDo = new TunnelNodeDO(state.ctx);
    state.setDO(nodeDo);

    const connectRes = (await nodeDo.fetch(
      new Request("https://node.internal/__tunnel/connect", {
        headers: {
          upgrade: "websocket",
          "x-backchat-caps": "deflate-raw",
        },
      }),
    )) as Response & { webSocket: MockWebSocket };
    const hostWs = connectRes.webSocket;
    hostWs.accept();

    const receivedFrames: Array<ReturnType<typeof decodeBinaryFrame>> = [];
    hostWs.addEventListener("message", (event) => {
      const data = (event as { data: string | ArrayBuffer }).data;
      if (typeof data !== "string") {
        receivedFrames.push(decodeBinaryFrame(data));
        return;
      }
      const msg = parseControlMessage(data);
      if (msg?.t === "http_req_end") {
        hostWs.send(
          JSON.stringify({
            t: "http_res",
            id: msg.id,
            status: 200,
            headers: [],
            hasBody: false,
          }),
        );
      }
    });

    const jsonPayload = JSON.stringify({ payload: "upload-data-".repeat(300) });
    const res1 = await nodeDo.fetch(
      new Request("https://bc-test.openma.dev/api/upload", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: jsonPayload,
      }),
    );
    expect(res1.status).toBe(200);
    expect(receivedFrames[0]?.frameType).toBe(FRAME_HTTP_REQ_BODY);
    expect(receivedFrames[0]?.compressed).toBe(true);
    expect(new TextDecoder().decode(await inflateRawWeb(receivedFrames[0]!.payload))).toBe(
      jsonPayload,
    );

    // Non-compressible content-type (image/png) is sent uncompressed even if bytes are repetitive
    const fakePng = new Uint8Array(2048).fill(0x42);
    const res2 = await nodeDo.fetch(
      new Request("https://bc-test.openma.dev/api/image", {
        method: "POST",
        headers: { "content-type": "image/png" },
        body: fakePng,
      }),
    );
    expect(res2.status).toBe(200);
    expect(receivedFrames[1]?.frameType).toBe(FRAME_HTTP_REQ_BODY);
    expect(receivedFrames[1]?.compressed).toBe(false);
    expect(receivedFrames[1]?.payload.byteLength).toBe(2048);
  });

  it("routes bulk assets and interactive traffic across dual lanes with 0ms failover when one lane drops", async () => {
    installCfGlobals();
    const state = createMockDoState();
    const nodeDo = new TunnelNodeDO(state.ctx);
    state.setDO(nodeDo);

    const interactiveConnect = (await nodeDo.fetch(
      new Request("https://node.internal/__tunnel/connect", {
        headers: {
          upgrade: "websocket",
          "x-backchat-lane": "interactive",
          "x-backchat-colo": "NRT",
        },
      }),
    )) as Response & { webSocket: MockWebSocket };
    const bulkConnect = (await nodeDo.fetch(
      new Request("https://node.internal/__tunnel/connect", {
        headers: {
          upgrade: "websocket",
          "x-backchat-lane": "bulk",
          "x-backchat-colo": "NRT",
        },
      }),
    )) as Response & { webSocket: MockWebSocket };

    const interactiveHostWs = interactiveConnect.webSocket;
    const bulkHostWs = bulkConnect.webSocket;
    const interactivePaths: Array<string> = [];
    const bulkPaths: Array<string> = [];
    const interactiveControls: Array<TunnelControlMessage> = [];
    const bulkCloseEvents: Array<{ code: number; reason: string }> = [];
    const interactiveCloseEvents: Array<{ code: number; reason: string }> = [];

    const attachHostResponder = (
      ws: MockWebSocket,
      tag: string,
      paths: Array<string>,
      controls?: Array<TunnelControlMessage>,
    ) => {
      ws.addEventListener("message", (event) => {
        const data = (event as { data: string | ArrayBuffer }).data;
        if (typeof data !== "string") return;
        const msg = parseControlMessage(data);
        if (!msg) return;
        controls?.push(msg);
        if (msg.t === "http_req") {
          paths.push(`${msg.method} ${msg.path}`);
          ws.send(
            JSON.stringify({
              t: "http_res",
              id: msg.id,
              status: 200,
              headers: [["content-type", "text/plain"]],
              hasBody: true,
            }),
          );
          ws.send(
            encodeBinaryFrame(
              FRAME_HTTP_RES_BODY,
              msg.id,
              new TextEncoder().encode(`served-by:${tag}:${msg.path}`),
            ),
          );
          ws.send(JSON.stringify({ t: "http_res_end", id: msg.id }));
        } else if (msg.t === "ws_open") {
          paths.push(`WS ${msg.path}`);
          ws.send(JSON.stringify({ t: "ws_opened", id: msg.id, protocol: "t3" }));
        }
      });
    };

    attachHostResponder(interactiveHostWs, "interactive", interactivePaths, interactiveControls);
    attachHostResponder(bulkHostWs, "bulk", bulkPaths);
    interactiveHostWs.addEventListener("close", (e) => {
      interactiveCloseEvents.push(e as { code: number; reason: string });
    });
    bulkHostWs.addEventListener("close", (e) => {
      bulkCloseEvents.push(e as { code: number; reason: string });
    });
    interactiveHostWs.accept();
    bulkHostWs.accept();

    const statusDual = (await (
      await nodeDo.fetch(new Request("https://node.internal/__tunnel/status"))
    ).json()) as { online: boolean; lanes: Array<string>; reconnectCount: number };
    expect(statusDual.online).toBe(true);
    expect(statusDual.lanes).toEqual(["bulk", "interactive"]);
    expect(statusDual.reconnectCount).toBe(0);

    // Asset GET goes to bulk; API GET and WS go to interactive.
    const assetRes = await nodeDo.fetch(new Request("https://bc-test.openma.dev/assets/app.js"));
    expect(await assetRes.text()).toBe("served-by:bulk:/assets/app.js");

    // Hibernation recovery restores BOTH lanes!
    const hibernatedDo = new TunnelNodeDO(state.ctx);
    state.setDO(hibernatedDo);
    const statusAfterHibernation = (await (
      await hibernatedDo.fetch(new Request("https://node.internal/__tunnel/status"))
    ).json()) as { online: boolean; lanes: Array<string> };
    expect(statusAfterHibernation.online).toBe(true);
    expect(statusAfterHibernation.lanes).toEqual(["bulk", "interactive"]);

    const apiRes = await hibernatedDo.fetch(new Request("https://bc-test.openma.dev/api/threads"));
    expect(await apiRes.text()).toBe("served-by:interactive:/api/threads");

    const wsUpgrade = (await hibernatedDo.fetch(
      new Request("https://bc-test.openma.dev/ws", {
        headers: { upgrade: "websocket", "sec-websocket-protocol": "t3" },
      }),
    )) as Response & { webSocket: MockWebSocket };
    expect(wsUpgrade.status).toBe(101);
    const clientWs = wsUpgrade.webSocket;
    clientWs.accept();
    const clientReceived: Array<string> = [];
    clientWs.addEventListener("message", (event) => {
      const data = (event as { data: string | ArrayBuffer }).data;
      if (typeof data === "string") clientReceived.push(data);
    });

    expect(bulkPaths).toEqual(["GET /assets/app.js"]);
    expect(interactivePaths).toEqual(["GET /api/threads", "WS /ws"]);

    // Close ONLY the bulk lane -> interactive WS stays 100% live AND subsequent /assets/* fails over in 0ms!
    bulkHostWs.close(1006, "Bulk lane dropped");

    const statusAfterBulkDrop = (await (
      await hibernatedDo.fetch(new Request("https://node.internal/__tunnel/status"))
    ).json()) as { online: boolean; lanes: Array<string>; activeWebSockets: number };
    expect(statusAfterBulkDrop.online).toBe(true);
    expect(statusAfterBulkDrop.lanes).toEqual(["interactive"]);
    expect(statusAfterBulkDrop.activeWebSockets).toBe(1);

    // Existing interactive WebSocket is completely undisturbed.
    const wsOpenMsg = interactiveControls.find((m) => m.t === "ws_open") as {
      t: "ws_open";
      id: number;
    };
    interactiveHostWs.send(
      JSON.stringify({ t: "ws_txt", id: wsOpenMsg.id, data: "still-alive-after-bulk-drop" }),
    );
    expect(clientReceived).toEqual(["still-alive-after-bulk-drop"]);

    // Subsequent asset request immediately fails over to interactive with zero error!
    const failoverAssetRes = await hibernatedDo.fetch(
      new Request("https://bc-test.openma.dev/assets/chunk-2.js"),
    );
    expect(failoverAssetRes.status).toBe(200);
    expect(await failoverAssetRes.text()).toBe("served-by:interactive:/assets/chunk-2.js");

    // Reconnect bulk lane and then verify /__tunnel/revoke closes ALL lanes with 4003.
    const bulkReconnect = (await hibernatedDo.fetch(
      new Request("https://node.internal/__tunnel/connect", {
        headers: { upgrade: "websocket", "x-backchat-lane": "bulk" },
      }),
    )) as Response & { webSocket: MockWebSocket };
    const bulkHostWs2 = bulkReconnect.webSocket;
    const bulk2Closes: Array<{ code: number; reason: string }> = [];
    bulkHostWs2.addEventListener("close", (e) => {
      bulk2Closes.push(e as { code: number; reason: string });
    });
    bulkHostWs2.accept();

    await hibernatedDo.fetch(
      new Request("https://node.internal/__tunnel/revoke", { method: "POST" }),
    );
    expect(interactiveCloseEvents[0]?.code).toBe(4003);
    expect(bulk2Closes[0]?.code).toBe(4003);
  });

  it("buffers and replays missed frames for resumable WebSockets across disconnects, supports Make-Before-Break, overflow reset, and TTL expiry", async () => {
    installCfGlobals();
    const state = createMockDoState();
    const nodeDo = new TunnelNodeDO(state.ctx);
    state.setDO(nodeDo);

    const hostConnect = (await nodeDo.fetch(
      new Request("https://node.internal/__tunnel/connect", {
        headers: {
          upgrade: "websocket",
          "x-backchat-caps": "bin-ws-txt,ws-txt-batch,deflate-raw",
        },
      }),
    )) as Response & { webSocket: MockWebSocket };
    const hostWs = hostConnect.webSocket;
    hostWs.accept();

    const hostControls: Array<TunnelControlMessage> = [];
    const hostBinaries: Array<ReturnType<typeof decodeBinaryFrame>> = [];
    hostWs.addEventListener("message", (event) => {
      const data = (event as { data: string | ArrayBuffer }).data;
      if (typeof data === "string") {
        const msg = parseControlMessage(data);
        if (msg) {
          hostControls.push(msg);
          if (msg.t === "ws_open") {
            hostWs.send(JSON.stringify({ t: "ws_opened", id: msg.id, protocol: "t3" }));
          }
        }
      } else {
        hostBinaries.push(decodeBinaryFrame(data));
      }
    });

    // 1. Initial resumable WS connect: bc_resume & bc_ack must be stripped from upstream path.
    const upgrade1 = (await nodeDo.fetch(
      new Request("https://bc-test.openma.dev/ws?token=abc&bc_resume=sess_12345678&bc_ack=0", {
        headers: { upgrade: "websocket", "sec-websocket-protocol": "t3" },
      }),
    )) as Response & { webSocket: MockWebSocket };
    expect(upgrade1.status).toBe(101);
    expect(upgrade1.headers.get("x-backchat-resumed")).toBe("0");

    const open1 = hostControls.find((m) => m.t === "ws_open") as {
      t: "ws_open";
      id: number;
      path: string;
    };
    expect(open1.path).toBe("/ws?token=abc");
    const streamId = open1.id;

    const client1 = upgrade1.webSocket;
    client1.accept();
    const received1: Array<string> = [];
    client1.addEventListener("message", (event) => {
      const data = (event as { data: string | ArrayBuffer }).data;
      if (typeof data === "string") received1.push(data);
    });

    // Mac sends frames 1 & 2 while client 1 is attached.
    const enc = new TextEncoder();
    hostWs.send(encodeBinaryFrame(FRAME_WS_TXT, streamId, enc.encode("frame-1")));
    hostWs.send(encodeBinaryFrame(FRAME_WS_TXT, streamId, enc.encode("frame-2")));
    expect(received1).toEqual(["frame-1", "frame-2"]);

    // Client 1 disconnects abnormally -> NO ws_close sent to Mac!
    client1.close(1006, "Network drop");
    expect(hostControls.some((m) => m.t === "ws_close")).toBe(false);

    const statusDetached = (await (
      await nodeDo.fetch(new Request("https://node.internal/__tunnel/status"))
    ).json()) as { resumableSessions: number; activeWebSockets: number };
    expect(statusDetached.resumableSessions).toBe(1);
    expect(statusDetached.activeWebSockets).toBe(0);

    // While client is offline, Mac sends frames 3 & 4 (using a batch frame).
    const offlineBatch = encodeWsTextBatch([enc.encode("frame-3"), enc.encode("frame-4")]);
    hostWs.send(encodeBinaryFrame(FRAME_WS_TXT_BATCH, streamId, offlineBatch));

    // Client reconnects with bc_resume=sess_12345678&bc_ack=2 -> instant resume + replay!
    const upgrade2 = (await nodeDo.fetch(
      new Request("https://bc-test.openma.dev/ws?bc_resume=sess_12345678&bc_ack=2", {
        headers: { upgrade: "websocket", "sec-websocket-protocol": "t3" },
      }),
    )) as Response & { webSocket: MockWebSocket };
    expect(upgrade2.status).toBe(101);
    expect(upgrade2.headers.get("x-backchat-resumed")).toBe("1");
    expect(upgrade2.headers.get("x-backchat-resume-seq")).toBe("4");
    expect(upgrade2.headers.get("sec-websocket-protocol")).toBe("t3");
    // No second ws_open was sent to Mac!
    expect(hostControls.filter((m) => m.t === "ws_open")).toHaveLength(1);

    const client2 = upgrade2.webSocket;
    const received2: Array<string> = [];
    client2.addEventListener("message", (event) => {
      const data = (event as { data: string | ArrayBuffer }).data;
      if (typeof data === "string") received2.push(data);
    });
    client2.accept();
    expect(received2).toEqual(["frame-3", "frame-4"]);

    // Live frame 5 continues seamlessly and client->Mac uses same streamId.
    hostWs.send(encodeBinaryFrame(FRAME_WS_TXT, streamId, enc.encode("frame-5")));
    expect(received2).toEqual(["frame-3", "frame-4", "frame-5"]);

    client2.send("hello-from-resumed-client");
    expect(hostBinaries.at(-1)?.streamId).toBe(streamId);

    // 2. Make-Before-Break handover: client 3 reconnects BEFORE client 2 closes!
    const client2CloseEvents: Array<{ code: number; reason: string }> = [];
    client2.addEventListener("close", (e) => {
      client2CloseEvents.push(e as { code: number; reason: string });
    });

    const upgrade3 = (await nodeDo.fetch(
      new Request("https://bc-test.openma.dev/ws?bc_resume=sess_12345678&bc_ack=4", {
        headers: { upgrade: "websocket" },
      }),
    )) as Response & { webSocket: MockWebSocket };
    expect(upgrade3.status).toBe(101);
    expect(upgrade3.headers.get("x-backchat-resumed")).toBe("1");
    expect(upgrade3.headers.get("x-backchat-resume-seq")).toBe("5");
    // Old socket closed with 4001 and NO ws_close sent to Mac!
    expect(client2CloseEvents[0]?.code).toBe(4001);
    expect(hostControls.some((m) => m.t === "ws_close")).toBe(false);

    const client3 = upgrade3.webSocket;
    const received3: Array<string> = [];
    client3.addEventListener("message", (event) => {
      const data = (event as { data: string | ArrayBuffer }).data;
      if (typeof data === "string") received3.push(data);
    });
    client3.accept();
    expect(received3).toEqual(["frame-5"]);

    // 3. Ring buffer overflow -> stale ack falls back to fresh upstream stream with x-backchat-resumed: 0.
    const bigChunk = "x".repeat(Math.ceil(RESUMABLE_WS_MAX_BYTES / 2) + 1024);
    hostWs.send(encodeBinaryFrame(FRAME_WS_TXT, streamId, enc.encode(bigChunk)));
    hostWs.send(encodeBinaryFrame(FRAME_WS_TXT, streamId, enc.encode(bigChunk)));
    client3.close(1006, "Drop after overflow");

    const upgradeReset = (await nodeDo.fetch(
      new Request("https://bc-test.openma.dev/ws?bc_resume=sess_12345678&bc_ack=1", {
        headers: { upgrade: "websocket" },
      }),
    )) as Response & { webSocket: MockWebSocket };
    expect(upgradeReset.status).toBe(101);
    expect(upgradeReset.headers.get("x-backchat-resumed")).toBe("0");
    // Old stream received ws_close and a fresh ws_open was issued.
    expect(hostControls.some((m) => m.t === "ws_close" && m.id === streamId)).toBe(true);
    expect(hostControls.filter((m) => m.t === "ws_open")).toHaveLength(2);

    // 4. TTL expiry cleans up detached session and sends ws_close to Mac.
    vi.useFakeTimers();
    const freshStreamId = (
      hostControls.filter((m) => m.t === "ws_open")[1] as { t: "ws_open"; id: number }
    ).id;
    const client4 = upgradeReset.webSocket;
    client4.accept();
    client4.close(1006, "Phone went into tunnel");

    expect(hostControls.some((m) => m.t === "ws_close" && m.id === freshStreamId)).toBe(false);
    vi.advanceTimersByTime(RESUMABLE_WS_TTL_MS + 10);
    expect(hostControls.some((m) => m.t === "ws_close" && m.id === freshStreamId)).toBe(true);

    const statusExpired = (await (
      await nodeDo.fetch(new Request("https://node.internal/__tunnel/status"))
    ).json()) as { resumableSessions: number };
    expect(statusExpired.resumableSessions).toBe(0);

    // 5. Explicit client close (1000 + "client_close") tears down upstream immediately.
    vi.useRealTimers();
    const upgradeExplicit = (await nodeDo.fetch(
      new Request("https://bc-test.openma.dev/ws?bc_resume=sess_explicit1", {
        headers: { upgrade: "websocket" },
      }),
    )) as Response & { webSocket: MockWebSocket };
    const explicitStreamId = (
      hostControls.filter((m) => m.t === "ws_open")[2] as { t: "ws_open"; id: number }
    ).id;
    const clientExplicit = upgradeExplicit.webSocket;
    clientExplicit.accept();
    clientExplicit.close(1000, "client_close");
    expect(hostControls.some((m) => m.t === "ws_close" && m.id === explicitStreamId)).toBe(true);
  });

  it("forwards lanes and resumableSessions in /api/admin/nodes and renders dual-lane badge in admin HTML", async () => {
    const html = renderAdminHtml("openma.ai", "bc-");
    expect(html).toContain("双通道");
    expect(html).toContain("resumableSessions");

    const env = {
      RELAY_ADMIN_SECRET: "test-admin-secret",
      TUNNEL_DOMAIN: "openma.ai",
      TUNNEL_SUBDOMAIN_PREFIX: "bc-",
      TUNNEL_REGISTRY: {
        idFromName: () => "global",
        get: () => ({
          fetch: async (url: string) => {
            if (url.endsWith("/internal/nodes")) {
              return new Response(
                JSON.stringify({
                  nodes: [
                    {
                      slug: "duallane1234567890ab",
                      environmentId: "env-1",
                      label: "Mac Studio",
                      locationHint: "apac",
                      active: true,
                      createdAt: "2026-01-01T00:00:00.000Z",
                      lastConnectedAt: "2026-01-01T00:01:00.000Z",
                      revokedAt: null,
                    },
                  ],
                }),
                { status: 200, headers: { "content-type": "application/json" } },
              );
            }
            return new Response(
              JSON.stringify({
                apnsConfigured: false,
                totalDevices: 0,
                totalLiveActivities: 0,
                bySlug: {},
              }),
              { status: 200, headers: { "content-type": "application/json" } },
            );
          },
        }),
      },
      TUNNEL_NODE: {
        idFromName: (name: string) => name,
        get: () => ({
          fetch: async () =>
            new Response(
              JSON.stringify({
                online: true,
                lanes: ["bulk", "interactive"],
                resumableSessions: 2,
                connectedAt: "2026-01-01T00:01:00.000Z",
                colo: "NRT",
                rttMs: 14,
                reconnectCount: 0,
                totalRequests: 10,
                bytesIn: 100,
                bytesOut: 200,
                rawBytesIn: 100,
                rawBytesOut: 400,
                savedBytes: 200,
                activeWebSockets: 2,
                heldWebhooks: 0,
              }),
              { status: 200, headers: { "content-type": "application/json" } },
            ),
        }),
      },
    } as unknown as TunnelWorkerEnv;

    const res = await worker.fetch(
      new Request("https://relay.backchat.openma.ai/api/admin/nodes", {
        headers: {
          host: "relay.backchat.openma.ai",
          authorization: "Bearer test-admin-secret",
        },
      }),
      env,
    );
    expect(res.status).toBe(200);
    const data = (await res.json()) as {
      nodes: Array<{ lanes: Array<string>; resumableSessions: number }>;
    };
    expect(data.nodes[0]?.lanes).toEqual(["bulk", "interactive"]);
    expect(data.nodes[0]?.resumableSessions).toBe(2);
  });
});

describe("worker immutable asset edge cache", () => {
  it("caches public immutable hashed assets on Cloudflare Edge and bypasses TunnelNodeDO on hit", async () => {
    const originalCaches = (globalThis as Record<string, unknown>).caches;
    const cacheStore = new Map<string, Response>();
    const waitUntilPromises: Array<Promise<unknown>> = [];

    const mockCache = {
      async match(req: Request): Promise<Response | undefined> {
        const hit = cacheStore.get(req.url);
        return hit ? hit.clone() : undefined;
      },
      async put(req: Request, res: Response): Promise<void> {
        cacheStore.set(req.url, res.clone());
      },
    };
    (globalThis as Record<string, unknown>).caches = { default: mockCache };

    let nodeFetchCount = 0;
    const slug = "edgecache1234567890a";
    const env = {
      TUNNEL_DOMAIN: "openma.ai",
      TUNNEL_SUBDOMAIN_PREFIX: "bc-",
      TUNNEL_REGISTRY: {
        idFromName: () => "global",
        get: () => ({
          fetch: async () =>
            new Response(JSON.stringify({ active: true, locationHint: "apac" }), {
              status: 200,
              headers: { "content-type": "application/json" },
            }),
        }),
      },
      TUNNEL_NODE: {
        idFromName: (name: string) => name,
        get: () => ({
          fetch: async (req: Request) => {
            nodeFetchCount += 1;
            const reqUrl = new URL(req.url);
            if (reqUrl.pathname === "/assets/with-cookie-Ab12Cd34.js") {
              return new Response("console.log('cookie');", {
                status: 200,
                headers: {
                  "content-type": "application/javascript",
                  "cache-control": "public, max-age=31536000, immutable",
                  "set-cookie": "session=secret",
                },
              });
            }
            return new Response("console.log('cached-bundle');", {
              status: 200,
              headers: {
                "content-type": "application/javascript",
                "cache-control": "public, max-age=31536000, immutable",
              },
            });
          },
        }),
      },
    } as unknown as TunnelWorkerEnv;

    const ctx = {
      waitUntil(promise: Promise<unknown>) {
        waitUntilPromises.push(promise);
      },
    } as unknown as ExecutionContext;

    try {
      const assetUrl = `https://bc-${slug}.openma.ai/assets/index-Ab12Cd34.js`;

      // 1st GET: cache miss -> goes to DO and writes to caches.default
      const first = await worker.fetch(
        new Request(assetUrl, {
          headers: { host: `bc-${slug}.openma.ai`, cookie: "t3_session=abc" },
        }),
        env,
        ctx,
      );
      expect(first.status).toBe(200);
      expect(await first.text()).toBe("console.log('cached-bundle');");
      expect(nodeFetchCount).toBe(1);
      await Promise.all(waitUntilPromises.splice(0, waitUntilPromises.length));

      // 2nd GET (even with different cookie): cache hit -> ZERO DO round-trip!
      const second = await worker.fetch(
        new Request(assetUrl, {
          headers: { host: `bc-${slug}.openma.ai`, cookie: "t3_session=other" },
        }),
        env,
        ctx,
      );
      expect(second.status).toBe(200);
      expect(await second.text()).toBe("console.log('cached-bundle');");
      expect(nodeFetchCount).toBe(1);

      // HEAD request also served from edge cache with empty body
      const headRes = await worker.fetch(
        new Request(assetUrl, {
          method: "HEAD",
          headers: { host: `bc-${slug}.openma.ai` },
        }),
        env,
        ctx,
      );
      expect(headRes.status).toBe(200);
      expect(await headRes.text()).toBe("");
      expect(nodeFetchCount).toBe(1);

      // Response containing Set-Cookie is NEVER cached
      const cookieAssetUrl = `https://bc-${slug}.openma.ai/assets/with-cookie-Ab12Cd34.js`;
      await worker.fetch(
        new Request(cookieAssetUrl, { headers: { host: `bc-${slug}.openma.ai` } }),
        env,
        ctx,
      );
      await Promise.all(waitUntilPromises.splice(0, waitUntilPromises.length));
      await worker.fetch(
        new Request(cookieAssetUrl, { headers: { host: `bc-${slug}.openma.ai` } }),
        env,
        ctx,
      );
      expect(nodeFetchCount).toBe(3);
    } finally {
      if (originalCaches === undefined) {
        delete (globalThis as Record<string, unknown>).caches;
      } else {
        (globalThis as Record<string, unknown>).caches = originalCaches;
      }
    }
  });
});

describe("webhook holding & credential hardening", () => {
  afterEach(() => {
    vi.useRealTimers();
    restoreCfGlobals();
  });

  async function generateEd25519KeyPair() {
    const pair = (await crypto.subtle.generateKey({ name: "Ed25519" }, true, [
      "sign",
      "verify",
    ])) as CryptoKeyPair;
    const rawPub = new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey));
    return {
      privateKey: pair.privateKey,
      publicKeyBase64Url: encodeBase64Url(rawPub),
    };
  }

  async function generateX25519KeyPair() {
    const pair = (await crypto.subtle.generateKey({ name: "X25519" }, true, [
      "deriveBits",
    ])) as CryptoKeyPair;
    const rawPub = new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey));
    return {
      privateKey: pair.privateKey,
      publicKeyBase64Url: encodeBase64Url(rawPub),
    };
  }

  async function signPop(
    privateKey: CryptoKey,
    input: {
      method: string;
      path: string;
      slug: string;
      environmentId: string;
      ts: number;
      nonce: string;
      instanceId?: string;
    },
  ): Promise<string> {
    const payload = buildNodePopPayload({
      ...input,
      instanceId: input.instanceId ?? "",
    });
    const sig = new Uint8Array(
      await crypto.subtle.sign("Ed25519", privateKey, payload as Uint8Array<ArrayBuffer>),
    );
    return encodeBase64Url(sig);
  }

  it("enforces Ed25519 PoP binding, replay protection, and token rotation reuse revocation", async () => {
    const fixedEpoch = Date.UTC(2026, 5, 1, 0, 0, 0);
    vi.useFakeTimers();
    vi.setSystemTime(fixedEpoch);
    installCfGlobals();
    const regMock = createMockDoState();
    const registry = new TunnelRegistryDO(regMock.ctx);
    const nodeMock = createMockDoState();
    const nodeDo = new TunnelNodeDO(nodeMock.ctx);
    nodeMock.setDO(nodeDo);

    await registry.fetch(
      new Request("https://registry.internal/internal/policy", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ openBeta: true }),
      }),
    );

    const edKey = await generateEd25519KeyPair();
    const xKey = await generateX25519KeyPair();

    const env = {
      TUNNEL_DOMAIN: "openma.ai",
      TUNNEL_SUBDOMAIN_PREFIX: "bc-",
      TUNNEL_REGISTRY: {
        idFromName: () => "global",
        get: () => ({
          fetch: (input: RequestInfo | URL, init?: RequestInit) =>
            registry.fetch(input instanceof Request ? input : new Request(input, init)),
        }),
      },
      TUNNEL_NODE: {
        idFromName: (name: string) => name,
        get: () => ({
          fetch: (input: RequestInfo | URL, init?: RequestInit) =>
            nodeDo.fetch(input instanceof Request ? input : new Request(input, init)),
        }),
      },
    } as unknown as TunnelWorkerEnv;

    const regRes = await worker.fetch(
      new Request("https://api.backchat.openma.ai/api/v1/devices/register", {
        method: "POST",
        headers: {
          host: "api.backchat.openma.ai",
          "content-type": "application/json",
          "cf-connecting-ip": "203.0.113.10",
        },
        body: JSON.stringify({
          environmentId: "env-pop-hardened",
          label: "My Mac",
          identityPubKey: edKey.publicKeyBase64Url,
          webhookEncPubKey: xKey.publicKeyBase64Url,
        }),
      }),
      env,
    );
    expect(regRes.status).toBe(201);
    const registered = (await regRes.json()) as {
      slug: string;
      nodeToken: string;
      popBound: boolean;
      webhookSealed: boolean;
    };
    expect(registered.popBound).toBe(true);
    expect(registered.webhookSealed).toBe(true);

    // 1. Connecting with ONLY leaked nodeToken (no PoP signature) is rejected!
    const noPopRes = await worker.fetch(
      new Request("https://api.backchat.openma.ai/api/v1/stream", {
        headers: {
          host: "api.backchat.openma.ai",
          upgrade: "websocket",
          authorization: `Bearer ${registered.nodeToken}`,
          "x-backchat-slug": registered.slug,
          "x-backchat-environment-id": "env-pop-hardened",
        },
      }),
      env,
    );
    expect(noPopRes.status).toBe(401);
    expect(((await noPopRes.json()) as { error: string }).error).toBe("pop_required");

    // 2. Connecting with wrong Ed25519 key is rejected!
    const attackerKey = await generateEd25519KeyPair();
    const ts1 = fixedEpoch;
    const badSig = await signPop(attackerKey.privateKey, {
      method: "GET",
      path: "/api/v1/stream",
      slug: registered.slug,
      environmentId: "env-pop-hardened",
      ts: ts1,
      nonce: "nonce-attacker-1",
      instanceId: "inst-attacker",
    });
    const wrongKeyRes = await worker.fetch(
      new Request("https://api.backchat.openma.ai/api/v1/stream", {
        headers: {
          host: "api.backchat.openma.ai",
          upgrade: "websocket",
          authorization: `Bearer ${registered.nodeToken}`,
          "x-backchat-slug": registered.slug,
          "x-backchat-environment-id": "env-pop-hardened",
          "x-backchat-instance-id": "inst-attacker",
          "x-backchat-pop-ts": String(ts1),
          "x-backchat-pop-nonce": "nonce-attacker-1",
          "x-backchat-pop-sig": badSig,
        },
      }),
      env,
    );
    expect(wrongKeyRes.status).toBe(401);
    expect(((await wrongKeyRes.json()) as { error: string }).error).toBe("invalid_pop_signature");

    // 3. Legitimate host connects with valid Ed25519 PoP signature -> 101!
    const ts2 = fixedEpoch;
    const validSig = await signPop(edKey.privateKey, {
      method: "GET",
      path: "/api/v1/stream",
      slug: registered.slug,
      environmentId: "env-pop-hardened",
      ts: ts2,
      nonce: "nonce-legit-001",
      instanceId: "inst-legit-a",
    });
    const okConnect = (await worker.fetch(
      new Request("https://api.backchat.openma.ai/api/v1/stream", {
        headers: {
          host: "api.backchat.openma.ai",
          upgrade: "websocket",
          authorization: `Bearer ${registered.nodeToken}`,
          "x-backchat-slug": registered.slug,
          "x-backchat-environment-id": "env-pop-hardened",
          "x-backchat-instance-id": "inst-legit-a",
          "x-backchat-pop-ts": String(ts2),
          "x-backchat-pop-nonce": "nonce-legit-001",
          "x-backchat-pop-sig": validSig,
          "cf-connecting-ip": "203.0.113.10",
        },
      }),
      env,
    )) as Response & { webSocket: MockWebSocket };
    expect(okConnect.status).toBe(101);
    const legitHostWs = okConnect.webSocket;
    const legitAlerts: Array<TunnelControlMessage> = [];
    legitHostWs.addEventListener("message", (event) => {
      const data = (event as { data: string | ArrayBuffer }).data;
      if (typeof data === "string") {
        const msg = parseControlMessage(data);
        if (msg) legitAlerts.push(msg);
      }
    });
    legitHostWs.accept();

    // 4. Replaying the exact same PoP nonce is rejected!
    const replayRes = await worker.fetch(
      new Request("https://api.backchat.openma.ai/api/v1/stream", {
        headers: {
          host: "api.backchat.openma.ai",
          upgrade: "websocket",
          authorization: `Bearer ${registered.nodeToken}`,
          "x-backchat-slug": registered.slug,
          "x-backchat-environment-id": "env-pop-hardened",
          "x-backchat-instance-id": "inst-legit-a",
          "x-backchat-pop-ts": String(ts2),
          "x-backchat-pop-nonce": "nonce-legit-001",
          "x-backchat-pop-sig": validSig,
          "cf-connecting-ip": "203.0.113.10",
        },
      }),
      env,
    );
    expect(replayRes.status).toBe(401);
    expect(((await replayRes.json()) as { error: string }).error).toBe("pop_replay");

    // 5. Anti-hijack: even with a valid signature (e.g. full stateDir stolen!), a second machine
    // on a different IP cannot silently hijack while legitimate machine is online -> 409 + security_alert!
    const ts3 = fixedEpoch;
    const clonedSig = await signPop(edKey.privateKey, {
      method: "GET",
      path: "/api/v1/stream",
      slug: registered.slug,
      environmentId: "env-pop-hardened",
      ts: ts3,
      nonce: "nonce-cloned-002",
      instanceId: "inst-cloned-b",
    });
    const hijackRes = await worker.fetch(
      new Request("https://api.backchat.openma.ai/api/v1/stream", {
        headers: {
          host: "api.backchat.openma.ai",
          upgrade: "websocket",
          authorization: `Bearer ${registered.nodeToken}`,
          "x-backchat-slug": registered.slug,
          "x-backchat-environment-id": "env-pop-hardened",
          "x-backchat-instance-id": "inst-cloned-b",
          "x-backchat-pop-ts": String(ts3),
          "x-backchat-pop-nonce": "nonce-cloned-002",
          "x-backchat-pop-sig": clonedSig,
          "cf-connecting-ip": "198.51.100.99",
        },
      }),
      env,
    );
    expect(hijackRes.status).toBe(409);
    expect(((await hijackRes.json()) as { error: string }).error).toBe("tunnel_session_conflict");
    expect(legitAlerts.some((m) => m.t === "security_alert" && m.code === "takeover_blocked")).toBe(
      true,
    );

    // 6. Token rotation + reuse detection auto-revokes the node!
    const ts4 = fixedEpoch;
    const rotateSig = await signPop(edKey.privateKey, {
      method: "POST",
      path: "/api/v1/devices/rotate-token",
      slug: registered.slug,
      environmentId: "env-pop-hardened",
      ts: ts4,
      nonce: "nonce-rotate-003",
    });
    const rotateRes = await worker.fetch(
      new Request("https://api.backchat.openma.ai/api/v1/devices/rotate-token", {
        method: "POST",
        headers: {
          host: "api.backchat.openma.ai",
          authorization: `Bearer ${registered.nodeToken}`,
          "x-backchat-slug": registered.slug,
          "x-backchat-environment-id": "env-pop-hardened",
          "x-backchat-pop-ts": String(ts4),
          "x-backchat-pop-nonce": "nonce-rotate-003",
          "x-backchat-pop-sig": rotateSig,
        },
      }),
      env,
    );
    expect(rotateRes.status).toBe(200);
    const rotated = (await rotateRes.json()) as { nodeToken: string };
    expect(rotated.nodeToken).not.toBe(registered.nodeToken);

    // Presenting the OLD rotated token revokes the entire node immediately!
    const ts5 = fixedEpoch;
    const reuseSig = await signPop(edKey.privateKey, {
      method: "GET",
      path: "/api/v1/stream",
      slug: registered.slug,
      environmentId: "env-pop-hardened",
      ts: ts5,
      nonce: "nonce-reuse-004",
      instanceId: "inst-cloned-b",
    });
    const reuseRes = await worker.fetch(
      new Request("https://api.backchat.openma.ai/api/v1/stream", {
        headers: {
          host: "api.backchat.openma.ai",
          upgrade: "websocket",
          authorization: `Bearer ${registered.nodeToken}`,
          "x-backchat-slug": registered.slug,
          "x-backchat-environment-id": "env-pop-hardened",
          "x-backchat-instance-id": "inst-cloned-b",
          "x-backchat-pop-ts": String(ts5),
          "x-backchat-pop-nonce": "nonce-reuse-004",
          "x-backchat-pop-sig": reuseSig,
        },
      }),
      env,
    );
    expect(reuseRes.status).toBe(401);
    expect(((await reuseRes.json()) as { error: string }).error).toBe("token_reuse_revoked");

    // Even the NEW token is now rejected because the node was auto-revoked!
    const ts6 = fixedEpoch;
    const afterRevokeSig = await signPop(edKey.privateKey, {
      method: "GET",
      path: "/api/v1/stream",
      slug: registered.slug,
      environmentId: "env-pop-hardened",
      ts: ts6,
      nonce: "nonce-after-revoke-005",
    });
    const afterRevokeRes = await worker.fetch(
      new Request("https://api.backchat.openma.ai/api/v1/stream", {
        headers: {
          host: "api.backchat.openma.ai",
          upgrade: "websocket",
          authorization: `Bearer ${rotated.nodeToken}`,
          "x-backchat-slug": registered.slug,
          "x-backchat-environment-id": "env-pop-hardened",
          "x-backchat-pop-ts": String(ts6),
          "x-backchat-pop-nonce": "nonce-after-revoke-005",
          "x-backchat-pop-sig": afterRevokeSig,
        },
      }),
      env,
    );
    expect(afterRevokeRes.status).toBe(401);
    expect(((await afterRevokeRes.json()) as { error: string }).error).toBe("node_not_active");
  });

  it("holds /api/hooks/ GET & large POST offline, seals them with X25519+AES-GCM in DO SQLite, and replays sealed envelopes", async () => {
    installCfGlobals();
    const mock = createMockDoState();
    const nodeDo = new TunnelNodeDO(mock.ctx);
    mock.setDO(nodeDo);

    const xKey = await generateX25519KeyPair();
    const slug = "hookseal1234567890ab";

    // 1. Offline GET /api/hooks/:id/:token is queued & sealed!
    const getRes = await nodeDo.fetch(
      new Request(`https://bc-${slug}.openma.ai/api/hooks/task-1/secret-tok?ping=1`, {
        method: "GET",
        headers: {
          "x-backchat-public-host": `bc-${slug}.openma.ai`,
          "x-backchat-internal-slug": slug,
          "x-backchat-internal-webhook-enc-pubkey": xKey.publicKeyBase64Url,
          "x-custom-sig": "super-secret-header-value",
        },
      }),
    );
    expect(getRes.status).toBe(202);
    expect(await getRes.json()).toMatchObject({ queued: true, heldCount: 1, sealed: true });

    // 2. Offline POST /api/hooks/:id/:token with 400 KiB payload (> old 256 KiB cap, <= 1 MiB) succeeds!
    const largeSecretBody = JSON.stringify({
      secret: "top-secret-webhook-body",
      pad: "A".repeat(400 * 1024),
    });
    const postRes = await nodeDo.fetch(
      new Request(`https://bc-${slug}.openma.ai/api/hooks/task-2/secret-tok-2`, {
        method: "POST",
        headers: {
          "content-type": "application/json",
          "x-backchat-public-host": `bc-${slug}.openma.ai`,
          "x-backchat-internal-slug": slug,
          "x-backchat-internal-webhook-enc-pubkey": xKey.publicKeyBase64Url,
        },
        body: largeSecretBody,
      }),
    );
    expect(postRes.status).toBe(202);
    expect(await postRes.json()).toMatchObject({ queued: true, heldCount: 2, sealed: true });

    // Verify DO SQLite contains NO plaintext headers or body!
    const rows = mock.db
      .prepare("SELECT method, path, headers_json, body_b64, sealed_envelope FROM held_webhooks")
      .all() as Array<{
      method: string;
      path: string;
      headers_json: string;
      body_b64: string;
      sealed_envelope: string | null;
    }>;
    expect(rows).toHaveLength(2);
    for (const row of rows) {
      expect(row.headers_json).toBe("[]");
      expect(row.body_b64).toBe("");
      expect(row.sealed_envelope).not.toBeNull();
      expect(row.sealed_envelope).not.toContain("top-secret-webhook-body");
      expect(row.sealed_envelope).not.toContain("super-secret-header-value");
    }

    // 3. When host connects, NodeDO replays both as sealed envelopes with original method header!
    const replayed: Array<{
      method: string;
      path: string;
      headers: ReadonlyArray<readonly [string, string]>;
      bodyChunks: Array<Uint8Array>;
    }> = [];
    const reqById = new Map<number, (typeof replayed)[number]>();

    const hostUpgrade = (await nodeDo.fetch(
      new Request("https://node.internal/__tunnel/connect", {
        headers: {
          upgrade: "websocket",
          "x-backchat-internal-slug": slug,
          "x-backchat-internal-webhook-enc-pubkey": xKey.publicKeyBase64Url,
        },
      }),
    )) as Response & { webSocket: MockWebSocket };
    const hostWs = hostUpgrade.webSocket;
    hostWs.addEventListener("message", (event) => {
      const data = (event as { data: string | ArrayBuffer }).data;
      if (typeof data === "string") {
        const msg = parseControlMessage(data);
        if (msg?.t === "http_req") {
          const rec = { method: msg.method, path: msg.path, headers: msg.headers, bodyChunks: [] };
          reqById.set(msg.id, rec);
          replayed.push(rec);
        } else if (msg?.t === "http_req_end") {
          hostWs.send(
            JSON.stringify({
              t: "http_res",
              id: msg.id,
              status: 200,
              headers: [["content-type", "application/json"]],
              hasBody: false,
            }),
          );
        }
      } else {
        const frame = decodeBinaryFrame(new Uint8Array(data));
        if (frame?.frameType === FRAME_HTTP_REQ_BODY) {
          reqById.get(frame.streamId)?.bodyChunks.push(frame.payload);
        }
      }
    });
    hostWs.accept();
    await mock.flushWaitUntil();

    expect(replayed).toHaveLength(2);
    expect(replayed[0]?.path).toBe("/api/hooks/task-1/secret-tok?ping=1");
    expect(replayed[0]?.headers).toEqual(
      expect.arrayContaining([
        [SEALED_WEBHOOK_HEADER, "1"],
        [SEALED_WEBHOOK_METHOD_HEADER, "GET"],
      ]),
    );
    expect(replayed[1]?.path).toBe("/api/hooks/task-2/secret-tok-2");
    expect(replayed[1]?.headers).toEqual(
      expect.arrayContaining([
        [SEALED_WEBHOOK_HEADER, "1"],
        [SEALED_WEBHOOK_METHOD_HEADER, "POST"],
      ]),
    );
  });

  it("upgrades legacy unbound nodes in-place once on first PoP connect without changing slug and refuses key overwrite", async () => {
    installCfGlobals();
    const fixedEpoch = 1_750_000_000_000;
    vi.useFakeTimers();
    vi.setSystemTime(fixedEpoch);

    const regMock = createMockDoState();
    const registry = new TunnelRegistryDO(regMock.ctx);
    const nodeMock = createMockDoState();
    const nodeDo = new TunnelNodeDO(nodeMock.ctx);
    nodeMock.setDO(nodeDo);

    await registry.fetch(
      new Request("https://registry.internal/internal/policy", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ openBeta: true }),
      }),
    );

    const env = {
      TUNNEL_DOMAIN: "openma.ai",
      TUNNEL_SUBDOMAIN_PREFIX: "bc-",
      TUNNEL_REGISTRY: {
        idFromName: () => "global",
        get: () => ({
          fetch: (input: RequestInfo | URL, init?: RequestInit) =>
            registry.fetch(input instanceof Request ? input : new Request(input, init)),
        }),
      },
      TUNNEL_NODE: {
        idFromName: (name: string) => name,
        get: () => ({
          fetch: (input: RequestInfo | URL, init?: RequestInit) =>
            nodeDo.fetch(input instanceof Request ? input : new Request(input, init)),
        }),
      },
    } as unknown as TunnelWorkerEnv;

    // 1. Register a legacy node WITHOUT identityPubKey or webhookEncPubKey.
    const regRes = await worker.fetch(
      new Request("https://api.backchat.openma.ai/api/v1/devices/register", {
        method: "POST",
        headers: {
          host: "api.backchat.openma.ai",
          "content-type": "application/json",
          "cf-connecting-ip": "203.0.113.20",
        },
        body: JSON.stringify({
          environmentId: "env-legacy-upgrade",
          label: "Legacy Mac",
        }),
      }),
      env,
    );
    expect(regRes.status).toBe(201);
    const legacy = (await regRes.json()) as {
      slug: string;
      nodeToken: string;
      popBound: boolean;
      webhookSealed: boolean;
    };
    expect(legacy.popBound).toBe(false);
    expect(legacy.webhookSealed).toBe(false);

    // 2. Old client without PoP can still connect cleanly (backward compatible).
    const legacyConnect = (await worker.fetch(
      new Request("https://api.backchat.openma.ai/api/v1/stream", {
        headers: {
          host: "api.backchat.openma.ai",
          upgrade: "websocket",
          authorization: `Bearer ${legacy.nodeToken}`,
          "x-backchat-slug": legacy.slug,
          "x-backchat-environment-id": "env-legacy-upgrade",
        },
      }),
      env,
    )) as Response & { webSocket: MockWebSocket };
    expect(legacyConnect.status).toBe(101);
    legacyConnect.webSocket.accept();
    legacyConnect.webSocket.close(1000, "restarting for upgrade");

    const edKey = await generateEd25519KeyPair();
    const xKey = await generateX25519KeyPair();

    // 3. Presenting identityPubKey WITHOUT valid PoP fails and does NOT bind keys.
    const unsignedBindRes = await worker.fetch(
      new Request("https://api.backchat.openma.ai/api/v1/stream", {
        headers: {
          host: "api.backchat.openma.ai",
          upgrade: "websocket",
          authorization: `Bearer ${legacy.nodeToken}`,
          "x-backchat-slug": legacy.slug,
          "x-backchat-environment-id": "env-legacy-upgrade",
          "x-backchat-identity-pubkey": edKey.publicKeyBase64Url,
          "x-backchat-webhook-enc-pubkey": xKey.publicKeyBase64Url,
        },
      }),
      env,
    );
    expect(unsignedBindRes.status).toBe(401);
    expect(((await unsignedBindRes.json()) as { error: string }).error).toBe("pop_required");

    // 4. Upgraded host connects with pubkey headers + valid Ed25519 PoP -> binds in-place on SAME slug!
    const bindSig = await signPop(edKey.privateKey, {
      method: "GET",
      path: "/api/v1/stream",
      slug: legacy.slug,
      environmentId: "env-legacy-upgrade",
      ts: fixedEpoch,
      nonce: "nonce-bind-001",
      instanceId: "inst-upgraded-1",
    });
    const upgradedConnect = (await worker.fetch(
      new Request("https://api.backchat.openma.ai/api/v1/stream", {
        headers: {
          host: "api.backchat.openma.ai",
          upgrade: "websocket",
          authorization: `Bearer ${legacy.nodeToken}`,
          "x-backchat-slug": legacy.slug,
          "x-backchat-environment-id": "env-legacy-upgrade",
          "x-backchat-instance-id": "inst-upgraded-1",
          "x-backchat-identity-pubkey": edKey.publicKeyBase64Url,
          "x-backchat-webhook-enc-pubkey": xKey.publicKeyBase64Url,
          "x-backchat-pop-ts": String(fixedEpoch),
          "x-backchat-pop-nonce": "nonce-bind-001",
          "x-backchat-pop-sig": bindSig,
          "cf-connecting-ip": "203.0.113.20",
        },
      }),
      env,
    )) as Response & { webSocket: MockWebSocket };
    expect(upgradedConnect.status).toBe(101);
    const receivedControls: Array<TunnelControlMessage> = [];
    upgradedConnect.webSocket.addEventListener("message", (event) => {
      const data = (event as { data: string | ArrayBuffer }).data;
      if (typeof data === "string") {
        const msg = parseControlMessage(data);
        if (msg) receivedControls.push(msg);
      }
    });
    upgradedConnect.webSocket.accept();
    expect(receivedControls).toContainEqual({
      t: "node_security",
      popBound: true,
      webhookSealed: true,
    });

    // 5. After in-place binding, unsigned legacy connects are now rejected!
    const noPopAfterBind = await worker.fetch(
      new Request("https://api.backchat.openma.ai/api/v1/stream", {
        headers: {
          host: "api.backchat.openma.ai",
          upgrade: "websocket",
          authorization: `Bearer ${legacy.nodeToken}`,
          "x-backchat-slug": legacy.slug,
          "x-backchat-environment-id": "env-legacy-upgrade",
        },
      }),
      env,
    );
    expect(noPopAfterBind.status).toBe(401);
    expect(((await noPopAfterBind.json()) as { error: string }).error).toBe("pop_required");

    // 6. Immutability: attacker with stolen nodeToken CANNOT overwrite bound keys with their own key!
    const attackerEd = await generateEd25519KeyPair();
    const attackerX = await generateX25519KeyPair();
    const attackerSig = await signPop(attackerEd.privateKey, {
      method: "GET",
      path: "/api/v1/stream",
      slug: legacy.slug,
      environmentId: "env-legacy-upgrade",
      ts: fixedEpoch,
      nonce: "nonce-overwrite-attempt",
      instanceId: "inst-attacker-x",
    });
    const overwriteAttempt = await worker.fetch(
      new Request("https://api.backchat.openma.ai/api/v1/stream", {
        headers: {
          host: "api.backchat.openma.ai",
          upgrade: "websocket",
          authorization: `Bearer ${legacy.nodeToken}`,
          "x-backchat-slug": legacy.slug,
          "x-backchat-environment-id": "env-legacy-upgrade",
          "x-backchat-instance-id": "inst-attacker-x",
          "x-backchat-identity-pubkey": attackerEd.publicKeyBase64Url,
          "x-backchat-webhook-enc-pubkey": attackerX.publicKeyBase64Url,
          "x-backchat-pop-ts": String(fixedEpoch),
          "x-backchat-pop-nonce": "nonce-overwrite-attempt",
          "x-backchat-pop-sig": attackerSig,
        },
      }),
      env,
    );
    expect(overwriteAttempt.status).toBe(401);
    expect(((await overwriteAttempt.json()) as { error: string }).error).toBe(
      "invalid_pop_signature",
    );

    // 7. Disconnect host and send an offline webhook to the SAME original slug -> sealed in SQLite!
    upgradedConnect.webSocket.close(1000, "going offline");
    vi.advanceTimersByTime(20_000);
    const offlineHook = await worker.fetch(
      new Request(`https://bc-${legacy.slug}.openma.ai/api/hooks/task-legacy/tok-1`, {
        method: "POST",
        headers: {
          host: `bc-${legacy.slug}.openma.ai`,
          "content-type": "application/json",
        },
        body: JSON.stringify({ secret: "upgraded-in-place-payload" }),
      }),
      env,
    );
    expect(offlineHook.status).toBe(202);
    expect(await offlineHook.json()).toMatchObject({ queued: true, heldCount: 1, sealed: true });
    const rows = nodeMock.db
      .prepare("SELECT headers_json, body_b64, sealed_envelope FROM held_webhooks")
      .all() as Array<{
      headers_json: string;
      body_b64: string;
      sealed_envelope: string | null;
    }>;
    expect(rows).toHaveLength(1);
    expect(rows[0]?.headers_json).toBe("[]");
    expect(rows[0]?.body_b64).toBe("");
    expect(rows[0]?.sealed_envelope).not.toBeNull();
    expect(rows[0]?.sealed_envelope).not.toContain("upgraded-in-place-payload");
  });

  it("answers OPTIONS CORS preflight for well-known environment and E2EE HTTP at the edge while host is offline", async () => {
    const regMock = createMockDoState();
    const registry = new TunnelRegistryDO(regMock.ctx);
    const nodeMock = createMockDoState();
    const nodeDo = new TunnelNodeDO(nodeMock.ctx);
    nodeMock.setDO(nodeDo);

    await registry.fetch(
      new Request("https://registry.internal/internal/policy", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ openBeta: true }),
      }),
    );

    const env = {
      TUNNEL_DOMAIN: "openma.ai",
      TUNNEL_SUBDOMAIN_PREFIX: "bc-",
      TUNNEL_REGISTRY: {
        idFromName: () => "global",
        get: () => ({
          fetch: (input: RequestInfo | URL, init?: RequestInit) =>
            registry.fetch(input instanceof Request ? input : new Request(input, init)),
        }),
      },
      TUNNEL_NODE: {
        idFromName: (name: string) => name,
        get: () => ({
          fetch: (input: RequestInfo | URL, init?: RequestInit) =>
            nodeDo.fetch(input instanceof Request ? input : new Request(input, init)),
        }),
      },
    } as unknown as TunnelWorkerEnv;

    const regRes = await worker.fetch(
      new Request("https://api.backchat.openma.ai/api/v1/devices/register", {
        method: "POST",
        headers: {
          host: "api.backchat.openma.ai",
          "content-type": "application/json",
          "cf-connecting-ip": "203.0.113.21",
        },
        body: JSON.stringify({ environmentId: "env-preflight-edge", label: "Preflight Node" }),
      }),
      env,
    );
    expect(regRes.status).toBe(201);
    const reg = (await regRes.json()) as { slug: string };

    // Host is offline; OPTIONS preflights for discovery and E2EE envelope should still return 204.
    for (const pathname of [
      "/.well-known/t3/environment",
      "/api/e2ee/http",
      "/api/tunnel/e2ee/http",
    ]) {
      const preflight = await worker.fetch(
        new Request(`https://bc-${reg.slug}.openma.ai${pathname}`, {
          method: "OPTIONS",
          headers: {
            host: `bc-${reg.slug}.openma.ai`,
            origin: "https://app.t3.codes",
            "access-control-request-method":
              pathname === "/.well-known/t3/environment" ? "GET" : "POST",
            "access-control-request-headers":
              "authorization, x-backchat-lane, x-t3-orchestration-protocol",
          },
        }),
        env,
      );
      expect(preflight.status).toBe(204);
      expect(preflight.headers.get("access-control-allow-origin")).toBe("*");
      expect(preflight.headers.get("access-control-allow-headers")).toContain("x-backchat-lane");
      expect(preflight.headers.get("access-control-allow-headers")).toContain(
        "x-t3-orchestration-protocol",
      );
      expect(preflight.headers.get("x-backchat-edge-preflight")).toBe("1");
    }

    // E2EE bulk lane hint routes POST /api/e2ee/http (and legacy path) onto bulk lane, while
    // non-E2EE POSTs stay on interactive.
    expect(selectPreferredLaneForHttp("POST", "/api/e2ee/http", "bulk")).toBe("bulk");
    expect(selectPreferredLaneForHttp("POST", "/api/tunnel/e2ee/http", "bulk")).toBe("bulk");
    expect(selectPreferredLaneForHttp("POST", "/api/e2ee/http", null)).toBe("interactive");
    expect(selectPreferredLaneForHttp("POST", "/api/threads", "bulk")).toBe("interactive");

    // Non-allowlisted paths like /mcp must not receive synthetic edge CORS preflights.
    const mcpPreflight = await worker.fetch(
      new Request(`https://bc-${reg.slug}.openma.ai/mcp`, {
        method: "OPTIONS",
        headers: {
          host: `bc-${reg.slug}.openma.ai`,
          origin: "https://app.t3.codes",
        },
      }),
      env,
    );
    expect(mcpPreflight.status).toBe(503);
    expect(mcpPreflight.headers.get("x-backchat-edge-preflight")).toBeNull();
  });
});
