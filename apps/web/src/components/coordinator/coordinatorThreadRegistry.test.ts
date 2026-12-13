import { EnvironmentId, ThreadId } from "@t3tools/contracts";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import {
  ensureCoordinatorThread,
  fetchCoordinatorPulse,
  fetchCoordinatorThreads,
  updateCoordinatorConfig,
} from "./coordinatorApi";
import {
  filterOutCoordinatorThreads,
  getCoordinatorThreadIdsForTests,
  isCoordinatorThreadForEnvironment,
  recordCoordinatorThread,
  resetCoordinatorThreadRegistryForTests,
  setCoordinatorThreads,
} from "./coordinatorThreadRegistry";

function createMemoryStorage(): Storage {
  const store = new Map<string, string>();
  return {
    get length() {
      return store.size;
    },
    clear() {
      store.clear();
    },
    getItem(key: string) {
      return store.get(key) ?? null;
    },
    key(index: number) {
      return [...store.keys()][index] ?? null;
    },
    removeItem(key: string) {
      store.delete(key);
    },
    setItem(key: string, value: string) {
      store.set(key, value);
    },
  };
}

describe("coordinatorThreadRegistry", () => {
  afterEach(() => {
    resetCoordinatorThreadRegistryForTests();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("reconciles authoritative lists, updates and clears single bindings, and persists project-to-thread map", () => {
    const storage = createMemoryStorage();
    vi.stubGlobal("window", { localStorage: storage });

    const localEnv = EnvironmentId.make("local");
    const remoteEnv = EnvironmentId.make("remote");
    const threads = [
      { environmentId: localEnv, id: ThreadId.make("coord-a") },
      { environmentId: localEnv, id: ThreadId.make("coord-b") },
      { environmentId: localEnv, id: ThreadId.make("regular-1") },
      { environmentId: remoteEnv, id: ThreadId.make("coord-a") },
    ];

    setCoordinatorThreads([
      { projectId: "proj-a", threadId: "coord-a" },
      { projectId: "proj-b", threadId: "coord-b" },
    ]);
    expect(JSON.parse(storage.getItem("backchat:coordinator-thread-ids") ?? "{}")).toEqual({
      "proj-a": "coord-a",
      "proj-b": "coord-b",
    });

    const idsAfterSet = getCoordinatorThreadIdsForTests();
    expect(isCoordinatorThreadForEnvironment(threads[0]!, localEnv, idsAfterSet)).toBe(true);
    expect(isCoordinatorThreadForEnvironment(threads[3]!, localEnv, idsAfterSet)).toBe(false);
    expect(isCoordinatorThreadForEnvironment(threads[0]!, null, idsAfterSet)).toBe(false);

    const filtered = filterOutCoordinatorThreads(threads, localEnv, idsAfterSet);
    expect(filtered.map((t) => `${t.environmentId}:${t.id}`)).toEqual([
      "local:regular-1",
      "remote:coord-a",
    ]);

    // Replacing proj-a drops the stale binding; clearing proj-b removes it completely.
    recordCoordinatorThread("proj-a", "coord-a-v2");
    recordCoordinatorThread("proj-b", null);
    expect(JSON.parse(storage.getItem("backchat:coordinator-thread-ids") ?? "{}")).toEqual({
      "proj-a": "coord-a-v2",
    });
    expect([...getCoordinatorThreadIdsForTests()]).toEqual(["coord-a-v2"]);

    // Preserves array reference identity when no thread is excluded.
    const untouched = filterOutCoordinatorThreads(
      threads,
      localEnv,
      getCoordinatorThreadIdsForTests(),
    );
    expect(untouched).toBe(threads);
    expect(filterOutCoordinatorThreads(threads, null, idsAfterSet)).toBe(threads);

    // Cold reload hydrates synchronously from persisted project->thread map.
    resetCoordinatorThreadRegistryForTests();
    storage.setItem(
      "backchat:coordinator-thread-ids",
      JSON.stringify({ "proj-cold": "coord-cold" }),
    );
    expect([...getCoordinatorThreadIdsForTests()]).toEqual(["coord-cold"]);
  });

  it("syncs registry immediately from coordinatorApi responses and rejects invalid thread list payloads", async () => {
    const storage = createMemoryStorage();
    vi.stubGlobal("window", {
      location: new URL("http://127.0.0.1:3773/"),
      localStorage: storage,
    });

    const fetchSpy = vi.spyOn(globalThis, "fetch");

    fetchSpy.mockResolvedValueOnce(
      new Response(
        JSON.stringify({ ok: true, threadId: "thread-ensured", created: true, archived: false }),
        { status: 200, headers: { "content-type": "application/json" } },
      ),
    );
    await ensureCoordinatorThread({ projectId: "proj-1" });
    expect(JSON.parse(storage.getItem("backchat:coordinator-thread-ids") ?? "{}")).toEqual({
      "proj-1": "thread-ensured",
    });

    fetchSpy.mockResolvedValueOnce(
      new Response(
        JSON.stringify({
          projectId: "proj-2",
          config: { coordinatorThreadId: "thread-from-pulse" },
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      ),
    );
    await fetchCoordinatorPulse("proj-2");
    expect(JSON.parse(storage.getItem("backchat:coordinator-thread-ids") ?? "{}")).toEqual({
      "proj-1": "thread-ensured",
      "proj-2": "thread-from-pulse",
    });

    fetchSpy.mockResolvedValueOnce(
      new Response(JSON.stringify({ ok: true }), {
        status: 200,
        headers: { "content-type": "application/json" },
      }),
    );
    await updateCoordinatorConfig({ projectId: "proj-1", coordinatorThreadId: null });
    expect(JSON.parse(storage.getItem("backchat:coordinator-thread-ids") ?? "{}")).toEqual({
      "proj-2": "thread-from-pulse",
    });

    fetchSpy.mockResolvedValueOnce(
      new Response(
        JSON.stringify({
          threads: [{ projectId: "proj-3", threadId: "thread-listed" }],
        }),
        { status: 200, headers: { "content-type": "application/json" } },
      ),
    );
    await expect(fetchCoordinatorThreads()).resolves.toEqual({
      threads: [{ projectId: "proj-3", threadId: "thread-listed" }],
    });

    // Non-JSON / SPA fallback HTML must throw instead of returning an empty array that wipes state.
    fetchSpy.mockResolvedValueOnce(
      new Response("<html></html>", {
        status: 200,
        headers: { "content-type": "text/html" },
      }),
    );
    await expect(fetchCoordinatorThreads()).rejects.toThrow("Invalid coordinator threads response");
  });
});
