const DEFAULT_DESKTOP_UPDATE_REPO = "openma-ai/backchat";
const MANIFEST_CACHE_TTL_SECONDS = 300;
const MANIFEST_STALE_WHILE_REVALIDATE_SECONDS = 300;
const IMMUTABLE_ASSET_MAX_AGE_SECONDS = 31_536_000;
const R2_DESKTOP_UPDATES_PREFIX = "desktop-updates/";

const ALLOWED_MANIFEST_FILENAMES = new Set([
  "latest-mac.yml",
  "latest.yml",
  "latest-linux.yml",
  "nightly-mac.yml",
  "nightly.yml",
  "nightly-linux.yml",
]);

const ALLOWED_ASSET_PATTERN =
  /^Backchat-([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?)-[A-Za-z0-9._-]+\.(?:zip|dmg|AppImage|exe|blockmap)$/;

export interface DesktopUpdateTarget {
  readonly kind: "manifest" | "asset";
  readonly filename: string;
  readonly upstreamUrl: string;
  readonly immutable: boolean;
}

export function resolveDesktopUpdateTarget(
  rawFilename: string,
  repo = DEFAULT_DESKTOP_UPDATE_REPO,
): DesktopUpdateTarget | null {
  const filename = rawFilename.trim();
  if (!filename || filename.includes("/") || filename.includes("\\") || filename.includes("..")) {
    return null;
  }

  const normalizedRepo = repo.trim().replace(/^\/+|\/+$/g, "") || DEFAULT_DESKTOP_UPDATE_REPO;
  if (ALLOWED_MANIFEST_FILENAMES.has(filename)) {
    return {
      kind: "manifest",
      filename,
      upstreamUrl: `https://github.com/${normalizedRepo}/releases/latest/download/${encodeURIComponent(filename)}`,
      immutable: false,
    };
  }

  const match = ALLOWED_ASSET_PATTERN.exec(filename);
  if (!match?.[1]) {
    return null;
  }
  const version = match[1];
  return {
    kind: "asset",
    filename,
    upstreamUrl: `https://github.com/${normalizedRepo}/releases/download/v${encodeURIComponent(version)}/${encodeURIComponent(filename)}`,
    immutable: true,
  };
}

function getEdgeCache(): Cache | null {
  try {
    const cacheStorage = (globalThis as { readonly caches?: { readonly default?: Cache } }).caches;
    return cacheStorage?.default ?? null;
  } catch {
    return null;
  }
}

function parseSingleByteRange(
  rangeHeader: string | null,
  totalSize: number,
): { readonly offset: number; readonly length: number; readonly end: number } | null {
  if (!rangeHeader || totalSize <= 0) return null;
  const match = /^bytes=(\d*)-(\d*)$/i.exec(rangeHeader.trim());
  if (!match) return null;
  const startRaw = match[1] ?? "";
  const endRaw = match[2] ?? "";
  if (startRaw === "" && endRaw === "") return null;

  let start: number;
  let end: number;
  if (startRaw === "") {
    const suffix = Number(endRaw);
    if (!Number.isFinite(suffix) || suffix <= 0) return null;
    start = Math.max(0, totalSize - suffix);
    end = totalSize - 1;
  } else {
    start = Number(startRaw);
    end = endRaw === "" ? totalSize - 1 : Math.min(totalSize - 1, Number(endRaw));
  }
  if (
    !Number.isFinite(start) ||
    !Number.isFinite(end) ||
    start < 0 ||
    start > end ||
    start >= totalSize
  ) {
    return null;
  }
  return { offset: start, length: end - start + 1, end };
}

function guessContentType(filename: string): string {
  if (filename.endsWith(".yml")) return "text/yaml; charset=utf-8";
  if (filename.endsWith(".zip")) return "application/zip";
  return "application/octet-stream";
}

function cacheControlHeaderFor(target: DesktopUpdateTarget): string {
  return target.immutable
    ? `public, max-age=${IMMUTABLE_ASSET_MAX_AGE_SECONDS}, immutable`
    : `public, max-age=${MANIFEST_CACHE_TTL_SECONDS}, stale-while-revalidate=${MANIFEST_STALE_WHILE_REVALIDATE_SECONDS}`;
}

function buildR2ResponseHeaders(
  meta: Pick<R2Object, "httpMetadata" | "httpEtag" | "uploaded">,
  target: DesktopUpdateTarget,
): Headers {
  const headers = new Headers();
  headers.set("content-type", meta.httpMetadata?.contentType ?? guessContentType(target.filename));
  headers.set("etag", meta.httpEtag);
  headers.set("last-modified", meta.uploaded.toUTCString());
  headers.set("accept-ranges", "bytes");
  headers.set("cache-control", cacheControlHeaderFor(target));
  headers.set("x-content-type-options", "nosniff");
  headers.set("x-backchat-update-source", "r2");
  headers.set("x-backchat-update-cache", "MISS");
  return headers;
}

async function tryServeFromR2(
  bucket: R2Bucket,
  request: Request,
  method: string,
  target: DesktopUpdateTarget,
): Promise<Response | null> {
  const key = `${R2_DESKTOP_UPDATES_PREFIX}${target.filename}`;
  const rangeHeader = request.headers.get("range");
  const ifNoneMatch = request.headers.get("if-none-match");

  // Full GET (the common path): single R2 get() instead of head() + get() to halve Class B ops.
  if (method === "GET" && !rangeHeader) {
    const obj = await bucket.get(key, ifNoneMatch ? { onlyIf: request.headers } : undefined);
    if (!obj) return null;

    const headers = buildR2ResponseHeaders(obj, target);
    if (ifNoneMatch && ifNoneMatch === obj.httpEtag) {
      if ("body" in obj && obj.body) {
        await obj.body.cancel().catch(() => {});
      }
      return new Response(null, { status: 304, headers });
    }
    if (!("body" in obj) || !obj.body) {
      return new Response(null, { status: 304, headers });
    }
    headers.set("content-length", String(obj.size));
    return new Response(obj.body, { status: 200, headers });
  }

  const head = await bucket.head(key);
  if (!head) return null;

  const headers = buildR2ResponseHeaders(head, target);
  if (ifNoneMatch && ifNoneMatch === head.httpEtag) {
    return new Response(null, { status: 304, headers });
  }

  if (method === "HEAD") {
    headers.set("content-length", String(head.size));
    return new Response(null, { status: 200, headers });
  }

  const parsed = parseSingleByteRange(rangeHeader, head.size);
  if (!parsed) {
    headers.set("content-range", `bytes */${head.size}`);
    return new Response(null, { status: 416, headers });
  }
  const obj = await bucket.get(key, {
    range: { offset: parsed.offset, length: parsed.length },
  });
  if (!obj) return null;
  headers.set("content-length", String(parsed.length));
  headers.set("content-range", `bytes ${parsed.offset}-${parsed.end}/${head.size}`);
  return new Response(obj.body, { status: 206, headers });
}

export async function handleDesktopUpdateRequest(
  request: Request,
  rawFilename: string,
  options: {
    readonly repo?: string;
    readonly bucket?: R2Bucket;
    readonly ctx?: ExecutionContext;
    readonly fetchFn?: typeof fetch;
  } = {},
): Promise<Response> {
  const method = request.method.toUpperCase();
  if (method !== "GET" && method !== "HEAD") {
    return new Response(JSON.stringify({ error: "method_not_allowed" }), {
      status: 405,
      headers: { "content-type": "application/json; charset=utf-8", "cache-control": "no-store" },
    });
  }

  const target = resolveDesktopUpdateTarget(rawFilename, options.repo);
  if (!target) {
    return new Response(JSON.stringify({ error: "not_found" }), {
      status: 404,
      headers: { "content-type": "application/json; charset=utf-8", "cache-control": "no-store" },
    });
  }

  const hasRange = request.headers.has("range");
  const edgeCache = !hasRange && method === "GET" ? getEdgeCache() : null;
  const cacheUrl = new URL(request.url);
  cacheUrl.search = "";
  const cacheKey = new Request(cacheUrl.toString(), { method: "GET" });

  if (edgeCache) {
    try {
      const cached = await edgeCache.match(cacheKey);
      if (cached) {
        const hitHeaders = new Headers(cached.headers);
        hitHeaders.set("x-backchat-update-cache", "HIT");
        return new Response(cached.body, {
          status: cached.status,
          statusText: cached.statusText,
          headers: hitHeaders,
        });
      }
    } catch {
      // Ignore cache API lookup errors and fetch directly.
    }
  }

  if (options.bucket) {
    const r2Response = await tryServeFromR2(options.bucket, request, method, target);
    if (r2Response) {
      if (edgeCache && r2Response.status === 200) {
        const cachePromise = edgeCache.put(cacheKey, r2Response.clone()).catch(() => {});
        if (options.ctx && typeof options.ctx.waitUntil === "function") {
          options.ctx.waitUntil(cachePromise);
        }
      }
      return r2Response;
    }
  }

  const upstreamHeaders = new Headers({
    "user-agent": "Backchat-Update-Edge/1.0",
  });
  const rangeHeader = request.headers.get("range");
  if (rangeHeader) {
    upstreamHeaders.set("range", rangeHeader);
  }
  const ifNoneMatch = request.headers.get("if-none-match");
  if (ifNoneMatch) {
    upstreamHeaders.set("if-none-match", ifNoneMatch);
  }

  const fetchFn = options.fetchFn ?? fetch;
  const upstreamRes = await fetchFn(target.upstreamUrl, {
    method,
    headers: upstreamHeaders,
    redirect: "follow",
  });

  if (!upstreamRes.ok && upstreamRes.status !== 206 && upstreamRes.status !== 304) {
    return new Response(
      JSON.stringify({
        error: upstreamRes.status === 404 ? "release_asset_not_found" : "upstream_error",
        status: upstreamRes.status,
      }),
      {
        status: upstreamRes.status === 404 ? 404 : 502,
        headers: { "content-type": "application/json; charset=utf-8", "cache-control": "no-store" },
      },
    );
  }

  const responseHeaders = new Headers();
  for (const headerName of [
    "content-type",
    "content-length",
    "content-range",
    "accept-ranges",
    "etag",
    "last-modified",
  ]) {
    const value = upstreamRes.headers.get(headerName);
    if (value) {
      responseHeaders.set(headerName, value);
    }
  }
  if (!responseHeaders.has("accept-ranges") && target.kind === "asset") {
    responseHeaders.set("accept-ranges", "bytes");
  }
  responseHeaders.set("cache-control", cacheControlHeaderFor(target));
  responseHeaders.set("x-content-type-options", "nosniff");
  responseHeaders.set("x-backchat-update-source", "github");
  responseHeaders.set("x-backchat-update-cache", "MISS");

  const finalResponse = new Response(method === "HEAD" ? null : upstreamRes.body, {
    status: upstreamRes.status,
    statusText: upstreamRes.statusText,
    headers: responseHeaders,
  });

  if (edgeCache && upstreamRes.status === 200) {
    const cachePromise = edgeCache.put(cacheKey, finalResponse.clone()).catch(() => {});
    if (options.ctx && typeof options.ctx.waitUntil === "function") {
      options.ctx.waitUntil(cachePromise);
    }
  }

  return finalResponse;
}
