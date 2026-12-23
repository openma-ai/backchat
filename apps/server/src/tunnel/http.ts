// oxlint-disable effecttsgo/node-builtin-import, effecttsgo/global-fetch-in-effect, effecttsgo/global-json-in-effect -- Dispatches local loopback HTTP for sealed E2EE requests and proxies P2P offer signaling JSON to backchat-tunnel relay.
import * as NodeHttp from "node:http";
import * as NodeOS from "node:os";
import { AuthAccessReadScope, AuthAccessWriteScope } from "@t3tools/contracts";
import {
  RelayDeviceRegistrationRequest,
  RelayLiveActivityRegistrationRequest,
} from "@t3tools/contracts/relay";
import {
  deriveHttpX25519KeyPair,
  E2eeVerificationError,
  sealE2eeHttpResponse,
  unsealE2eeHttpRequest,
} from "@t3tools/shared/e2eeChannel";
import * as Clock from "effect/Clock";
import * as Config from "effect/Config";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import * as Stream from "effect/Stream";
import { HttpRouter, HttpServer, HttpServerRequest, HttpServerResponse } from "effect/http";

import * as EnvironmentAuth from "../auth/EnvironmentAuth.ts";
import * as ServerConfig from "../config.ts";
import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import { loopbackUrlHostForAddress } from "../startupAccess.ts";
import { sanitizeLocalRequestPath } from "./BackchatTunnelProtocol.ts";
import {
  buildE2eePairingUrl,
  createServerE2eeSession,
  getOrCreateBackchatE2eeIdentity,
  signBackchatNodePopHeaders,
} from "./BackchatE2eeIdentity.ts";
import {
  fetchBackchatPushSnapshot,
  forwardLiveActivityRegistration,
  forwardPushDeviceRegistration,
  forwardPushDeviceUnregistration,
  type BackchatPushForwardResult,
  type BackchatPushSnapshotResult,
} from "./BackchatPushBridge.ts";
import {
  getBackchatTunnelMetrics,
  isBackchatTunnelConnected,
  triggerBackchatTunnelReconcile,
} from "./BackchatTunnelLayer.ts";
import {
  DEFAULT_BACKCHAT_TUNNEL_RELAY_URL,
  fetchBackchatTunnelPolicy,
  readPersistedTunnelConfig,
  registerWithBackchatTunnel,
  removePersistedTunnelConfig,
  rotateBackchatTunnelToken,
  writePersistedTunnelConfig,
} from "./BackchatTunnelState.ts";

const NO_STORE = { "cache-control": "no-store" } as const;
const MAX_E2EE_HTTP_ENVELOPE_BYTES = 16 * 1024 * 1024;
const MAX_E2EE_HTTP_RESPONSE_BYTES = 32 * 1024 * 1024;
const E2EE_HTTP_REPLAY_TTL_MS = 5 * 60 * 1_000;
const E2EE_HTTP_REPLAY_MAX_ENTRIES = 16_384;

const ALLOWED_INNER_HTTP_METHODS = new Set([
  "GET",
  "HEAD",
  "POST",
  "PUT",
  "PATCH",
  "DELETE",
  "OPTIONS",
]);

const INNER_HOP_BY_HOP_REQUEST_HEADERS = new Set([
  "accept-encoding",
  "connection",
  "content-length",
  "host",
  "keep-alive",
  "proxy-authenticate",
  "proxy-authorization",
  "proxy-connection",
  "te",
  "trailer",
  "transfer-encoding",
  "upgrade",
  "x-forwarded-host",
  "x-forwarded-proto",
]);

const INNER_HOP_BY_HOP_RESPONSE_HEADERS = new Set([
  "connection",
  "keep-alive",
  "proxy-authenticate",
  "proxy-authorization",
  "proxy-connection",
  "te",
  "trailer",
  "transfer-encoding",
  "upgrade",
]);

const decodePushDeviceRequest = Schema.decodeUnknownOption(RelayDeviceRegistrationRequest);
const decodeLiveActivityRequest = Schema.decodeUnknownOption(RelayLiveActivityRegistrationRequest);
const E2eeHandshakeRequestSchema = Schema.Struct({
  v: Schema.Literal(1),
  t: Schema.Literal("e2ee_hello"),
  clientX25519Pub: Schema.String,
  clientNonce: Schema.String,
});
const decodeE2eeHandshakeRequest = Schema.decodeUnknownOption(E2eeHandshakeRequestSchema);
const E2eePolicyRequestSchema = Schema.Struct({
  strictE2eeOnly: Schema.Boolean,
});
const decodeE2eePolicyRequest = Schema.decodeUnknownOption(E2eePolicyRequestSchema);

class TunnelHttpOperationError extends Schema.TaggedError<TunnelHttpOperationError>()(
  "TunnelHttpOperationError",
  { detail: Schema.String },
) {}

class E2eeHttpPayloadTooLargeError extends Schema.TaggedError<E2eeHttpPayloadTooLargeError>()(
  "E2eeHttpPayloadTooLargeError",
  {},
) {}

class E2eeHttpLoopbackError extends Schema.TaggedError<E2eeHttpLoopbackError>()(
  "E2eeHttpLoopbackError",
  { detail: Schema.String },
) {}

class E2eeHttpReplayCache {
  private readonly seen = new Map<string, number>();

  checkAndRecord(nonceId: string, nowMs: number): boolean {
    const existingExpiry = this.seen.get(nonceId);
    if (existingExpiry !== undefined) {
      if (existingExpiry > nowMs) {
        return false;
      }
      this.seen.delete(nonceId);
    }
    if (this.seen.size >= E2EE_HTTP_REPLAY_MAX_ENTRIES) {
      for (const [key, expiresAt] of this.seen) {
        if (expiresAt <= nowMs) {
          this.seen.delete(key);
        }
      }
      while (this.seen.size >= E2EE_HTTP_REPLAY_MAX_ENTRIES) {
        const oldestKey = this.seen.keys().next().value;
        if (oldestKey === undefined) {
          break;
        }
        this.seen.delete(oldestKey);
      }
    }
    this.seen.set(nonceId, nowMs + E2EE_HTTP_REPLAY_TTL_MS);
    return true;
  }
}

function validateInnerHttpPath(
  rawPath: string,
):
  | { readonly ok: true; readonly safePath: string }
  | { readonly ok: false; readonly status: number; readonly error: string } {
  const safePath = sanitizeLocalRequestPath(rawPath);
  if (!safePath) {
    return { ok: false, status: 400, error: "invalid_inner_path" };
  }
  const pathOnly = safePath.split("?")[0] ?? safePath;
  for (const segment of pathOnly.split("/")) {
    if (segment === "..") {
      return { ok: false, status: 400, error: "invalid_inner_path" };
    }
    try {
      if (decodeURIComponent(segment) === "..") {
        return { ok: false, status: 400, error: "invalid_inner_path" };
      }
    } catch {
      return { ok: false, status: 400, error: "invalid_inner_path" };
    }
  }
  let parsed: URL;
  try {
    parsed = new URL(safePath, "http://127.0.0.1");
  } catch {
    return { ok: false, status: 400, error: "invalid_inner_path" };
  }
  const normalizedPathname = parsed.pathname.toLowerCase();
  if (
    normalizedPathname === "/api/e2ee/http" ||
    normalizedPathname.startsWith("/api/e2ee/http/") ||
    normalizedPathname === "/api/tunnel/e2ee/http" ||
    normalizedPathname.startsWith("/api/tunnel/e2ee/http/")
  ) {
    return { ok: false, status: 403, error: "recursive_e2ee_path" };
  }
  return { ok: true, safePath };
}

function decodeInnerBodyBase64(bodyBase64: string | undefined): Uint8Array | null {
  if (bodyBase64 === undefined || bodyBase64.length === 0) {
    return new Uint8Array(0);
  }
  const trimmed = bodyBase64.trim();
  if (!/^[A-Za-z0-9+/_-]*={0,2}$/.test(trimmed)) {
    return null;
  }
  const normalized = trimmed.replace(/-/g, "+").replace(/_/g, "/");
  const padLen = (4 - (normalized.length % 4)) % 4;
  if (padLen === 3) {
    return null;
  }
  const buf = Buffer.from(normalized + "=".repeat(padLen), "base64");
  return new Uint8Array(buf.buffer, buf.byteOffset, buf.byteLength);
}

function buildLoopbackHeaders(
  innerHeaders: ReadonlyArray<readonly [string, string]>,
  outerRequest: HttpServerRequest.HttpServerRequest,
  method: string,
  bodyByteLength: number,
): Record<string, string | Array<string>> {
  const headers: Record<string, string | Array<string>> = {};
  for (const [rawName, value] of innerHeaders) {
    const name = rawName.toLowerCase();
    if (!name || INNER_HOP_BY_HOP_REQUEST_HEADERS.has(name)) {
      continue;
    }
    const existing = headers[name];
    if (existing === undefined) {
      headers[name] = value;
    } else if (Array.isArray(existing)) {
      existing.push(value);
    } else {
      headers[name] = [existing, value];
    }
  }
  const outerHost = outerRequest.headers.host;
  if (typeof outerHost === "string" && outerHost.trim().length > 0) {
    headers.host = outerHost;
  }
  const outerForwardedProto = outerRequest.headers["x-forwarded-proto"];
  if (typeof outerForwardedProto === "string" && outerForwardedProto.trim().length > 0) {
    headers["x-forwarded-proto"] = outerForwardedProto;
  } else if (outerRequest.protocol === "https") {
    headers["x-forwarded-proto"] = "https";
  }
  const outerForwardedHost = outerRequest.headers["x-forwarded-host"];
  if (typeof outerForwardedHost === "string" && outerForwardedHost.trim().length > 0) {
    headers["x-forwarded-host"] = outerForwardedHost;
  }
  if (bodyByteLength > 0 && method !== "GET" && method !== "HEAD") {
    headers["content-length"] = String(bodyByteLength);
  }
  return headers;
}

function collectInnerResponseHeaders(
  rawHeaders: ReadonlyArray<string>,
): Array<readonly [string, string]> {
  const out: Array<readonly [string, string]> = [];
  for (let i = 0; i + 1 < rawHeaders.length; i += 2) {
    const name = rawHeaders[i]?.toLowerCase() ?? "";
    const value = rawHeaders[i + 1] ?? "";
    if (!name || INNER_HOP_BY_HOP_RESPONSE_HEADERS.has(name)) {
      continue;
    }
    out.push([name, value]);
  }
  return out;
}

const readBoundedRequestBytes = Effect.fn("tunnel.http.readBoundedRequestBytes")(function* (
  request: HttpServerRequest.HttpServerRequest,
  maxBytes: number,
) {
  const contentLengthHeader = request.headers["content-length"];
  if (contentLengthHeader !== undefined) {
    const declaredLength = Number(contentLengthHeader);
    if (Number.isFinite(declaredLength) && declaredLength > maxBytes) {
      return yield* new E2eeHttpPayloadTooLargeError({});
    }
  }
  const collected = yield* request.stream.pipe(
    Stream.runFoldEffect<
      { readonly chunks: Array<Uint8Array>; totalBytes: number },
      Uint8Array,
      E2eeHttpPayloadTooLargeError,
      never
    >(
      () => ({ chunks: [], totalBytes: 0 }),
      (acc, chunk) => {
        const nextTotal = acc.totalBytes + chunk.byteLength;
        if (nextTotal > maxBytes) {
          return Effect.fail(new E2eeHttpPayloadTooLargeError({}));
        }
        if (chunk.byteLength > 0) {
          acc.chunks.push(chunk);
          acc.totalBytes = nextTotal;
        }
        return Effect.succeed(acc);
      },
    ),
  );
  if (collected.totalBytes === 0) {
    return new Uint8Array(0);
  }
  if (collected.chunks.length === 1) {
    return collected.chunks[0]!;
  }
  const merged = new Uint8Array(collected.totalBytes);
  let offset = 0;
  for (const chunk of collected.chunks) {
    merged.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return merged;
});

const dispatchLoopbackHttpRequest = Effect.fn("tunnel.http.dispatchLoopbackHttpRequest")(
  function* (input: {
    readonly localHost: string;
    readonly localPort: number;
    readonly method: string;
    readonly path: string;
    readonly headers: Record<string, string | Array<string>>;
    readonly bodyBytes: Uint8Array;
  }) {
    return yield* Effect.callback<
      {
        readonly status: number;
        readonly headers: ReadonlyArray<readonly [string, string]>;
        readonly bodyBytes: Uint8Array;
      },
      E2eeHttpLoopbackError
    >((resume) => {
      let settled = false;
      const finish = (
        effect: Effect.Effect<
          {
            readonly status: number;
            readonly headers: ReadonlyArray<readonly [string, string]>;
            readonly bodyBytes: Uint8Array;
          },
          E2eeHttpLoopbackError
        >,
      ) => {
        if (settled) return;
        settled = true;
        resume(effect);
      };

      const localReq = NodeHttp.request(
        {
          host: input.localHost,
          port: input.localPort,
          method: input.method,
          path: input.path,
          headers: input.headers,
        },
        (localRes) => {
          const status = localRes.statusCode ?? 502;
          const headers = collectInnerResponseHeaders(localRes.rawHeaders);
          const chunks: Array<Buffer> = [];
          let totalBytes = 0;

          localRes.on("data", (chunk: Buffer | string) => {
            const buf = Buffer.isBuffer(chunk) ? chunk : Buffer.from(chunk);
            totalBytes += buf.byteLength;
            if (totalBytes > MAX_E2EE_HTTP_RESPONSE_BYTES) {
              localRes.destroy();
              finish(
                Effect.fail(
                  new E2eeHttpLoopbackError({ detail: "Inner response exceeds maximum size." }),
                ),
              );
              return;
            }
            if (buf.byteLength > 0) {
              chunks.push(buf);
            }
          });
          localRes.on("end", () => {
            const merged = totalBytes > 0 ? Buffer.concat(chunks, totalBytes) : Buffer.alloc(0);
            finish(
              Effect.succeed({
                status,
                headers,
                bodyBytes: new Uint8Array(merged.buffer, merged.byteOffset, merged.byteLength),
              }),
            );
          });
          localRes.on("error", (error) => {
            finish(
              Effect.fail(
                new E2eeHttpLoopbackError({
                  detail: error.message || "Local response stream failed.",
                }),
              ),
            );
          });
        },
      );

      localReq.on("error", (error) => {
        finish(
          Effect.fail(
            new E2eeHttpLoopbackError({
              detail: error.message || "Local upstream request failed.",
            }),
          ),
        );
      });

      if (input.bodyBytes.byteLength > 0 && input.method !== "GET" && input.method !== "HEAD") {
        localReq.end(input.bodyBytes);
      } else {
        localReq.end();
      }

      return Effect.sync(() => {
        localReq.destroy();
      });
    });
  },
);

const json = (body: unknown, status = 200) =>
  HttpServerResponse.jsonUnsafe(body, { status, headers: NO_STORE });

const authenticate = Effect.fn("tunnel.http.authenticate")(function* (
  requiredScope: typeof AuthAccessReadScope | typeof AuthAccessWriteScope,
) {
  const request = yield* HttpServerRequest.HttpServerRequest;
  const auth = yield* EnvironmentAuth.EnvironmentAuth;
  const session = yield* auth.authenticateHttpRequest(request).pipe(Effect.option);
  if (session._tag === "None") {
    return { ok: false as const, response: json({ error: "unauthorized" }, 401) };
  }
  if (!session.value.scopes.includes(requiredScope)) {
    return { ok: false as const, response: json({ error: "insufficient_scope" }, 403) };
  }
  return { ok: true as const, session: session.value };
});

const statusRoute = HttpRouter.add(
  "GET",
  "/api/tunnel/status",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthAccessReadScope);
    if (!authResult.ok) return authResult.response;

    const config = yield* ServerConfig.ServerConfig;
    const environmentId = yield* (yield* ServerEnvironment.ServerEnvironmentIdentity)
      .getEnvironmentId;
    const persisted = readPersistedTunnelConfig(config.stateDir);
    const active =
      persisted !== null && persisted.environmentId === environmentId ? persisted : null;
    const relayUrl = active?.relayUrl ?? DEFAULT_BACKCHAT_TUNNEL_RELAY_URL;
    const envStrictE2ee = yield* Config.String("BACKCHAT_TUNNEL_STRICT_E2EE").pipe(
      Config.option,
      Effect.map((opt) => Option.getOrUndefined(opt)?.trim() === "1"),
    );
    const identity = getOrCreateBackchatE2eeIdentity(config.stateDir);
    const policy = yield* Effect.tryPromise({
      try: () => fetchBackchatTunnelPolicy(relayUrl),
      catch: (error) =>
        new TunnelHttpOperationError({
          detail: error instanceof Error ? error.message : String(error),
        }),
    }).pipe(Effect.orElseSucceed(() => null));

    return json({
      configured: active !== null,
      connected: active !== null && isBackchatTunnelConnected(config.stateDir),
      publicUrl: active?.publicUrl ?? null,
      slug: active?.slug ?? null,
      relayUrl,
      label: active?.label ?? null,
      popBound: active?.popBound ?? false,
      webhookSealed: active?.webhookSealed ?? false,
      strictE2eeOnly: active?.strictE2eeOnly === true || envStrictE2ee,
      e2eeFingerprint: identity.fingerprint,
      registeredAt: active?.registeredAt ?? null,
      metrics: active !== null ? getBackchatTunnelMetrics(config.stateDir) : null,
      policy,
    });
  }),
);

const enableRoute = HttpRouter.add(
  "POST",
  "/api/tunnel/enable",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthAccessWriteScope);
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const body = yield* request.json.pipe(
      Effect.map((value) =>
        typeof value === "object" && value !== null ? (value as Record<string, unknown>) : {},
      ),
      Effect.orElseSucceed(() => ({}) as Record<string, unknown>),
    );

    const config = yield* ServerConfig.ServerConfig;
    const environmentId = yield* (yield* ServerEnvironment.ServerEnvironmentIdentity)
      .getEnvironmentId;
    const relayUrl =
      typeof body.relayUrl === "string" && body.relayUrl.trim().length > 0
        ? body.relayUrl.trim()
        : DEFAULT_BACKCHAT_TUNNEL_RELAY_URL;
    const joinCode = typeof body.joinCode === "string" ? body.joinCode.trim() : "";
    const label =
      typeof body.label === "string" && body.label.trim().length > 0
        ? body.label.trim()
        : NodeOS.hostname();

    const registered = yield* Effect.tryPromise({
      try: () =>
        registerWithBackchatTunnel({
          relayUrl,
          ...(joinCode.length > 0 ? { joinCode } : {}),
          environmentId,
          label,
          stateDir: config.stateDir,
        }),
      catch: (error) =>
        new TunnelHttpOperationError({
          detail: error instanceof Error ? error.message : String(error),
        }),
    }).pipe(Effect.result);

    if (registered._tag === "Failure") {
      return json({ error: "tunnel_enable_failed", message: registered.failure.detail }, 400);
    }

    writePersistedTunnelConfig(config.stateDir, registered.success);
    triggerBackchatTunnelReconcile(config.stateDir);

    return json({
      configured: true,
      connected: isBackchatTunnelConnected(config.stateDir),
      publicUrl: registered.success.publicUrl,
      slug: registered.success.slug,
      relayUrl: registered.success.relayUrl,
      label: registered.success.label ?? null,
      registeredAt: registered.success.registeredAt,
    });
  }),
);

const disableRoute = HttpRouter.add(
  "POST",
  "/api/tunnel/disable",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthAccessWriteScope);
    if (!authResult.ok) return authResult.response;

    const config = yield* ServerConfig.ServerConfig;
    removePersistedTunnelConfig(config.stateDir);
    triggerBackchatTunnelReconcile(config.stateDir);

    return json({
      configured: false,
      connected: false,
      publicUrl: null,
      slug: null,
    });
  }),
);

const pushRegisterDeviceRoute = HttpRouter.add(
  "POST",
  "/api/tunnel/push/devices",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthAccessWriteScope);
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const rawBody = yield* request.json.pipe(Effect.orElseSucceed(() => null));
    const decoded = decodePushDeviceRequest(rawBody);
    if (decoded._tag === "None") {
      return json({ error: "invalid_push_device_payload" }, 400);
    }

    const config = yield* ServerConfig.ServerConfig;
    const result = yield* Effect.tryPromise({
      try: () => forwardPushDeviceRegistration(config.stateDir, decoded.value),
      catch: (error) =>
        new TunnelHttpOperationError({
          detail: error instanceof Error ? error.message : String(error),
        }),
    }).pipe(
      Effect.orElseSucceed((): BackchatPushForwardResult => ({
        ok: false,
        configured: false,
        status: 502,
        error: "forward_failed",
      })),
    );

    if (!result.configured) {
      return json({ error: "tunnel_not_configured" }, 503);
    }
    return json(
      result.data ?? { ok: result.ok, ...(result.error ? { error: result.error } : {}) },
      result.status || (result.ok ? 200 : 502),
    );
  }),
);

const pushUnregisterDeviceRoute = HttpRouter.add(
  "DELETE",
  "/api/tunnel/push/devices/:deviceId",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthAccessWriteScope);
    if (!authResult.ok) return authResult.response;

    const params = yield* HttpRouter.params;
    const deviceId = params.deviceId?.trim() ?? "";
    if (!deviceId) {
      return json({ error: "missing_device_id" }, 400);
    }

    const config = yield* ServerConfig.ServerConfig;
    const result = yield* Effect.tryPromise({
      try: () => forwardPushDeviceUnregistration(config.stateDir, deviceId),
      catch: (error) =>
        new TunnelHttpOperationError({
          detail: error instanceof Error ? error.message : String(error),
        }),
    }).pipe(
      Effect.orElseSucceed((): BackchatPushForwardResult => ({
        ok: false,
        configured: false,
        status: 502,
        error: "forward_failed",
      })),
    );

    if (!result.configured) {
      return json({ error: "tunnel_not_configured" }, 503);
    }
    return json(
      result.data ?? { ok: result.ok, ...(result.error ? { error: result.error } : {}) },
      result.status || (result.ok ? 200 : 502),
    );
  }),
);

const pushRegisterLiveActivityRoute = HttpRouter.add(
  "POST",
  "/api/tunnel/push/live-activities",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthAccessWriteScope);
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const rawBody = yield* request.json.pipe(Effect.orElseSucceed(() => null));
    const decoded = decodeLiveActivityRequest(rawBody);
    if (decoded._tag === "None") {
      return json({ error: "invalid_live_activity_payload" }, 400);
    }

    const config = yield* ServerConfig.ServerConfig;
    const result = yield* Effect.tryPromise({
      try: () => forwardLiveActivityRegistration(config.stateDir, decoded.value),
      catch: (error) =>
        new TunnelHttpOperationError({
          detail: error instanceof Error ? error.message : String(error),
        }),
    }).pipe(
      Effect.orElseSucceed((): BackchatPushForwardResult => ({
        ok: false,
        configured: false,
        status: 502,
        error: "forward_failed",
      })),
    );

    if (!result.configured) {
      return json({ error: "tunnel_not_configured" }, 503);
    }
    return json(
      result.data ?? { ok: result.ok, ...(result.error ? { error: result.error } : {}) },
      result.status || (result.ok ? 200 : 502),
    );
  }),
);

const pushSnapshotRoute = HttpRouter.add(
  "GET",
  "/api/tunnel/push/snapshot",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthAccessReadScope);
    if (!authResult.ok) return authResult.response;

    const config = yield* ServerConfig.ServerConfig;
    const result = yield* Effect.tryPromise({
      try: () => fetchBackchatPushSnapshot(config.stateDir),
      catch: (error) =>
        new TunnelHttpOperationError({
          detail: error instanceof Error ? error.message : String(error),
        }),
    }).pipe(
      Effect.orElseSucceed((): BackchatPushSnapshotResult => ({
        ok: false,
        configured: false,
        status: 502,
        aggregate: null,
        error: "fetch_failed",
      })),
    );

    if (!result.configured) {
      return json({ error: "tunnel_not_configured" }, 503);
    }
    return json(
      result.data ?? { ok: result.ok, aggregate: result.aggregate },
      result.status || (result.ok ? 200 : 502),
    );
  }),
);

const e2eeIdentityRoute = HttpRouter.add(
  "GET",
  "/api/tunnel/e2ee/identity",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthAccessReadScope);
    if (!authResult.ok) return authResult.response;

    const config = yield* ServerConfig.ServerConfig;
    const identity = getOrCreateBackchatE2eeIdentity(config.stateDir);
    const persisted = readPersistedTunnelConfig(config.stateDir);
    return json({
      publicKeyBase64Url: identity.publicKeyBase64Url,
      fingerprint: identity.fingerprint,
      pairingUrl: persisted ? buildE2eePairingUrl(persisted.publicUrl, config.stateDir) : null,
      createdAt: identity.createdAt,
    });
  }),
);

const e2eeHandshakeRoute = HttpRouter.add(
  "POST",
  "/api/tunnel/e2ee/handshake",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthAccessWriteScope);
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const rawBody = yield* request.json.pipe(Effect.orElseSucceed(() => null));
    const decoded = decodeE2eeHandshakeRequest(rawBody);
    if (decoded._tag === "None") {
      return json({ error: "invalid_e2ee_hello" }, 400);
    }

    const config = yield* ServerConfig.ServerConfig;
    const environmentId = yield* (yield* ServerEnvironment.ServerEnvironmentIdentity)
      .getEnvironmentId;
    const session = yield* Effect.try({
      try: () => createServerE2eeSession(config.stateDir, environmentId, decoded.value),
      catch: () => new TunnelHttpOperationError({ detail: "e2ee_handshake_failed" }),
    }).pipe(Effect.result);
    if (session._tag === "Failure") {
      return json({ error: "e2ee_handshake_failed" }, 400);
    }
    return json(session.success.serverHello);
  }),
);

const rotateTokenRoute = HttpRouter.add(
  "POST",
  "/api/tunnel/rotate-token",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthAccessWriteScope);
    if (!authResult.ok) return authResult.response;

    const config = yield* ServerConfig.ServerConfig;
    const environmentId = yield* (yield* ServerEnvironment.ServerEnvironmentIdentity)
      .getEnvironmentId;
    const persisted = readPersistedTunnelConfig(config.stateDir);
    if (!persisted || persisted.environmentId !== environmentId) {
      return json({ error: "tunnel_not_configured" }, 503);
    }

    const rotated = yield* Effect.tryPromise({
      try: () => rotateBackchatTunnelToken(config.stateDir, persisted),
      catch: (error) =>
        new TunnelHttpOperationError({
          detail: error instanceof Error ? error.message : String(error),
        }),
    }).pipe(Effect.result);

    if (rotated._tag === "Failure") {
      return json({ error: "tunnel_rotate_failed", message: rotated.failure.detail }, 400);
    }

    triggerBackchatTunnelReconcile(config.stateDir);
    return json({
      rotated: true,
      slug: rotated.success.slug,
      publicUrl: rotated.success.publicUrl,
      popBound: rotated.success.popBound ?? false,
      webhookSealed: rotated.success.webhookSealed ?? false,
    });
  }),
);

const p2pOfferRoute = HttpRouter.add(
  "POST",
  "/api/tunnel/p2p/offer",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthAccessWriteScope);
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const rawBody = yield* request.json.pipe(Effect.orElseSucceed(() => null));
    if (typeof rawBody !== "object" || rawBody === null) {
      return json({ error: "invalid_p2p_offer" }, 400);
    }

    const config = yield* ServerConfig.ServerConfig;
    const persisted = readPersistedTunnelConfig(config.stateDir);
    if (!persisted) {
      return json({ error: "tunnel_not_configured" }, 503);
    }

    const relayBase = persisted.relayUrl.replace(/\/+$/, "");
    const identity = getOrCreateBackchatE2eeIdentity(config.stateDir);
    const popHeaders = signBackchatNodePopHeaders({
      identityPrivateKey32: identity.privateKey,
      method: "POST",
      path: "/api/p2p/offer",
      slug: persisted.slug,
      environmentId: persisted.environmentId,
    });
    const forwarded = yield* Effect.tryPromise({
      try: async () => {
        const res = await fetch(`${relayBase}/api/p2p/offer`, {
          method: "POST",
          headers: {
            authorization: `Bearer ${persisted.nodeToken}`,
            "x-backchat-slug": persisted.slug,
            "x-backchat-environment-id": persisted.environmentId,
            "content-type": "application/json",
            accept: "application/json",
            ...popHeaders,
          },
          body: JSON.stringify(rawBody),
        });
        const data = (await res.json().catch(() => ({}))) as unknown;
        return { status: res.status, data };
      },
      catch: (error) =>
        new TunnelHttpOperationError({
          detail: error instanceof Error ? error.message : String(error),
        }),
    }).pipe(
      Effect.orElseSucceed(() => ({
        status: 502,
        data: { error: "p2p_signaling_unreachable" },
      })),
    );

    return json(forwarded.data, forwarded.status);
  }),
);

const e2eePolicyRoute = HttpRouter.add(
  "POST",
  "/api/tunnel/e2ee/policy",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthAccessWriteScope);
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const rawBody = yield* request.json.pipe(Effect.orElseSucceed(() => null));
    const decoded = decodeE2eePolicyRequest(rawBody);
    if (decoded._tag === "None") {
      return json({ error: "invalid_e2ee_policy_payload" }, 400);
    }

    const config = yield* ServerConfig.ServerConfig;
    const environmentId = yield* (yield* ServerEnvironment.ServerEnvironmentIdentity)
      .getEnvironmentId;
    const persisted = readPersistedTunnelConfig(config.stateDir);
    if (!persisted || persisted.environmentId !== environmentId) {
      return json({ error: "tunnel_not_configured" }, 503);
    }

    writePersistedTunnelConfig(config.stateDir, {
      ...persisted,
      strictE2eeOnly: decoded.value.strictE2eeOnly,
    });
    triggerBackchatTunnelReconcile(config.stateDir);

    return json({
      ok: true,
      strictE2eeOnly: decoded.value.strictE2eeOnly,
    });
  }),
);

const makeE2eeHttpRoute = () => {
  const replayCache = new E2eeHttpReplayCache();
  const handleE2eeHttp = Effect.gen(function* () {
    const request = yield* HttpServerRequest.HttpServerRequest;
    const bodyResult = yield* readBoundedRequestBytes(request, MAX_E2EE_HTTP_ENVELOPE_BYTES).pipe(
      Effect.result,
    );
    if (bodyResult._tag === "Failure") {
      if (bodyResult.failure._tag === "E2eeHttpPayloadTooLargeError") {
        return json({ error: "payload_too_large" }, 413);
      }
      return json({ error: "invalid_request_body" }, 400);
    }

    const config = yield* ServerConfig.ServerConfig;
    const environmentId = yield* (yield* ServerEnvironment.ServerEnvironmentIdentity)
      .getEnvironmentId;
    const httpServer = yield* HttpServer.HttpServer;
    const address = httpServer.address;
    if (typeof address === "string" || !("port" in address)) {
      return json({ error: "local_listener_unavailable" }, 503);
    }
    const localHost = loopbackUrlHostForAddress(address).replace(/^\[|\]$/gu, "");
    const localPort = address.port;

    const identity = getOrCreateBackchatE2eeIdentity(config.stateDir);
    const unsealedResult = yield* Effect.try({
      try: () => {
        const httpKeyPair = deriveHttpX25519KeyPair(identity.privateKey);
        try {
          return unsealE2eeHttpRequest({
            envelope: bodyResult.success,
            serverHttpX25519Priv32: httpKeyPair.privateKey,
            serverHttpX25519Pub32: httpKeyPair.publicKey,
            environmentId,
          });
        } finally {
          httpKeyPair.privateKey.fill(0);
        }
      },
      catch: (error) =>
        new TunnelHttpOperationError({
          detail: error instanceof E2eeVerificationError ? error.code : "invalid_e2ee_envelope",
        }),
    }).pipe(Effect.result);
    if (unsealedResult._tag === "Failure") {
      return json({ error: unsealedResult.failure.detail }, 400);
    }
    const unsealed = unsealedResult.success;

    return yield* Effect.gen(function* () {
      const nowMs = yield* Clock.currentTimeMillis;
      if (!replayCache.checkAndRecord(unsealed.requestNonceId, nowMs)) {
        return json({ error: "replay_detected" }, 409);
      }

      const method = unsealed.request.method.trim().toUpperCase();
      if (!ALLOWED_INNER_HTTP_METHODS.has(method)) {
        return json({ error: "invalid_inner_method" }, 400);
      }

      const validatedPath = validateInnerHttpPath(unsealed.request.path);
      if (!validatedPath.ok) {
        return json({ error: validatedPath.error }, validatedPath.status);
      }

      const bodyBytes =
        unsealed.request.bodyBytes !== undefined
          ? unsealed.request.bodyBytes
          : decodeInnerBodyBase64(unsealed.request.bodyBase64);
      if (bodyBytes === null) {
        return json({ error: "invalid_inner_body" }, 400);
      }

      const innerHeaders = buildLoopbackHeaders(
        unsealed.request.headers,
        request,
        method,
        bodyBytes.byteLength,
      );
      const innerResponse = yield* dispatchLoopbackHttpRequest({
        localHost,
        localPort,
        method,
        path: validatedPath.safePath,
        headers: innerHeaders,
        bodyBytes,
      }).pipe(Effect.result);

      if (innerResponse._tag === "Failure") {
        return json({ error: "inner_dispatch_failed" }, 502);
      }

      const sealedResponse = sealE2eeHttpResponse({
        resKey: unsealed.resKey,
        resNonce: unsealed.resNonce,
        requestNonce: unsealed.requestNonce,
        version: unsealed.envelopeVersion,
        response:
          unsealed.envelopeVersion === 2
            ? {
                status: innerResponse.success.status,
                headers: innerResponse.success.headers,
                ...(innerResponse.success.bodyBytes.byteLength > 0
                  ? { bodyBytes: innerResponse.success.bodyBytes }
                  : {}),
              }
            : {
                status: innerResponse.success.status,
                headers: innerResponse.success.headers,
                ...(innerResponse.success.bodyBytes.byteLength > 0
                  ? { bodyBase64: Buffer.from(innerResponse.success.bodyBytes).toString("base64") }
                  : {}),
              },
      });

      return HttpServerResponse.uint8Array(sealedResponse, {
        status: 200,
        contentType: "application/octet-stream",
        headers: NO_STORE,
      });
    }).pipe(
      Effect.ensuring(
        Effect.sync(() => {
          unsealed.resKey.fill(0);
          unsealed.resNonce.fill(0);
        }),
      ),
    );
  });

  return Layer.mergeAll(
    HttpRouter.add("POST", "/api/e2ee/http", handleE2eeHttp),
    HttpRouter.add("POST", "/api/tunnel/e2ee/http", handleE2eeHttp),
  );
};

export const layer = Layer.unwrap(
  Effect.sync(() =>
    Layer.mergeAll(
      statusRoute,
      enableRoute,
      disableRoute,
      rotateTokenRoute,
      pushRegisterDeviceRoute,
      pushUnregisterDeviceRoute,
      pushRegisterLiveActivityRoute,
      pushSnapshotRoute,
      e2eeIdentityRoute,
      e2eeHandshakeRoute,
      e2eePolicyRoute,
      makeE2eeHttpRoute(),
      p2pOfferRoute,
    ),
  ),
);
