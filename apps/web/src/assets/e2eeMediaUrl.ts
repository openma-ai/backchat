import { e2eeFetch, resolveVerifiedE2eeHttpPeer } from "@t3tools/client-runtime/rpc";
import { useEffect, useState } from "react";

const MAX_CACHED_BLOB_URLS = 64;

interface CachedBlobEntry {
  readonly blobUrl: string;
  refCount: number;
}

const blobCache = new Map<string, CachedBlobEntry>();
const inflightLoads = new Map<string, Promise<string>>();

export function isE2eeProtectedMediaUrl(src: string | null | undefined): boolean {
  if (!src) return false;
  try {
    const parsed = new URL(src);
    if (parsed.protocol !== "http:" && parsed.protocol !== "https:") return false;
    return resolveVerifiedE2eeHttpPeer(parsed) !== null;
  } catch {
    return false;
  }
}

function evictOverflowCache(): void {
  if (blobCache.size <= MAX_CACHED_BLOB_URLS) return;
  for (const [key, entry] of blobCache) {
    if (blobCache.size <= MAX_CACHED_BLOB_URLS) break;
    if (entry.refCount > 0) continue;
    blobCache.delete(key);
    URL.revokeObjectURL(entry.blobUrl);
  }
}

function retainCachedBlob(src: string): string | null {
  const existing = blobCache.get(src);
  if (!existing) return null;
  // Refresh LRU order.
  blobCache.delete(src);
  blobCache.set(src, existing);
  existing.refCount += 1;
  return existing.blobUrl;
}

function releaseCachedBlob(src: string): void {
  const existing = blobCache.get(src);
  if (!existing) return;
  existing.refCount = Math.max(0, existing.refCount - 1);
  evictOverflowCache();
}

async function loadE2eeBlobUrl(src: string, forceReload: boolean): Promise<string> {
  if (forceReload) {
    const existing = blobCache.get(src);
    if (existing && existing.refCount === 0) {
      blobCache.delete(src);
      URL.revokeObjectURL(existing.blobUrl);
    }
  } else {
    const cached = blobCache.get(src);
    if (cached) return cached.blobUrl;
    const inflight = inflightLoads.get(src);
    if (inflight) return inflight;
  }

  const request = (async () => {
    const response = await e2eeFetch(src);
    if (!response.ok) {
      throw new Error(`E2EE media fetch failed (${response.status})`);
    }
    const blob = await response.blob();
    const blobUrl = URL.createObjectURL(blob);
    const previous = blobCache.get(src);
    if (previous) {
      if (previous.refCount === 0) {
        URL.revokeObjectURL(previous.blobUrl);
        blobCache.delete(src);
      } else {
        // Keep the actively referenced entry alive and discard the duplicate blob.
        URL.revokeObjectURL(blobUrl);
        return previous.blobUrl;
      }
    }
    blobCache.set(src, { blobUrl, refCount: 0 });
    evictOverflowCache();
    return blobUrl;
  })();

  inflightLoads.set(src, request);
  try {
    return await request;
  } finally {
    if (inflightLoads.get(src) === request) {
      inflightLoads.delete(src);
    }
  }
}

export function resetE2eeMediaCacheForTests(): void {
  for (const entry of blobCache.values()) {
    URL.revokeObjectURL(entry.blobUrl);
  }
  blobCache.clear();
  inflightLoads.clear();
}

export interface E2eeMediaSrcState {
  readonly resolvedSrc: string | null;
  readonly failed: boolean;
  readonly protected: boolean;
}

/**
 * Transparently fetches remote assets through E2EE HTTP when the URL targets a verified E2EE peer,
 * returning a cached `blob:` URL so `<img>` and `<video>` work even under strict E2EE mode.
 * Non-E2EE, loopback, `data:`, and `blob:` URLs pass through synchronously with zero overhead.
 */
function peekCachedBlob(src: string): string | null {
  return blobCache.get(src)?.blobUrl ?? null;
}

export function useE2eeMediaSrc(src: string | null | undefined, attempt = 0): E2eeMediaSrcState {
  const needsE2ee = isE2eeProtectedMediaUrl(src);
  const [state, setState] = useState<{
    readonly src: string;
    readonly attempt: number;
    readonly blobUrl: string | null;
    readonly failed: boolean;
  } | null>(null);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- syncs with E2EE media fetch and ref-counted blob URL lifecycle
  useEffect(() => {
    if (!needsE2ee || !src) return;
    let active = true;
    let retained = false;

    if (attempt === 0) {
      const immediate = retainCachedBlob(src);
      if (immediate !== null) {
        retained = true;
        return () => {
          active = false;
          if (retained) releaseCachedBlob(src);
        };
      }
    }

    void loadE2eeBlobUrl(src, attempt > 0).then(
      () => {
        if (!active) return;
        const retainedUrl = retainCachedBlob(src);
        if (retainedUrl !== null) {
          retained = true;
          setState({ src, attempt, blobUrl: retainedUrl, failed: false });
        } else {
          setState({ src, attempt, blobUrl: null, failed: true });
        }
      },
      () => {
        if (!active) return;
        setState({ src, attempt, blobUrl: null, failed: true });
      },
    );

    return () => {
      active = false;
      if (retained) releaseCachedBlob(src);
    };
  }, [needsE2ee, src, attempt]);

  if (!needsE2ee) {
    return { resolvedSrc: src ?? null, failed: false, protected: false };
  }
  if (attempt === 0 && src) {
    const cached = peekCachedBlob(src);
    if (cached !== null) {
      return { resolvedSrc: cached, failed: false, protected: true };
    }
  }
  if (state !== null && state.src === src && state.attempt === attempt) {
    return { resolvedSrc: state.blobUrl, failed: state.failed, protected: true };
  }
  return { resolvedSrc: null, failed: false, protected: true };
}
