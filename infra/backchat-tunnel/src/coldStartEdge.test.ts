import { describe, expect, it } from "vite-plus/test";

import { TunnelNodeDO } from "./nodeDo.ts";
import worker, { isBlockedScannerPath } from "./worker.ts";

describe("Worker edge scanner shield", () => {
  it("blocks common vulnerability scanner probe paths before waking Durable Objects", () => {
    expect(isBlockedScannerPath("/.env")).toBe(true);
    expect(isBlockedScannerPath("/kyc/.env")).toBe(true);
    expect(isBlockedScannerPath("/docker/.env.local")).toBe(true);
    expect(isBlockedScannerPath("/.git/config")).toBe(true);
    expect(isBlockedScannerPath("/app/.git/HEAD")).toBe(true);
    expect(isBlockedScannerPath("/.vscode/settings.json")).toBe(true);
    expect(isBlockedScannerPath("/@fs/proc/self/environ")).toBe(true);
    expect(isBlockedScannerPath("/wp-config.php~")).toBe(true);
    expect(isBlockedScannerPath("/firebase-key.json")).toBe(true);
    expect(isBlockedScannerPath("/adminer.php")).toBe(true);
    expect(isBlockedScannerPath("/wp-login.php")).toBe(true);
    expect(isBlockedScannerPath("/wp-admin/install.php")).toBe(true);
    expect(isBlockedScannerPath("/phpmyadmin/index.php")).toBe(true);

    // Valid Backchat routes must never be blocked.
    expect(isBlockedScannerPath("/")).toBe(false);
    expect(isBlockedScannerPath("/ws")).toBe(false);
    expect(isBlockedScannerPath("/.well-known/t3/environment")).toBe(false);
    expect(isBlockedScannerPath("/api/coordinator/pulse")).toBe(false);
    expect(isBlockedScannerPath("/assets/main-abcd1234.js")).toBe(false);
  });

  it("drops /cdn-cgi/* beacons at the Worker edge without touching RegistryDO or NodeDO", async () => {
    let doCalls = 0;
    const fakeEnv = {
      TUNNEL_REGISTRY: {
        idFromName: () => ({ toString: () => "registry" }),
        get: () => ({
          fetch: async () => {
            doCalls += 1;
            return new Response("{}", { status: 200 });
          },
        }),
      },
      TUNNEL_NODE: {
        idFromName: () => ({ toString: () => "node" }),
        get: () => ({
          fetch: async () => {
            doCalls += 1;
            return new Response("{}", { status: 200 });
          },
        }),
      },
      TUNNEL_DOMAIN: "openma.ai",
      TUNNEL_SUBDOMAIN_PREFIX: "bc-",
    } as never;

    const rumPreflight = await worker.fetch(
      new Request("https://bc-abcdef1234567890abcd.openma.ai/cdn-cgi/rum", {
        method: "OPTIONS",
        headers: { host: "bc-abcdef1234567890abcd.openma.ai" },
      }),
      fakeEnv,
    );
    expect(rumPreflight.status).toBe(204);

    const cdnGet = await worker.fetch(
      new Request("https://bc-abcdef1234567890abcd.openma.ai/cdn-cgi/trace", {
        method: "GET",
        headers: { host: "bc-abcdef1234567890abcd.openma.ai" },
      }),
      fakeEnv,
    );
    expect(cdnGet.status).toBe(404);
    expect(doCalls).toBe(0);
  });

  it("serves neutral /api/v1/config with the same edge-cached policy payload as /api/tunnel/policy", async () => {
    let registryCalls = 0;
    const fakeEnv = {
      TUNNEL_REGISTRY: {
        idFromName: () => ({ toString: () => "registry" }),
        get: () => ({
          fetch: async () => {
            registryCalls += 1;
            return new Response(JSON.stringify({ openBeta: true, inviteRequired: false }), {
              status: 200,
              headers: { "content-type": "application/json" },
            });
          },
        }),
      },
      TUNNEL_NODE: {
        idFromName: () => ({ toString: () => "node" }),
        get: () => ({ fetch: async () => new Response("ok") }),
      },
      TUNNEL_DOMAIN: "openma.ai",
      TUNNEL_SUBDOMAIN_PREFIX: "bc-",
    } as never;

    const first = await worker.fetch(
      new Request("https://relay.backchat.openma.ai/api/v1/config", { method: "GET" }),
      fakeEnv,
    );
    expect(first.status).toBe(200);
    expect(await first.json()).toEqual({
      openBeta: true,
      inviteRequired: false,
      tunnelDomain: "openma.ai",
      subdomainPrefix: "bc-",
    });

    const second = await worker.fetch(
      new Request("https://relay.backchat.openma.ai/api/tunnel/policy", { method: "GET" }),
      fakeEnv,
    );
    expect(second.status).toBe(200);
    expect(registryCalls).toBe(1);
  });
});

describe("NodeDO zero-SQLite in-memory warm bootstrap cache", () => {
  it("stores encrypted warm bootstrap in RAM, serves authenticated reads in 1 hop, and clears on revoke", async () => {
    const node = new TunnelNodeDO();

    // Fail-closed: reject unencrypted warm bootstrap blobs.
    const unencryptedRes = await node.fetch(
      new Request("https://node.internal/__tunnel/warm-bootstrap", {
        method: "PUT",
        headers: { "content-type": "application/octet-stream" },
        body: new Uint8Array([1, 2, 3]),
      }),
    );
    expect(unencryptedRes.status).toBe(400);

    // Accept encrypted ciphertext blob with sequence metadata.
    const ciphertext = new Uint8Array([10, 20, 30, 40]);
    const putRes = await node.fetch(
      new Request("https://node.internal/__tunnel/warm-bootstrap", {
        method: "PUT",
        headers: {
          "content-type": "application/octet-stream",
          "x-backchat-warm-encrypted": "1",
          "x-backchat-warm-seq": "42",
        },
        body: ciphertext,
      }),
    );
    expect(putRes.status).toBe(200);

    // Unauthenticated client read is rejected fail-closed.
    const unauthRead = await node.fetch(
      new Request("https://node.internal/__backchat/warm-bootstrap", { method: "GET" }),
    );
    expect(unauthRead.status).toBe(401);

    // Authenticated client read returns ciphertext directly from NodeDO RAM without a host tunnel.
    const authRead = await node.fetch(
      new Request("https://node.internal/__backchat/warm-bootstrap", {
        method: "GET",
        headers: { authorization: "Bearer test-session" },
      }),
    );
    expect(authRead.status).toBe(200);
    expect(authRead.headers.get("x-backchat-warm-seq")).toBe("42");
    expect(authRead.headers.get("x-backchat-warm-encrypted")).toBe("1");
    expect(new Uint8Array(await authRead.arrayBuffer())).toEqual(ciphertext);

    // Revoking node clears RAM warm cache immediately.
    const revokeRes = await node.fetch(
      new Request("https://node.internal/__tunnel/revoke", { method: "POST" }),
    );
    expect(revokeRes.status).toBe(200);

    const afterRevoke = await node.fetch(
      new Request("https://node.internal/__backchat/warm-bootstrap", {
        method: "GET",
        headers: { authorization: "Bearer test-session" },
      }),
    );
    expect(afterRevoke.status).toBe(204);
  });

  it("forwards ws_reject response headers and persists ping-reported rttMs across hibernation", async () => {
    const sentToHost: Array<string> = [];
    let attachment: unknown = null;
    const hostWs = {
      readyState: 1,
      send: (msg: string | ArrayBuffer) => {
        if (typeof msg === "string") sentToHost.push(msg);
      },
      close: () => {},
      serializeAttachment: (value: unknown) => {
        attachment = value;
      },
      deserializeAttachment: () => attachment,
    } as unknown as WebSocket;

    const fakeCtx = {
      getWebSockets: (tag?: string) => (tag === "host" ? [hostWs] : []),
      acceptWebSocket: () => {},
      waitUntil: () => {},
    } as unknown as DurableObjectState;

    const node = new TunnelNodeDO(fakeCtx);
    (
      node as unknown as {
        hostSockets: Map<string, WebSocket>;
        hostConnectedAtByLane: Map<string, number>;
        hostCapsByLane: Map<string, Set<string>>;
      }
    ).hostSockets.set("interactive", hostWs);
    (
      node as unknown as {
        hostConnectedAtByLane: Map<string, number>;
      }
    ).hostConnectedAtByLane.set("interactive", 1_700_000_000_000);
    (
      node as unknown as {
        hostCapsByLane: Map<string, Set<string>>;
      }
    ).hostCapsByLane.set("interactive", new Set(["deflate-raw"]));

    // Host reports rttMs on timestamped ping -> DO updates rttMs and persists it into attachment.
    (
      node as unknown as {
        onHostMessage: (source: WebSocket, lane: "interactive", raw: string) => void;
      }
    ).onHostMessage(hostWs, "interactive", JSON.stringify({ t: "ping", ts: 12345, rttMs: 47.4 }));

    const statusBefore = (await (
      await node.fetch(new Request("https://node.internal/__tunnel/status"))
    ).json()) as { rttMs: number | null };
    expect(statusBefore.rttMs).toBe(47);
    expect(sentToHost).toContain(JSON.stringify({ t: "pong", ts: 12345 }));

    // Fresh DO instance waking from hibernation restores rttMs from host WebSocket attachment.
    const wokenNode = new TunnelNodeDO(fakeCtx);
    const statusAfter = (await (
      await wokenNode.fetch(new Request("https://node.internal/__tunnel/status"))
    ).json()) as { rttMs: number | null; online: boolean };
    expect(statusAfter.online).toBe(true);
    expect(statusAfter.rttMs).toBe(47);

    // ws_reject preserves status, custom headers (x-t3-tunnel-port-refused), and body.
    const upgradePromise = node.fetch(
      new Request("https://bc-abcdef1234567890abcd.openma.ai/api/preview/tunnel?port=54321", {
        method: "GET",
        headers: {
          upgrade: "websocket",
          host: "bc-abcdef1234567890abcd.openma.ai",
          "x-backchat-public-host": "bc-abcdef1234567890abcd.openma.ai",
        },
      }),
    );

    const openMsg = sentToHost
      .map((s) => JSON.parse(s) as { t: string; id?: number })
      .find((m) => m.t === "ws_open");
    expect(openMsg?.id).toBeTypeOf("number");

    (
      node as unknown as {
        onHostMessage: (source: WebSocket, lane: "interactive", raw: string) => void;
      }
    ).onHostMessage(
      hostWs,
      "interactive",
      JSON.stringify({
        t: "ws_reject",
        id: openMsg!.id,
        status: 404,
        message: "Nothing accepted a connection on loopback port 54321.",
        headers: [["x-t3-tunnel-port-refused", "1"]],
      }),
    );

    const rejected = await upgradePromise;
    expect(rejected.status).toBe(404);
    expect(rejected.headers.get("x-t3-tunnel-port-refused")).toBe("1");
    expect(await rejected.text()).toBe("Nothing accepted a connection on loopback port 54321.");
  });

  it("warm-caches /.well-known/t3/environment in NodeDO RAM while online and invalidates on revoke", async () => {
    const waitUntilPromises: Array<Promise<unknown>> = [];
    let hostHttpReqCount = 0;
    const descriptorJson = JSON.stringify({
      environmentId: "env-1",
      label: "Mac Mini",
      serverVersion: "0.1.23",
    });

    let nodeRef: TunnelNodeDO | null = null;
    const hostWs = {
      readyState: 1,
      send: (msg: string | ArrayBuffer) => {
        if (typeof msg !== "string" || !nodeRef) return;
        const parsed = JSON.parse(msg) as { t: string; id?: number; path?: string };
        if (parsed.t === "http_req" && typeof parsed.id === "number") {
          hostHttpReqCount += 1;
          const id = parsed.id;
          const internal = nodeRef as unknown as {
            onHostMessage: (
              source: WebSocket,
              lane: "interactive",
              raw: string | ArrayBuffer,
            ) => void;
          };
          internal.onHostMessage(
            hostWs,
            "interactive",
            JSON.stringify({
              t: "http_res",
              id,
              status: 200,
              headers: [
                ["content-type", "application/json"],
                ["access-control-allow-origin", "*"],
              ],
              hasBody: true,
            }),
          );
          const payload = new TextEncoder().encode(descriptorJson);
          const frame = new Uint8Array(5 + payload.byteLength);
          frame[0] = 0x02; // FRAME_HTTP_RES_BODY
          new DataView(frame.buffer).setUint32(1, id, false);
          frame.set(payload, 5);
          internal.onHostMessage(hostWs, "interactive", frame.buffer);
          internal.onHostMessage(hostWs, "interactive", JSON.stringify({ t: "http_res_end", id }));
        }
      },
      close: () => {
        (hostWs as { readyState: number }).readyState = 3;
      },
    } as unknown as WebSocket;

    const fakeCtx = {
      getWebSockets: (tag?: string) => (tag === "host" && hostWs.readyState === 1 ? [hostWs] : []),
      acceptWebSocket: () => {},
      waitUntil: (p: Promise<unknown>) => {
        waitUntilPromises.push(p);
      },
    } as unknown as DurableObjectState;

    const node = new TunnelNodeDO(fakeCtx);
    nodeRef = node;
    const internal = node as unknown as {
      hostSockets: Map<string, WebSocket>;
      hostConnectedAtByLane: Map<string, number>;
      hostCapsByLane: Map<string, Set<string>>;
    };
    internal.hostSockets.set("interactive", hostWs);
    internal.hostConnectedAtByLane.set("interactive", 1_700_000_000_000);
    internal.hostCapsByLane.set("interactive", new Set(["deflate-raw"]));

    // 1st GET: cache MISS -> hits host once and populates RAM cache.
    const first = await node.fetch(
      new Request("https://bc-abcdef1234567890abcd.openma.ai/.well-known/t3/environment", {
        method: "GET",
        headers: { "x-backchat-public-host": "bc-abcdef1234567890abcd.openma.ai" },
      }),
    );
    expect(first.status).toBe(200);
    expect(first.headers.get("x-backchat-env-cache")).toBe("MISS");
    expect(await first.text()).toBe(descriptorJson);
    await Promise.all(waitUntilPromises.splice(0, waitUntilPromises.length));
    expect(hostHttpReqCount).toBe(1);

    // 2nd GET: cache HIT -> ZERO host tunnel round-trip!
    const second = await node.fetch(
      new Request("https://bc-abcdef1234567890abcd.openma.ai/.well-known/t3/environment", {
        method: "GET",
        headers: { "x-backchat-public-host": "bc-abcdef1234567890abcd.openma.ai" },
      }),
    );
    expect(second.status).toBe(200);
    expect(second.headers.get("x-backchat-env-cache")).toBe("HIT");
    expect(second.headers.get("access-control-allow-origin")).toBe("*");
    expect(await second.text()).toBe(descriptorJson);
    expect(hostHttpReqCount).toBe(1);

    // Cache-Control: no-cache bypasses cache and fetches fresh descriptor from host.
    const bypass = await node.fetch(
      new Request("https://bc-abcdef1234567890abcd.openma.ai/.well-known/t3/environment", {
        method: "GET",
        headers: {
          "x-backchat-public-host": "bc-abcdef1234567890abcd.openma.ai",
          "cache-control": "no-cache",
        },
      }),
    );
    expect(bypass.status).toBe(200);
    expect(bypass.headers.get("x-backchat-env-cache")).toBe("MISS");
    expect(await bypass.text()).toBe(descriptorJson);
    await Promise.all(waitUntilPromises.splice(0, waitUntilPromises.length));
    expect(hostHttpReqCount).toBe(2);

    // Revoking/disconnecting clears cache and never lies about offline host -> returns 503.
    await node.fetch(new Request("https://node.internal/__tunnel/revoke", { method: "POST" }));
    const offline = await node.fetch(
      new Request("https://bc-abcdef1234567890abcd.openma.ai/.well-known/t3/environment", {
        method: "GET",
        headers: { "x-backchat-public-host": "bc-abcdef1234567890abcd.openma.ai" },
      }),
    );
    expect(offline.status).toBe(503);
  });
});
