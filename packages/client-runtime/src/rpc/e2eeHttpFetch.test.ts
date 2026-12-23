import {
  deriveHttpX25519KeyPair,
  E2eeVerificationError,
  encodeBase64Url,
  generateEd25519Identity,
  sealE2eeHttpResponse,
  unsealE2eeHttpRequest,
} from "@t3tools/shared/e2eeChannel";
import { afterEach, describe, expect, it } from "vite-plus/test";

import {
  clearVerifiedE2eeHttpPeers,
  decodeBase64Any,
  E2EE_HTTP_ENVELOPE_PATH,
  E2EE_HTTP_LANE_HEADER,
  LEGACY_E2EE_HTTP_ENVELOPE_PATH,
  registerVerifiedE2eeHttpPeer,
  wrapFetchWithE2eeHttp,
} from "./e2eeHttpFetch.ts";

const ENVIRONMENT_ID = "env-http-e2ee";

describe("wrapFetchWithE2eeHttp", () => {
  afterEach(() => {
    clearVerifiedE2eeHttpPeers();
  });

  it("seals remote HTTP requests into POST /api/e2ee/http (binary v2) and hides path, Authorization, and body from the outer wire", async () => {
    const serverIdentity = generateEd25519Identity();
    const serverHttpKeys = deriveHttpX25519KeyPair(serverIdentity.privateKey);
    registerVerifiedE2eeHttpPeer({
      httpBaseUrl: "https://remote.backchat.test/",
      environmentId: ENVIRONMENT_ID,
      verified: {
        fingerprint: serverIdentity.fingerprint,
        httpX25519Pub: serverHttpKeys.publicKey,
      },
    });

    const outerCalls: Array<{
      readonly url: string;
      readonly method: string;
      readonly headers: Headers;
      readonly bodyBytes: Uint8Array;
    }> = [];

    const mockFetch: typeof fetch = async (input, init) => {
      const url =
        typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      const method = (init?.method ?? "GET").toUpperCase();
      const headers = new Headers(init?.headers);
      const bodyBytes = new Uint8Array(await new Response(init?.body).arrayBuffer());
      outerCalls.push({ url, method, headers, bodyBytes });

      const unsealed = unsealE2eeHttpRequest({
        envelope: bodyBytes,
        serverHttpX25519Priv32: serverHttpKeys.privateKey,
        serverHttpX25519Pub32: serverHttpKeys.publicKey,
        environmentId: ENVIRONMENT_ID,
      });

      expect(unsealed.envelopeVersion).toBe(2);
      expect(unsealed.request.method).toBe("POST");
      expect(unsealed.request.path).toBe("/api/secret/action?foo=bar");
      const innerHeaders = new Headers(unsealed.request.headers as Array<[string, string]>);
      expect(innerHeaders.get("authorization")).toBe("Bearer super-secret-token");
      expect(innerHeaders.get("x-custom")).toBe("visible-inside-only");
      const rawReqBytes =
        unsealed.request.bodyBytes ?? decodeBase64Any(unsealed.request.bodyBase64!);
      const decodedReqBody = new TextDecoder().decode(rawReqBytes);
      expect(JSON.parse(decodedReqBody)).toEqual({ prompt: "classified" });

      const responseJson = JSON.stringify({ ok: true, answer: 42 });
      const sealedRes = sealE2eeHttpResponse({
        resKey: unsealed.resKey,
        resNonce: unsealed.resNonce,
        requestNonce: unsealed.requestNonce,
        response: {
          status: 200,
          headers: [
            ["content-type", "application/json"],
            ["x-inner-reply", "sealed"],
          ],
          // Verify standard base64 decoding interoperability as well
          bodyBase64: Buffer.from(responseJson, "utf8").toString("base64"),
        },
      });
      return new Response(sealedRes.slice().buffer, {
        status: 200,
        headers: { "content-type": "application/octet-stream" },
      });
    };

    const e2eeFetch = wrapFetchWithE2eeHttp(mockFetch);
    const response = await e2eeFetch("https://remote.backchat.test/api/secret/action?foo=bar", {
      method: "POST",
      headers: {
        authorization: "Bearer super-secret-token",
        "content-type": "application/json",
        "x-custom": "visible-inside-only",
      },
      body: JSON.stringify({ prompt: "classified" }),
    });

    expect(outerCalls).toHaveLength(1);
    const outer = outerCalls[0]!;
    expect(outer.url).toBe(`https://remote.backchat.test${E2EE_HTTP_ENVELOPE_PATH}`);
    expect(outer.method).toBe("POST");
    expect(outer.headers.get("content-type")).toBe("application/octet-stream");
    // No plaintext Authorization or custom headers leak to the outer Relay!
    expect(outer.headers.get("authorization")).toBeNull();
    expect(outer.headers.get("x-custom")).toBeNull();
    const wireText = new TextDecoder().decode(outer.bodyBytes);
    expect(wireText).not.toContain("super-secret-token");
    expect(wireText).not.toContain("classified");
    expect(wireText).not.toContain("/api/secret/action");

    expect(response.status).toBe(200);
    expect(response.headers.get("x-inner-reply")).toBe("sealed");
    expect(await response.json()).toEqual({ ok: true, answer: 42 });
  });

  it("unseals inner 4xx, 5xx, and 204 responses faithfully and passes through outer 503 relay errors", async () => {
    const serverIdentity = generateEd25519Identity();
    const serverHttpKeys = deriveHttpX25519KeyPair(serverIdentity.privateKey);
    const peer = {
      environmentId: ENVIRONMENT_ID,
      serverHttpX25519Pub32: serverHttpKeys.publicKey,
    };

    let mode: "401" | "500" | "204" | "outer-503" = "401";
    const mockFetch: typeof fetch = async (_input, init) => {
      if (mode === "outer-503") {
        return new Response(JSON.stringify({ error: "tunnel_offline" }), {
          status: 503,
          headers: { "content-type": "application/json" },
        });
      }
      const envelope = new Uint8Array(await new Response(init?.body).arrayBuffer());
      const unsealed = unsealE2eeHttpRequest({
        envelope,
        serverHttpX25519Priv32: serverHttpKeys.privateKey,
        serverHttpX25519Pub32: serverHttpKeys.publicKey,
        environmentId: ENVIRONMENT_ID,
      });
      const innerResponse =
        mode === "401"
          ? {
              status: 401,
              headers: [["content-type", "application/json"]] as const,
              bodyBase64: encodeBase64Url(
                new TextEncoder().encode(JSON.stringify({ error: "unauthorized" })),
              ),
            }
          : mode === "500"
            ? {
                status: 500,
                headers: [["content-type", "text/plain"]] as const,
                bodyBase64: encodeBase64Url(new TextEncoder().encode("internal boom")),
              }
            : {
                status: 204,
                headers: [] as const,
              };
      const sealedRes = sealE2eeHttpResponse({
        resKey: unsealed.resKey,
        resNonce: unsealed.resNonce,
        requestNonce: unsealed.requestNonce,
        response: innerResponse,
      });
      return new Response(sealedRes.slice().buffer, {
        status: 200,
        headers: { "content-type": "application/octet-stream" },
      });
    };

    const e2eeFetch = wrapFetchWithE2eeHttp(mockFetch, () => peer, { retryDelaysMs: [0, 0] });

    mode = "401";
    const r401 = await e2eeFetch("https://remote.backchat.test/api/protected");
    expect(r401.status).toBe(401);
    expect(await r401.json()).toEqual({ error: "unauthorized" });

    mode = "500";
    const r500 = await e2eeFetch("https://remote.backchat.test/api/crash");
    expect(r500.status).toBe(500);
    expect(await r500.text()).toBe("internal boom");

    mode = "204";
    const r204 = await e2eeFetch("https://remote.backchat.test/api/empty", { method: "DELETE" });
    expect(r204.status).toBe(204);
    expect(await r204.text()).toBe("");

    mode = "outer-503";
    const r503 = await e2eeFetch("https://remote.backchat.test/api/offline");
    expect(r503.status).toBe(503);
    expect(await r503.json()).toEqual({ error: "tunnel_offline" });
  });

  it("bypasses /.well-known/t3/environment, /api/tunnel/e2ee/*, and loopback origins", async () => {
    const serverIdentity = generateEd25519Identity();
    const serverHttpKeys = deriveHttpX25519KeyPair(serverIdentity.privateKey);
    const peer = {
      environmentId: ENVIRONMENT_ID,
      serverHttpX25519Pub32: serverHttpKeys.publicKey,
    };

    const passedUrls: Array<string> = [];
    const mockFetch: typeof fetch = async (input) => {
      const url =
        typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      passedUrls.push(url);
      return new Response("ok", { status: 200 });
    };

    const e2eeFetch = wrapFetchWithE2eeHttp(mockFetch, () => peer);
    await e2eeFetch("https://remote.backchat.test/.well-known/t3/environment");
    await e2eeFetch("https://remote.backchat.test/api/tunnel/e2ee/policy", { method: "POST" });
    await e2eeFetch("http://127.0.0.1:3773/api/status");
    await e2eeFetch("http://localhost:3773/api/status");
    await e2eeFetch("data:image/png;base64,AA==");
    await e2eeFetch("file:///tmp/local.svg");
    await e2eeFetch("content://media/external/images/1");

    expect(passedUrls).toEqual([
      "https://remote.backchat.test/.well-known/t3/environment",
      "https://remote.backchat.test/api/tunnel/e2ee/policy",
      "http://127.0.0.1:3773/api/status",
      "http://localhost:3773/api/status",
      "data:image/png;base64,AA==",
      "file:///tmp/local.svg",
      "content://media/external/images/1",
    ]);

    // Unregistered external origins pass through unchanged with the default resolver
    const passthroughFetch = wrapFetchWithE2eeHttp(mockFetch);
    await passthroughFetch("https://api.github.com/repos/t3tools/t3code/releases");
    expect(passedUrls.at(-1)).toBe("https://api.github.com/repos/t3tools/t3code/releases");
  });

  it("fails closed when the sealed response ciphertext is tampered", async () => {
    const serverIdentity = generateEd25519Identity();
    const serverHttpKeys = deriveHttpX25519KeyPair(serverIdentity.privateKey);
    const peer = {
      environmentId: ENVIRONMENT_ID,
      serverHttpX25519Pub32: serverHttpKeys.publicKey,
    };

    const mockFetch: typeof fetch = async (_input, init) => {
      const envelope = new Uint8Array(await new Response(init?.body).arrayBuffer());
      const unsealed = unsealE2eeHttpRequest({
        envelope,
        serverHttpX25519Priv32: serverHttpKeys.privateKey,
        serverHttpX25519Pub32: serverHttpKeys.publicKey,
        environmentId: ENVIRONMENT_ID,
      });
      const sealedRes = sealE2eeHttpResponse({
        resKey: unsealed.resKey,
        resNonce: unsealed.resNonce,
        requestNonce: unsealed.requestNonce,
        response: {
          status: 200,
          headers: [],
          bodyBase64: encodeBase64Url(new Uint8Array([1, 2, 3])),
        },
      });
      sealedRes[sealedRes.byteLength - 1] = sealedRes[sealedRes.byteLength - 1]! ^ 0xff;
      return new Response(sealedRes.slice().buffer, {
        status: 200,
        headers: { "content-type": "application/octet-stream" },
      });
    };

    const e2eeFetch = wrapFetchWithE2eeHttp(mockFetch, () => peer);
    await expect(e2eeFetch("https://remote.backchat.test/api/test")).rejects.toThrow(
      E2eeVerificationError,
    );
  });

  it("retries idempotent GET requests on transient 503 with fresh nonces, routes assets to bulk lane, and does not retry POST", async () => {
    const serverIdentity = generateEd25519Identity();
    const serverHttpKeys = deriveHttpX25519KeyPair(serverIdentity.privateKey);
    const peer = {
      environmentId: ENVIRONMENT_ID,
      serverHttpX25519Pub32: serverHttpKeys.publicKey,
    };

    const seenNonces: Array<string> = [];
    const seenLanes: Array<string | null> = [];
    let getAttempts = 0;
    let postAttempts = 0;

    const mockFetch: typeof fetch = async (_input, init) => {
      const headers = new Headers(init?.headers);
      const envelope = new Uint8Array(await new Response(init?.body).arrayBuffer());
      const unsealed = unsealE2eeHttpRequest({
        envelope,
        serverHttpX25519Priv32: serverHttpKeys.privateKey,
        serverHttpX25519Pub32: serverHttpKeys.publicKey,
        environmentId: ENVIRONMENT_ID,
      });
      seenNonces.push(unsealed.requestNonceId);
      seenLanes.push(headers.get(E2EE_HTTP_LANE_HEADER));

      if (unsealed.request.method === "POST") {
        postAttempts += 1;
        return new Response(JSON.stringify({ error: "tunnel_offline" }), { status: 503 });
      }

      getAttempts += 1;
      if (getAttempts === 1) {
        return new Response(JSON.stringify({ error: "tunnel_disconnected" }), { status: 503 });
      }
      const sealedRes = sealE2eeHttpResponse({
        resKey: unsealed.resKey,
        resNonce: unsealed.resNonce,
        requestNonce: unsealed.requestNonce,
        version: 2,
        response: {
          status: 200,
          headers: [["content-type", "image/png"]],
          bodyBytes: new Uint8Array([137, 80, 78, 71]),
        },
      });
      return new Response(sealedRes.slice().buffer, {
        status: 200,
        headers: { "content-type": "application/octet-stream" },
      });
    };

    const e2eeFetch = wrapFetchWithE2eeHttp(mockFetch, () => peer, { retryDelaysMs: [0, 0] });

    // GET /api/assets/... retries once on 503 with a brand-new nonce and sets bulk lane header.
    const assetRes = await e2eeFetch("https://remote.backchat.test/api/assets/att-1?ticket=t");
    expect(assetRes.status).toBe(200);
    expect(new Uint8Array(await assetRes.arrayBuffer())).toEqual(new Uint8Array([137, 80, 78, 71]));
    expect(getAttempts).toBe(2);
    expect(seenNonces[0]).not.toBe(seenNonces[1]);
    expect(seenLanes).toEqual(["bulk", "bulk"]);

    // Non-idempotent POST must NOT auto-retry on 503.
    const postRes = await e2eeFetch("https://remote.backchat.test/api/mutate", {
      method: "POST",
      body: "{}",
    });
    expect(postRes.status).toBe(503);
    expect(postAttempts).toBe(1);
    expect(seenLanes.at(-1)).toBeNull();
  });

  it("transparently downgrades to legacy /api/tunnel/e2ee/http and v1 envelope for older servers", async () => {
    const serverIdentity = generateEd25519Identity();
    const serverHttpKeys = deriveHttpX25519KeyPair(serverIdentity.privateKey);
    const peer = {
      environmentId: ENVIRONMENT_ID,
      serverHttpX25519Pub32: serverHttpKeys.publicKey,
    };

    const seenUrls: Array<string> = [];
    const seenVersions: Array<number> = [];
    const mockFetch: typeof fetch = async (input, init) => {
      const url =
        typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      seenUrls.push(url);
      if (url.endsWith(E2EE_HTTP_ENVELOPE_PATH)) {
        return new Response("Not Found", { status: 404 });
      }
      const envelope = new Uint8Array(await new Response(init?.body).arrayBuffer());
      seenVersions.push(envelope[0]!);
      const unsealed = unsealE2eeHttpRequest({
        envelope,
        serverHttpX25519Priv32: serverHttpKeys.privateKey,
        serverHttpX25519Pub32: serverHttpKeys.publicKey,
        environmentId: ENVIRONMENT_ID,
      });
      const sealedRes = sealE2eeHttpResponse({
        resKey: unsealed.resKey,
        resNonce: unsealed.resNonce,
        requestNonce: unsealed.requestNonce,
        version: 1,
        response: {
          status: 200,
          headers: [["content-type", "application/json"]],
          bodyBase64: encodeBase64Url(new TextEncoder().encode('{"legacy":true}')),
        },
      });
      return new Response(sealedRes.slice().buffer, {
        status: 200,
        headers: { "content-type": "application/octet-stream" },
      });
    };

    const e2eeFetch = wrapFetchWithE2eeHttp(mockFetch, () => peer, { retryDelaysMs: [0] });
    const first = await e2eeFetch("https://legacy.backchat.test/api/status");
    expect(first.status).toBe(200);
    expect(await first.json()).toEqual({ legacy: true });

    // Second request uses cached legacy path + v1 directly without hitting /api/e2ee/http again.
    const second = await e2eeFetch("https://legacy.backchat.test/api/status");
    expect(second.status).toBe(200);
    expect(seenUrls).toEqual([
      `https://legacy.backchat.test${E2EE_HTTP_ENVELOPE_PATH}`,
      `https://legacy.backchat.test${LEGACY_E2EE_HTTP_ENVELOPE_PATH}`,
      `https://legacy.backchat.test${LEGACY_E2EE_HTTP_ENVELOPE_PATH}`,
    ]);
    expect(seenVersions).toEqual([1, 1]);
  });
});
