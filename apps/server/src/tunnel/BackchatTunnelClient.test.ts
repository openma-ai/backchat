// @effect-diagnostics nodeBuiltinImport:off - Uses raw Node HTTP/TCP servers to test tunnel framing end to end.
import * as NodeCrypto from "node:crypto";
import * as NodeHttp from "node:http";
import type * as NodeNet from "node:net";
import { describe, expect, it } from "vite-plus/test";

import { BackchatTunnelClient } from "./BackchatTunnelClient.ts";
import {
  decodeBinaryFrame,
  encodeBinaryFrame,
  FRAME_HTTP_REQ_BODY,
  FRAME_HTTP_RES_BODY,
  FRAME_WS_BIN,
  parseControlMessage,
  type TunnelControlMessage,
} from "./BackchatTunnelProtocol.ts";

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
    const relaySockets = new Set<NodeNet.Socket>();
    let relaySocket: NodeNet.Socket | undefined;
    const receivedControls: Array<TunnelControlMessage> = [];
    const receivedBinary: Array<{ frameType: number; streamId: number; payload: Uint8Array }> = [];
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
    });

    try {
      client.start();
      await relayConnectedPromise;

      expect(relayAuthHeader).toBe("Bearer bcn_test_secret_token");
      expect(relaySlugHeader).toBe("abcdef1234567890abcd");
      expect(relayEnvHeader).toBe("env-test-123");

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
          .map((f) => Buffer.from(f.payload)),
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
        receivedControls.some((m) => m.t === "ws_txt" && m.id === 10 && m.data === "echo:ping-rpc"),
      );

      sendToAgentBin(FRAME_WS_BIN, 10, new Uint8Array([1, 2, 3, 4]));
      await waitUntil(() =>
        receivedBinary.some(
          (f) =>
            f.frameType === FRAME_WS_BIN &&
            f.streamId === 10 &&
            Array.from(f.payload).join(",") === "4,3,2,1",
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
});
