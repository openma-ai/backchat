const DEFAULT_DESKTOP_UPDATE_REPO = "openma-ai/backchat";
const MANIFEST_CACHE_TTL_SECONDS = 60;
const MANIFEST_STALE_WHILE_REVALIDATE_SECONDS = 300;
const IMMUTABLE_ASSET_MAX_AGE_SECONDS = 31_536_000;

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

export async function handleDesktopUpdateRequest(
  request: Request,
  rawFilename: string,
  options: {
    readonly repo?: string;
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
      // Ignore cache API lookup errors and fetch upstream directly.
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
  responseHeaders.set(
    "cache-control",
    target.immutable
      ? `public, max-age=${IMMUTABLE_ASSET_MAX_AGE_SECONDS}, immutable`
      : `public, max-age=${MANIFEST_CACHE_TTL_SECONDS}, stale-while-revalidate=${MANIFEST_STALE_WHILE_REVALIDATE_SECONDS}`,
  );
  responseHeaders.set("x-content-type-options", "nosniff");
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
