import {
  ControlHubCore,
  type HubSocketAdapter,
  type PairedNodeRecord,
  type PairingCodeRecord,
  type SuperAgentHistoryEntry,
} from "./core.ts";
import {
  authorizeNodeRequest,
  handleHubHttpRequest,
  isAuthorizedAdmin,
  type HubHttpConfig,
} from "./httpHandlers.ts";

// Minimal Cloudflare Workers / Durable Objects structural types so this file
// typechecks cleanly in any environment without requiring @cloudflare/workers-types.
interface CfSqlCursor<T> {
  toArray(): T[];
}
interface CfSqlStorage {
  exec<T = Record<string, unknown>>(query: string, ...bindings: unknown[]): CfSqlCursor<T>;
}
interface CfHibernatingWebSocket extends WebSocket {
  serializeAttachment?: (value: unknown) => void;
  deserializeAttachment?: () => unknown;
}
interface CfDurableObjectState {
  readonly storage: { readonly sql: CfSqlStorage };
  acceptWebSocket(ws: WebSocket, tags?: string[]): void;
  getWebSockets(tag?: string): CfHibernatingWebSocket[];
  getTags(ws: WebSocket): string[];
  setWebSocketAutoResponse(pair: unknown): void;
}
interface CfDurableObjectStub {
  fetch(request: Request): Promise<Response>;
}
interface CfDurableObjectNamespace {
  idFromName(name: string): unknown;
  get(id: unknown): CfDurableObjectStub;
}

declare class WebSocketPair {
  readonly 0: CfHibernatingWebSocket;
  readonly 1: CfHibernatingWebSocket;
}
declare const WebSocketRequestResponsePair: {
  new (request: string, response: string): unknown;
};

export interface ControlHubWorkerEnv {
  readonly CONTROL_HUB_ROOM: CfDurableObjectNamespace;
  readonly HUB_NAME?: string;
  readonly HUB_ADMIN_TOKEN?: string;
  readonly HUB_NODE_TOKEN?: string;
  readonly HUB_TRUST_CF_ACCESS?: string;
  readonly HUB_LLM_PROVIDER?: string;
  readonly HUB_LLM_BASE_URL?: string;
  readonly HUB_LLM_API_KEY?: string;
  readonly HUB_LLM_MODEL?: string;
}

function buildConfig(env: ControlHubWorkerEnv, onSuperAgentUpdated?: () => void): HubHttpConfig {
  const provider =
    env.HUB_LLM_PROVIDER === "anthropic" ? ("anthropic" as const) : ("openai" as const);
  return {
    adminToken: env.HUB_ADMIN_TOKEN?.trim(),
    nodeToken: env.HUB_NODE_TOKEN?.trim(),
    trustCloudflareAccessHeader: env.HUB_TRUST_CF_ACCESS === "true",
    llm: env.HUB_LLM_API_KEY?.trim()
      ? {
          provider,
          baseUrl: env.HUB_LLM_BASE_URL?.trim(),
          apiKey: env.HUB_LLM_API_KEY.trim(),
          model: env.HUB_LLM_MODEL?.trim(),
        }
      : undefined,
    onSuperAgentUpdated,
  };
}

/**
 * Swappable Cloudflare Durable Object implementation of Backchat Control Hub.
 *
 * Uses Cloudflare WebSocket Hibernation API + SQLite storage (available on the
 * Workers Free tier) for zero idle billing and zero external database setup.
 */
export class ControlHubRoom {
  readonly #state: CfDurableObjectState;
  readonly #env: ControlHubWorkerEnv;
  readonly #core: ControlHubCore;
  readonly #adapters = new WeakMap<WebSocket, HubSocketAdapter>();
  readonly #roles = new WeakMap<WebSocket, "node" | "console">();

  constructor(state: CfDurableObjectState, env: ControlHubWorkerEnv) {
    this.#state = state;
    this.#env = env;
    this.#core = new ControlHubCore({
      hubName: env.HUB_NAME?.trim() || "Backchat Control Hub (Cloudflare)",
      onPairingChanged: () => this.#persistPairingState(),
    });

    this.#state.storage.sql.exec(
      "CREATE TABLE IF NOT EXISTS superagent_history (id TEXT PRIMARY KEY, payload TEXT NOT NULL, ts INTEGER NOT NULL)",
    );
    this.#state.storage.sql.exec(
      "CREATE TABLE IF NOT EXISTS pairing_codes (id TEXT PRIMARY KEY, code_hash TEXT NOT NULL, label TEXT, created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL, attempts INTEGER NOT NULL)",
    );
    this.#state.storage.sql.exec(
      "CREATE TABLE IF NOT EXISTS paired_nodes (node_id TEXT PRIMARY KEY, token_hash TEXT NOT NULL, label TEXT NOT NULL, platform TEXT NOT NULL, created_at INTEGER NOT NULL, expires_at INTEGER NOT NULL, last_seen_at INTEGER)",
    );

    const historyRows = this.#state.storage.sql
      .exec<{ readonly payload: string }>(
        "SELECT payload FROM superagent_history ORDER BY ts ASC LIMIT 60",
      )
      .toArray();
    const restoredHistory: SuperAgentHistoryEntry[] = [];
    for (const row of historyRows) {
      try {
        restoredHistory.push(JSON.parse(row.payload) as SuperAgentHistoryEntry);
      } catch {
        // Ignore corrupted history entries.
      }
    }
    this.#core.replaceSuperAgentHistory(restoredHistory);

    const codeRows = this.#state.storage.sql
      .exec<{
        readonly id: string;
        readonly code_hash: string;
        readonly label: string | null;
        readonly created_at: number;
        readonly expires_at: number;
        readonly attempts: number;
      }>("SELECT id, code_hash, label, created_at, expires_at, attempts FROM pairing_codes")
      .toArray();
    const pairingCodes: PairingCodeRecord[] = codeRows.map((row) => ({
      id: row.id,
      codeHash: row.code_hash,
      label: row.label,
      createdAtMs: row.created_at,
      expiresAtMs: row.expires_at,
      attempts: row.attempts,
    }));

    const pairedRows = this.#state.storage.sql
      .exec<{
        readonly node_id: string;
        readonly token_hash: string;
        readonly label: string;
        readonly platform: string;
        readonly created_at: number;
        readonly expires_at: number;
        readonly last_seen_at: number | null;
      }>(
        "SELECT node_id, token_hash, label, platform, created_at, expires_at, last_seen_at FROM paired_nodes",
      )
      .toArray();
    const pairedNodes: PairedNodeRecord[] = pairedRows.map((row) => ({
      nodeId: row.node_id,
      tokenHash: row.token_hash,
      label: row.label,
      platform: row.platform,
      createdAtMs: row.created_at,
      expiresAtMs: row.expires_at,
      lastSeenAtMs: row.last_seen_at,
    }));

    this.#core.restorePairingState({ pairingCodes, pairedNodes });

    // Automatically answer protocol pings during hibernation without waking the DO.
    this.#state.setWebSocketAutoResponse(
      new WebSocketRequestResponsePair('{"v":1,"t":"ping"}', '{"v":1,"t":"pong"}'),
    );

    // Re-attach hibernated sockets after wake.
    for (const ws of this.#state.getWebSockets("console")) {
      const adapter = this.#adapterFor(ws);
      this.#roles.set(ws, "console");
      this.#core.attachConsole(adapter);
    }
    for (const ws of this.#state.getWebSockets("node")) {
      const adapter = this.#adapterFor(ws);
      this.#roles.set(ws, "node");
      const attachment = ws.deserializeAttachment?.() as {
        readonly boundNodeId?: unknown;
      } | null;
      if (attachment && typeof attachment.boundNodeId === "string" && attachment.boundNodeId) {
        this.#core.bindNodeSocketIdentity(adapter, attachment.boundNodeId);
      }
    }
  }

  async fetch(request: Request): Promise<Response> {
    const url = new URL(request.url);
    const config = buildConfig(this.#env, () => this.#persistHistory());

    if (request.headers.get("upgrade")?.toLowerCase() === "websocket") {
      if (url.pathname === "/v1/node") {
        const auth = await authorizeNodeRequest(request, this.#core, config);
        if (!auth.ok) {
          return new Response("Unauthorized", { status: 401 });
        }
        const pair = new WebSocketPair();
        const client = pair[0];
        const server = pair[1];
        this.#state.acceptWebSocket(server, ["node"]);
        if (auth.boundNodeId) {
          server.serializeAttachment?.({ role: "node", boundNodeId: auth.boundNodeId });
        }
        this.#roles.set(server, "node");
        const adapter = this.#adapterFor(server);
        if (auth.boundNodeId) {
          this.#core.bindNodeSocketIdentity(adapter, auth.boundNodeId);
        }
        return new Response(null, { status: 101, webSocket: client } as ResponseInit);
      }

      if (url.pathname === "/v1/console") {
        if (!isAuthorizedAdmin(request, config)) {
          return new Response("Unauthorized", { status: 401 });
        }
        const pair = new WebSocketPair();
        const client = pair[0];
        const server = pair[1];
        this.#state.acceptWebSocket(server, ["console"]);
        this.#roles.set(server, "console");
        this.#core.attachConsole(this.#adapterFor(server));
        return new Response(null, { status: 101, webSocket: client } as ResponseInit);
      }

      return new Response("Not found", { status: 404 });
    }

    return handleHubHttpRequest(request, this.#core, config);
  }

  webSocketMessage(ws: WebSocket, message: string | ArrayBuffer): void {
    const role =
      this.#roles.get(ws) ?? (this.#state.getTags(ws).includes("node") ? "node" : "console");
    if (role !== "node") return;
    if (typeof message !== "string") {
      ws.close(1003, "Binary frames are forbidden on Control Hub");
      return;
    }
    this.#core.handleNodeMessage(this.#adapterFor(ws), message);
  }

  webSocketClose(ws: WebSocket): void {
    const role =
      this.#roles.get(ws) ?? (this.#state.getTags(ws).includes("node") ? "node" : "console");
    const adapter = this.#adapterFor(ws);
    if (role === "node") {
      this.#core.handleNodeDisconnect(adapter);
    } else {
      this.#core.detachConsole(adapter);
    }
  }

  webSocketError(ws: WebSocket): void {
    this.webSocketClose(ws);
  }

  #adapterFor(ws: WebSocket): HubSocketAdapter {
    const existing = this.#adapters.get(ws);
    if (existing) return existing;
    const created: HubSocketAdapter = {
      sendText: (payload) => {
        try {
          ws.send(payload);
        } catch {
          // Ignore send failures on closing sockets.
        }
      },
      close: (code, reason) => {
        try {
          ws.close(code, reason);
        } catch {
          // Ignore close errors.
        }
      },
    };
    this.#adapters.set(ws, created);
    return created;
  }

  #persistHistory(): void {
    const entries = this.#core.listSuperAgentHistory();
    this.#state.storage.sql.exec("DELETE FROM superagent_history");
    for (const entry of entries) {
      this.#state.storage.sql.exec(
        "INSERT OR REPLACE INTO superagent_history (id, payload, ts) VALUES (?, ?, ?)",
        entry.id,
        JSON.stringify(entry),
        entry.timestampMs,
      );
    }
  }

  #persistPairingState(): void {
    const snapshot = this.#core.exportPairingState();
    this.#state.storage.sql.exec("DELETE FROM pairing_codes");
    for (const code of snapshot.pairingCodes) {
      this.#state.storage.sql.exec(
        "INSERT OR REPLACE INTO pairing_codes (id, code_hash, label, created_at, expires_at, attempts) VALUES (?, ?, ?, ?, ?, ?)",
        code.id,
        code.codeHash,
        code.label,
        code.createdAtMs,
        code.expiresAtMs,
        code.attempts,
      );
    }
    this.#state.storage.sql.exec("DELETE FROM paired_nodes");
    for (const node of snapshot.pairedNodes) {
      this.#state.storage.sql.exec(
        "INSERT OR REPLACE INTO paired_nodes (node_id, token_hash, label, platform, created_at, expires_at, last_seen_at) VALUES (?, ?, ?, ?, ?, ?, ?)",
        node.nodeId,
        node.tokenHash,
        node.label,
        node.platform,
        node.createdAtMs,
        node.expiresAtMs,
        node.lastSeenAtMs,
      );
    }
  }
}

export default {
  async fetch(request: Request, env: ControlHubWorkerEnv): Promise<Response> {
    const id = env.CONTROL_HUB_ROOM.idFromName("primary");
    const stub = env.CONTROL_HUB_ROOM.get(id);
    return stub.fetch(request);
  },
};
