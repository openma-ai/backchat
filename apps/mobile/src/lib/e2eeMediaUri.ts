import { useEffect, useState } from "react";

import { downloadAttachmentForPreview, type AttachmentPreviewFile } from "./attachmentDownload";
import { isE2eeHttpUrl } from "./e2eeHttpUrl";

const MAX_CACHED_E2EE_FILES = 48;

const cachedFiles = new Map<string, AttachmentPreviewFile>();
const inflightDownloads = new Map<string, Promise<AttachmentPreviewFile | null>>();

function getCachedUri(url: string): string | null {
  const existing = cachedFiles.get(url);
  if (!existing) return null;
  // Refresh LRU order.
  cachedFiles.delete(url);
  cachedFiles.set(url, existing);
  return existing.uri;
}

function storeCachedFile(url: string, file: AttachmentPreviewFile): string {
  const previous = cachedFiles.get(url);
  if (previous) {
    previous.dispose();
    cachedFiles.delete(url);
  }
  cachedFiles.set(url, file);
  while (cachedFiles.size > MAX_CACHED_E2EE_FILES) {
    const oldestKey = cachedFiles.keys().next().value;
    if (oldestKey === undefined) break;
    const oldest = cachedFiles.get(oldestKey);
    cachedFiles.delete(oldestKey);
    oldest?.dispose();
  }
  return file.uri;
}

async function resolveE2eeCachedFile(
  url: string,
  name: string,
  mimeType: string,
): Promise<string | null> {
  const immediate = getCachedUri(url);
  if (immediate !== null) return immediate;

  let inflight = inflightDownloads.get(url);
  if (!inflight) {
    const controller = new AbortController();
    inflight = downloadAttachmentForPreview({
      url,
      attachment: { name, mimeType },
      signal: controller.signal,
    });
    inflightDownloads.set(url, inflight);
  }

  try {
    const downloaded = await inflight;
    if (!downloaded) return null;
    const alreadyStored = getCachedUri(url);
    if (alreadyStored !== null) {
      return alreadyStored;
    }
    return storeCachedFile(url, downloaded);
  } finally {
    if (inflightDownloads.get(url) === inflight) {
      inflightDownloads.delete(url);
    }
  }
}

export interface E2eeMediaUriState {
  readonly uri: string | null;
  readonly failed: boolean;
  readonly protected: boolean;
}

/**
 * Resolves remote asset URIs hosted on verified E2EE peers to local cached `file://` URIs fetched
 * through `/api/e2ee/http` so `expo-image` renders thumbnails under strict E2EE mode.
 */
export function useE2eeMediaUri(
  uri: string | null | undefined,
  options?: { readonly name?: string | undefined; readonly mimeType?: string | undefined },
): E2eeMediaUriState {
  const needsE2ee = isE2eeHttpUrl(uri);
  const name = options?.name ?? "image";
  const mimeType = options?.mimeType ?? "application/octet-stream";
  const [state, setState] = useState<{
    readonly sourceUri: string;
    readonly localUri: string | null;
    readonly failed: boolean;
  } | null>(null);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- syncs with E2EE download cache for expo-image local file playback
  useEffect(() => {
    if (!needsE2ee || !uri || getCachedUri(uri) !== null) return;
    let active = true;
    void resolveE2eeCachedFile(uri, name, mimeType).then(
      (localUri) => {
        if (!active) return;
        setState({ sourceUri: uri, localUri, failed: localUri === null });
      },
      () => {
        if (!active) return;
        setState({ sourceUri: uri, localUri: null, failed: true });
      },
    );
    return () => {
      active = false;
    };
  }, [needsE2ee, uri, name, mimeType]);

  if (!needsE2ee) {
    return { uri: uri ?? null, failed: false, protected: false };
  }
  const cached = uri ? getCachedUri(uri) : null;
  if (cached !== null) {
    return { uri: cached, failed: false, protected: true };
  }
  if (state !== null && state.sourceUri === uri) {
    return { uri: state.localUri, failed: state.failed, protected: true };
  }
  return { uri: null, failed: false, protected: true };
}
