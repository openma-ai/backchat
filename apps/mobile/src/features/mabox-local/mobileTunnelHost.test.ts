import {
  AuthAccessTokenResult,
  AuthAccessTokenType,
  AuthEnvironmentBootstrapTokenType,
  AuthSessionState,
  AuthTokenExchangeGrantType,
  AuthWebSocketTicketResult,
  ExecutionEnvironmentDescriptor,
} from "@t3tools/contracts";
import * as Schema from "effect/Schema";
import { describe, expect, it } from "vite-plus/test";

import type { MobileBackgroundKeepAliveAdapter } from "../../native/maboxBackgroundKeepAlive";
import { MobileLocalRuntimeController } from "./mobileLocalRuntimeController";
import {
  decodeTunnelBinaryFrame,
  encodeTunnelBinaryFrame,
  formatPairCodeDisplay,
  MobileTunnelHost,
  type MobileWebSocketLike,
} from "./mobileTunnelHost";

const enc = new TextEncoder();
const dec = new TextDecoder();

const decodeDescriptor = Schema.decodeUnknownSync(
  Schema.toCodecJson(ExecutionEnvironmentDescriptor),
);
const decodeAccessToken = Schema.decodeUnknownSync(Schema.toCodecJson(AuthAccessTokenResult));
const decodeSessionState = Schema.decodeUnknownSync(Schema.toCodecJson(AuthSessionState));
const decodeWsTicket = Schema.decodeUnknownSync(Schema.toCodecJson(AuthWebSocketTicketResult));

function createFakeKeepAliveAdapter(): MobileBackgroundKeepAliveAdapter {
  return {
    async acquire(input) {
      return { acquired: false, taskId: input.taskId, mode: "none", platform: "unavailable" };
    },
    updateProgress() {
      return false;
    },
    async release() {
      return false;
    },
    async releaseAll() {},
    getStatus() {
      return {
        active: false,
        taskId: null,
        mode: "none",
        supportedMode: "none",
        platform: "unavailable",
      };
    },
    subscribeExpiring() {
      return () => {};
    },
  };
}

function createControllerWithFakeBridge(): MobileLocalRuntimeController {
  const controller = new MobileLocalRuntimeController({
    keepAlive: createFakeKeepAliveAdapter(),
    initialNetworkOnline: true,
  });
  const files = new Map<string, string>([["/README.md", "# On-Device iPhone Sandbox\n"]]);
  controller.attachBridge(
    {
      capabilities: {
        wasmSupported: true,
        jspiSupported: true,
        opfsSupported: true,
        dormantWasmLoaded: true,
        unkernelLoaded: false,
        userAgent: "TestiOS",
      },
      async rpc<T>(_sandboxId: string, method: string, params?: Record<string, unknown>) {
        if (method === "sandbox/list") {
          return {
            tier: "mobile-dormant-wasm",
            durationMs: 1,
            result: {
              sandboxes: [
                {
                  id: "sb-main",
                  name: "mobile-workspace",
                  parentId: null,
                  fenceToken: 1,
                  opfsBytes: 512,
                  modifiedCount: files.size,
                },
              ],
            } as T,
          };
        }
        if (method === "fs/read") {
          return {
            tier: "mobile-dormant-wasm",
            durationMs: 1,
            result: { text: files.get(String(params?.path)) ?? "" } as T,
          };
        }
        if (method === "fs/write") {
          files.set(String(params?.path), String(params?.text ?? ""));
          return { tier: "mobile-dormant-wasm", durationMs: 1, result: { ok: true } as T };
        }
        return { tier: "mobile-dormant-wasm", durationMs: 1, result: {} as T };
      },
      async exportHandoffEnvelope() {
        throw new Error("not used");
      },
      async reconcileDiscardStale() {
        throw new Error("not used");
      },
    },
    {
      wasmSupported: true,
      jspiSupported: true,
      opfsSupported: true,
      dormantWasmLoaded: true,
      unkernelLoaded: false,
      userAgent: "TestiOS",
    },
  );
  return controller;
}

describe("MobileTunnelHost (Phone/iPad QR & Pair Code)", () => {
  it("registers with Backchat Tunnel, serves contract-valid descriptor/auth/RPC, and enforces one-time pair codes", async () => {
    const controller = createControllerWithFakeBridge();
    const sentFrames: Array<string | Uint8Array> = [];
    const handlers: {
      open?: () => void;
      message?: (event: { readonly data: unknown }) => void;
    } = {};

    const fakeWs: MobileWebSocketLike = {
      readyState: 1,
      binaryType: "arraybuffer",
      send(data) {
        sentFrames.push(data instanceof ArrayBuffer ? new Uint8Array(data) : data);
      },
      close() {},
      addEventListener(type: string, listener: (...args: never[]) => void) {
        if (type === "open") handlers.open = listener as unknown as () => void;
        if (type === "message") {
          handlers.message = listener as unknown as (ev: { readonly data: unknown }) => void;
        }
      },
    };

    const host = new MobileTunnelHost({
      controller,
      environmentId: "mobile-iphone-test",
      label: "Botty iPhone (Mabox)",
      fetchImpl: async () =>
        new Response(
          JSON.stringify({
            slug: "iphone-demo",
            publicUrl: "https://bc-iphone-demo.openma.ai",
            nodeToken: "node-secret-tok",
            environmentId: "mobile-iphone-test",
          }),
          { status: 200, headers: { "content-type": "application/json" } },
        ),
      webSocketFactory: () => fakeWs,
    });

    await host.start();
    handlers.open?.();

    const snap = host.getSnapshot();
    expect(snap.status).toBe("connected");
    expect(snap.publicUrl).toBe("https://bc-iphone-demo.openma.ai");
    expect(snap.pairCode).toBeTruthy();
    expect(snap.pairUrl).toBe(`https://bc-iphone-demo.openma.ai/pair#token=${snap.pairCode}`);
    expect(formatPairCodeDisplay(snap.pairCode!)).toMatch(/^[A-Z0-9]{4}-[A-Z0-9]{4}-[A-Z0-9]{4}$/);

    // 1. /.well-known/t3/environment decodes cleanly against @t3tools/contracts
    const descRes = await host.handleTunneledHttpRequest({
      method: "GET",
      path: "/.well-known/t3/environment",
      headers: [],
      bodyBytes: new Uint8Array(0),
    });
    expect(descRes.status).toBe(200);
    const descriptor = decodeDescriptor(JSON.parse(dec.decode(descRes.bodyBytes)));
    expect(descriptor.environmentId).toBe("mobile-iphone-test");

    // 2. Wrong pair code fails closed (401)
    const wrongForm = new URLSearchParams({
      grant_type: AuthTokenExchangeGrantType,
      subject_token: "WRONGCODE123",
      subject_token_type: AuthEnvironmentBootstrapTokenType,
      requested_token_type: AuthAccessTokenType,
    });
    const wrongRes = await host.handleTunneledHttpRequest({
      method: "POST",
      path: "/oauth/token",
      headers: [["content-type", "application/x-www-form-urlencoded"]],
      bodyBytes: enc.encode(wrongForm.toString()),
    });
    expect(wrongRes.status).toBe(401);

    // 3. Valid pair code exchanges for Bearer token & validates against AuthAccessTokenResult
    const okForm = new URLSearchParams({
      grant_type: AuthTokenExchangeGrantType,
      subject_token: formatPairCodeDisplay(snap.pairCode!),
      subject_token_type: AuthEnvironmentBootstrapTokenType,
      requested_token_type: AuthAccessTokenType,
      client_label: "Friend iPad",
    });
    const tokenRes = await host.handleTunneledHttpRequest({
      method: "POST",
      path: "/oauth/token",
      headers: [["content-type", "application/x-www-form-urlencoded"]],
      bodyBytes: enc.encode(okForm.toString()),
    });
    expect(tokenRes.status).toBe(200);
    const tokenPayload = decodeAccessToken(JSON.parse(dec.decode(tokenRes.bodyBytes)));

    // 4. Replaying the consumed one-time pair code fails closed (401)
    const replayRes = await host.handleTunneledHttpRequest({
      method: "POST",
      path: "/oauth/token",
      headers: [["content-type", "application/x-www-form-urlencoded"]],
      bodyBytes: enc.encode(okForm.toString()),
    });
    expect(replayRes.status).toBe(401);

    // 5. /api/auth/session + /api/auth/websocket-ticket decode cleanly against contracts
    const sessionRes = await host.handleTunneledHttpRequest({
      method: "GET",
      path: "/api/auth/session",
      headers: [["authorization", `Bearer ${tokenPayload.access_token}`]],
      bodyBytes: new Uint8Array(0),
    });
    const sessionState = decodeSessionState(JSON.parse(dec.decode(sessionRes.bodyBytes)));
    expect(sessionState.authenticated).toBe(true);

    const ticketRes = await host.handleTunneledHttpRequest({
      method: "POST",
      path: "/api/auth/websocket-ticket/rpc",
      headers: [["authorization", `Bearer ${tokenPayload.access_token}`]],
      bodyBytes: new Uint8Array(0),
    });
    const ticketPayload = decodeWsTicket(JSON.parse(dec.decode(ticketRes.bodyBytes)));
    expect(ticketPayload.expiresAt).toBeTruthy();

    // 6. Authenticated remote peer reads & writes directly to this phone's Mabox sandbox
    const unauthRpc = await host.handleTunneledHttpRequest({
      method: "POST",
      path: "/v1/mabox/rpc",
      headers: [],
      bodyBytes: enc.encode(JSON.stringify({ sandboxId: "sb-main", method: "sandbox/list" })),
    });
    expect(unauthRpc.status).toBe(401);

    const rpcRes = await host.handleTunneledHttpRequest({
      method: "POST",
      path: "/v1/mabox/rpc",
      headers: [["authorization", `Bearer ${tokenPayload.access_token}`]],
      bodyBytes: enc.encode(
        JSON.stringify({ sandboxId: "sb-main", method: "fs/read", params: { path: "/README.md" } }),
      ),
    });
    expect(rpcRes.status).toBe(200);
    expect(dec.decode(rpcRes.bodyBytes)).toContain("On-Device iPhone Sandbox");

    // 7. Binary tunnel frame round-trip + ping/pong over relay WebSocket
    handlers.message?.({ data: JSON.stringify({ t: "ping", ts: 1234 }) });
    expect(sentFrames).toContain(JSON.stringify({ t: "pong", ts: 1234 }));

    const encoded = encodeTunnelBinaryFrame(0x02, 42, enc.encode("hello"));
    const decoded = decodeTunnelBinaryFrame(encoded);
    expect(decoded?.frameType).toBe(0x02);
    expect(decoded?.streamId).toBe(42);
    expect(dec.decode(decoded!.payload)).toBe("hello");

    host.stop();
  });
});
