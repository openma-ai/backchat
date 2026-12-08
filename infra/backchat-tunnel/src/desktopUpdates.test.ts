import { describe, expect, it } from "vite-plus/test";
import { handleDesktopUpdateRequest, resolveDesktopUpdateTarget } from "./desktopUpdates.ts";

describe("desktop update edge accelerator", () => {
  it("resolves allowlisted manifests and versioned Backchat assets while rejecting traversal", () => {
    expect(resolveDesktopUpdateTarget("latest-mac.yml")).toEqual({
      kind: "manifest",
      filename: "latest-mac.yml",
      upstreamUrl: "https://github.com/openma-ai/backchat/releases/latest/download/latest-mac.yml",
      immutable: false,
    });

    expect(resolveDesktopUpdateTarget("Backchat-0.1.17-arm64.zip.blockmap")).toEqual({
      kind: "asset",
      filename: "Backchat-0.1.17-arm64.zip.blockmap",
      upstreamUrl:
        "https://github.com/openma-ai/backchat/releases/download/v0.1.17/Backchat-0.1.17-arm64.zip.blockmap",
      immutable: true,
    });

    expect(resolveDesktopUpdateTarget("../secret.txt")).toBeNull();
    expect(resolveDesktopUpdateTarget("evil.zip")).toBeNull();
    expect(resolveDesktopUpdateTarget("foo/latest-mac.yml")).toBeNull();
  });

  it("preserves HTTP Range 206 Partial Content for differential blockmap downloads", async () => {
    let seenRange: string | null = null;
    let seenUrl = "";
    const mockFetch: typeof fetch = async (input, init) => {
      seenUrl =
        typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
      seenRange = new Headers(init?.headers).get("range");
      return new Response(new Uint8Array([1, 2, 3, 4]), {
        status: 206,
        headers: {
          "content-type": "application/zip",
          "content-length": "4",
          "content-range": "bytes 0-3/1000",
          "accept-ranges": "bytes",
          etag: '"abc123"',
        },
      });
    };

    const res = await handleDesktopUpdateRequest(
      new Request(
        "https://relay.backchat.openma.ai/api/desktop-updates/Backchat-0.1.17-arm64.zip",
        {
          headers: { range: "bytes=0-3" },
        },
      ),
      "Backchat-0.1.17-arm64.zip",
      { fetchFn: mockFetch },
    );

    expect(seenUrl).toBe(
      "https://github.com/openma-ai/backchat/releases/download/v0.1.17/Backchat-0.1.17-arm64.zip",
    );
    expect(seenRange).toBe("bytes=0-3");
    expect(res.status).toBe(206);
    expect(res.headers.get("content-range")).toBe("bytes 0-3/1000");
    expect(res.headers.get("accept-ranges")).toBe("bytes");
    expect(res.headers.get("cache-control")).toContain("immutable");
    expect(new Uint8Array(await res.arrayBuffer())).toEqual(new Uint8Array([1, 2, 3, 4]));
  });

  it("rejects non-GET/HEAD methods and unknown filenames fail-closed", async () => {
    const badMethod = await handleDesktopUpdateRequest(
      new Request("https://relay.backchat.openma.ai/api/desktop-updates/latest-mac.yml", {
        method: "POST",
      }),
      "latest-mac.yml",
    );
    expect(badMethod.status).toBe(405);

    const badFile = await handleDesktopUpdateRequest(
      new Request("https://relay.backchat.openma.ai/api/desktop-updates/random.sh"),
      "random.sh",
    );
    expect(badFile.status).toBe(404);
  });
});
