// oxlint-disable effecttsgo/global-fetch-in-effect, effecttsgo/global-json-in-effect -- Proxies P2P offer signaling JSON to backchat-tunnel relay.
import * as NodeOS from "node:os";
import { AuthAccessReadScope, AuthAccessWriteScope } from "@t3tools/contracts";
import {
  RelayDeviceRegistrationRequest,
  RelayLiveActivityRegistrationRequest,
} from "@t3tools/contracts/relay";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import { HttpRouter, HttpServerRequest, HttpServerResponse } from "effect/http";

import * as EnvironmentAuth from "../auth/EnvironmentAuth.ts";
import * as ServerConfig from "../config.ts";
import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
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
const decodePushDeviceRequest = Schema.decodeUnknownOption(RelayDeviceRegistrationRequest);
const decodeLiveActivityRequest = Schema.decodeUnknownOption(RelayLiveActivityRegistrationRequest);
const E2eeHandshakeRequestSchema = Schema.Struct({
  v: Schema.Literal(1),
  t: Schema.Literal("e2ee_hello"),
  clientX25519Pub: Schema.String,
  clientNonce: Schema.String,
});
const decodeE2eeHandshakeRequest = Schema.decodeUnknownOption(E2eeHandshakeRequestSchema);

class TunnelHttpOperationError extends Schema.TaggedError<TunnelHttpOperationError>()(
  "TunnelHttpOperationError",
  { detail: Schema.String },
) {}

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

export const layer = Layer.mergeAll(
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
  p2pOfferRoute,
);
