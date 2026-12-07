// @effect-diagnostics nodeBuiltinImport:off - Reads hostname as default tunnel machine label.
import * as NodeOS from "node:os";
import { AuthAccessReadScope, AuthAccessWriteScope } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";
import { HttpRouter, HttpServerRequest, HttpServerResponse } from "effect/http";

import * as EnvironmentAuth from "../auth/EnvironmentAuth.ts";
import * as ServerConfig from "../config.ts";
import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import {
  isBackchatTunnelConnected,
  triggerBackchatTunnelReconcile,
} from "./BackchatTunnelLayer.ts";
import {
  DEFAULT_BACKCHAT_TUNNEL_RELAY_URL,
  fetchBackchatTunnelPolicy,
  readPersistedTunnelConfig,
  registerWithBackchatTunnel,
  removePersistedTunnelConfig,
  writePersistedTunnelConfig,
} from "./BackchatTunnelState.ts";

const NO_STORE = { "cache-control": "no-store" } as const;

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
      registeredAt: active?.registeredAt ?? null,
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

export const layer = Layer.mergeAll(statusRoute, enableRoute, disableRoute);
