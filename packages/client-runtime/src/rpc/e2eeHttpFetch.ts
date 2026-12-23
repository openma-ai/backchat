import {
  encodeBase64Url,
  sealE2eeHttpRequest,
  unsealE2eeHttpResponse,
  type E2eeHttpEnvelopeVersion,
  type VerifiedE2eeIdentityBundle,
} from "@t3tools/shared/e2eeChannel";
import { isLocalLoopbackHost } from "@t3tools/shared/hostClassification";

const textEncoder = new TextEncoder();
const textDecoder = new TextDecoder();

export const E2EE_HTTP_ENVELOPE_PATH = "/api/e2ee/http";
export const LEGACY_E2EE_HTTP_ENVELOPE_PATH = "/api/tunnel/e2ee/http";
export const E2EE_HTTP_LANE_HEADER = "x-backchat-lane";

const WELL_KNOWN_ENVIRONMENT_PATH = "/.well-known/t3/environment";
const E2EE_BYPASS_PREFIXES = ["/api/e2ee", "/api/tunnel/e2ee"] as const;
const BULK_INNER_PATH_PREFIXES = ["/api/assets/", "/assets/"] as const;
const NULL_BODY_STATUSES = new Set([101, 204, 205, 304]);
const RETRYABLE_OUTER_STATUSES = new Set([502, 503]);
const DEFAULT_IDEMPOTENT_RETRY_DELAYS_MS: ReadonlyArray<number> = [300, 900];

const BASE64_DECODE_TABLE = (() => {
  const alphabet = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
  const table = new Int16Array(128);
  table.fill(-1);
  for (let i = 0; i < alphabet.length; i += 1) {
    table[alphabet.charCodeAt(i)] = i;
  }
  return table;
})();

export interface E2eeHttpPeer {
  readonly environmentId: string;
  readonly serverHttpX25519Pub32: Uint8Array;
  readonly fingerprint?: string | undefined;
}

export type E2eeHttpPeerResolver = (
  url: URL,
) => E2eeHttpPeer | null | undefined | Promise<E2eeHttpPeer | null | undefined>;

interface OriginCompatState {
  legacyPath: boolean;
  legacyVersion: boolean;
}

const verifiedPeersByOrigin = new Map<string, E2eeHttpPeer>();
const compatByOrigin = new Map<string, OriginCompatState>();

export function registerVerifiedE2eeHttpPeer(input: {
  readonly httpBaseUrl: string;
  readonly environmentId: string;
  readonly verified: Pick<VerifiedE2eeIdentityBundle, "fingerprint" | "httpX25519Pub">;
}): void {
  let parsed: URL;
  try {
    parsed = new URL(input.httpBaseUrl);
  } catch {
    return;
  }
  if (parsed.protocol !== "http:" && parsed.protocol !== "https:") {
    return;
  }
  if (isLocalLoopbackHost(parsed.hostname)) {
    return;
  }
  verifiedPeersByOrigin.set(parsed.origin, {
    environmentId: input.environmentId,
    serverHttpX25519Pub32: input.verified.httpX25519Pub.slice(),
    fingerprint: input.verified.fingerprint,
  });
}

export function unregisterVerifiedE2eeHttpPeerByOrigin(httpBaseUrl: string): void {
  try {
    const parsed = new URL(httpBaseUrl);
    verifiedPeersByOrigin.delete(parsed.origin);
    compatByOrigin.delete(parsed.origin);
  } catch {
    // Ignore invalid URLs.
  }
}

export function unregisterVerifiedE2eeHttpPeerByEnvironment(environmentId: string): void {
  for (const [origin, peer] of verifiedPeersByOrigin.entries()) {
    if (peer.environmentId === environmentId) {
      verifiedPeersByOrigin.delete(origin);
      compatByOrigin.delete(origin);
    }
  }
}

export function resolveVerifiedE2eeHttpPeer(url: URL): E2eeHttpPeer | null {
  if (isLocalLoopbackHost(url.hostname)) {
    return null;
  }
  return verifiedPeersByOrigin.get(url.origin) ?? null;
}

export function clearVerifiedE2eeHttpPeers(): void {
  verifiedPeersByOrigin.clear();
  compatByOrigin.clear();
}

function decodeBase64Char(str: string, index: number): number {
  const code = str.charCodeAt(index);
  if (code >= 128) {
    throw new RangeError("Invalid base64 character.");
  }
  const value = BASE64_DECODE_TABLE[code]!;
  if (value < 0) {
    throw new RangeError("Invalid base64 character.");
  }
  return value;
}

export function decodeBase64Any(input: string): Uint8Array {
  const normalized = input
    .replace(/\s+/g, "")
    .replace(/-/g, "+")
    .replace(/_/g, "/")
    .replace(/=+$/, "");
  if (normalized.length === 0) {
    return new Uint8Array(0);
  }
  const mod = normalized.length % 4;
  if (mod === 1) {
    throw new RangeError("Invalid base64 string length.");
  }
  const fullGroups = Math.floor(normalized.length / 4);
  const outLen = fullGroups * 3 + (mod === 2 ? 1 : mod === 3 ? 2 : 0);
  const out = new Uint8Array(outLen);

  let inIdx = 0;
  let outIdx = 0;
  for (let g = 0; g < fullGroups; g += 1) {
    const a = decodeBase64Char(normalized, inIdx);
    const b = decodeBase64Char(normalized, inIdx + 1);
    const c = decodeBase64Char(normalized, inIdx + 2);
    const d = decodeBase64Char(normalized, inIdx + 3);
    inIdx += 4;
    const n = (a << 18) | (b << 12) | (c << 6) | d;
    out[outIdx++] = (n >>> 16) & 0xff;
    out[outIdx++] = (n >>> 8) & 0xff;
    out[outIdx++] = n & 0xff;
  }

  if (mod === 2) {
    const a = decodeBase64Char(normalized, inIdx);
    const b = decodeBase64Char(normalized, inIdx + 1);
    out[outIdx] = ((a << 2) | (b >>> 4)) & 0xff;
  } else if (mod === 3) {
    const a = decodeBase64Char(normalized, inIdx);
    const b = decodeBase64Char(normalized, inIdx + 1);
    const c = decodeBase64Char(normalized, inIdx + 2);
    const n = (a << 10) | (b << 4) | (c >>> 2);
    out[outIdx++] = (n >>> 8) & 0xff;
    out[outIdx] = n & 0xff;
  }

  return out;
}

function shouldBypassE2eeHttpPath(pathname: string): boolean {
  if (pathname === WELL_KNOWN_ENVIRONMENT_PATH) {
    return true;
  }
  return E2EE_BYPASS_PREFIXES.some(
    (prefix) => pathname === prefix || pathname.startsWith(`${prefix}/`),
  );
}

function isIdempotentHttpMethod(method: string): boolean {
  return method === "GET" || method === "HEAD";
}

function selectOuterLaneHeader(method: string, pathname: string): "bulk" | undefined {
  if (!isIdempotentHttpMethod(method)) {
    return undefined;
  }
  const lower = pathname.toLowerCase();
  return BULK_INNER_PATH_PREFIXES.some((prefix) => lower.startsWith(prefix)) ? "bulk" : undefined;
}

function isAbortError(error: unknown, signal: AbortSignal | undefined): boolean {
  if (signal?.aborted) {
    return true;
  }
  return error instanceof Error && error.name === "AbortError";
}

function sleepWithAbort(ms: number, signal: AbortSignal | undefined): Promise<void> {
  if (ms <= 0) {
    if (signal?.aborted) {
      return Promise.reject(signal.reason ?? new DOMException("Aborted", "AbortError"));
    }
    return Promise.resolve();
  }
  return new Promise((resolve, reject) => {
    if (signal?.aborted) {
      reject(signal.reason ?? new DOMException("Aborted", "AbortError"));
      return;
    }
    const onAbort = () => {
      clearTimeout(timer);
      reject(signal?.reason ?? new DOMException("Aborted", "AbortError"));
    };
    // oxlint-disable-next-line effecttsgo/global-timers -- Plain fetch wrapper has no Effect runtime; abort-aware timer backs idempotent retry backoff.
    const timer = setTimeout(() => {
      signal?.removeEventListener("abort", onAbort);
      resolve();
    }, ms);
    signal?.addEventListener("abort", onAbort, { once: true });
  });
}

function parseRequestUrl(input: RequestInfo | URL): URL | null {
  const raw =
    typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
  try {
    const url = new URL(raw);
    if (url.protocol !== "http:" && url.protocol !== "https:") {
      return null;
    }
    return url;
  } catch {
    return null;
  }
}

function toArrayBuffer(bytes: Uint8Array): ArrayBuffer {
  const copy = new Uint8Array(bytes.byteLength);
  copy.set(bytes);
  return copy.buffer;
}

async function extractRequestBodyBytes(
  input: RequestInfo | URL,
  init: RequestInit | undefined,
  method: string,
  headers: Headers,
): Promise<Uint8Array | undefined> {
  const body = init?.body;
  if (body !== undefined) {
    if (body === null) {
      return undefined;
    }
    if (typeof body === "string") {
      return textEncoder.encode(body);
    }
    if (body instanceof Uint8Array) {
      return body;
    }
    if (body instanceof ArrayBuffer) {
      return new Uint8Array(body);
    }
    if (ArrayBuffer.isView(body)) {
      return new Uint8Array(body.buffer, body.byteOffset, body.byteLength);
    }
    if (typeof URLSearchParams !== "undefined" && body instanceof URLSearchParams) {
      if (!headers.has("content-type")) {
        headers.set("content-type", "application/x-www-form-urlencoded;charset=UTF-8");
      }
      return textEncoder.encode(body.toString());
    }
    const synthetic = new Response(body);
    const syntheticContentType = synthetic.headers.get("content-type");
    if (syntheticContentType && !headers.has("content-type")) {
      headers.set("content-type", syntheticContentType);
    }
    const buffer = await synthetic.arrayBuffer();
    return new Uint8Array(buffer);
  }

  if (
    typeof Request !== "undefined" &&
    input instanceof Request &&
    method !== "GET" &&
    method !== "HEAD"
  ) {
    const buffer = await input.clone().arrayBuffer();
    return buffer.byteLength > 0 ? new Uint8Array(buffer) : undefined;
  }

  return undefined;
}

function isUtf8TextContentType(contentType: string | null): boolean {
  if (!contentType) {
    return false;
  }
  const [rawMime = "", ...params] = contentType.split(";");
  const mime = rawMime.trim().toLowerCase();
  const isJsonOrText =
    mime === "application/json" ||
    mime.endsWith("+json") ||
    mime.startsWith("text/") ||
    mime === "application/javascript" ||
    mime === "application/xml" ||
    mime.endsWith("+xml");
  if (!isJsonOrText) {
    return false;
  }
  for (const param of params) {
    const [rawKey, rawValue] = param.split("=", 2);
    if (rawKey?.trim().toLowerCase() === "charset") {
      const charset = rawValue
        ?.trim()
        .replace(/^["']|["']$/g, "")
        .toLowerCase();
      return charset === "utf-8" || charset === "utf8";
    }
  }
  return true;
}

export interface WrapFetchWithE2eeHttpOptions {
  readonly retryDelaysMs?: ReadonlyArray<number> | undefined;
}

export function wrapFetchWithE2eeHttp(
  fetchFn: typeof globalThis.fetch,
  resolvePeer: E2eeHttpPeerResolver = resolveVerifiedE2eeHttpPeer,
  options?: WrapFetchWithE2eeHttpOptions,
): typeof globalThis.fetch {
  const retryDelaysMs = options?.retryDelaysMs ?? DEFAULT_IDEMPOTENT_RETRY_DELAYS_MS;

  const wrapped = async (input: RequestInfo | URL, init?: RequestInit): Promise<Response> => {
    const url = parseRequestUrl(input);
    if (
      url === null ||
      isLocalLoopbackHost(url.hostname) ||
      shouldBypassE2eeHttpPath(url.pathname)
    ) {
      return fetchFn(input, init);
    }

    const peer = await resolvePeer(url);
    if (!peer) {
      return fetchFn(input, init);
    }

    const isRequestInput = typeof Request !== "undefined" && input instanceof Request;
    const method = (init?.method ?? (isRequestInput ? input.method : "GET")).toUpperCase();
    const headers = new Headers(isRequestInput ? input.headers : undefined);
    if (init?.headers !== undefined) {
      const override = new Headers(init.headers);
      override.forEach((value, key) => {
        headers.set(key, value);
      });
    }

    const bodyBytes = await extractRequestBodyBytes(input, init, method, headers);
    const headerEntries: Array<readonly [string, string]> = [];
    headers.forEach((value, key) => {
      headerEntries.push([key, value]);
    });

    const signal = init?.signal ?? (isRequestInput ? input.signal : undefined);
    const innerPath = `${url.pathname}${url.search}`;
    const outerLane = selectOuterLaneHeader(method, url.pathname);
    const maxTransientRetries = isIdempotentHttpMethod(method) ? retryDelaysMs.length : 0;

    let transientAttempt = 0;
    let compatDowngrades = 0;

    while (true) {
      const compat = compatByOrigin.get(url.origin);
      const envelopePath = compat?.legacyPath
        ? LEGACY_E2EE_HTTP_ENVELOPE_PATH
        : E2EE_HTTP_ENVELOPE_PATH;
      const envelopeVersion: E2eeHttpEnvelopeVersion = compat?.legacyVersion ? 1 : 2;

      const sealed = sealE2eeHttpRequest({
        serverHttpX25519Pub32: peer.serverHttpX25519Pub32,
        environmentId: peer.environmentId,
        version: envelopeVersion,
        request:
          envelopeVersion === 2
            ? {
                method,
                path: innerPath,
                headers: headerEntries,
                ...(bodyBytes !== undefined && bodyBytes.byteLength > 0 ? { bodyBytes } : {}),
              }
            : {
                method,
                path: innerPath,
                headers: headerEntries,
                ...(bodyBytes !== undefined && bodyBytes.byteLength > 0
                  ? { bodyBase64: encodeBase64Url(bodyBytes) }
                  : {}),
              },
      });

      const outerHeaders: Record<string, string> = {
        "content-type": "application/octet-stream",
        ...(outerLane !== undefined ? { [E2EE_HTTP_LANE_HEADER]: outerLane } : {}),
      };

      try {
        let outerResponse: Response;
        try {
          outerResponse = await fetchFn(`${url.origin}${envelopePath}`, {
            method: "POST",
            headers: outerHeaders,
            body: toArrayBuffer(sealed.envelope),
            credentials: "omit",
            ...(signal !== undefined ? { signal } : {}),
          });
        } catch (error) {
          if (transientAttempt < maxTransientRetries && !isAbortError(error, signal)) {
            const delayMs = retryDelaysMs[transientAttempt] ?? 0;
            transientAttempt += 1;
            await sleepWithAbort(delayMs, signal);
            continue;
          }
          throw error;
        }

        // Transparent downgrade when speaking to an older server that only exposes the legacy path or v1 envelope.
        if (
          compatDowngrades < 2 &&
          !compat?.legacyPath &&
          (outerResponse.status === 404 || outerResponse.status === 403)
        ) {
          void outerResponse.body?.cancel().catch(() => undefined);
          compatByOrigin.set(url.origin, { legacyPath: true, legacyVersion: true });
          compatDowngrades += 1;
          continue;
        }
        if (compatDowngrades < 2 && envelopeVersion === 2 && outerResponse.status === 400) {
          const text = await outerResponse
            .clone()
            .text()
            .catch(() => "");
          if (text.includes("invalid_envelope")) {
            void outerResponse.body?.cancel().catch(() => undefined);
            compatByOrigin.set(url.origin, {
              legacyPath: compat?.legacyPath ?? false,
              legacyVersion: true,
            });
            compatDowngrades += 1;
            continue;
          }
        }

        if (
          transientAttempt < maxTransientRetries &&
          RETRYABLE_OUTER_STATUSES.has(outerResponse.status)
        ) {
          void outerResponse.body?.cancel().catch(() => undefined);
          const delayMs = retryDelaysMs[transientAttempt] ?? 0;
          transientAttempt += 1;
          await sleepWithAbort(delayMs, signal);
          continue;
        }

        if (!outerResponse.ok) {
          return outerResponse;
        }

        const encryptedResponseBytes = new Uint8Array(await outerResponse.arrayBuffer());
        const unsealed = unsealE2eeHttpResponse({
          envelope: encryptedResponseBytes,
          resKey: sealed.resKey,
          resNonce: sealed.resNonce,
          expectedRequestNonce: sealed.requestNonce,
        });

        const restoredHeaders = new Headers();
        for (const [key, value] of unsealed.headers) {
          try {
            restoredHeaders.append(key, value);
          } catch {
            // Skip invalid or forbidden response headers cleanly.
          }
        }

        let responseBody: BodyInit | null = null;
        if (!NULL_BODY_STATUSES.has(unsealed.status)) {
          const decodedBytes =
            unsealed.bodyBytes !== undefined
              ? unsealed.bodyBytes
              : unsealed.bodyBase64 !== undefined
                ? decodeBase64Any(unsealed.bodyBase64)
                : null;
          if (decodedBytes !== null) {
            // React Native's whatwg-fetch decodes ArrayBuffer bodies as Latin-1 in .text()/.json().
            responseBody = isUtf8TextContentType(restoredHeaders.get("content-type"))
              ? textDecoder.decode(decodedBytes)
              : toArrayBuffer(decodedBytes);
          }
        }

        return new Response(responseBody, {
          status: unsealed.status,
          headers: restoredHeaders,
        });
      } finally {
        sealed.resKey.fill(0);
        sealed.resNonce.fill(0);
      }
    }
  };

  return wrapped as typeof globalThis.fetch;
}

export const e2eeFetch: typeof globalThis.fetch = wrapFetchWithE2eeHttp(
  // oxlint-disable-next-line effecttsgo/global-fetch -- Shared drop-in fetch wrapper delegates to globalThis.fetch for non-Effect callers.
  (input, init) => globalThis.fetch(input, init),
  resolveVerifiedE2eeHttpPeer,
);
