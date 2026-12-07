import { describe, expect, it } from "vite-plus/test";
import {
  buildWorkerResponseHeaders,
  decodeBinaryFrame,
  encodeBinaryFrame,
  extractForwardedRequestHeaders,
  FRAME_HTTP_REQ_BODY,
  FRAME_HTTP_RES_BODY,
  FRAME_WS_BIN,
  parseTunnelSlugFromHost,
  sanitizeWebSocketCloseCode,
  timingSafeEqualStrings,
} from "./protocol.ts";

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
