import {
  clearVerifiedE2eeHttpPeers,
  E2EE_HTTP_ENVELOPE_PATH,
  registerVerifiedE2eeHttpPeer,
} from "@t3tools/client-runtime/rpc";
import {
  deriveHttpX25519KeyPair,
  encodeBase64Url,
  generateEd25519Identity,
  sealE2eeHttpResponse,
  unsealE2eeHttpRequest,
} from "@t3tools/shared/e2eeChannel";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import type { SavedRemoteConnection } from "../../lib/connection";
import {
  buildCoordinatorAuthHeaders,
  buildCoordinatorEndpointUrl,
  ensureMobileCoordinatorThread,
  fetchMobileCoordinatorThreads,
  formatCoordinatorOpenError,
} from "./coordinatorMobileApi";
import {
  filterOutMobileCoordinatorThreads,
  getMobileCoordinatorThreadId,
  getMobileCoordinatorThreadKeysForTests,
  recordMobileCoordinatorThread,
  resetMobileCoordinatorThreadRegistryForTests,
  setMobileCoordinatorThreads,
  syncMobileCoordinatorConnections,
} from "./coordinatorThreadRegistry";

describe("coordinatorMobileApi", () => {
  afterEach(() => {
    clearVerifiedE2eeHttpPeers();
    resetMobileCoordinatorThreadRegistryForTests();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("formats offline, auth, missing-route, and raw code errors into user-friendly copy", () => {
    expect(formatCoordinatorOpenError(new Error("tunnel_offline"))).toBe(
      "This machine is currently offline. Reconnect to open its Coordinator.",
    );
    expect(formatCoordinatorOpenError(new Error("Request failed (503)"))).toBe(
      "This machine is currently offline. Reconnect to open its Coordinator.",
    );
    expect(formatCoordinatorOpenError(new Error("Network request failed"))).toBe(
      "This machine is currently offline. Reconnect to open its Coordinator.",
    );
    expect(formatCoordinatorOpenError(new Error("Request failed (401)"))).toBe(
      "Your session expired or lacks permission to open this Coordinator.",
    );
    expect(formatCoordinatorOpenError(new Error("Request failed (404)"))).toBe(
      "Coordinator isn't available on this machine yet. Update T3 Code on the host to use it.",
    );
    expect(formatCoordinatorOpenError(new Error("unexpected_internal_code"))).toBe(
      "Couldn't open Coordinator right now. Try again in a moment.",
    );
    expect(formatCoordinatorOpenError(new Error("Project does not exist."))).toBe(
      "Project does not exist.",
    );
  });

  it("joins coordinator endpoint URLs cleanly and sets bearer auth header", async () => {
    expect(
      buildCoordinatorEndpointUrl("https://env.backchat.test///", "/api/coordinator/threads"),
    ).toBe("https://env.backchat.test/api/coordinator/threads");
    await expect(
      buildCoordinatorAuthHeaders({ bearerToken: "secret-123", dpopAccessToken: undefined }),
    ).resolves.toEqual({
      "content-type": "application/json",
      authorization: "Bearer secret-123",
    });
  });

  it("signs DPoP proof and sets DPoP authorization scheme for DPoP connections", async () => {
    const signDpopProof = vi.fn(async () => "signed.dpop.jwt");
    const headers = await buildCoordinatorAuthHeaders(
      { bearerToken: null, dpopAccessToken: "dpop-access-123" },
      {
        method: "post",
        url: "https://env.backchat.test/api/coordinator/thread/ensure",
        signDpopProof,
      },
    );

    expect(signDpopProof).toHaveBeenCalledWith({
      method: "POST",
      url: "https://env.backchat.test/api/coordinator/thread/ensure",
      accessToken: "dpop-access-123",
    });
    expect(headers).toEqual({
      "content-type": "application/json",
      authorization: "DPoP dpop-access-123",
      dpop: "signed.dpop.jwt",
    });
  });

  it("fetches and ensures coordinator threads against the connection endpoint", async () => {
    const connection = {
      environmentId: "env-a",
      httpBaseUrl: "https://env-a.backchat.test",
      bearerToken: "tok-a",
    } as unknown as SavedRemoteConnection;

    const fetchSpy = vi.spyOn(globalThis, "fetch");
    fetchSpy.mockResolvedValueOnce(
      new Response(JSON.stringify({ threads: [{ projectId: "proj-1", threadId: "coord-1" }] }), {
        status: 200,
        headers: { "content-type": "application/json" },
      }),
    );
    await expect(fetchMobileCoordinatorThreads(connection)).resolves.toEqual({
      threads: [{ projectId: "proj-1", threadId: "coord-1" }],
    });

    fetchSpy.mockResolvedValueOnce(
      new Response(
        JSON.stringify({ ok: true, threadId: "coord-2", created: true, archived: false }),
        { status: 200, headers: { "content-type": "application/json" } },
      ),
    );
    await expect(
      ensureMobileCoordinatorThread(connection, { projectId: "proj-2" }),
    ).resolves.toEqual({
      ok: true,
      threadId: "coord-2",
      created: true,
      archived: false,
    });
    expect(fetchSpy).toHaveBeenNthCalledWith(
      2,
      "https://env-a.backchat.test/api/coordinator/thread/ensure",
      expect.objectContaining({
        method: "POST",
        body: JSON.stringify({ projectId: "proj-2" }),
      }),
    );
  });

  it("filters bound coordinator threads per environment, resolves project bindings, and preserves array identity", () => {
    const threads = [
      { environmentId: "env-a", id: "coord-1" },
      { environmentId: "env-a", id: "regular-1" },
      { environmentId: "env-b", id: "coord-1" },
    ];

    setMobileCoordinatorThreads("env-a", [{ projectId: "proj-1", threadId: "coord-1" }]);
    const hiddenKeys = getMobileCoordinatorThreadKeysForTests();
    expect([...hiddenKeys]).toEqual(["env-a:coord-1"]);
    expect(getMobileCoordinatorThreadId("env-a", "proj-1")).toBe("coord-1");
    expect(getMobileCoordinatorThreadId("env-b", "proj-1")).toBeNull();

    expect(
      filterOutMobileCoordinatorThreads(threads, hiddenKeys).map(
        (t) => `${t.environmentId}:${t.id}`,
      ),
    ).toEqual(["env-a:regular-1", "env-b:coord-1"]);

    // Preserves array identity when nothing is hidden.
    expect(filterOutMobileCoordinatorThreads(threads, new Set(["env-c:coord-1"]))).toBe(threads);
    expect(filterOutMobileCoordinatorThreads(threads, new Set())).toBe(threads);

    // Updating and clearing single bindings drops stale keys cleanly.
    recordMobileCoordinatorThread("env-a", "proj-1", "coord-2");
    expect(getMobileCoordinatorThreadId("env-a", "proj-1")).toBe("coord-2");
    expect([...getMobileCoordinatorThreadKeysForTests()]).toEqual(["env-a:coord-2"]);
    expect(
      filterOutMobileCoordinatorThreads(threads, getMobileCoordinatorThreadKeysForTests()),
    ).toBe(threads);
    recordMobileCoordinatorThread("env-a", "proj-1", null);
    expect(getMobileCoordinatorThreadId("env-a", "proj-1")).toBeNull();
    expect(getMobileCoordinatorThreadKeysForTests().size).toBe(0);
  });

  it("hydrates coordinator threads automatically when an environment recovers to connected", async () => {
    const connection = {
      environmentId: "env-a",
      httpBaseUrl: "https://env-a.backchat.test",
      bearerToken: "tok-a",
    } as unknown as SavedRemoteConnection;

    const fetchSpy = vi.spyOn(globalThis, "fetch");
    fetchSpy.mockResolvedValueOnce(
      new Response(JSON.stringify({ threads: [{ projectId: "proj-1", threadId: "coord-1" }] }), {
        status: 200,
        headers: { "content-type": "application/json" },
      }),
    );

    // Starts disconnected: skips eager HTTP request.
    syncMobileCoordinatorConnections([connection], []);
    expect(fetchSpy).not.toHaveBeenCalled();
    expect(getMobileCoordinatorThreadId("env-a", "proj-1")).toBeNull();

    // Transitions to connected: hydrates bindings.
    syncMobileCoordinatorConnections([connection], ["env-a"]);
    await vi.waitFor(() => {
      expect(getMobileCoordinatorThreadId("env-a", "proj-1")).toBe("coord-1");
    });
    expect(fetchSpy).toHaveBeenCalledTimes(1);

    // Repeating while already connected & synced is a no-op.
    syncMobileCoordinatorConnections([connection], ["env-a"]);
    expect(fetchSpy).toHaveBeenCalledTimes(1);

    // Disconnect clears the synced marker while keeping existing bindings hidden,
    // and reconnect re-hydrates fresh bindings after a host restart.
    fetchSpy.mockResolvedValueOnce(
      new Response(JSON.stringify({ threads: [{ projectId: "proj-1", threadId: "coord-2" }] }), {
        status: 200,
        headers: { "content-type": "application/json" },
      }),
    );
    syncMobileCoordinatorConnections([connection], []);
    expect(getMobileCoordinatorThreadId("env-a", "proj-1")).toBe("coord-1");

    syncMobileCoordinatorConnections([connection], ["env-a"]);
    await vi.waitFor(() => {
      expect(getMobileCoordinatorThreadId("env-a", "proj-1")).toBe("coord-2");
    });
    expect(fetchSpy).toHaveBeenCalledTimes(2);
  });

  it("seals coordinator HTTP requests over /api/tunnel/e2ee/http when the peer is verified for httpE2ee", async () => {
    const serverIdentity = generateEd25519Identity();
    const serverHttpKeys = deriveHttpX25519KeyPair(serverIdentity.privateKey);
    registerVerifiedE2eeHttpPeer({
      httpBaseUrl: "https://env-e2ee.backchat.test",
      environmentId: "env-e2ee",
      verified: {
        fingerprint: serverIdentity.fingerprint,
        httpX25519Pub: serverHttpKeys.publicKey,
      },
    });

    const connection = {
      environmentId: "env-e2ee",
      httpBaseUrl: "https://env-e2ee.backchat.test",
      bearerToken: "secret-mobile-bearer",
    } as unknown as SavedRemoteConnection;

    const fetchSpy = vi.spyOn(globalThis, "fetch").mockImplementation(async (input, init) => {
      const url =
        typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      expect(url).toBe(`https://env-e2ee.backchat.test${E2EE_HTTP_ENVELOPE_PATH}`);
      expect(new Headers(init?.headers).get("authorization")).toBeNull();
      const envelope = new Uint8Array(await new Response(init?.body).arrayBuffer());
      const unsealed = unsealE2eeHttpRequest({
        envelope,
        serverHttpX25519Priv32: serverHttpKeys.privateKey,
        serverHttpX25519Pub32: serverHttpKeys.publicKey,
        environmentId: "env-e2ee",
      });
      expect(unsealed.request.path).toBe("/api/coordinator/threads");
      expect(
        new Headers(unsealed.request.headers as Array<[string, string]>).get("authorization"),
      ).toBe("Bearer secret-mobile-bearer");
      const sealedRes = sealE2eeHttpResponse({
        resKey: unsealed.resKey,
        resNonce: unsealed.resNonce,
        requestNonce: unsealed.requestNonce,
        response: {
          status: 200,
          headers: [["content-type", "application/json"]],
          bodyBase64: encodeBase64Url(
            new TextEncoder().encode(
              JSON.stringify({ threads: [{ projectId: "proj-e2ee", threadId: "coord-e2ee" }] }),
            ),
          ),
        },
      });
      return new Response(sealedRes.slice().buffer, {
        status: 200,
        headers: { "content-type": "application/octet-stream" },
      });
    });

    await expect(fetchMobileCoordinatorThreads(connection)).resolves.toEqual({
      threads: [{ projectId: "proj-e2ee", threadId: "coord-e2ee" }],
    });
    expect(fetchSpy).toHaveBeenCalledTimes(1);
  });
});
