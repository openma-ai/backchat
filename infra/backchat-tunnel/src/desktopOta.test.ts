/* oxlint-disable effecttsgo/global-date -- Cloudflare Worker test double does not use Effect. */
import { describe, expect, it } from "vite-plus/test";

import { handleAdminDesktopOtaRequest, handlePublicDesktopOtaRequest } from "./desktopOta.ts";
import { handleDesktopUpdateRequest } from "./desktopUpdates.ts";

function makeMemoryBucket(): R2Bucket {
  const store = new Map<string, { body: Uint8Array; httpMetadata?: R2HTTPMetadata }>();
  return {
    async head(key: string) {
      const item = store.get(key);
      if (!item) return null;
      return {
        key,
        size: item.body.byteLength,
        etag: `etag-${key}`,
        httpEtag: `"etag-${key}"`,
        uploaded: new Date("2026-12-08T00:00:00.000Z"),
        httpMetadata: item.httpMetadata ?? {},
      } as unknown as R2Object;
    },
    async get(key: string, options?: R2GetOptions) {
      const item = store.get(key);
      if (!item) return null;
      let slice = item.body;
      const range = options?.range as { offset?: number; length?: number } | undefined;
      if (range && typeof range.offset === "number" && typeof range.length === "number") {
        slice = item.body.subarray(range.offset, range.offset + range.length);
      }
      return {
        key,
        size: item.body.byteLength,
        etag: `etag-${key}`,
        httpEtag: `"etag-${key}"`,
        uploaded: new Date("2026-12-08T00:00:00.000Z"),
        httpMetadata: item.httpMetadata ?? {},
        body: new Response(new Uint8Array(slice)).body,
      } as unknown as R2ObjectBody;
    },
    async put(key: string, value: ArrayBuffer | string, options?: R2PutOptions) {
      const bytes =
        typeof value === "string" ? new TextEncoder().encode(value) : new Uint8Array(value);
      store.set(key, {
        body: bytes,
        ...(options?.httpMetadata ? { httpMetadata: options.httpMetadata as R2HTTPMetadata } : {}),
      });
      return null;
    },
  } as unknown as R2Bucket;
}

describe("R2 desktop updates & Desktop OTA endpoints", () => {
  it("serves desktop updates from R2 first with Range 206 support and falls back to GitHub", async () => {
    const bucket = makeMemoryBucket();
    await bucket.put("desktop-updates/Backchat-0.1.22-arm64.zip", "0123456789abcdef");

    const fullRes = await handleDesktopUpdateRequest(
      new Request("https://api.backchat.openma.ai/api/desktop-updates/Backchat-0.1.22-arm64.zip"),
      "Backchat-0.1.22-arm64.zip",
      { bucket },
    );
    expect(fullRes.status).toBe(200);
    expect(fullRes.headers.get("x-backchat-update-source")).toBe("r2");
    expect(await fullRes.text()).toBe("0123456789abcdef");

    const rangeRes = await handleDesktopUpdateRequest(
      new Request("https://api.backchat.openma.ai/api/desktop-updates/Backchat-0.1.22-arm64.zip", {
        headers: { range: "bytes=4-9" },
      }),
      "Backchat-0.1.22-arm64.zip",
      { bucket },
    );
    expect(rangeRes.status).toBe(206);
    expect(rangeRes.headers.get("content-range")).toBe("bytes 4-9/16");
    expect(await rangeRes.text()).toBe("456789");

    let fallbackCalled = false;
    const ghRes = await handleDesktopUpdateRequest(
      new Request("https://api.backchat.openma.ai/api/desktop-updates/Backchat-0.1.20-arm64.zip"),
      "Backchat-0.1.20-arm64.zip",
      {
        bucket,
        fetchFn: async () => {
          fallbackCalled = true;
          return new Response("legacy-gh-zip", { status: 200 });
        },
      },
    );
    expect(fallbackCalled).toBe(true);
    expect(ghRes.headers.get("x-backchat-update-source")).toBe("github");
    expect(await ghRes.text()).toBe("legacy-gh-zip");
  });

  it("handles Desktop OTA blob dedupe check, blob upload/fetch, and signed manifest lifecycle", async () => {
    const bucket = makeMemoryBucket();
    const shaA = "a".repeat(64);
    const shaB = "b".repeat(64);

    // 1. No manifest yet -> 204
    const emptyManifest = await handlePublicDesktopOtaRequest(
      new Request(
        "https://api.backchat.openma.ai/api/desktop-ota/manifest?nativeVersion=0.1.22&channel=production",
      ),
      new URL(
        "https://api.backchat.openma.ai/api/desktop-ota/manifest?nativeVersion=0.1.22&channel=production",
      ),
      bucket,
    );
    expect(emptyManifest.status).toBe(204);

    // 2. Batch check reports both blobs missing
    const check1 = await handleAdminDesktopOtaRequest(
      new Request("https://api.backchat.openma.ai/api/admin/desktop-ota/blobs/check", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ sha256s: [shaA, shaB] }),
      }),
      new URL("https://api.backchat.openma.ai/api/admin/desktop-ota/blobs/check"),
      bucket,
    );
    expect(check1.status).toBe(200);
    expect(await check1.json()).toEqual({ total: 2, missing: [shaA, shaB] });

    // 3. Upload blob A
    const putA = await handleAdminDesktopOtaRequest(
      new Request(`https://api.backchat.openma.ai/api/admin/desktop-ota/blobs/${shaA}`, {
        method: "PUT",
        body: new Uint8Array([31, 139, 8, 0, 1, 2, 3]),
      }),
      new URL(`https://api.backchat.openma.ai/api/admin/desktop-ota/blobs/${shaA}`),
      bucket,
    );
    expect(putA.status).toBe(200);

    // 4. Re-check now only reports blob B missing
    const check2 = await handleAdminDesktopOtaRequest(
      new Request("https://api.backchat.openma.ai/api/admin/desktop-ota/blobs/check", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({ sha256s: [shaA, shaB] }),
      }),
      new URL("https://api.backchat.openma.ai/api/admin/desktop-ota/blobs/check"),
      bucket,
    );
    expect(await check2.json()).toEqual({ total: 2, missing: [shaB] });

    // 5. Public fetch of blob A returns immutable gzip header
    const getA = await handlePublicDesktopOtaRequest(
      new Request(`https://api.backchat.openma.ai/api/desktop-ota/blobs/${shaA}`),
      new URL(`https://api.backchat.openma.ai/api/desktop-ota/blobs/${shaA}`),
      bucket,
    );
    expect(getA.status).toBe(200);
    expect(getA.headers.get("x-backchat-blob-encoding")).toBe("gzip");
    expect(getA.headers.get("cache-control")).toContain("immutable");

    // 6. Publish signed manifest and read it back publicly
    const manifest = {
      schemaVersion: 1,
      id: "ota-20261208-01",
      nativeVersion: "0.1.22",
      channel: "production",
      createdAt: "2026-12-08T22:00:00.000Z",
      files: {
        "apps/server/dist/bin.mjs": { sha256: shaA, size: 1234 },
      },
      signature:
        "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA==",
    };
    const putManifest = await handleAdminDesktopOtaRequest(
      new Request("https://api.backchat.openma.ai/api/admin/desktop-ota/manifest", {
        method: "PUT",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(manifest),
      }),
      new URL("https://api.backchat.openma.ai/api/admin/desktop-ota/manifest"),
      bucket,
    );
    expect(putManifest.status).toBe(200);

    const getManifest = await handlePublicDesktopOtaRequest(
      new Request(
        "https://api.backchat.openma.ai/api/desktop-ota/manifest?nativeVersion=0.1.22&channel=production",
      ),
      new URL(
        "https://api.backchat.openma.ai/api/desktop-ota/manifest?nativeVersion=0.1.22&channel=production",
      ),
      bucket,
    );
    expect(getManifest.status).toBe(200);
    expect(await getManifest.json()).toEqual(manifest);
  });
});
