import { PRIMARY_LOCAL_ENVIRONMENT_ID } from "@t3tools/contracts";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

import { __resetDesktopPrimaryAuthForTests } from "~/environments/primary/desktopAuth";
import { fetchCoordinatorPulse } from "./coordinatorApi";

describe("coordinatorApi", () => {
  afterEach(() => {
    __resetDesktopPrimaryAuthForTests();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  it("awaits desktop bearer token and omits credentials in packaged Electron desktop", async () => {
    vi.stubGlobal("window", {
      location: { origin: "backchat://app", href: "backchat://app/" },
      desktopBridge: {
        getLocalEnvironmentEnabled: () => true,
        getLocalEnvironmentBootstraps: () => [
          {
            id: PRIMARY_LOCAL_ENVIRONMENT_ID,
            label: "Local",
            httpBaseUrl: "http://127.0.0.1:43210",
            wsBaseUrl: "ws://127.0.0.1:43210",
          },
        ],
        getLocalEnvironmentBearerToken: () => Promise.resolve("desktop-secret-token"),
      },
    });

    const fetchSpy = vi.spyOn(globalThis, "fetch").mockResolvedValue(
      new Response(JSON.stringify({ projectId: "proj-1", backend: "local" }), {
        status: 200,
        headers: { "content-type": "application/json" },
      }),
    );

    const pulse = await fetchCoordinatorPulse("proj-1");

    expect(pulse.projectId).toBe("proj-1");
    expect(fetchSpy).toHaveBeenCalledTimes(1);
    const [url, init] = fetchSpy.mock.calls[0]!;
    expect(url).toBe("http://127.0.0.1:43210/api/coordinator/pulse?projectId=proj-1");
    expect(init?.credentials).toBe("omit");
    const headers = new Headers(init?.headers);
    expect(headers.get("authorization")).toBe("Bearer desktop-secret-token");
  });

  it("uses credentials include without desktop bearer token in browser", async () => {
    vi.stubGlobal("window", {
      location: new URL("http://127.0.0.1:3773/"),
    });

    const fetchSpy = vi.spyOn(globalThis, "fetch").mockResolvedValue(
      new Response(JSON.stringify({ projectId: "proj-2", backend: "github" }), {
        status: 200,
        headers: { "content-type": "application/json" },
      }),
    );

    await fetchCoordinatorPulse("proj-2");

    expect(fetchSpy).toHaveBeenCalledTimes(1);
    const [url, init] = fetchSpy.mock.calls[0]!;
    expect(url).toBe("http://127.0.0.1:3773/api/coordinator/pulse?projectId=proj-2");
    expect(init?.credentials).toBe("include");
    const headers = new Headers(init?.headers);
    expect(headers.get("authorization")).toBeNull();
  });

  it("surfaces a readable error when server returns a non-JSON error body", async () => {
    vi.stubGlobal("window", {
      location: new URL("http://127.0.0.1:3773/"),
    });

    vi.spyOn(globalThis, "fetch").mockResolvedValue(new Response("Bad Gateway", { status: 502 }));

    await expect(fetchCoordinatorPulse("proj-3")).rejects.toThrow(
      "Coordinator request failed (502)",
    );
  });
});
