const SHA256_HEX_RE = /^[a-f0-9]{64}$/;
const SAFE_SEGMENT_RE = /^[A-Za-z0-9._-]{1,64}$/;
const IMMUTABLE_MAX_AGE_SECONDS = 31_536_000;
const BLOB_PREFIX = "desktop-ota/blobs/";
const MANIFEST_PREFIX = "desktop-ota/manifests/";
const HISTORY_PREFIX = "desktop-ota/history/";

export interface DesktopOtaManifestFileEntry {
  readonly sha256: string;
  readonly size: number;
}

export interface DesktopOtaSignedManifest {
  readonly schemaVersion: 1;
  readonly id: string;
  readonly nativeVersion: string;
  readonly channel: string;
  readonly createdAt: string;
  readonly message?: string;
  readonly files: Readonly<Record<string, DesktopOtaManifestFileEntry>>;
  /** Base64-encoded Ed25519 signature over canonical JSON of the manifest without `signature`. */
  readonly signature: string;
}

function json(body: unknown, status = 200, extraHeaders: Record<string, string> = {}): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      "content-type": "application/json; charset=utf-8",
      "cache-control": "no-store",
      "x-content-type-options": "nosniff",
      ...extraHeaders,
    },
  });
}

function isValidSignedManifest(raw: unknown): raw is DesktopOtaSignedManifest {
  if (!raw || typeof raw !== "object") return false;
  const obj = raw as Record<string, unknown>;
  if (obj.schemaVersion !== 1) return false;
  if (typeof obj.id !== "string" || !SAFE_SEGMENT_RE.test(obj.id)) return false;
  if (typeof obj.nativeVersion !== "string" || !SAFE_SEGMENT_RE.test(obj.nativeVersion)) {
    return false;
  }
  if (typeof obj.channel !== "string" || !SAFE_SEGMENT_RE.test(obj.channel)) return false;
  if (typeof obj.createdAt !== "string" || obj.createdAt.length === 0) return false;
  if (typeof obj.signature !== "string" || obj.signature.length < 32) return false;
  if (!obj.files || typeof obj.files !== "object" || Array.isArray(obj.files)) return false;
  for (const [relPath, entry] of Object.entries(obj.files as Record<string, unknown>)) {
    if (
      relPath.length === 0 ||
      relPath.startsWith("/") ||
      relPath.includes("..") ||
      relPath.includes("\\") ||
      relPath.includes("\0")
    ) {
      return false;
    }
    if (!entry || typeof entry !== "object") return false;
    const file = entry as Record<string, unknown>;
    if (typeof file.sha256 !== "string" || !SHA256_HEX_RE.test(file.sha256)) return false;
    if (typeof file.size !== "number" || !Number.isInteger(file.size) || file.size < 0) {
      return false;
    }
  }
  return true;
}

export async function handlePublicDesktopOtaRequest(
  request: Request,
  url: URL,
  bucket: R2Bucket | undefined,
): Promise<Response> {
  if (!bucket) {
    return json({ error: "releases_bucket_unconfigured" }, 503);
  }
  const method = request.method.toUpperCase();
  if (method !== "GET" && method !== "HEAD") {
    return json({ error: "method_not_allowed" }, 405);
  }

  if (url.pathname === "/api/desktop-ota/manifest") {
    const nativeVersion = url.searchParams.get("nativeVersion")?.trim() ?? "";
    const channel = url.searchParams.get("channel")?.trim() || "production";
    if (!SAFE_SEGMENT_RE.test(nativeVersion) || !SAFE_SEGMENT_RE.test(channel)) {
      return json({ error: "invalid_manifest_query" }, 400);
    }
    const key = `${MANIFEST_PREFIX}${channel}/${nativeVersion}.json`;
    const obj = method === "HEAD" ? await bucket.head(key) : await bucket.get(key);
    if (!obj) {
      return new Response(null, {
        status: 204,
        headers: {
          "cache-control": "no-cache",
          "x-content-type-options": "nosniff",
        },
      });
    }
    const headers = new Headers({
      "content-type": "application/json; charset=utf-8",
      "cache-control": "no-cache",
      etag: obj.httpEtag,
      "x-content-type-options": "nosniff",
    });
    if (method === "HEAD") {
      headers.set("content-length", String(obj.size));
      return new Response(null, { status: 200, headers });
    }
    return new Response((obj as R2ObjectBody).body, { status: 200, headers });
  }

  if (url.pathname.startsWith("/api/desktop-ota/blobs/")) {
    const sha256 = url.pathname.slice("/api/desktop-ota/blobs/".length).trim().toLowerCase();
    if (!SHA256_HEX_RE.test(sha256)) {
      return json({ error: "invalid_blob_hash" }, 400);
    }
    const key = `${BLOB_PREFIX}${sha256}.gz`;
    const obj = method === "HEAD" ? await bucket.head(key) : await bucket.get(key);
    if (!obj) {
      return json({ error: "blob_not_found" }, 404);
    }
    const headers = new Headers({
      "content-type": "application/octet-stream",
      "content-length": String(obj.size),
      etag: obj.httpEtag,
      "cache-control": `public, max-age=${IMMUTABLE_MAX_AGE_SECONDS}, immutable`,
      "x-backchat-blob-encoding": "gzip",
      "x-content-type-options": "nosniff",
    });
    return new Response(method === "HEAD" ? null : (obj as R2ObjectBody).body, {
      status: 200,
      headers,
    });
  }

  return json({ error: "not_found" }, 404);
}

export async function handleAdminDesktopOtaRequest(
  request: Request,
  url: URL,
  bucket: R2Bucket | undefined,
): Promise<Response> {
  if (!bucket) {
    return json({ error: "releases_bucket_unconfigured" }, 503);
  }
  const method = request.method.toUpperCase();

  if (method === "POST" && url.pathname === "/api/admin/desktop-ota/blobs/check") {
    let body: { sha256s?: unknown };
    try {
      body = (await request.json()) as { sha256s?: unknown };
    } catch {
      return json({ error: "invalid_json" }, 400);
    }
    if (!Array.isArray(body.sha256s) || body.sha256s.length > 2000) {
      return json({ error: "invalid_sha256s" }, 400);
    }
    const normalized = new Set<string>();
    for (const item of body.sha256s) {
      if (typeof item !== "string" || !SHA256_HEX_RE.test(item.toLowerCase())) {
        return json({ error: "invalid_blob_hash" }, 400);
      }
      normalized.add(item.toLowerCase());
    }
    const hashes = [...normalized];
    const missing: Array<string> = [];
    const BATCH = 32;
    for (let i = 0; i < hashes.length; i += BATCH) {
      const slice = hashes.slice(i, i + BATCH);
      const heads = await Promise.all(slice.map((hash) => bucket.head(`${BLOB_PREFIX}${hash}.gz`)));
      for (let j = 0; j < slice.length; j += 1) {
        if (heads[j] === null) {
          missing.push(slice[j]!);
        }
      }
    }
    return json({ total: hashes.length, missing });
  }

  if (method === "PUT" && url.pathname.startsWith("/api/admin/desktop-ota/blobs/")) {
    const sha256 = url.pathname.slice("/api/admin/desktop-ota/blobs/".length).trim().toLowerCase();
    if (!SHA256_HEX_RE.test(sha256)) {
      return json({ error: "invalid_blob_hash" }, 400);
    }
    const payload = await request.arrayBuffer();
    if (payload.byteLength === 0) {
      return json({ error: "empty_blob" }, 400);
    }
    await bucket.put(`${BLOB_PREFIX}${sha256}.gz`, payload, {
      httpMetadata: { contentType: "application/octet-stream" },
      customMetadata: { encoding: "gzip", sha256 },
    });
    return json({ ok: true, sha256, compressedBytes: payload.byteLength });
  }

  if (method === "PUT" && url.pathname === "/api/admin/desktop-ota/manifest") {
    let raw: unknown;
    try {
      raw = await request.json();
    } catch {
      return json({ error: "invalid_json" }, 400);
    }
    if (!isValidSignedManifest(raw)) {
      return json({ error: "invalid_manifest" }, 400);
    }
    const serialized = JSON.stringify(raw);
    const liveKey = `${MANIFEST_PREFIX}${raw.channel}/${raw.nativeVersion}.json`;
    const historyKey = `${HISTORY_PREFIX}${raw.channel}/${raw.nativeVersion}/${raw.id}.json`;
    await Promise.all([
      bucket.put(liveKey, serialized, {
        httpMetadata: { contentType: "application/json; charset=utf-8" },
      }),
      bucket.put(historyKey, serialized, {
        httpMetadata: { contentType: "application/json; charset=utf-8" },
      }),
    ]);
    return json({
      ok: true,
      id: raw.id,
      channel: raw.channel,
      nativeVersion: raw.nativeVersion,
      fileCount: Object.keys(raw.files).length,
    });
  }

  return json({ error: "not_found" }, 404);
}
