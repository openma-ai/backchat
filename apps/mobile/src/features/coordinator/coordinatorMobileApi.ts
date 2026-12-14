import { resolveVerifiedE2eeHttpPeer, wrapFetchWithE2eeHttp } from "@t3tools/client-runtime/rpc";
import { msg } from "gt-react-native";

import { m, type MessageResolver } from "../../i18n/messages";
import type { SavedRemoteConnection } from "../../lib/connection";

const e2eeFetch = wrapFetchWithE2eeHttp(
  (input, init) => globalThis.fetch(input, init),
  resolveVerifiedE2eeHttpPeer,
);

export interface CoordinatorMobileThreadBinding {
  readonly projectId: string;
  readonly threadId: string;
}

export function buildCoordinatorEndpointUrl(baseUrl: string, path: string): string {
  const normalizedBase = baseUrl.trim().replace(/\/+$/, "");
  const normalizedPath = path.startsWith("/") ? path : `/${path}`;
  return `${normalizedBase}${normalizedPath}`;
}

async function signMobileDpopProof(input: {
  readonly method: string;
  readonly url: string;
  readonly accessToken: string;
}): Promise<string> {
  const [{ DpopProof }, Effect, { loadOrCreateProofKey }, { runtime }] = await Promise.all([
    import("@t3tools/client-runtime/relay"),
    import("effect/Effect"),
    import("../cloud/dpop"),
    import("../../lib/runtime"),
  ]);
  return runtime.runPromise(
    Effect.gen(function* () {
      const key = yield* loadOrCreateProofKey();
      return yield* DpopProof.createProof({
        method: input.method,
        url: input.url,
        accessToken: input.accessToken,
        key,
      });
    }),
  );
}

export async function buildCoordinatorAuthHeaders(
  connection: Pick<SavedRemoteConnection, "bearerToken" | "dpopAccessToken">,
  options?: {
    readonly method?: string;
    readonly url?: string;
    readonly signDpopProof?: (input: {
      readonly method: string;
      readonly url: string;
      readonly accessToken: string;
    }) => Promise<string>;
  },
): Promise<Record<string, string>> {
  const headers: Record<string, string> = { "content-type": "application/json" };
  if (connection.bearerToken) {
    headers.authorization = `Bearer ${connection.bearerToken}`;
  } else if (connection.dpopAccessToken) {
    const sign = options?.signDpopProof ?? signMobileDpopProof;
    if (options?.url) {
      headers.authorization = `DPoP ${connection.dpopAccessToken}`;
      headers.dpop = await sign({
        method: (options.method ?? "GET").toUpperCase(),
        url: options.url,
        accessToken: connection.dpopAccessToken,
      });
    } else {
      headers.authorization = `DPoP ${connection.dpopAccessToken}`;
    }
  }
  return headers;
}

async function requestJson<T>(
  connection: SavedRemoteConnection,
  path: string,
  init?: RequestInit,
): Promise<T> {
  const url = buildCoordinatorEndpointUrl(connection.httpBaseUrl, path);
  const method = (init?.method ?? "GET").toUpperCase();
  const authHeaders = await buildCoordinatorAuthHeaders(connection, { method, url });
  const response = await e2eeFetch(url, {
    ...init,
    method,
    headers: {
      ...authHeaders,
      ...(init?.headers as Record<string, string> | undefined),
    },
  });
  const payload = (await response.json().catch(() => ({}))) as { error?: string } & T;
  if (!response.ok) {
    throw new Error(payload.error || `Request failed (${response.status})`);
  }
  return payload;
}

export async function fetchMobileCoordinatorThreads(
  connection: SavedRemoteConnection,
): Promise<{ readonly threads: ReadonlyArray<CoordinatorMobileThreadBinding> }> {
  const payload = await requestJson<{
    readonly threads?: ReadonlyArray<CoordinatorMobileThreadBinding>;
  }>(connection, "/api/coordinator/threads", { method: "GET" });
  if (!Array.isArray(payload.threads)) {
    throw new Error("Invalid coordinator threads response");
  }
  return { threads: payload.threads };
}

export function ensureMobileCoordinatorThread(
  connection: SavedRemoteConnection,
  input: { readonly projectId: string },
): Promise<{
  readonly ok: boolean;
  readonly threadId: string;
  readonly created: boolean;
  readonly archived: boolean;
}> {
  return requestJson(connection, "/api/coordinator/thread/ensure", {
    method: "POST",
    body: JSON.stringify(input),
  });
}

const OFFLINE_ERROR_PATTERN =
  /tunnel_offline|environment_offline|\boffline\b|failed to fetch|network request failed|networkerror|econnrefused|enotfound|etimedout|timed out|timeout|aborted|\b50[234]\b|bad gateway|service unavailable|gateway timeout/i;
const AUTH_ERROR_PATTERN = /\b401\b|\b403\b|unauthorized|forbidden/i;
const NOT_FOUND_ERROR_PATTERN = /\b404\b|not found/i;
const RAW_ERROR_CODE_PATTERN = /^[a-z0-9_]+$/;
const GENERIC_HTTP_ERROR_PATTERN = /^request failed \(\d+\)$/i;

export function formatCoordinatorOpenError(error: unknown, resolve: MessageResolver = m): string {
  const raw =
    error instanceof Error ? error.message.trim() : typeof error === "string" ? error.trim() : "";
  if (raw.length === 0) {
    return resolve(msg("Couldn't open Coordinator right now. Try again in a moment."));
  }
  if (OFFLINE_ERROR_PATTERN.test(raw)) {
    return resolve(msg("This machine is currently offline. Reconnect to open its Coordinator."));
  }
  if (AUTH_ERROR_PATTERN.test(raw)) {
    return resolve(msg("Your session expired or lacks permission to open this Coordinator."));
  }
  if (NOT_FOUND_ERROR_PATTERN.test(raw)) {
    return resolve(
      msg("Coordinator isn't available on this machine yet. Update T3 Code on the host to use it."),
    );
  }
  if (RAW_ERROR_CODE_PATTERN.test(raw) || GENERIC_HTTP_ERROR_PATTERN.test(raw)) {
    return resolve(msg("Couldn't open Coordinator right now. Try again in a moment."));
  }
  return raw;
}
