import * as NodeSqlite from "node:sqlite";
import { afterEach, describe, expect, it } from "vite-plus/test";
import { TunnelNodeDO } from "./nodeDo.ts";
import {
  buildWorkerResponseHeaders,
  decodeBinaryFrame,
  deriveLocationHint,
  encodeBinaryFrame,
  extractForwardedRequestHeaders,
  FRAME_HTTP_REQ_BODY,
  FRAME_HTTP_RES_BODY,
  FRAME_WS_BIN,
  parseControlMessage,
  parseTunnelSlugFromHost,
  sanitizeWebSocketCloseCode,
  timingSafeEqualStrings,
  type TunnelControlMessage,
} from "./protocol.ts";
import { TunnelRegistryDO } from "./registryDo.ts";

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
    expect(wsFrame?.streamId).toBe(7);
    expect(Array.from(wsFrame?.payload ?? [])).toEqual([9, 8]);

    expect(decodeBinaryFrame(new Uint8Array([FRAME_HTTP_REQ_BODY, 0, 0, 1]))).toBeNull();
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
});
