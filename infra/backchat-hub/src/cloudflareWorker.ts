import { ControlHubCore, type HubSocketAdapter, type SuperAgentHistoryEntry } from "./core.ts";
import {
  handleHubHttpRequest,
  isAuthorizedAdmin,
  isAuthorizedNode,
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
interface CfDurableObjectState {
  readonly storage: { readonly sql: CfSqlStorage };
  acceptWebSocket(ws: WebSocket, tags?: string[]): void;
  getWebSockets(tag?: string): WebSocket[];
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
  readonly 0: WebSocket;
  readonly 1: WebSocket;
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
    });

    this.#state.storage.sql.exec(
      "CREATE TABLE IF NOT EXISTS superagent_history (id TEXT PRIMARY KEY, payload TEXT NOT NULL, ts INTEGER NOT NULL)",
    );
    const rows = this.#state.storage.sql
      .exec<{ readonly payload: string }>(
        "SELECT payload FROM superagent_history ORDER BY ts ASC LIMIT 60",
      )
      .toArray();
    const restored: SuperAgentHistoryEntry[] = [];
    for (const row of rows) {
      try {
        restored.push(JSON.parse(row.payload) as SuperAgentHistoryEntry);
      } catch {
        // Ignore corrupted history entries.
      }
    }
    this.#core.replaceSuperAgentHistory(restored);

    // Automatically answer protocol pings during hibernation without waking the DO.
    this.#state.setWebSocketAutoResponse(
      new WebSocketRequestResponsePair('{"v":1,"t":"ping"}', '{"v":1,"t":"pong"}'),
    );

    // Re-attach hibernated console sockets after wake.
    for (const ws of this.#state.getWebSockets("console")) {
      const adapter = this.#adapterFor(ws);
      this.#roles.set(ws, "console");
      this.#core.attachConsole(adapter);
    }
    for (const ws of this.#state.getWebSockets("node")) {
      this.#adapterFor(ws);
      this.#roles.set(ws, "node");
    }
  }

  async fetch(request: Request): Promise<Response> {
    const url = new URL(request.url);
    const config = buildConfig(this.#env, () => this.#persistHistory());

    if (request.headers.get("upgrade")?.toLowerCase() === "websocket") {
      if (url.pathname === "/v1/node") {
        if (!isAuthorizedNode(request, config)) {
          return new Response("Unauthorized", { status: 401 });
        }
        const pair = new WebSocketPair();
        const client = pair[0];
        const server = pair[1];
        this.#state.acceptWebSocket(server, ["node"]);
        this.#roles.set(server, "node");
        this.#adapterFor(server);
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
}

export default {
  async fetch(request: Request, env: ControlHubWorkerEnv): Promise<Response> {
    const id = env.CONTROL_HUB_ROOM.idFromName("primary");
    const stub = env.CONTROL_HUB_ROOM.get(id);
    return stub.fetch(request);
  },
};
