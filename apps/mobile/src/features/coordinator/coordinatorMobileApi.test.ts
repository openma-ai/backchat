import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import type { SavedRemoteConnection } from "../../lib/connection";
import {
  buildCoordinatorAuthHeaders,
  buildCoordinatorEndpointUrl,
  ensureMobileCoordinatorThread,
  fetchMobileCoordinatorThreads,
  stewardAvatarBadge,
} from "./coordinatorMobileApi";
import {
  filterOutMobileCoordinatorThreads,
  getMobileCoordinatorThreadKeysForTests,
  recordMobileCoordinatorThread,
  resetMobileCoordinatorThreadRegistryForTests,
  setMobileCoordinatorThreads,
} from "./coordinatorThreadRegistry";

describe("coordinatorMobileApi", () => {
  afterEach(() => {
    resetMobileCoordinatorThreadRegistryForTests();
    vi.restoreAllMocks();
  });

  it("builds deterministic Grok-Bot-style steward avatar badges", () => {
    const a = stewardAvatarBadge("mabox-core");
    const b = stewardAvatarBadge("mabox-core");
    expect(a).toEqual(b);
    expect(a.letters).toBe("MC");
    expect(stewardAvatarBadge("Backchat").letters).toBe("BA");
  });

  it("joins coordinator endpoint URLs cleanly and sets bearer auth header", async () => {
    expect(
      buildCoordinatorEndpointUrl("https://env.backchat.test///", "/api/coordinator/pulse"),
    ).toBe("https://env.backchat.test/api/coordinator/pulse");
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
        url: "https://env.backchat.test/api/coordinator/issues",
        signDpopProof,
      },
    );

    expect(signDpopProof).toHaveBeenCalledWith({
      method: "POST",
      url: "https://env.backchat.test/api/coordinator/issues",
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

  it("filters bound coordinator threads per environment and preserves array identity when unchanged", () => {
    const threads = [
      { environmentId: "env-a", id: "coord-1" },
      { environmentId: "env-a", id: "regular-1" },
      { environmentId: "env-b", id: "coord-1" },
    ];

    setMobileCoordinatorThreads("env-a", [{ projectId: "proj-1", threadId: "coord-1" }]);
    const hiddenKeys = getMobileCoordinatorThreadKeysForTests();
    expect([...hiddenKeys]).toEqual(["env-a:coord-1"]);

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
    expect([...getMobileCoordinatorThreadKeysForTests()]).toEqual(["env-a:coord-2"]);
    expect(
      filterOutMobileCoordinatorThreads(threads, getMobileCoordinatorThreadKeysForTests()),
    ).toBe(threads);
    recordMobileCoordinatorThread("env-a", "proj-1", null);
    expect(getMobileCoordinatorThreadKeysForTests().size).toBe(0);
  });
});
