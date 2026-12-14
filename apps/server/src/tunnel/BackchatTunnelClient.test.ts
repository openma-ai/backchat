// oxlint-disable effecttsgo/node-builtin-import, effecttsgo/global-timers -- Local HTTP/WS test harness uses Node net/http/ws/zlib timers directly.
import * as NodeCrypto from "node:crypto";
import * as NodeHttp from "node:http";
import type * as NodeNet from "node:net";
import * as NodeZlib from "node:zlib";
import { describe, expect, it } from "vite-plus/test";

import {
  generateEd25519Identity,
  encodeBase64Url,
  decodeBase64Url,
} from "@t3tools/shared/e2eeChannel";

import { deriveWebhookEncryptionPublicKey } from "./BackchatE2eeIdentity.ts";
import { BackchatTunnelClient, type BackchatTunnelSecurityAlert } from "./BackchatTunnelClient.ts";
import {
  CLIENT_TUNNEL_CAPABILITIES,
  decodeBinaryFrame,
  decodeWsTextBatch,
  encodeBinaryFrame,
  encodeWsTextBatch,
  FRAME_HTTP_REQ_BODY,
  FRAME_HTTP_RES_BODY,
  FRAME_WS_BIN,
  FRAME_WS_TXT,
  FRAME_WS_TXT_BATCH,
  isCompressibleContentType,
  NODE_POP_DOMAIN,
  parseControlMessage,
  SEALED_WEBHOOK_HEADER,
  SEALED_WEBHOOK_HKDF_INFO,
  SEALED_WEBHOOK_METHOD_HEADER,
  TUNNEL_LANES,
  type DecodedBinaryFrame,
  type TunnelControlMessage,
  type TunnelLane,
} from "./BackchatTunnelProtocol.ts";

function inflateFramePayload(frame: DecodedBinaryFrame): Buffer {
  return frame.compressed ? NodeZlib.inflateRawSync(frame.payload) : Buffer.from(frame.payload);
}

/** Minimal RFC 6455 frame builder (server -> client, unmasked). */
function buildServerWsFrame(opcode: number, payload: Uint8Array): Buffer {
  const len = payload.byteLength;
  let header: Buffer;
  if (len < 126) {
    header = Buffer.from([0x80 | opcode, len]);
  } else if (len < 65536) {
    header = Buffer.alloc(4);
    header[0] = 0x80 | opcode;
    header[1] = 126;
    header.writeUInt16BE(len, 2);
  } else {
    header = Buffer.alloc(10);
    header[0] = 0x80 | opcode;
    header[1] = 127;
    header.writeBigUInt64BE(BigInt(len), 2);
  }
  return Buffer.concat([header, payload]);
}

/** Minimal RFC 6455 close frame builder (server -> client, unmasked). */
function buildServerWsCloseFrame(code: number, reason = ""): Buffer {
  const reasonBytes = Buffer.from(reason, "utf8");
  const payload = Buffer.alloc(2 + reasonBytes.byteLength);
  payload.writeUInt16BE(code, 0);
  reasonBytes.copy(payload, 2);
  return buildServerWsFrame(0x08, payload);
}

/** Minimal RFC 6455 parser for masked client -> server frames. */
function attachServerWsParser(
  socket: NodeNet.Socket,
  onFrame: (opcode: number, payload: Buffer) => void,
): void {
  let buf = Buffer.alloc(0);
  socket.on("data", (chunk: Buffer) => {
    buf = Buffer.concat([buf, chunk]);
    while (buf.length >= 2) {
      const byte0 = buf[0]!;
      const byte1 = buf[1]!;
      const opcode = byte0 & 0x0f;
      const masked = (byte1 & 0x80) !== 0;
      let len = byte1 & 0x7f;
      let offset = 2;
      if (len === 126) {
        if (buf.length < 4) return;
        len = buf.readUInt16BE(2);
        offset = 4;
      } else if (len === 127) {
        if (buf.length < 10) return;
        len = Number(buf.readBigUInt64BE(2));
        offset = 10;
      }
      const maskBytes = masked ? 4 : 0;
      if (buf.length < offset + maskBytes + len) return;
      const mask = masked ? buf.subarray(offset, offset + 4) : null;
      const data = Buffer.from(buf.subarray(offset + maskBytes, offset + maskBytes + len));
      if (mask) {
        for (let i = 0; i < data.length; i += 1) {
          data[i] = data[i]! ^ mask[i % 4]!;
        }
      }
      buf = buf.subarray(offset + maskBytes + len);
      onFrame(opcode, data);
    }
  });
}

function acceptUpgrade(
  req: NodeHttp.IncomingMessage,
  socket: NodeNet.Socket,
  protocol?: string,
): void {
  const key = req.headers["sec-websocket-key"] ?? "";
  const accept = NodeCrypto.createHash("sha1")
    .update(`${key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11`)
    .digest("base64");
  const lines = [
    "HTTP/1.1 101 Switching Protocols",
    "Upgrade: websocket",
    "Connection: Upgrade",
    `Sec-WebSocket-Accept: ${accept}`,
    ...(protocol ? [`Sec-WebSocket-Protocol: ${protocol}`] : []),
    "",
    "",
  ];
  socket.write(lines.join("\r\n"));
}

describe("BackchatTunnelClient", () => {
  it("forwards HTTP requests, preserves Host/X-Forwarded-Proto/Set-Cookie, and duplexes WebSockets", async () => {
    const observedHosts: Array<string | undefined> = [];
    const observedProtos: Array<string | undefined> = [];

    // 1. Local target server (simulating apps/server on 127.0.0.1)
    const localServer = NodeHttp.createServer((req, res) => {
      observedHosts.push(req.headers.host);
      observedProtos.push(
        typeof req.headers["x-forwarded-proto"] === "string"
          ? req.headers["x-forwarded-proto"]
          : undefined,
      );
      if (req.url === "/echo" && req.method === "POST") {
        const chunks: Array<Buffer> = [];
        req.on("data", (chunk: Buffer) => chunks.push(chunk));
        req.on("end", () => {
          res.statusCode = 200;
          res.setHeader("content-type", "application/json");
          res.setHeader("set-cookie", ["c1=v1; Path=/", "c2=v2; Secure"]);
          res.end(
            JSON.stringify({
              host: req.headers.host,
              proto: req.headers["x-forwarded-proto"],
              body: Buffer.concat(chunks).toString("utf8"),
            }),
          );
        });
        return;
      }
      if (req.url === "/empty") {
        res.statusCode = 204;
        res.end();
        return;
      }
      res.statusCode = 404;
      res.end("not found");
    });

    let wsUpgradeHost: string | undefined;
    let wsUpgradeProto: string | undefined;
    const localUpgradedSockets = new Set<NodeNet.Socket>();
    localServer.on("upgrade", (req, socket) => {
      const netSocket = socket as NodeNet.Socket;
      localUpgradedSockets.add(netSocket);
      netSocket.on("close", () => localUpgradedSockets.delete(netSocket));
      wsUpgradeHost = req.headers.host;
      wsUpgradeProto =
        typeof req.headers["x-forwarded-proto"] === "string"
          ? req.headers["x-forwarded-proto"]
          : undefined;
      acceptUpgrade(req, netSocket, "t3-rpc");
      attachServerWsParser(netSocket, (opcode, payload) => {
        if (opcode === 0x01) {
          socket.write(buildServerWsFrame(0x01, Buffer.from(`echo:${payload.toString("utf8")}`)));
        } else if (opcode === 0x02) {
          socket.write(buildServerWsFrame(0x02, Buffer.from([...payload].reverse())));
        } else if (opcode === 0x08) {
          netSocket.end();
        }
      });
    });

    await new Promise<void>((resolve) => localServer.listen(0, "127.0.0.1", resolve));
    const localPort = (localServer.address() as NodeNet.AddressInfo).port;

    // 2. Mock Relay server accepting outbound WSS connection from BackchatTunnelClient
    let relayAuthHeader: string | undefined;
    let relaySlugHeader: string | undefined;
    let relayEnvHeader: string | undefined;
    let relayCapsHeader: string | undefined;
    const relaySockets = new Set<NodeNet.Socket>();
    let relaySocket: NodeNet.Socket | undefined;
    const receivedControls: Array<TunnelControlMessage> = [];
    const receivedBinary: Array<DecodedBinaryFrame> = [];
    let onRelayConnected!: () => void;
    const relayConnectedPromise = new Promise<void>((resolve) => {
      onRelayConnected = resolve;
    });
    const waiters: Array<{ readonly predicate: () => boolean; readonly resolve: () => void }> = [];
    const notifyWaiters = () => {
      for (let i = waiters.length - 1; i >= 0; i -= 1) {
        const waiter = waiters[i]!;
        if (waiter.predicate()) {
          waiters.splice(i, 1);
          waiter.resolve();
        }
      }
    };
    const waitUntil = (predicate: () => boolean): Promise<void> => {
      if (predicate()) {
        return Promise.resolve();
      }
      return new Promise<void>((resolve) => {
        waiters.push({ predicate, resolve });
      });
    };

    const relayServer = NodeHttp.createServer();
    relayServer.on("upgrade", (req, socket) => {
      relayAuthHeader = req.headers.authorization;
      relaySlugHeader =
        typeof req.headers["x-backchat-slug"] === "string"
          ? req.headers["x-backchat-slug"]
          : undefined;
      relayEnvHeader =
        typeof req.headers["x-backchat-environment-id"] === "string"
          ? req.headers["x-backchat-environment-id"]
          : undefined;
      relayCapsHeader =
        typeof req.headers["x-backchat-caps"] === "string"
          ? req.headers["x-backchat-caps"]
          : undefined;
      const upgraded = socket as NodeNet.Socket;
      relaySocket = upgraded;
      relaySockets.add(upgraded);
      acceptUpgrade(req, upgraded);
      attachServerWsParser(upgraded, (opcode, payload) => {
        if (opcode === 0x01) {
          const parsed = parseControlMessage(payload.toString("utf8"));
          if (parsed) {
            receivedControls.push(parsed);
            notifyWaiters();
          }
        } else if (opcode === 0x02) {
          const frame = decodeBinaryFrame(payload);
          if (frame) {
            receivedBinary.push(frame);
            notifyWaiters();
          }
        }
      });
      onRelayConnected();
    });

    await new Promise<void>((resolve) => relayServer.listen(0, "127.0.0.1", resolve));
    const relayPort = (relayServer.address() as NodeNet.AddressInfo).port;

    const client = new BackchatTunnelClient({
      relayUrl: `http://127.0.0.1:${relayPort}`,
      slug: "abcdef1234567890abcd",
      publicUrl: "https://bc-abcdef1234567890abcd.openma.dev",
      nodeToken: "bcn_test_secret_token",
      environmentId: "env-test-123",
      localPort,
      dualLane: false,
    });

    try {
      client.start();
      await relayConnectedPromise;

      expect(relayAuthHeader).toBe("Bearer bcn_test_secret_token");
      expect(relaySlugHeader).toBe("abcdef1234567890abcd");
      expect(relayEnvHeader).toBe("env-test-123");
      expect(relayCapsHeader).toBe(CLIENT_TUNNEL_CAPABILITIES);

      const sendToAgentControl = (msg: TunnelControlMessage) => {
        relaySocket!.write(buildServerWsFrame(0x01, Buffer.from(JSON.stringify(msg), "utf8")));
      };
      const sendToAgentBin = (frameType: number, streamId: number, payload: Uint8Array) => {
        relaySocket!.write(
          buildServerWsFrame(0x02, Buffer.from(encodeBinaryFrame(frameType, streamId, payload))),
        );
      };

      // Test 1: POST /echo with streaming body and multi Set-Cookie response
      sendToAgentControl({
        t: "http_req",
        id: 1,
        method: "POST",
        path: "/echo",
        headers: [["content-type", "text/plain"]],
        hasBody: true,
      });
      sendToAgentBin(FRAME_HTTP_REQ_BODY, 1, new TextEncoder().encode("hello-tunnel"));
      sendToAgentControl({ t: "http_req_end", id: 1 });

      await waitUntil(() => receivedControls.some((m) => m.t === "http_res_end" && m.id === 1));
      const httpRes = receivedControls.find(
        (m): m is Extract<TunnelControlMessage, { readonly t: "http_res" }> =>
          m.t === "http_res" && m.id === 1,
      );
      expect(httpRes?.status).toBe(200);
      const setCookies = httpRes?.headers.filter(([k]) => k === "set-cookie").map(([, v]) => v);
      expect(setCookies).toEqual(["c1=v1; Path=/", "c2=v2; Secure"]);

      const bodyBytes = Buffer.concat(
        receivedBinary
          .filter((f) => f.frameType === FRAME_HTTP_RES_BODY && f.streamId === 1)
          .map((f) => inflateFramePayload(f)),
      );
      expect(JSON.parse(bodyBytes.toString("utf8"))).toEqual({
        host: "bc-abcdef1234567890abcd.openma.dev",
        proto: "https",
        body: "hello-tunnel",
      });

      // Test 2: 204 No Content
      sendToAgentControl({
        t: "http_req",
        id: 2,
        method: "GET",
        path: "/empty",
        headers: [],
        hasBody: false,
      });
      await waitUntil(() => receivedControls.some((m) => m.t === "http_res" && m.id === 2));
      const emptyRes = receivedControls.find(
        (m): m is Extract<TunnelControlMessage, { readonly t: "http_res" }> =>
          m.t === "http_res" && m.id === 2,
      );
      expect(emptyRes?.status).toBe(204);
      expect(emptyRes?.hasBody).toBe(false);

      // Test 3: WebSocket upgrade preserving exact public Host for DPoP verification + duplex text/binary
      sendToAgentControl({
        t: "ws_open",
        id: 10,
        path: "/ws?wsTicket=t1",
        headers: [["origin", "https://bc-abcdef1234567890abcd.openma.dev"]],
        protocols: ["t3-rpc"],
      });
      await waitUntil(() => receivedControls.some((m) => m.t === "ws_opened" && m.id === 10));
      const wsOpened = receivedControls.find(
        (m): m is Extract<TunnelControlMessage, { readonly t: "ws_opened" }> =>
          m.t === "ws_opened" && m.id === 10,
      );
      expect(wsOpened?.protocol).toBe("t3-rpc");
      expect(wsUpgradeHost).toBe("bc-abcdef1234567890abcd.openma.dev");
      expect(wsUpgradeProto).toBe("https");

      sendToAgentControl({ t: "ws_txt", id: 10, data: "ping-rpc" });
      await waitUntil(() =>
        receivedBinary.some(
          (f) =>
            f.frameType === FRAME_WS_TXT &&
            f.streamId === 10 &&
            inflateFramePayload(f).toString("utf8") === "echo:ping-rpc",
        ),
      );

      sendToAgentBin(FRAME_WS_BIN, 10, new Uint8Array([1, 2, 3, 4]));
      await waitUntil(() =>
        receivedBinary.some(
          (f) =>
            f.frameType === FRAME_WS_BIN &&
            f.streamId === 10 &&
            Array.from(inflateFramePayload(f)).join(",") === "4,3,2,1",
        ),
      );

      sendToAgentControl({ t: "ws_close", id: 10, code: 1000, reason: "done" });
      expect(observedHosts).toEqual([
        "bc-abcdef1234567890abcd.openma.dev",
        "bc-abcdef1234567890abcd.openma.dev",
      ]);
      expect(observedProtos).toEqual(["https", "https"]);
    } finally {
      client.stop();
      for (const s of relaySockets) {
        s.destroy();
      }
      for (const s of localUpgradedSockets) {
        s.destroy();
      }
      relayServer.closeAllConnections();
      localServer.closeAllConnections();
      await new Promise<void>((resolve) => relayServer.close(() => resolve()));
      await new Promise<void>((resolve) => localServer.close(() => resolve()));
    }
  });

  it("detects zombie sockets when pong times out, reconnects, measures RTT, and supports ts-less ping/pong", async () => {
    const localServer = NodeHttp.createServer((_req, res) => {
      res.statusCode = 200;
      res.end("ok");
    });
    await new Promise<void>((resolve) => localServer.listen(0, "127.0.0.1", resolve));
    const localPort = (localServer.address() as NodeNet.AddressInfo).port;

    const relaySockets = new Set<NodeNet.Socket>();
    const pingsByConn: Array<Array<TunnelControlMessage>> = [];
    let connectionCount = 0;

    const waiters: Array<{ readonly predicate: () => boolean; readonly resolve: () => void }> = [];
    const notifyWaiters = () => {
      for (let i = waiters.length - 1; i >= 0; i -= 1) {
        const waiter = waiters[i]!;
        if (waiter.predicate()) {
          waiters.splice(i, 1);
          waiter.resolve();
        }
      }
    };
    const waitUntil = (predicate: () => boolean): Promise<void> => {
      if (predicate()) return Promise.resolve();
      return new Promise<void>((resolve) => {
        waiters.push({ predicate, resolve });
      });
    };

    const relayServer = NodeHttp.createServer();
    relayServer.on("upgrade", (req, socket) => {
      const connIdx = connectionCount;
      connectionCount += 1;
      const connPings: Array<TunnelControlMessage> = [];
      pingsByConn.push(connPings);
      const upgraded = socket as NodeNet.Socket;
      relaySockets.add(upgraded);
      acceptUpgrade(req, upgraded);
      notifyWaiters();

      attachServerWsParser(upgraded, (opcode, payload) => {
        if (opcode !== 0x01) return;
        const parsed = parseControlMessage(payload.toString("utf8"));
        if (!parsed) return;
        if (parsed.t === "ping") {
          connPings.push(parsed);
          notifyWaiters();
          // Connection 0 intentionally blackholes pings (simulates zombie socket).
          // Connection 1+ replies with pong (with or without ts matching the ping).
          if (connIdx >= 1) {
            setTimeout(() => {
              if (!upgraded.destroyed) {
                const reply: TunnelControlMessage =
                  parsed.ts !== undefined ? { t: "pong", ts: parsed.ts } : { t: "pong" };
                upgraded.write(
                  buildServerWsFrame(0x01, Buffer.from(JSON.stringify(reply), "utf8")),
                );
              }
            }, 10);
          }
        }
      });
    });

    await new Promise<void>((resolve) => relayServer.listen(0, "127.0.0.1", resolve));
    const relayPort = (relayServer.address() as NodeNet.AddressInfo).port;

    const connectionStates: Array<boolean> = [];
    const client = new BackchatTunnelClient({
      relayUrl: `http://127.0.0.1:${relayPort}`,
      slug: "abcdef1234567890abcd",
      publicUrl: "https://bc-abcdef1234567890abcd.openma.dev",
      nodeToken: "bcn_test_secret_token",
      environmentId: "env-test-123",
      localPort,
      dualLane: false,
      heartbeatIntervalMs: 60,
      pongTimeoutMs: 120,
      initialReconnectDelayMs: 40,
      onConnectionChange: (connected) => connectionStates.push(connected),
    });

    try {
      client.start();

      // Connection 0 gets no pong -> zombie timeout -> reconnects as connection 1.
      await waitUntil(() => connectionCount >= 2);
      // On connection 1, wait for initial RTT probe + 3 heartbeat cycles (including ts-less pings & 3rd RTT ping)
      // which proves compact ts-less pongs keep the connection alive past pongTimeoutMs without disconnecting!
      await waitUntil(
        () => (pingsByConn[1]?.length ?? 0) >= 4 && client.getMetrics().lastPongAt !== null,
      );

      const metrics = client.getMetrics();
      expect(metrics.connected).toBe(true);
      expect(metrics.reconnectCount).toBe(1);
      expect(metrics.rttMs).not.toBeNull();
      expect(metrics.rttMs!).toBeGreaterThanOrEqual(0);
      expect(metrics.lastConnectedAt).not.toBeNull();
      expect(metrics.lastPongAt).not.toBeNull();
      expect(metrics.bytesIn).toBeGreaterThan(0);
      expect(metrics.bytesOut).toBeGreaterThan(0);
      expect(connectionStates).toContain(false);
      // Connection 1 should send an initial timestamped ping, compact ts-less pings, then timestamped ping on 3rd tick.
      expect(pingsByConn[1]?.[0]).toMatchObject({ t: "ping", ts: expect.any(Number) });
      expect(pingsByConn[1]?.[1]).toEqual({ t: "ping" });
      expect(pingsByConn[1]?.[2]).toEqual({ t: "ping" });
      expect(pingsByConn[1]?.[3]).toMatchObject({ t: "ping", ts: expect.any(Number) });
      expect(connectionCount).toBe(2);
    } finally {
      client.stop();
      for (const s of relaySockets) s.destroy();
      relayServer.closeAllConnections();
      localServer.closeAllConnections();
      await new Promise<void>((resolve) => relayServer.close(() => resolve()));
      await new Promise<void>((resolve) => localServer.close(() => resolve()));
    }
  });

  it("aborts local streaming HTTP response immediately on http_res_cancel", async () => {
    let localStreamClosed = false;
    let onLocalStreamClosed!: () => void;
    const localStreamClosedPromise = new Promise<void>((resolve) => {
      onLocalStreamClosed = resolve;
    });
    let chunksWrittenByLocal = 0;
    let streamInterval: ReturnType<typeof setInterval> | null = null;

    const localServer = NodeHttp.createServer((_req, res) => {
      res.writeHead(200, { "content-type": "text/plain" });
      chunksWrittenByLocal += 1;
      res.write("chunk-1\n");
      streamInterval = setInterval(() => {
        if (res.destroyed || res.writableEnded) {
          if (streamInterval) clearInterval(streamInterval);
          return;
        }
        chunksWrittenByLocal += 1;
        res.write(`chunk-${chunksWrittenByLocal}\n`);
      }, 30);
      res.on("close", () => {
        localStreamClosed = true;
        if (streamInterval) {
          clearInterval(streamInterval);
          streamInterval = null;
        }
        onLocalStreamClosed();
      });
    });
    await new Promise<void>((resolve) => localServer.listen(0, "127.0.0.1", resolve));
    const localPort = (localServer.address() as NodeNet.AddressInfo).port;

    let relaySocket: NodeNet.Socket | undefined;
    const relaySockets = new Set<NodeNet.Socket>();
    const receivedControls: Array<TunnelControlMessage> = [];
    const receivedBinary: Array<DecodedBinaryFrame> = [];
    let onConnected!: () => void;
    const connectedPromise = new Promise<void>((resolve) => {
      onConnected = resolve;
    });
    const waiters: Array<{ readonly predicate: () => boolean; readonly resolve: () => void }> = [];
    const notify = () => {
      for (let i = waiters.length - 1; i >= 0; i -= 1) {
        const w = waiters[i]!;
        if (w.predicate()) {
          waiters.splice(i, 1);
          w.resolve();
        }
      }
    };
    const waitUntil = (predicate: () => boolean): Promise<void> =>
      predicate()
        ? Promise.resolve()
        : new Promise<void>((resolve) => waiters.push({ predicate, resolve }));

    const relayServer = NodeHttp.createServer();
    relayServer.on("upgrade", (req, socket) => {
      const upgraded = socket as NodeNet.Socket;
      relaySocket = upgraded;
      relaySockets.add(upgraded);
      acceptUpgrade(req, upgraded);
      attachServerWsParser(upgraded, (opcode, payload) => {
        if (opcode === 0x01) {
          const parsed = parseControlMessage(payload.toString("utf8"));
          if (parsed) {
            receivedControls.push(parsed);
            if (parsed.t === "ping") {
              upgraded.write(
                buildServerWsFrame(
                  0x01,
                  Buffer.from(
                    JSON.stringify(
                      parsed.ts !== undefined ? { t: "pong", ts: parsed.ts } : { t: "pong" },
                    ),
                    "utf8",
                  ),
                ),
              );
            }
            notify();
          }
        } else if (opcode === 0x02) {
          const frame = decodeBinaryFrame(payload);
          if (frame) {
            receivedBinary.push(frame);
            notify();
          }
        }
      });
      onConnected();
    });
    await new Promise<void>((resolve) => relayServer.listen(0, "127.0.0.1", resolve));
    const relayPort = (relayServer.address() as NodeNet.AddressInfo).port;

    const client = new BackchatTunnelClient({
      relayUrl: `http://127.0.0.1:${relayPort}`,
      slug: "abcdef1234567890abcd",
      publicUrl: "https://bc-abcdef1234567890abcd.openma.dev",
      nodeToken: "bcn_test_secret_token",
      environmentId: "env-test-123",
      localPort,
      dualLane: false,
    });

    try {
      client.start();
      await connectedPromise;

      const sendControl = (msg: TunnelControlMessage) => {
        relaySocket!.write(buildServerWsFrame(0x01, Buffer.from(JSON.stringify(msg), "utf8")));
      };

      sendControl({
        t: "http_req",
        id: 77,
        method: "GET",
        path: "/slow-stream",
        headers: [],
        hasBody: false,
      });

      await waitUntil(() =>
        receivedBinary.some((f) => f.frameType === FRAME_HTTP_RES_BODY && f.streamId === 77),
      );
      sendControl({ t: "http_res_cancel", id: 77 });
      await localStreamClosedPromise;

      const countAtCancel = receivedBinary.filter((f) => f.streamId === 77).length;
      // Round-trip a ping/pong to flush any pending frames on the tunnel socket without sleeping.
      sendControl({ t: "ping", ts: 99977 });
      await waitUntil(() => receivedControls.some((m) => m.t === "pong" && m.ts === 99977));

      expect(localStreamClosed).toBe(true);
      expect(receivedBinary.filter((f) => f.streamId === 77).length).toBe(countAtCancel);
      expect(
        receivedControls.some((m) => (m.t === "http_res_end" || m.t === "http_err") && m.id === 77),
      ).toBe(false);
    } finally {
      if (streamInterval) clearInterval(streamInterval);
      client.stop();
      for (const s of relaySockets) s.destroy();
      relayServer.closeAllConnections();
      localServer.closeAllConnections();
      await new Promise<void>((resolve) => relayServer.close(() => resolve()));
      await new Promise<void>((resolve) => localServer.close(() => resolve()));
    }
  });

  it("pauses local HTTP response stream when relay bufferedAmount exceeds high water and resumes after drain", async () => {
    const chunkPayload = Buffer.alloc(64 * 1024, 0x61); // 64 KB
    const totalChunks = 6;
    const localServer = NodeHttp.createServer((_req, res) => {
      res.writeHead(200, { "content-type": "application/octet-stream" });
      let sent = 0;
      const writeNext = () => {
        if (sent >= totalChunks) {
          res.end();
          return;
        }
        sent += 1;
        res.write(chunkPayload);
        setTimeout(writeNext, 15);
      };
      writeNext();
    });
    await new Promise<void>((resolve) => localServer.listen(0, "127.0.0.1", resolve));
    const localPort = (localServer.address() as NodeNet.AddressInfo).port;

    let relaySocket: NodeNet.Socket | undefined;
    const relaySockets = new Set<NodeNet.Socket>();
    const receivedControls: Array<TunnelControlMessage> = [];
    const receivedBinary: Array<DecodedBinaryFrame> = [];
    let onConnected!: () => void;
    const connectedPromise = new Promise<void>((resolve) => {
      onConnected = resolve;
    });
    const waiters: Array<{ readonly predicate: () => boolean; readonly resolve: () => void }> = [];
    const notify = () => {
      for (let i = waiters.length - 1; i >= 0; i -= 1) {
        const w = waiters[i]!;
        if (w.predicate()) {
          waiters.splice(i, 1);
          w.resolve();
        }
      }
    };
    const waitUntil = (predicate: () => boolean): Promise<void> =>
      predicate()
        ? Promise.resolve()
        : new Promise<void>((resolve) => waiters.push({ predicate, resolve }));

    const relayServer = NodeHttp.createServer();
    relayServer.on("upgrade", (req, socket) => {
      const upgraded = socket as NodeNet.Socket;
      relaySocket = upgraded;
      relaySockets.add(upgraded);
      acceptUpgrade(req, upgraded);
      attachServerWsParser(upgraded, (opcode, payload) => {
        if (opcode === 0x01) {
          const parsed = parseControlMessage(payload.toString("utf8"));
          if (parsed) {
            receivedControls.push(parsed);
            if (parsed.t === "ping") {
              upgraded.write(
                buildServerWsFrame(
                  0x01,
                  Buffer.from(
                    JSON.stringify(
                      parsed.ts !== undefined ? { t: "pong", ts: parsed.ts } : { t: "pong" },
                    ),
                    "utf8",
                  ),
                ),
              );
            }
            notify();
          }
        } else if (opcode === 0x02) {
          const frame = decodeBinaryFrame(payload);
          if (frame) {
            receivedBinary.push(frame);
            notify();
          }
        }
      });
      onConnected();
    });
    await new Promise<void>((resolve) => relayServer.listen(0, "127.0.0.1", resolve));
    const relayPort = (relayServer.address() as NodeNet.AddressInfo).port;

    const client = new BackchatTunnelClient({
      relayUrl: `http://127.0.0.1:${relayPort}`,
      slug: "abcdef1234567890abcd",
      publicUrl: "https://bc-abcdef1234567890abcd.openma.dev",
      nodeToken: "bcn_test_secret_token",
      environmentId: "env-test-123",
      localPort,
      dualLane: false,
    });

    try {
      client.start();
      await connectedPromise;

      // Simulate high relay WebSocket bufferedAmount (> 512 KB) to trigger backpressure pause.
      let simulatedBufferedAmount = 700 * 1024;
      const internalClient = client as unknown as {
        lanes: Map<TunnelLane, { ws: object | null }>;
        activeHttpResponses: Map<number, { lane: TunnelLane; res: NodeHttp.IncomingMessage }>;
      };
      const interactiveWs = internalClient.lanes.get("interactive")?.ws;
      expect(interactiveWs).toBeTruthy();
      Object.defineProperty(interactiveWs!, "bufferedAmount", {
        get: () => simulatedBufferedAmount,
        configurable: true,
      });

      const sendControl = (msg: TunnelControlMessage) => {
        relaySocket!.write(buildServerWsFrame(0x01, Buffer.from(JSON.stringify(msg), "utf8")));
      };

      sendControl({
        t: "http_req",
        id: 88,
        method: "GET",
        path: "/large-stream",
        headers: [],
        hasBody: false,
      });

      // Wait for first body frame to arrive and trigger pause().
      await waitUntil(() =>
        receivedBinary.some((f) => f.frameType === FRAME_HTTP_RES_BODY && f.streamId === 88),
      );
      const localRes = internalClient.activeHttpResponses.get(88)?.res;
      expect(localRes).toBeDefined();
      expect(localRes?.isPaused()).toBe(true);

      // Interactive control frames (ping/pong) continue uninterrupted while HTTP stream is paused!
      sendControl({ t: "ping", ts: 12345 });
      await waitUntil(() => receivedControls.some((m) => m.t === "pong" && m.ts === 12345));

      // Drain bufferedAmount below low water (< 128 KB) and verify stream resumes and completes.
      simulatedBufferedAmount = 0;
      await waitUntil(() => receivedControls.some((m) => m.t === "http_res_end" && m.id === 88));

      const totalBytesReceived = receivedBinary
        .filter((f) => f.frameType === FRAME_HTTP_RES_BODY && f.streamId === 88)
        .reduce((sum, f) => sum + inflateFramePayload(f).byteLength, 0);
      expect(totalBytesReceived).toBe(totalChunks * chunkPayload.byteLength);
    } finally {
      client.stop();
      for (const s of relaySockets) s.destroy();
      relayServer.closeAllConnections();
      localServer.closeAllConnections();
      await new Promise<void>((resolve) => relayServer.close(() => resolve()));
      await new Promise<void>((resolve) => localServer.close(() => resolve()));
    }
  });

  it("encodes and decodes compressed binary frames, WS text batches, and content-type heuristics", () => {
    const sample = new TextEncoder().encode("payload-bytes");
    for (const frameType of [
      FRAME_HTTP_REQ_BODY,
      FRAME_HTTP_RES_BODY,
      FRAME_WS_BIN,
      FRAME_WS_TXT,
      FRAME_WS_TXT_BATCH,
    ]) {
      const uncompressed = encodeBinaryFrame(frameType, 42, sample, false);
      const decodedPlain = decodeBinaryFrame(uncompressed);
      expect(decodedPlain).toEqual({
        frameType,
        compressed: false,
        streamId: 42,
        payload: sample,
      });

      const compressed = encodeBinaryFrame(frameType, 99, sample, true);
      const decodedCompressed = decodeBinaryFrame(compressed);
      expect(decodedCompressed).toEqual({
        frameType,
        compressed: true,
        streamId: 99,
        payload: sample,
      });
    }

    expect(decodeBinaryFrame(encodeBinaryFrame(0x00, 1, sample))).toBeNull();
    expect(decodeBinaryFrame(encodeBinaryFrame(0x06, 1, sample))).toBeNull();

    const batchInputs = [
      new TextEncoder().encode("first"),
      new TextEncoder().encode(""),
      new TextEncoder().encode("third-🚀-utf8"),
    ];
    const encodedBatch = encodeWsTextBatch(batchInputs);
    const decodedBatch = decodeWsTextBatch(encodedBatch);
    expect(decodedBatch?.map((b) => new TextDecoder().decode(b))).toEqual([
      "first",
      "",
      "third-🚀-utf8",
    ]);
    expect(decodeWsTextBatch(encodedBatch.subarray(0, encodedBatch.byteLength - 2))).toBeNull();

    expect(isCompressibleContentType("application/json; charset=utf-8")).toBe(true);
    expect(isCompressibleContentType("text/plain")).toBe(true);
    expect(isCompressibleContentType("image/svg+xml")).toBe(true);
    expect(isCompressibleContentType("application/json", "identity")).toBe(true);
    expect(isCompressibleContentType("application/json", "gzip")).toBe(false);
    expect(isCompressibleContentType("image/png")).toBe(false);
    expect(isCompressibleContentType("image/jpeg")).toBe(false);
    expect(isCompressibleContentType("video/mp4")).toBe(false);
    expect(isCompressibleContentType("audio/mpeg")).toBe(false);
    expect(isCompressibleContentType("font/woff2")).toBe(false);
    expect(isCompressibleContentType("application/gzip")).toBe(false);
    expect(isCompressibleContentType("application/x-gzip")).toBe(false);
    expect(isCompressibleContentType("application/zip")).toBe(false);
    expect(isCompressibleContentType("application/zstd")).toBe(false);
    expect(isCompressibleContentType("application/br")).toBe(false);
    expect(isCompressibleContentType("application/pdf")).toBe(false);
    expect(TUNNEL_LANES).toEqual(["interactive", "bulk"]);
    expect(CLIENT_TUNNEL_CAPABILITIES.split(",")).toContain("dual-lane");
  });

  it("compresses compressible HTTP/WS payloads with deflate-raw, skips incompressible PNG, batches WS text preserving boundaries, and tracks savedBytes", async () => {
    const largeJsonBody = JSON.stringify({
      items: Array.from({ length: 200 }, (_, i) => ({
        id: i,
        name: `workspace-item-${i}`,
        status: "running",
        description: "repeated tunnel payload text for adaptive deflate-raw compression testing",
      })),
    });
    const pngBytes = NodeCrypto.randomBytes(8 * 1024);
    const receivedUploadBodies: Array<string> = [];
    const receivedLocalWsTexts: Array<string> = [];

    const localServer = NodeHttp.createServer((req, res) => {
      if (req.url === "/large-json") {
        res.writeHead(200, { "content-type": "application/json; charset=utf-8" });
        // Stream in tiny chunks to exercise HTTP response coalescing + compression.
        const full = Buffer.from(largeJsonBody, "utf8");
        for (let offset = 0; offset < full.byteLength; offset += 512) {
          res.write(full.subarray(offset, Math.min(offset + 512, full.byteLength)));
        }
        res.end();
        return;
      }
      if (req.url === "/image.png") {
        res.writeHead(200, { "content-type": "image/png" });
        res.end(pngBytes);
        return;
      }
      if (req.url === "/upload" && req.method === "POST") {
        const chunks: Array<Buffer> = [];
        req.on("data", (chunk: Buffer) => chunks.push(chunk));
        req.on("end", () => {
          receivedUploadBodies.push(Buffer.concat(chunks).toString("utf8"));
          res.writeHead(200, { "content-type": "text/plain" });
          res.end("uploaded");
        });
        return;
      }
      res.writeHead(404);
      res.end("not found");
    });

    const localUpgradedSockets = new Set<NodeNet.Socket>();
    localServer.on("upgrade", (req, socket) => {
      const netSocket = socket as NodeNet.Socket;
      localUpgradedSockets.add(netSocket);
      netSocket.on("close", () => localUpgradedSockets.delete(netSocket));
      acceptUpgrade(req, netSocket);
      attachServerWsParser(netSocket, (opcode, payload) => {
        if (opcode === 0x01) {
          const text = payload.toString("utf8");
          receivedLocalWsTexts.push(text);
          if (text === "burst") {
            // Send 5 distinct messages synchronously so BackchatTunnelClient micro-batches them.
            for (let i = 0; i < 5; i += 1) {
              const msg = JSON.stringify({ seq: i, payload: "x".repeat(400) });
              netSocket.write(buildServerWsFrame(0x01, Buffer.from(msg, "utf8")));
            }
          } else if (text === "order-check") {
            netSocket.write(buildServerWsFrame(0x01, Buffer.from("before-bin", "utf8")));
            netSocket.write(buildServerWsFrame(0x02, Buffer.from([9, 8, 7])));
          }
        } else if (opcode === 0x08) {
          netSocket.end();
        }
      });
    });

    await new Promise<void>((resolve) => localServer.listen(0, "127.0.0.1", resolve));
    const localPort = (localServer.address() as NodeNet.AddressInfo).port;

    let relaySocket: NodeNet.Socket | undefined;
    const relaySockets = new Set<NodeNet.Socket>();
    const receivedControls: Array<TunnelControlMessage> = [];
    const receivedBinary: Array<DecodedBinaryFrame> = [];
    let onConnected!: () => void;
    const connectedPromise = new Promise<void>((resolve) => {
      onConnected = resolve;
    });
    const waiters: Array<{ readonly predicate: () => boolean; readonly resolve: () => void }> = [];
    const notify = () => {
      for (let i = waiters.length - 1; i >= 0; i -= 1) {
        const w = waiters[i]!;
        if (w.predicate()) {
          waiters.splice(i, 1);
          w.resolve();
        }
      }
    };
    const waitUntil = (predicate: () => boolean): Promise<void> =>
      predicate()
        ? Promise.resolve()
        : new Promise<void>((resolve) => waiters.push({ predicate, resolve }));

    const relayServer = NodeHttp.createServer();
    relayServer.on("upgrade", (req, socket) => {
      const upgraded = socket as NodeNet.Socket;
      relaySocket = upgraded;
      relaySockets.add(upgraded);
      acceptUpgrade(req, upgraded);
      attachServerWsParser(upgraded, (opcode, payload) => {
        if (opcode === 0x01) {
          const parsed = parseControlMessage(payload.toString("utf8"));
          if (parsed) {
            receivedControls.push(parsed);
            notify();
          }
        } else if (opcode === 0x02) {
          const frame = decodeBinaryFrame(payload);
          if (frame) {
            receivedBinary.push(frame);
            notify();
          }
        }
      });
      onConnected();
    });

    await new Promise<void>((resolve) => relayServer.listen(0, "127.0.0.1", resolve));
    const relayPort = (relayServer.address() as NodeNet.AddressInfo).port;

    const client = new BackchatTunnelClient({
      relayUrl: `http://127.0.0.1:${relayPort}`,
      slug: "abcdef1234567890abcd",
      publicUrl: "https://bc-abcdef1234567890abcd.openma.dev",
      nodeToken: "bcn_test_secret_token",
      environmentId: "env-test-123",
      localPort,
      dualLane: false,
      wsBatchFlushMs: 25,
    });

    try {
      client.start();
      await connectedPromise;

      const sendControl = (msg: TunnelControlMessage) => {
        relaySocket!.write(buildServerWsFrame(0x01, Buffer.from(JSON.stringify(msg), "utf8")));
      };
      const sendBin = (
        frameType: number,
        streamId: number,
        payload: Uint8Array,
        compressed = false,
      ) => {
        relaySocket!.write(
          buildServerWsFrame(
            0x02,
            Buffer.from(encodeBinaryFrame(frameType, streamId, payload, compressed)),
          ),
        );
      };

      // 1. Compressible JSON response should be compressed with deflate-raw.
      sendControl({
        t: "http_req",
        id: 101,
        method: "GET",
        path: "/large-json",
        headers: [],
        hasBody: false,
      });
      await waitUntil(() => receivedControls.some((m) => m.t === "http_res_end" && m.id === 101));
      const jsonFrames = receivedBinary.filter(
        (f) => f.frameType === FRAME_HTTP_RES_BODY && f.streamId === 101,
      );
      expect(jsonFrames.length).toBeGreaterThan(0);
      expect(jsonFrames.some((f) => f.compressed)).toBe(true);
      const wireJsonBytes = jsonFrames.reduce((sum, f) => sum + f.payload.byteLength, 0);
      const decodedJsonBody = Buffer.concat(jsonFrames.map(inflateFramePayload)).toString("utf8");
      expect(decodedJsonBody).toBe(largeJsonBody);
      expect(wireJsonBytes).toBeLessThan(Buffer.byteLength(largeJsonBody, "utf8") * 0.5);

      // 2. Incompressible image/png response should NOT be compressed.
      sendControl({
        t: "http_req",
        id: 102,
        method: "GET",
        path: "/image.png",
        headers: [],
        hasBody: false,
      });
      await waitUntil(() => receivedControls.some((m) => m.t === "http_res_end" && m.id === 102));
      const pngFrames = receivedBinary.filter(
        (f) => f.frameType === FRAME_HTTP_RES_BODY && f.streamId === 102,
      );
      expect(pngFrames.length).toBeGreaterThan(0);
      expect(pngFrames.every((f) => !f.compressed)).toBe(true);
      expect(Buffer.concat(pngFrames.map((f) => Buffer.from(f.payload))).equals(pngBytes)).toBe(
        true,
      );

      // 3. Incoming compressed FRAME_HTTP_REQ_BODY from relay is inflated properly.
      const uploadText = "compressed-upload-body-".repeat(200);
      const compressedUpload = NodeZlib.deflateRawSync(Buffer.from(uploadText, "utf8"), {
        level: 3,
      });
      sendControl({
        t: "http_req",
        id: 103,
        method: "POST",
        path: "/upload",
        headers: [["content-type", "text/plain"]],
        hasBody: true,
      });
      sendBin(FRAME_HTTP_REQ_BODY, 103, compressedUpload, true);
      sendControl({ t: "http_req_end", id: 103 });
      await waitUntil(() => receivedControls.some((m) => m.t === "http_res_end" && m.id === 103));
      expect(receivedUploadBodies).toEqual([uploadText]);

      // 4. WebSocket micro-batching (FRAME_WS_TXT_BATCH), incoming compressed batch, and ordering.
      sendControl({
        t: "ws_open",
        id: 201,
        path: "/ws",
        headers: [],
      });
      await waitUntil(() => receivedControls.some((m) => m.t === "ws_opened" && m.id === 201));

      // Relay -> client incoming compressed FRAME_WS_TXT_BATCH
      const inboundBatch = encodeWsTextBatch([
        new TextEncoder().encode("inbound-1"),
        new TextEncoder().encode("inbound-2-" + "z".repeat(1500)),
      ]);
      const inboundCompressed = NodeZlib.deflateRawSync(inboundBatch, { level: 3 });
      sendBin(FRAME_WS_TXT_BATCH, 201, inboundCompressed, true);

      // Trigger local server 5-message text burst via incoming FRAME_WS_TXT
      sendBin(FRAME_WS_TXT, 201, new TextEncoder().encode("burst"), false);
      await waitUntil(() =>
        receivedBinary.some((f) => f.frameType === FRAME_WS_TXT_BATCH && f.streamId === 201),
      );
      const batchFrame = receivedBinary.find(
        (f) => f.frameType === FRAME_WS_TXT_BATCH && f.streamId === 201,
      )!;
      expect(batchFrame.compressed).toBe(true);
      const unpacked = decodeWsTextBatch(inflateFramePayload(batchFrame));
      expect(unpacked?.map((m) => new TextDecoder().decode(m))).toEqual(
        Array.from({ length: 5 }, (_, i) => JSON.stringify({ seq: i, payload: "x".repeat(400) })),
      );
      expect(receivedLocalWsTexts.slice(0, 3)).toEqual([
        "inbound-1",
        `inbound-2-${"z".repeat(1500)}`,
        "burst",
      ]);

      // Ordering: text message followed immediately by binary frame flushes text BEFORE binary!
      const startIndex = receivedBinary.length;
      sendBin(FRAME_WS_TXT, 201, new TextEncoder().encode("order-check"), false);
      await waitUntil(() =>
        receivedBinary
          .slice(startIndex)
          .some((f) => f.frameType === FRAME_WS_BIN && f.streamId === 201),
      );
      const orderedFrames = receivedBinary.slice(startIndex).filter((f) => f.streamId === 201);
      expect(orderedFrames.map((f) => f.frameType)).toEqual([FRAME_WS_TXT, FRAME_WS_BIN]);
      expect(inflateFramePayload(orderedFrames[0]!).toString("utf8")).toBe("before-bin");
      expect(Array.from(inflateFramePayload(orderedFrames[1]!))).toEqual([9, 8, 7]);

      const metrics = client.getMetrics();
      expect(metrics.rawBytesIn).toBeGreaterThan(metrics.bytesIn);
      expect(metrics.rawBytesOut).toBeGreaterThan(metrics.bytesOut);
      expect(metrics.savedBytes).toBeGreaterThan(0);
    } finally {
      client.stop();
      for (const s of relaySockets) s.destroy();
      for (const s of localUpgradedSockets) s.destroy();
      relayServer.closeAllConnections();
      localServer.closeAllConnections();
      await new Promise<void>((resolve) => relayServer.close(() => resolve()));
      await new Promise<void>((resolve) => localServer.close(() => resolve()));
    }
  });

  it("opens interactive and bulk lanes with x-backchat-lane headers, preserves per-stream lane affinity, and reports activeLanes", async () => {
    const localServer = NodeHttp.createServer((req, res) => {
      res.writeHead(200, { "content-type": "text/plain" });
      res.end(`handled:${req.url ?? "/"}`);
    });
    await new Promise<void>((resolve) => localServer.listen(0, "127.0.0.1", resolve));
    const localPort = (localServer.address() as NodeNet.AddressInfo).port;

    const relaySockets = new Set<NodeNet.Socket>();
    const laneSockets = new Map<TunnelLane, NodeNet.Socket>();
    const observedLaneHeaders: Array<string | undefined> = [];
    const observedCapsHeaders: Array<string | undefined> = [];
    const controlsByLane: Record<TunnelLane, Array<TunnelControlMessage>> = {
      interactive: [],
      bulk: [],
    };
    const binaryByLane: Record<TunnelLane, Array<DecodedBinaryFrame>> = {
      interactive: [],
      bulk: [],
    };
    const waiters: Array<{ readonly predicate: () => boolean; readonly resolve: () => void }> = [];
    const notify = () => {
      for (let i = waiters.length - 1; i >= 0; i -= 1) {
        const w = waiters[i]!;
        if (w.predicate()) {
          waiters.splice(i, 1);
          w.resolve();
        }
      }
    };
    const waitUntil = (predicate: () => boolean): Promise<void> =>
      predicate()
        ? Promise.resolve()
        : new Promise<void>((resolve) => waiters.push({ predicate, resolve }));

    const relayServer = NodeHttp.createServer();
    relayServer.on("upgrade", (req, socket) => {
      const rawLane =
        typeof req.headers["x-backchat-lane"] === "string"
          ? req.headers["x-backchat-lane"]
          : undefined;
      observedLaneHeaders.push(rawLane);
      observedCapsHeaders.push(
        typeof req.headers["x-backchat-caps"] === "string"
          ? req.headers["x-backchat-caps"]
          : undefined,
      );
      const lane: TunnelLane = rawLane === "bulk" ? "bulk" : "interactive";
      const upgraded = socket as NodeNet.Socket;
      relaySockets.add(upgraded);
      laneSockets.set(lane, upgraded);
      acceptUpgrade(req, upgraded);
      attachServerWsParser(upgraded, (opcode, payload) => {
        if (opcode === 0x01) {
          const parsed = parseControlMessage(payload.toString("utf8"));
          if (parsed) {
            controlsByLane[lane].push(parsed);
            if (parsed.t === "ping") {
              // Give bulk a quick pong and interactive a distinct pong so we verify RTT reporting.
              const delayMs = lane === "bulk" ? 5 : 20;
              setTimeout(() => {
                if (!upgraded.destroyed) {
                  const reply: TunnelControlMessage =
                    parsed.ts !== undefined ? { t: "pong", ts: parsed.ts } : { t: "pong" };
                  upgraded.write(
                    buildServerWsFrame(0x01, Buffer.from(JSON.stringify(reply), "utf8")),
                  );
                }
              }, delayMs);
            }
            notify();
          }
        } else if (opcode === 0x02) {
          const frame = decodeBinaryFrame(payload);
          if (frame) {
            binaryByLane[lane].push(frame);
            notify();
          }
        }
      });
      notify();
    });

    await new Promise<void>((resolve) => relayServer.listen(0, "127.0.0.1", resolve));
    const relayPort = (relayServer.address() as NodeNet.AddressInfo).port;

    const client = new BackchatTunnelClient({
      relayUrl: `http://127.0.0.1:${relayPort}`,
      slug: "abcdef1234567890abcd",
      publicUrl: "https://bc-abcdef1234567890abcd.openma.dev",
      nodeToken: "bcn_test_secret_token",
      environmentId: "env-test-123",
      localPort,
    });

    try {
      client.start();
      await waitUntil(
        () =>
          laneSockets.has("interactive") &&
          laneSockets.has("bulk") &&
          client.getMetrics().activeLanes.length === 2,
      );

      expect([...observedLaneHeaders].sort()).toEqual(["bulk", "interactive"]);
      expect(observedCapsHeaders).toEqual([CLIENT_TUNNEL_CAPABILITIES, CLIENT_TUNNEL_CAPABILITIES]);
      expect(client.isConnected()).toBe(true);
      expect(client.getMetrics().activeLanes).toEqual(["interactive", "bulk"]);
      expect(client.getMetrics().reconnectCount).toBe(0);

      // Dispatch stream 301 on interactive and stream 302 on bulk; each must reply ONLY on its own lane.
      laneSockets.get("interactive")!.write(
        buildServerWsFrame(
          0x01,
          Buffer.from(
            JSON.stringify({
              t: "http_req",
              id: 301,
              method: "GET",
              path: "/interactive-check",
              headers: [],
              hasBody: false,
            } satisfies TunnelControlMessage),
            "utf8",
          ),
        ),
      );
      laneSockets.get("bulk")!.write(
        buildServerWsFrame(
          0x01,
          Buffer.from(
            JSON.stringify({
              t: "http_req",
              id: 302,
              method: "GET",
              path: "/bulk-check",
              headers: [],
              hasBody: false,
            } satisfies TunnelControlMessage),
            "utf8",
          ),
        ),
      );

      await waitUntil(
        () =>
          controlsByLane.interactive.some((m) => m.t === "http_res_end" && m.id === 301) &&
          controlsByLane.bulk.some((m) => m.t === "http_res_end" && m.id === 302),
      );

      expect(controlsByLane.bulk.some((m) => "id" in m && m.id === 301)).toBe(false);
      expect(binaryByLane.bulk.some((f) => f.streamId === 301)).toBe(false);
      expect(controlsByLane.interactive.some((m) => "id" in m && m.id === 302)).toBe(false);
      expect(binaryByLane.interactive.some((f) => f.streamId === 302)).toBe(false);

      const interactiveBody = Buffer.concat(
        binaryByLane.interactive
          .filter((f) => f.frameType === FRAME_HTTP_RES_BODY && f.streamId === 301)
          .map(inflateFramePayload),
      ).toString("utf8");
      const bulkBody = Buffer.concat(
        binaryByLane.bulk
          .filter((f) => f.frameType === FRAME_HTTP_RES_BODY && f.streamId === 302)
          .map(inflateFramePayload),
      ).toString("utf8");
      expect(interactiveBody).toBe("handled:/interactive-check");
      expect(bulkBody).toBe("handled:/bulk-check");
    } finally {
      client.stop();
      for (const s of relaySockets) s.destroy();
      relayServer.closeAllConnections();
      localServer.closeAllConnections();
      await new Promise<void>((resolve) => relayServer.close(() => resolve()));
      await new Promise<void>((resolve) => localServer.close(() => resolve()));
    }
  });

  it("isolates faults when bulk lane drops: only bulk streams tear down while interactive WS/HTTP stay live and bulk reconnects", async () => {
    let bulkStreamClosed = false;
    let onBulkStreamClosed!: () => void;
    const bulkStreamClosedPromise = new Promise<void>((resolve) => {
      onBulkStreamClosed = resolve;
    });
    let bulkStreamTimer: ReturnType<typeof setInterval> | null = null;

    const localServer = NodeHttp.createServer((req, res) => {
      if (req.url === "/bulk-stream") {
        res.writeHead(200, { "content-type": "text/plain" });
        res.write("bulk-chunk-0\n");
        let n = 1;
        bulkStreamTimer = setInterval(() => {
          if (res.destroyed || res.writableEnded) {
            if (bulkStreamTimer) clearInterval(bulkStreamTimer);
            return;
          }
          res.write(`bulk-chunk-${n}\n`);
          n += 1;
        }, 20);
        res.on("close", () => {
          bulkStreamClosed = true;
          if (bulkStreamTimer) {
            clearInterval(bulkStreamTimer);
            bulkStreamTimer = null;
          }
          onBulkStreamClosed();
        });
        return;
      }
      res.writeHead(200, { "content-type": "text/plain" });
      res.end(`ok:${req.url ?? "/"}`);
    });

    const localUpgradedSockets = new Set<NodeNet.Socket>();
    localServer.on("upgrade", (req, socket) => {
      const netSocket = socket as NodeNet.Socket;
      localUpgradedSockets.add(netSocket);
      netSocket.on("close", () => localUpgradedSockets.delete(netSocket));
      acceptUpgrade(req, netSocket);
      attachServerWsParser(netSocket, (opcode, payload) => {
        if (opcode === 0x01) {
          netSocket.write(
            buildServerWsFrame(0x01, Buffer.from(`live:${payload.toString("utf8")}`)),
          );
        } else if (opcode === 0x08) {
          netSocket.end();
        }
      });
    });

    await new Promise<void>((resolve) => localServer.listen(0, "127.0.0.1", resolve));
    const localPort = (localServer.address() as NodeNet.AddressInfo).port;

    const relaySockets = new Set<NodeNet.Socket>();
    const laneSockets = new Map<TunnelLane, NodeNet.Socket>();
    const laneConnectCounts: Record<TunnelLane, number> = {
      interactive: 0,
      bulk: 0,
    };
    const controlsByLane: Record<TunnelLane, Array<TunnelControlMessage>> = {
      interactive: [],
      bulk: [],
    };
    const binaryByLane: Record<TunnelLane, Array<DecodedBinaryFrame>> = {
      interactive: [],
      bulk: [],
    };
    const waiters: Array<{ readonly predicate: () => boolean; readonly resolve: () => void }> = [];
    const notify = () => {
      for (let i = waiters.length - 1; i >= 0; i -= 1) {
        const w = waiters[i]!;
        if (w.predicate()) {
          waiters.splice(i, 1);
          w.resolve();
        }
      }
    };
    const waitUntil = (predicate: () => boolean): Promise<void> =>
      predicate()
        ? Promise.resolve()
        : new Promise<void>((resolve) => waiters.push({ predicate, resolve }));

    const relayServer = NodeHttp.createServer();
    relayServer.on("upgrade", (req, socket) => {
      const lane: TunnelLane = req.headers["x-backchat-lane"] === "bulk" ? "bulk" : "interactive";
      const upgraded = socket as NodeNet.Socket;
      relaySockets.add(upgraded);
      laneSockets.set(lane, upgraded);
      laneConnectCounts[lane] += 1;
      acceptUpgrade(req, upgraded);
      attachServerWsParser(upgraded, (opcode, payload) => {
        if (opcode === 0x01) {
          const parsed = parseControlMessage(payload.toString("utf8"));
          if (parsed) {
            controlsByLane[lane].push(parsed);
            if (parsed.t === "ping") {
              const reply: TunnelControlMessage =
                parsed.ts !== undefined ? { t: "pong", ts: parsed.ts } : { t: "pong" };
              upgraded.write(buildServerWsFrame(0x01, Buffer.from(JSON.stringify(reply), "utf8")));
            }
            notify();
          }
        } else if (opcode === 0x02) {
          const frame = decodeBinaryFrame(payload);
          if (frame) {
            binaryByLane[lane].push(frame);
            notify();
          }
        }
      });
      notify();
    });

    await new Promise<void>((resolve) => relayServer.listen(0, "127.0.0.1", resolve));
    const relayPort = (relayServer.address() as NodeNet.AddressInfo).port;

    const connectionStates: Array<boolean> = [];
    const client = new BackchatTunnelClient({
      relayUrl: `http://127.0.0.1:${relayPort}`,
      slug: "abcdef1234567890abcd",
      publicUrl: "https://bc-abcdef1234567890abcd.openma.dev",
      nodeToken: "bcn_test_secret_token",
      environmentId: "env-test-123",
      localPort,
      initialReconnectDelayMs: 60,
      wsBatchFlushMs: 0,
      onConnectionChange: (connected) => connectionStates.push(connected),
    });

    try {
      client.start();
      await waitUntil(() => client.getMetrics().activeLanes.length === 2);

      const sendOnLane = (lane: TunnelLane, msg: TunnelControlMessage) => {
        laneSockets
          .get(lane)!
          .write(buildServerWsFrame(0x01, Buffer.from(JSON.stringify(msg), "utf8")));
      };

      // Open interactive WebSocket (stream 401) and bulk streaming HTTP (stream 402).
      sendOnLane("interactive", {
        t: "ws_open",
        id: 401,
        path: "/ws",
        headers: [],
      });
      await waitUntil(() =>
        controlsByLane.interactive.some((m) => m.t === "ws_opened" && m.id === 401),
      );

      sendOnLane("bulk", {
        t: "http_req",
        id: 402,
        method: "GET",
        path: "/bulk-stream",
        headers: [],
        hasBody: false,
      });
      await waitUntil(() =>
        binaryByLane.bulk.some((f) => f.frameType === FRAME_HTTP_RES_BODY && f.streamId === 402),
      );

      // Verify interactive WS works before bulk drop.
      sendOnLane("interactive", { t: "ws_txt", id: 401, data: "before-drop" });
      await waitUntil(() =>
        binaryByLane.interactive.some(
          (f) =>
            f.frameType === FRAME_WS_TXT &&
            f.streamId === 401 &&
            inflateFramePayload(f).toString("utf8") === "live:before-drop",
        ),
      );

      // Drop ONLY the bulk lane socket!
      const originalBulkSocket = laneSockets.get("bulk")!;
      originalBulkSocket.write(buildServerWsCloseFrame(1011, "Bulk lane dropped"));
      originalBulkSocket.end();

      // Bulk stream must tear down immediately.
      await bulkStreamClosedPromise;
      expect(bulkStreamClosed).toBe(true);

      // Interactive stays connected and never fires onConnectionChange(false)!
      expect(client.isConnected()).toBe(true);
      expect(connectionStates).toEqual([true]);

      // Interactive WS continues exchanging messages uninterrupted!
      sendOnLane("interactive", { t: "ws_txt", id: 401, data: "during-bulk-outage" });
      await waitUntil(() =>
        binaryByLane.interactive.some(
          (f) =>
            f.frameType === FRAME_WS_TXT &&
            f.streamId === 401 &&
            inflateFramePayload(f).toString("utf8") === "live:during-bulk-outage",
        ),
      );

      // Interactive HTTP request also succeeds seamlessly!
      sendOnLane("interactive", {
        t: "http_req",
        id: 403,
        method: "GET",
        path: "/interactive-still-healthy",
        headers: [],
        hasBody: false,
      });
      await waitUntil(() =>
        controlsByLane.interactive.some((m) => m.t === "http_res_end" && m.id === 403),
      );

      // Bulk lane reconnects automatically while interactive never disconnected!
      await waitUntil(
        () => laneConnectCounts.bulk >= 2 && client.getMetrics().activeLanes.length === 2,
      );
      expect(laneConnectCounts.interactive).toBe(1);
      expect(laneConnectCounts.bulk).toBe(2);
      expect(client.getMetrics().activeLanes).toEqual(["interactive", "bulk"]);
      expect(client.getMetrics().reconnectCount).toBe(1);
      expect(connectionStates).toEqual([true]);

      // New bulk HTTP request works on the reconnected bulk socket!
      sendOnLane("bulk", {
        t: "http_req",
        id: 404,
        method: "GET",
        path: "/bulk-recovered",
        headers: [],
        hasBody: false,
      });
      await waitUntil(() =>
        controlsByLane.bulk.some((m) => m.t === "http_res_end" && m.id === 404),
      );
      const recoveredBody = Buffer.concat(
        binaryByLane.bulk
          .filter((f) => f.frameType === FRAME_HTTP_RES_BODY && f.streamId === 404)
          .map(inflateFramePayload),
      ).toString("utf8");
      expect(recoveredBody).toBe("ok:/bulk-recovered");
    } finally {
      if (bulkStreamTimer) clearInterval(bulkStreamTimer);
      client.stop();
      for (const s of relaySockets) s.destroy();
      for (const s of localUpgradedSockets) s.destroy();
      relayServer.closeAllConnections();
      localServer.closeAllConnections();
      await new Promise<void>((resolve) => relayServer.close(() => resolve()));
      await new Promise<void>((resolve) => localServer.close(() => resolve()));
    }
  });

  it("closes both lanes immediately and prevents reconnection when any lane receives 4003 revocation", async () => {
    const waiters: Array<{ readonly predicate: () => boolean; readonly resolve: () => void }> = [];
    const notify = () => {
      for (let i = waiters.length - 1; i >= 0; i -= 1) {
        const w = waiters[i]!;
        if (w.predicate()) {
          waiters.splice(i, 1);
          w.resolve();
        }
      }
    };
    const waitUntil = (predicate: () => boolean): Promise<void> =>
      predicate()
        ? Promise.resolve()
        : new Promise<void>((resolve) => waiters.push({ predicate, resolve }));

    const localServer = NodeHttp.createServer((_req, res) => {
      res.writeHead(200);
      res.end("ok");
    });
    const localUpgradedSockets = new Set<NodeNet.Socket>();
    let localWsClosed = false;
    localServer.on("upgrade", (req, socket) => {
      const netSocket = socket as NodeNet.Socket;
      localUpgradedSockets.add(netSocket);
      netSocket.on("close", () => {
        localWsClosed = true;
        localUpgradedSockets.delete(netSocket);
        notify();
      });
      acceptUpgrade(req, netSocket);
      attachServerWsParser(netSocket, (opcode) => {
        if (opcode === 0x08) {
          if (!netSocket.writableEnded && !netSocket.destroyed) {
            netSocket.write(buildServerWsCloseFrame(1000));
            netSocket.end();
          }
        }
      });
    });
    await new Promise<void>((resolve) => localServer.listen(0, "127.0.0.1", resolve));
    const localPort = (localServer.address() as NodeNet.AddressInfo).port;

    const relaySockets = new Set<NodeNet.Socket>();
    const laneSockets = new Map<TunnelLane, NodeNet.Socket>();
    const closedLanes = new Set<TunnelLane>();
    let totalConnections = 0;
    const interactiveControls: Array<TunnelControlMessage> = [];

    const relayServer = NodeHttp.createServer();
    relayServer.on("upgrade", (req, socket) => {
      totalConnections += 1;
      const lane: TunnelLane = req.headers["x-backchat-lane"] === "bulk" ? "bulk" : "interactive";
      const upgraded = socket as NodeNet.Socket;
      relaySockets.add(upgraded);
      laneSockets.set(lane, upgraded);
      upgraded.on("close", () => {
        closedLanes.add(lane);
        notify();
      });
      acceptUpgrade(req, upgraded);
      attachServerWsParser(upgraded, (opcode, payload) => {
        if (opcode === 0x08) {
          if (!upgraded.writableEnded && !upgraded.destroyed) {
            upgraded.write(buildServerWsCloseFrame(1000));
            upgraded.end();
          }
          return;
        }
        if (opcode === 0x01) {
          const parsed = parseControlMessage(payload.toString("utf8"));
          if (parsed) {
            if (lane === "interactive") {
              interactiveControls.push(parsed);
            }
            if (parsed.t === "ping") {
              const reply: TunnelControlMessage =
                parsed.ts !== undefined ? { t: "pong", ts: parsed.ts } : { t: "pong" };
              upgraded.write(buildServerWsFrame(0x01, Buffer.from(JSON.stringify(reply), "utf8")));
            }
            notify();
          }
        }
      });
      notify();
    });

    await new Promise<void>((resolve) => relayServer.listen(0, "127.0.0.1", resolve));
    const relayPort = (relayServer.address() as NodeNet.AddressInfo).port;

    const connectionStates: Array<boolean> = [];
    const client = new BackchatTunnelClient({
      relayUrl: `http://127.0.0.1:${relayPort}`,
      slug: "abcdef1234567890abcd",
      publicUrl: "https://bc-abcdef1234567890abcd.openma.dev",
      nodeToken: "bcn_test_secret_token",
      environmentId: "env-test-123",
      localPort,
      initialReconnectDelayMs: 30,
      onConnectionChange: (connected) => {
        connectionStates.push(connected);
        notify();
      },
    });

    try {
      client.start();
      await waitUntil(() => client.getMetrics().activeLanes.length === 2);

      // Open a stream on interactive to verify revocation tears down streams across ALL lanes.
      laneSockets.get("interactive")!.write(
        buildServerWsFrame(
          0x01,
          Buffer.from(
            JSON.stringify({
              t: "ws_open",
              id: 501,
              path: "/ws",
              headers: [],
            } satisfies TunnelControlMessage),
            "utf8",
          ),
        ),
      );
      await waitUntil(() => interactiveControls.some((m) => m.t === "ws_opened" && m.id === 501));

      // Send 4003 revocation ONLY on the bulk lane.
      const bulkSocket = laneSockets.get("bulk")!;
      bulkSocket.write(buildServerWsCloseFrame(4003, "Node token revoked"));
      bulkSocket.end();

      // Both lanes must close and client must become disconnected.
      await waitUntil(
        () =>
          !client.isConnected() &&
          closedLanes.has("bulk") &&
          closedLanes.has("interactive") &&
          localWsClosed,
      );

      expect(client.isConnected()).toBe(false);
      expect(client.getMetrics().activeLanes).toEqual([]);
      expect(connectionStates).toEqual([true, false]);

      // Verify revoked state cleared all reconnect/watchdog timers so neither lane reconnects.
      const internalClient = client as unknown as {
        revoked: boolean;
        watchdogTimer: unknown;
        lanes: Map<
          TunnelLane,
          {
            ws: unknown;
            reconnectTimer: unknown;
            heartbeatTimer: unknown;
            pongTimeoutTimer: unknown;
          }
        >;
      };
      expect(internalClient.revoked).toBe(true);
      expect(internalClient.watchdogTimer).toBeNull();
      for (const lane of TUNNEL_LANES) {
        const state = internalClient.lanes.get(lane);
        expect(state?.ws).toBeNull();
        expect(state?.reconnectTimer).toBeNull();
        expect(state?.heartbeatTimer).toBeNull();
        expect(state?.pongTimeoutTimer).toBeNull();
      }
      expect(totalConnections).toBe(2);
      expect(client.isConnected()).toBe(false);
    } finally {
      client.stop();
      for (const s of relaySockets) s.destroy();
      for (const s of localUpgradedSockets) s.destroy();
      relayServer.closeAllConnections();
      localServer.closeAllConnections();
      await new Promise<void>((resolve) => relayServer.close(() => resolve()));
      await new Promise<void>((resolve) => localServer.close(() => resolve()));
    }
  });

  it("preserves non-101 WebSocket rejection status, headers, and body (e.g. PreviewTunnel x-t3-tunnel-port-refused)", async () => {
    const waiters: Array<{ readonly predicate: () => boolean; readonly resolve: () => void }> = [];
    const notify = () => {
      for (let i = waiters.length - 1; i >= 0; i -= 1) {
        const w = waiters[i]!;
        if (w.predicate()) {
          waiters.splice(i, 1);
          w.resolve();
        }
      }
    };
    const waitUntil = (predicate: () => boolean): Promise<void> =>
      predicate()
        ? Promise.resolve()
        : new Promise<void>((resolve) => waiters.push({ predicate, resolve }));

    let seenHostHeader = "";
    const localServer = NodeHttp.createServer((req, res) => {
      seenHostHeader = req.headers.host ?? "";
      res.writeHead(404, {
        "content-type": "text/plain; charset=utf-8",
        "x-t3-tunnel-port-refused": "1",
      });
      res.end("Nothing accepted a connection on loopback port 54321.");
    });
    await new Promise<void>((resolve) => localServer.listen(0, "127.0.0.1", resolve));
    const localPort = (localServer.address() as NodeNet.AddressInfo).port;

    const relaySockets = new Set<NodeNet.Socket>();
    const laneSockets = new Map<TunnelLane, NodeNet.Socket>();
    const receivedControls: Array<TunnelControlMessage> = [];

    const relayServer = NodeHttp.createServer();
    relayServer.on("upgrade", (req, socket) => {
      const lane: TunnelLane = req.headers["x-backchat-lane"] === "bulk" ? "bulk" : "interactive";
      const upgraded = socket as NodeNet.Socket;
      relaySockets.add(upgraded);
      laneSockets.set(lane, upgraded);
      acceptUpgrade(req, upgraded);
      attachServerWsParser(upgraded, (opcode, payload) => {
        if (opcode === 0x01) {
          const parsed = parseControlMessage(payload.toString("utf8"));
          if (parsed) {
            receivedControls.push(parsed);
            if (parsed.t === "ping") {
              const reply: TunnelControlMessage =
                parsed.ts !== undefined ? { t: "pong", ts: parsed.ts } : { t: "pong" };
              upgraded.write(buildServerWsFrame(0x01, Buffer.from(JSON.stringify(reply), "utf8")));
            }
            notify();
          }
        }
      });
      notify();
    });
    await new Promise<void>((resolve) => relayServer.listen(0, "127.0.0.1", resolve));
    const relayPort = (relayServer.address() as NodeNet.AddressInfo).port;

    const client = new BackchatTunnelClient({
      relayUrl: `http://127.0.0.1:${relayPort}`,
      slug: "abcdef1234567890abcd",
      publicUrl: "https://bc-abcdef1234567890abcd.openma.ai",
      nodeToken: "bcn_test_secret_token",
      environmentId: "env-test-123",
      localPort,
      dualLane: false,
      heartbeatIntervalMs: 30,
    });

    try {
      client.start();
      await waitUntil(() => client.isConnected() && laneSockets.has("interactive"));

      // Trigger ws_open to /api/preview/tunnel which local server rejects with 404 + x-t3-tunnel-port-refused: 1.
      laneSockets.get("interactive")!.write(
        buildServerWsFrame(
          0x01,
          Buffer.from(
            JSON.stringify({
              t: "ws_open",
              id: 777,
              path: "/api/preview/tunnel?port=54321",
              headers: [],
            } satisfies TunnelControlMessage),
            "utf8",
          ),
        ),
      );

      await waitUntil(() => receivedControls.some((m) => m.t === "ws_reject" && m.id === 777));

      const rejectMsgs = receivedControls.filter(
        (m): m is Extract<TunnelControlMessage, { readonly t: "ws_reject" }> =>
          m.t === "ws_reject" && m.id === 777,
      );
      expect(rejectMsgs).toHaveLength(1);
      expect(seenHostHeader).toBe("bc-abcdef1234567890abcd.openma.ai");
      expect(rejectMsgs[0]?.status).toBe(404);
      expect(rejectMsgs[0]?.message).toBe("Nothing accepted a connection on loopback port 54321.");
      expect(rejectMsgs[0]?.headers).toEqual(
        expect.arrayContaining([["x-t3-tunnel-port-refused", "1"]]),
      );

      // Verify subsequent timestamped ping includes measured rttMs.
      await waitUntil(() =>
        receivedControls.some((m) => m.t === "ping" && typeof m.rttMs === "number"),
      );
      const pingWithRtt = receivedControls.find(
        (m): m is Extract<TunnelControlMessage, { readonly t: "ping" }> =>
          m.t === "ping" && typeof m.rttMs === "number",
      );
      expect(pingWithRtt?.rttMs).toBeGreaterThanOrEqual(0);
    } finally {
      client.stop();
      for (const s of relaySockets) s.destroy();
      relayServer.closeAllConnections();
      localServer.closeAllConnections();
      await new Promise<void>((resolve) => relayServer.close(() => resolve()));
      await new Promise<void>((resolve) => localServer.close(() => resolve()));
    }
  });

  it("signs WebSocket connects with Ed25519 PoP, unseals X25519+AES-GCM offline webhooks, enforces allowPlaintextWebhooks under strict E2EE, and surfaces security_alert", async () => {
    const identity = generateEd25519Identity();
    const webhookEncPub = deriveWebhookEncryptionPublicKey(identity.privateKey);
    const slug = "abcdef1234567890abcd";
    const environmentId = "env-pop-client-test";

    const receivedLocalRequests: Array<{
      method: string;
      url: string;
      customHeader: string | undefined;
      body: string;
    }> = [];

    const localServer = NodeHttp.createServer((req, res) => {
      const chunks: Array<Buffer> = [];
      req.on("data", (c: Buffer) => chunks.push(c));
      req.on("end", () => {
        receivedLocalRequests.push({
          method: req.method ?? "GET",
          url: req.url ?? "/",
          customHeader:
            typeof req.headers["x-webhook-sig"] === "string"
              ? req.headers["x-webhook-sig"]
              : undefined,
          body: Buffer.concat(chunks).toString("utf8"),
        });
        res.writeHead(202, { "content-type": "application/json" });
        res.end(JSON.stringify({ accepted: true }));
      });
    });
    await new Promise<void>((resolve) => localServer.listen(0, "127.0.0.1", resolve));
    const localPort = (localServer.address() as NodeNet.AddressInfo).port;

    let observedConnectHeaders: NodeHttp.IncomingHttpHeaders | null = null;
    const relaySockets: Array<NodeNet.Socket> = [];
    const receivedControls: Array<TunnelControlMessage> = [];

    const relayServer = NodeHttp.createServer();
    relayServer.on("upgrade", (req, rawSocket) => {
      const socket = rawSocket as NodeNet.Socket;
      observedConnectHeaders = req.headers;
      acceptUpgrade(req, socket);
      relaySockets.push(socket);
      attachServerWsParser(socket, (opcode, data) => {
        if (opcode === 0x01) {
          const msg = parseControlMessage(data.toString("utf8"));
          if (msg) receivedControls.push(msg);
        }
      });
    });
    await new Promise<void>((resolve) => relayServer.listen(0, "127.0.0.1", resolve));
    const relayPort = (relayServer.address() as NodeNet.AddressInfo).port;

    const waitUntil = (predicate: () => boolean): Promise<void> =>
      new Promise((resolve, reject) => {
        let ticks = 0;
        const tick = () => {
          if (predicate()) {
            resolve();
            return;
          }
          ticks += 1;
          if (ticks > 500) {
            reject(new Error("Timed out waiting for condition"));
            return;
          }
          setTimeout(tick, 10);
        };
        tick();
      });

    const sendServerText = (socket: NodeNet.Socket, text: string) => {
      socket.write(buildServerWsFrame(0x01, Buffer.from(text, "utf8")));
    };
    const sendServerBinary = (socket: NodeNet.Socket, data: Uint8Array) => {
      socket.write(buildServerWsFrame(0x02, data));
    };

    const alerts: Array<BackchatTunnelSecurityAlert> = [];
    const securityStates: Array<{ readonly popBound: boolean; readonly webhookSealed: boolean }> =
      [];
    const client = new BackchatTunnelClient({
      relayUrl: `http://127.0.0.1:${relayPort}`,
      slug,
      publicUrl: `https://bc-${slug}.openma.ai`,
      nodeToken: "bcn_test_pop_token",
      environmentId,
      localPort,
      dualLane: false,
      strictE2eeOnly: true,
      allowPlaintextWebhooks: true,
      identityPrivateKey: identity.privateKey,
      instanceId: "inst-mac-test-1",
      onSecurityAlert: (alert) => alerts.push(alert),
      onNodeSecurity: (state) => securityStates.push(state),
      heartbeatIntervalMs: 60_000,
      pongTimeoutMs: 60_000,
    });

    try {
      client.start();
      await waitUntil(() => client.isConnected() && relaySockets.length === 1);

      // 1. Verify Ed25519 PoP signature & in-place key binding headers on WebSocket connect!
      expect(observedConnectHeaders).not.toBeNull();
      expect(observedConnectHeaders?.["x-backchat-identity-pubkey"]).toBe(
        encodeBase64Url(identity.publicKey),
      );
      expect(observedConnectHeaders?.["x-backchat-webhook-enc-pubkey"]).toBe(
        webhookEncPub.publicKeyBase64Url,
      );
      const popTs = String(observedConnectHeaders?.["x-backchat-pop-ts"] ?? "");
      const popNonce = String(observedConnectHeaders?.["x-backchat-pop-nonce"] ?? "");
      const popSig = String(observedConnectHeaders?.["x-backchat-pop-sig"] ?? "");
      const instanceId = String(observedConnectHeaders?.["x-backchat-instance-id"] ?? "");
      expect(instanceId).toBe("inst-mac-test-1");
      expect(popNonce.length).toBeGreaterThanOrEqual(8);

      const expectedPayload = new TextEncoder().encode(
        [
          NODE_POP_DOMAIN,
          "GET",
          "/api/v1/stream",
          slug,
          environmentId,
          popTs,
          popNonce,
          instanceId,
        ].join("\n"),
      );
      const wcPub = await crypto.subtle.importKey(
        "raw",
        identity.publicKey as Uint8Array<ArrayBuffer>,
        { name: "Ed25519" },
        false,
        ["verify"],
      );
      const sigOk = await crypto.subtle.verify(
        "Ed25519",
        wcPub,
        decodeBase64Url(popSig) as Uint8Array<ArrayBuffer>,
        expectedPayload as Uint8Array<ArrayBuffer>,
      );
      expect(sigOk).toBe(true);

      const hostSock = relaySockets[0]!;

      // 2. Seal an offline POST /api/hooks/task-99/tok with WebCrypto X25519+HKDF+AES-256-GCM
      const wcRecipPub = await crypto.subtle.importKey(
        "raw",
        webhookEncPub.publicKey as Uint8Array<ArrayBuffer>,
        { name: "X25519" },
        false,
        [],
      );
      const ephemeral = (await crypto.subtle.generateKey({ name: "X25519" }, true, [
        "deriveBits",
      ])) as unknown as NodeCrypto.webcrypto.CryptoKeyPair;
      const epkRaw = new Uint8Array(await crypto.subtle.exportKey("raw", ephemeral.publicKey));
      const sharedBits = await crypto.subtle.deriveBits(
        { name: "X25519", public: wcRecipPub },
        ephemeral.privateKey,
        256,
      );
      const hkdfKey = await crypto.subtle.importKey("raw", sharedBits, "HKDF", false, [
        "deriveKey",
      ]);
      const aesKey = await crypto.subtle.deriveKey(
        {
          name: "HKDF",
          hash: "SHA-256",
          salt: epkRaw as Uint8Array<ArrayBuffer>,
          info: new TextEncoder().encode(SEALED_WEBHOOK_HKDF_INFO),
        },
        hkdfKey,
        { name: "AES-GCM", length: 256 },
        false,
        ["encrypt"],
      );
      const iv = NodeCrypto.randomBytes(12);
      const hookPath = "/api/hooks/task-99/secret-tok";
      const hookBody = JSON.stringify({ event: "deploy_done", ok: true });
      const plaintext = new TextEncoder().encode(
        JSON.stringify({
          headers: [
            ["content-type", "application/json"],
            ["x-webhook-sig", "sha256=verified"],
          ],
          bodyB64Url: encodeBase64Url(new TextEncoder().encode(hookBody)),
        }),
      );
      const aad = new TextEncoder().encode(`${slug}\nPOST\n${hookPath}`);
      const ct = new Uint8Array(
        await crypto.subtle.encrypt(
          {
            name: "AES-GCM",
            iv: new Uint8Array(iv) as Uint8Array<ArrayBuffer>,
            additionalData: aad as Uint8Array<ArrayBuffer>,
          },
          aesKey,
          plaintext as Uint8Array<ArrayBuffer>,
        ),
      );
      const sealedEnvelopeJson = JSON.stringify({
        v: 1,
        epk: encodeBase64Url(epkRaw),
        iv: encodeBase64Url(new Uint8Array(iv)),
        ct: encodeBase64Url(ct),
      });

      sendServerText(
        hostSock,
        JSON.stringify({
          t: "http_req",
          id: 901,
          method: "POST",
          path: hookPath,
          headers: [
            [SEALED_WEBHOOK_HEADER, "1"],
            [SEALED_WEBHOOK_METHOD_HEADER, "POST"],
            ["content-type", "application/vnd.backchat.sealed-webhook+json"],
          ],
          hasBody: true,
        }),
      );
      sendServerBinary(
        hostSock,
        encodeBinaryFrame(FRAME_HTTP_REQ_BODY, 901, new TextEncoder().encode(sealedEnvelopeJson)),
      );
      sendServerText(hostSock, JSON.stringify({ t: "http_req_end", id: 901 }));

      await waitUntil(() => receivedControls.some((m) => m.t === "http_res_end" && m.id === 901));
      expect(receivedLocalRequests).toHaveLength(1);
      expect(receivedLocalRequests[0]).toEqual({
        method: "POST",
        url: hookPath,
        customHeader: "sha256=verified",
        body: hookBody,
      });

      // 3. Tampered sealed webhook ciphertext is rejected with 403 and NEVER forwarded locally!
      const tamperedEnvelope = JSON.stringify({
        v: 1,
        epk: encodeBase64Url(epkRaw),
        iv: encodeBase64Url(new Uint8Array(iv)),
        ct: encodeBase64Url(ct.map((b, i) => (i === 0 ? b ^ 0xff : b))),
      });
      sendServerText(
        hostSock,
        JSON.stringify({
          t: "http_req",
          id: 902,
          method: "POST",
          path: hookPath,
          headers: [
            [SEALED_WEBHOOK_HEADER, "1"],
            [SEALED_WEBHOOK_METHOD_HEADER, "POST"],
          ],
          hasBody: true,
        }),
      );
      sendServerBinary(
        hostSock,
        encodeBinaryFrame(FRAME_HTTP_REQ_BODY, 902, new TextEncoder().encode(tamperedEnvelope)),
      );
      sendServerText(hostSock, JSON.stringify({ t: "http_req_end", id: 902 }));

      await waitUntil(() => receivedControls.some((m) => m.t === "http_err" && m.id === 902));
      const decryptErr = receivedControls.find(
        (m): m is Extract<TunnelControlMessage, { readonly t: "http_err" }> =>
          m.t === "http_err" && m.id === 902,
      );
      expect(decryptErr?.status).toBe(403);
      expect(receivedLocalRequests).toHaveLength(1);

      // 4. Non-hook plaintext API is still blocked under strictE2eeOnly!
      sendServerText(
        hostSock,
        JSON.stringify({
          t: "http_req",
          id: 903,
          method: "GET",
          path: "/api/other",
          headers: [],
          hasBody: false,
        }),
      );
      await waitUntil(() => receivedControls.some((m) => m.t === "http_err" && m.id === 903));
      const strictErr = receivedControls.find(
        (m): m is Extract<TunnelControlMessage, { readonly t: "http_err" }> =>
          m.t === "http_err" && m.id === 903,
      );
      expect(strictErr?.status).toBe(403);

      // 5. Security alert and node_security control frames from relay are dispatched to callbacks!
      sendServerText(
        hostSock,
        JSON.stringify({
          t: "node_security",
          popBound: true,
          webhookSealed: true,
        }),
      );
      await waitUntil(() => securityStates.length === 1);
      expect(securityStates[0]).toEqual({ popBound: true, webhookSealed: true });

      sendServerText(
        hostSock,
        JSON.stringify({
          t: "security_alert",
          code: "takeover_blocked",
          message: "Blocked tunnel takeover attempt",
          at: 1700000000000,
        }),
      );
      await waitUntil(() => alerts.length === 1);
      expect(alerts[0]?.code).toBe("takeover_blocked");
      expect(client.getMetrics().lastSecurityAlert?.code).toBe("takeover_blocked");
    } finally {
      client.stop();
      for (const s of relaySockets) s.destroy();
      relayServer.closeAllConnections();
      localServer.closeAllConnections();
      await new Promise<void>((resolve) => relayServer.close(() => resolve()));
      await new Promise<void>((resolve) => localServer.close(() => resolve()));
    }
  });

  it("enforces strict E2EE on WebSocket upgrades while allowing /.well-known/t3/environment and clean /ws?e2ee=1", async () => {
    const waitUntil = (predicate: () => boolean, maxAttempts = 800): Promise<void> =>
      new Promise((resolve, reject) => {
        let attempts = 0;
        const check = () => {
          if (predicate()) {
            resolve();
            return;
          }
          attempts += 1;
          if (attempts >= maxAttempts) {
            reject(new Error("Timed out waiting for condition"));
            return;
          }
          setTimeout(check, 5);
        };
        check();
      });
    const sendServerText = (socket: NodeNet.Socket, text: string) => {
      socket.write(buildServerWsFrame(0x01, Buffer.from(text, "utf8")));
    };
    const receivedLocalWsPaths: Array<string> = [];
    const receivedLocalHttpPaths: Array<string> = [];

    const localServer = NodeHttp.createServer((req, res) => {
      receivedLocalHttpPaths.push(req.url ?? "");
      if (req.url === "/.well-known/t3/environment") {
        res.writeHead(200, { "content-type": "application/json" });
        res.end(JSON.stringify({ environmentId: "env-strict-ws", capabilities: { wsE2ee: true } }));
        return;
      }
      res.writeHead(200, { "content-type": "application/json" });
      res.end(JSON.stringify({ ok: true }));
    });
    localServer.on("upgrade", (req, socket) => {
      const netSocket = socket as NodeNet.Socket;
      receivedLocalWsPaths.push(req.url ?? "");
      acceptUpgrade(req, netSocket);
      attachServerWsParser(netSocket, (opcode, payload) => {
        if (opcode === 0x02) {
          netSocket.write(buildServerWsFrame(0x02, payload));
        } else if (opcode === 0x08) {
          netSocket.end(buildServerWsCloseFrame(1000));
        }
      });
    });
    await new Promise<void>((resolve) => localServer.listen(0, "127.0.0.1", () => resolve()));
    const localPort = (localServer.address() as NodeNet.AddressInfo).port;

    const relaySockets: Array<NodeNet.Socket> = [];
    const receivedControls: Array<TunnelControlMessage> = [];
    const receivedBinary: Array<DecodedBinaryFrame> = [];
    const relayServer = NodeHttp.createServer();
    relayServer.on("upgrade", (req, socket) => {
      const netSocket = socket as NodeNet.Socket;
      relaySockets.push(netSocket);
      acceptUpgrade(req, netSocket);
      attachServerWsParser(netSocket, (opcode, payload) => {
        if (opcode === 0x01) {
          const parsed = parseControlMessage(payload.toString("utf8"));
          if (parsed) receivedControls.push(parsed);
        } else if (opcode === 0x02) {
          const frame = decodeBinaryFrame(payload);
          if (frame) receivedBinary.push(frame);
        }
      });
    });
    await new Promise<void>((resolve) => relayServer.listen(0, "127.0.0.1", () => resolve()));
    const relayPort = (relayServer.address() as NodeNet.AddressInfo).port;

    const client = new BackchatTunnelClient({
      relayUrl: `http://127.0.0.1:${relayPort}`,
      slug: "strict-ws-node",
      publicUrl: "https://strict-ws-node.openma.ai",
      nodeToken: "secret-node-token",
      environmentId: "env-strict-ws",
      localPort,
      dualLane: false,
      strictE2eeOnly: true,
    });

    try {
      client.start();
      await waitUntil(() => client.isConnected() && relaySockets.length === 1);
      const hostSock = relaySockets[0]!;

      // 1. Allows /.well-known/t3/environment under strictE2eeOnly
      sendServerText(
        hostSock,
        JSON.stringify({
          t: "http_req",
          id: 1001,
          method: "GET",
          path: "/.well-known/t3/environment",
          headers: [],
          hasBody: false,
        }),
      );
      await waitUntil(() => receivedControls.some((m) => m.t === "http_res" && m.id === 1001));
      const envRes = receivedControls.find(
        (m): m is Extract<TunnelControlMessage, { readonly t: "http_res" }> =>
          m.t === "http_res" && m.id === 1001,
      );
      expect(envRes?.status).toBe(200);
      expect(receivedLocalHttpPaths).toContain("/.well-known/t3/environment");

      // 1b. Blocks browser SPA & asset paths under pure app-only strictE2eeOnly
      for (const [id, blockedPath] of [
        [1002, "/"],
        [1003, "/index.html"],
        [1004, "/assets/app.js"],
      ] as const) {
        sendServerText(
          hostSock,
          JSON.stringify({
            t: "http_req",
            id,
            method: "GET",
            path: blockedPath,
            headers: [],
            hasBody: false,
          }),
        );
        await waitUntil(() => receivedControls.some((m) => m.t === "http_err" && m.id === id));
        const err = receivedControls.find(
          (m): m is Extract<TunnelControlMessage, { readonly t: "http_err" }> =>
            m.t === "http_err" && m.id === id,
        );
        expect(err?.status).toBe(403);
        expect(err?.message).toContain("e2ee_required");
      }
      expect(receivedLocalHttpPaths).toEqual(["/.well-known/t3/environment"]);

      // 2. Blocks non-E2EE /ws upgrade
      sendServerText(
        hostSock,
        JSON.stringify({
          t: "ws_open",
          id: 2001,
          path: "/ws?orchestrationProtocol=2",
          headers: [],
        }),
      );
      await waitUntil(() => receivedControls.some((m) => m.t === "ws_reject" && m.id === 2001));
      const nonE2eeReject = receivedControls.find(
        (m): m is Extract<TunnelControlMessage, { readonly t: "ws_reject" }> =>
          m.t === "ws_reject" && m.id === 2001,
      );
      expect(nonE2eeReject?.status).toBe(403);
      expect(nonE2eeReject?.message).toContain("e2ee_required");

      // 3. Blocks /ws?e2ee=1&ticket=... and /ws?e2ee=1&wsTicket=... and /ws?e2ee=1&token=...
      for (const [id, badPath] of [
        [2002, "/ws?e2ee=1&ticket=plain-ticket"],
        [2003, "/ws?e2ee=1&wsTicket=plain-ws-ticket"],
        [2004, "/ws?e2ee=1&token=plain-token"],
        [2005, "/other?e2ee=1"],
      ] as const) {
        sendServerText(
          hostSock,
          JSON.stringify({
            t: "ws_open",
            id,
            path: badPath,
            headers: [],
          }),
        );
        await waitUntil(() => receivedControls.some((m) => m.t === "ws_reject" && m.id === id));
        const rej = receivedControls.find(
          (m): m is Extract<TunnelControlMessage, { readonly t: "ws_reject" }> =>
            m.t === "ws_reject" && m.id === id,
        );
        expect(rej?.status).toBe(403);
        expect(rej?.message).toContain("e2ee_required");
      }

      // 4. Blocks /ws?e2ee=1 carrying plaintext Authorization or DPoP header
      for (const [id, badHeader] of [
        [2006, ["authorization", "Bearer leaked-secret"] as const],
        [2007, ["Authorization", "DPoP leaked-dpop-token"] as const],
        [2008, ["dpop", "eyJ.leaked.proof"] as const],
      ] as const) {
        sendServerText(
          hostSock,
          JSON.stringify({
            t: "ws_open",
            id,
            path: "/ws?e2ee=1&orchestrationProtocol=2",
            headers: [badHeader],
          }),
        );
        await waitUntil(() => receivedControls.some((m) => m.t === "ws_reject" && m.id === id));
        const rej = receivedControls.find(
          (m): m is Extract<TunnelControlMessage, { readonly t: "ws_reject" }> =>
            m.t === "ws_reject" && m.id === id,
        );
        expect(rej?.status).toBe(403);
        expect(rej?.message).toContain("e2ee_required");
      }

      // None of the blocked upgrades ever reached the local server!
      expect(receivedLocalWsPaths).toHaveLength(0);

      // 5. Allows clean /ws?e2ee=1 upgrade (with no plaintext credential headers/params)
      sendServerText(
        hostSock,
        JSON.stringify({
          t: "ws_open",
          id: 2009,
          path: "/ws?e2ee=1&orchestrationProtocol=2&frameParts=1",
          headers: [["user-agent", "t3-mobile"]],
        }),
      );
      await waitUntil(() => receivedControls.some((m) => m.t === "ws_opened" && m.id === 2009));
      expect(receivedLocalWsPaths).toEqual(["/ws?e2ee=1&orchestrationProtocol=2&frameParts=1"]);

      // 6. Binary frames on /ws?e2ee=1 skip deflate compression even when compressible
      const compressiblePayload = new Uint8Array(1024).fill(0x41);
      hostSock.write(
        buildServerWsFrame(
          0x02,
          Buffer.from(encodeBinaryFrame(FRAME_WS_BIN, 2009, compressiblePayload)),
        ),
      );
      await waitUntil(() =>
        receivedBinary.some((f) => f.frameType === FRAME_WS_BIN && f.streamId === 2009),
      );
      const echoedBin = receivedBinary.find(
        (f) => f.frameType === FRAME_WS_BIN && f.streamId === 2009,
      );
      expect(echoedBin?.compressed).toBe(false);
      expect(echoedBin?.payload.byteLength).toBe(compressiblePayload.byteLength);
    } finally {
      client.stop();
      for (const s of relaySockets) s.destroy();
      relayServer.closeAllConnections();
      localServer.closeAllConnections();
      await new Promise<void>((resolve) => relayServer.close(() => resolve()));
      await new Promise<void>((resolve) => localServer.close(() => resolve()));
    }
  });
});
