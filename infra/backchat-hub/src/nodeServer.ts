// @effect-diagnostics nodeBuiltinImport:off -- standalone self-hosted Node/Docker Control Hub server.
import * as NodeHttp from "node:http";
import * as NodeURL from "node:url";

import { WebSocketServer, type WebSocket } from "ws";

import { ControlHubCore, type HubSocketAdapter } from "./core.ts";
import {
  authorizeNodeRequest,
  handleHubHttpRequest,
  isAuthorizedAdmin,
  type HubHttpConfig,
} from "./httpHandlers.ts";

export interface NodeControlHubOptions extends HubHttpConfig {
  readonly host?: string | undefined;
  readonly port?: number | undefined;
  readonly hubName?: string | undefined;
  readonly rpcTimeoutMs?: number | undefined;
}

export interface RunningNodeControlHub {
  readonly core: ControlHubCore;
  readonly url: string;
  readonly wsNodeUrl: string;
  readonly port: number;
  readonly close: () => Promise<void>;
}

function wrapWs(ws: WebSocket): HubSocketAdapter {
  return {
    sendText: (payload) => {
      if (ws.readyState === ws.OPEN) {
        ws.send(payload);
      }
    },
    close: (code, reason) => {
      try {
        ws.close(code, reason);
      } catch {
        // Ignore close errors on already-closed sockets.
      }
    },
  };
}

async function nodeRequestToWebRequest(req: NodeHttp.IncomingMessage): Promise<Request> {
  const host = req.headers.host || "127.0.0.1";
  const url = new URL(req.url || "/", `http://${host}`);
  const headers = new Headers();
  for (const [key, value] of Object.entries(req.headers)) {
    if (Array.isArray(value)) {
      for (const item of value) headers.append(key, item);
    } else if (typeof value === "string") {
      headers.set(key, value);
    }
  }
  const method = req.method || "GET";
  if (method === "GET" || method === "HEAD") {
    return new Request(url, { method, headers });
  }
  const chunks: Buffer[] = [];
  for await (const chunk of req) {
    chunks.push(typeof chunk === "string" ? Buffer.from(chunk) : (chunk as Buffer));
  }
  return new Request(url, { method, headers, body: Buffer.concat(chunks) });
}

export async function createNodeControlHubServer(
  options: NodeControlHubOptions = {},
): Promise<RunningNodeControlHub> {
  const core = new ControlHubCore({
    hubName: options.hubName,
    rpcTimeoutMs: options.rpcTimeoutMs,
  });

  const server = NodeHttp.createServer(async (req, res) => {
    try {
      const webReq = await nodeRequestToWebRequest(req);
      const webRes = await handleHubHttpRequest(webReq, core, options);
      res.statusCode = webRes.status;
      webRes.headers.forEach((value, key) => {
        res.setHeader(key, value);
      });
      const body = Buffer.from(await webRes.arrayBuffer());
      res.end(body);
    } catch (error) {
      res.statusCode = 500;
      res.setHeader("content-type", "application/json; charset=utf-8");
      res.end(
        JSON.stringify({
          error: error instanceof Error ? error.message : String(error),
        }),
      );
    }
  });

  const wss = new WebSocketServer({ noServer: true, maxPayload: 128 * 1024 });

  server.on("upgrade", (req, socket, head) => {
    void (async () => {
      const host = req.headers.host || "127.0.0.1";
      const url = new URL(req.url || "/", `http://${host}`);
      const headers = new Headers();
      for (const [key, value] of Object.entries(req.headers)) {
        if (typeof value === "string") headers.set(key, value);
      }
      const authReq = new Request(url, { method: "GET", headers });

      if (url.pathname === "/v1/node") {
        const auth = await authorizeNodeRequest(authReq, core, options);
        if (!auth.ok) {
          socket.write("HTTP/1.1 401 Unauthorized\r\n\r\n");
          socket.destroy();
          return;
        }
        wss.handleUpgrade(req, socket, head, (ws) => {
          const adapter = wrapWs(ws);
          if (auth.boundNodeId) {
            core.bindNodeSocketIdentity(adapter, auth.boundNodeId);
          }
          ws.on("message", (data, isBinary) => {
            if (isBinary) {
              adapter.close(1003, "Binary frames are forbidden on Control Hub");
              return;
            }
            core.handleNodeMessage(
              adapter,
              typeof data === "string" ? data : data.toString("utf8"),
            );
          });
          ws.on("close", () => core.handleNodeDisconnect(adapter));
          ws.on("error", () => core.handleNodeDisconnect(adapter));
        });
        return;
      }

      if (url.pathname === "/v1/console") {
        if (!isAuthorizedAdmin(authReq, options)) {
          socket.write("HTTP/1.1 401 Unauthorized\r\n\r\n");
          socket.destroy();
          return;
        }
        wss.handleUpgrade(req, socket, head, (ws) => {
          const adapter = wrapWs(ws);
          core.attachConsole(adapter);
          ws.on("close", () => core.detachConsole(adapter));
          ws.on("error", () => core.detachConsole(adapter));
        });
        return;
      }

      socket.write("HTTP/1.1 404 Not Found\r\n\r\n");
      socket.destroy();
    })();
  });

  const host = options.host ?? "127.0.0.1";
  const port = options.port ?? 8787;

  await new Promise<void>((resolve, reject) => {
    server.once("error", reject);
    server.listen(port, host, () => resolve());
  });

  const address = server.address();
  const actualPort = typeof address === "object" && address ? address.port : port;
  const baseUrl = `http://${host}:${actualPort}`;
  const wsNodeUrl = `ws://${host}:${actualPort}/v1/node`;

  return {
    core,
    url: baseUrl,
    wsNodeUrl,
    port: actualPort,
    close: async () => {
      for (const client of wss.clients) {
        try {
          client.close(1001, "Hub shutting down");
        } catch {
          // Ignore close errors during shutdown.
        }
      }
      await new Promise<void>((resolve) => wss.close(() => resolve()));
      await new Promise<void>((resolve) => server.close(() => resolve()));
    },
  };
}

const isMainModule =
  typeof process.argv[1] === "string" && NodeURL.fileURLToPath(import.meta.url) === process.argv[1];

if (isMainModule) {
  const host = process.env.HUB_HOST?.trim() || "0.0.0.0";
  const port = Number(process.env.HUB_PORT || 8787);
  const provider =
    process.env.HUB_LLM_PROVIDER === "anthropic" ? ("anthropic" as const) : ("openai" as const);
  void createNodeControlHubServer({
    host,
    port,
    hubName: process.env.HUB_NAME?.trim() || "Backchat Control Hub (Node)",
    adminToken: process.env.HUB_ADMIN_TOKEN?.trim(),
    nodeToken: process.env.HUB_NODE_TOKEN?.trim(),
    llm: process.env.HUB_LLM_API_KEY?.trim()
      ? {
          provider,
          baseUrl: process.env.HUB_LLM_BASE_URL?.trim(),
          apiKey: process.env.HUB_LLM_API_KEY.trim(),
          model: process.env.HUB_LLM_MODEL?.trim(),
        }
      : undefined,
  }).then((hub) => {
    process.stdout.write(`[backchat-hub] Listening on ${hub.url} (node WS: ${hub.wsNodeUrl})\n`);
  });
}
