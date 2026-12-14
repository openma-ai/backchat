import * as NodeOS from "node:os";
import * as Config from "effect/Config";
import * as Duration from "effect/Duration";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { HttpServer } from "effect/http";

import * as ServerConfig from "../config.ts";
import * as ServerEnvironment from "../environment/ServerEnvironment.ts";
import * as ServerActivation from "../serverActivation.ts";
import { loopbackUrlHostForAddress } from "../startupAccess.ts";
import { getOrCreateBackchatE2eeIdentity } from "./BackchatE2eeIdentity.ts";
import {
  BackchatTunnelClient,
  type BackchatTunnelMetrics,
  type TunnelLane,
} from "./BackchatTunnelClient.ts";
import {
  DEFAULT_BACKCHAT_TUNNEL_RELAY_URL,
  readPersistedTunnelConfig,
  registerWithBackchatTunnel,
  writePersistedTunnelConfig,
  type PersistedBackchatTunnelConfig,
} from "./BackchatTunnelState.ts";

const TUNNEL_RECONCILE_INTERVAL = Duration.seconds(5);

interface RuntimeTunnelHandle {
  readonly reconcile: () => void;
  readonly isConnected: () => boolean;
  readonly getMetrics: () => BackchatTunnelMetrics | null;
}

const runtimeHandles = new Map<string, RuntimeTunnelHandle>();

export type { BackchatTunnelMetrics, TunnelLane };

export function triggerBackchatTunnelReconcile(stateDir: string): void {
  runtimeHandles.get(stateDir)?.reconcile();
}

export function isBackchatTunnelConnected(stateDir: string): boolean {
  return runtimeHandles.get(stateDir)?.isConnected() ?? false;
}

export function getBackchatTunnelMetrics(stateDir: string): BackchatTunnelMetrics | null {
  return runtimeHandles.get(stateDir)?.getMetrics() ?? null;
}

class BackchatTunnelRegisterError extends Schema.TaggedError<BackchatTunnelRegisterError>()(
  "BackchatTunnelRegisterError",
  { cause: Schema.Defect() },
) {}

function tunnelKey(config: PersistedBackchatTunnelConfig, strictE2eeOnly: boolean): string {
  return `${config.relayUrl}|${config.slug}|${config.nodeToken}|${config.environmentId}|${strictE2eeOnly ? "strict" : "compat"}`;
}

export const layer = Layer.effectDiscard(
  Effect.gen(function* () {
    const config = yield* ServerConfig.ServerConfig;
    const environmentId = yield* (yield* ServerEnvironment.ServerEnvironmentIdentity)
      .getEnvironmentId;
    const envJoinCode = yield* Config.String("BACKCHAT_TUNNEL_JOIN_CODE").pipe(
      Config.option,
      Effect.map((opt) => Option.getOrUndefined(opt)?.trim() ?? ""),
    );
    const envRelayUrl = yield* Config.String("BACKCHAT_TUNNEL_RELAY_URL").pipe(
      Config.option,
      Effect.map((opt) => Option.getOrUndefined(opt)?.trim() || DEFAULT_BACKCHAT_TUNNEL_RELAY_URL),
    );
    const envLabel = yield* Config.String("BACKCHAT_TUNNEL_LABEL").pipe(
      Config.option,
      Effect.map((opt) => Option.getOrUndefined(opt)?.trim() || NodeOS.hostname()),
    );
    const envStrictE2ee = yield* Config.String("BACKCHAT_TUNNEL_STRICT_E2EE").pipe(
      Config.option,
      Effect.map((opt) => Option.getOrUndefined(opt)?.trim() === "1"),
    );
    const allowPlaintextWebhooks = yield* Config.String("BACKCHAT_TUNNEL_ALLOW_WEBHOOKS").pipe(
      Config.option,
      Effect.map((opt) => Option.getOrUndefined(opt)?.trim() === "1"),
    );

    yield* ServerActivation.forkParked(
      Effect.gen(function* () {
        const server = yield* HttpServer.HttpServer;
        const address = server.address;
        if (typeof address === "string" || !("port" in address)) {
          return;
        }
        const loopbackHost = loopbackUrlHostForAddress(address) === "[::1]" ? "::1" : "127.0.0.1";
        const localPort = address.port;

        let activeClient: BackchatTunnelClient | null = null;
        let activeKey: string | null = null;

        const stopActive = () => {
          if (activeClient) {
            activeClient.stop();
            activeClient = null;
            activeKey = null;
          }
        };

        const reconcileSync = () => {
          const persisted = readPersistedTunnelConfig(config.stateDir);
          if (!persisted || persisted.environmentId !== environmentId) {
            if (activeClient) {
              stopActive();
            }
            return;
          }
          const effectiveStrictE2ee = persisted.strictE2eeOnly === true || envStrictE2ee;
          const nextKey = tunnelKey(persisted, effectiveStrictE2ee);
          if (activeClient && activeKey === nextKey) {
            return;
          }
          stopActive();
          const identity = getOrCreateBackchatE2eeIdentity(config.stateDir);
          const client = new BackchatTunnelClient({
            relayUrl: persisted.relayUrl,
            slug: persisted.slug,
            publicUrl: persisted.publicUrl,
            nodeToken: persisted.nodeToken,
            environmentId: persisted.environmentId,
            localPort,
            localHost: loopbackHost,
            strictE2eeOnly: effectiveStrictE2ee,
            allowPlaintextWebhooks,
            identityPrivateKey: identity.privateKey,
            identityPublicKeyBase64Url: identity.publicKeyBase64Url,
            onNodeSecurity: (security) => {
              const current = readPersistedTunnelConfig(config.stateDir);
              if (
                !current ||
                current.slug !== persisted.slug ||
                current.environmentId !== persisted.environmentId
              ) {
                return;
              }
              if (
                current.popBound === security.popBound &&
                current.webhookSealed === security.webhookSealed
              ) {
                return;
              }
              try {
                writePersistedTunnelConfig(config.stateDir, {
                  ...current,
                  popBound: security.popBound,
                  webhookSealed: security.webhookSealed,
                });
              } catch {
                // Best-effort sync of relay-confirmed key binding state.
              }
            },
            onSecurityAlert: (alert) => {
              // oxlint-disable-next-line effecttsgo/run-effect-inside-effect -- Synchronous callback invoked by Node WebSocket tunnel client outside Effect fiber.
              Effect.runSync(
                Effect.logWarning("Backchat tunnel security alert", {
                  slug: persisted.slug,
                  code: alert.code,
                  message: alert.message,
                  at: alert.at,
                }),
              );
            },
          });
          client.start();
          activeClient = client;
          activeKey = nextKey;
        };

        runtimeHandles.set(config.stateDir, {
          reconcile: reconcileSync,
          isConnected: () => activeClient?.isConnected() ?? false,
          getMetrics: () => activeClient?.getMetrics() ?? null,
        });

        yield* Effect.addFinalizer(() =>
          Effect.sync(() => {
            runtimeHandles.delete(config.stateDir);
            stopActive();
          }),
        );

        // Optional headless zero-touch first-boot join via BACKCHAT_TUNNEL_JOIN_CODE.
        const existingAtBoot = readPersistedTunnelConfig(config.stateDir);
        if (
          envJoinCode.length > 0 &&
          (!existingAtBoot || existingAtBoot.environmentId !== environmentId)
        ) {
          yield* Effect.tryPromise({
            try: () =>
              registerWithBackchatTunnel({
                relayUrl: envRelayUrl,
                joinCode: envJoinCode,
                environmentId,
                label: envLabel,
                stateDir: config.stateDir,
              }),
            catch: (cause) => new BackchatTunnelRegisterError({ cause }),
          }).pipe(
            Effect.tap((registered) =>
              Effect.sync(() => writePersistedTunnelConfig(config.stateDir, registered)),
            ),
            Effect.tap((registered) =>
              Effect.logInfo("Registered Backchat Tunnel from BACKCHAT_TUNNEL_JOIN_CODE", {
                publicUrl: registered.publicUrl,
                slug: registered.slug,
              }),
            ),
            Effect.catch((cause) =>
              Effect.logWarning("Failed to register Backchat Tunnel from environment join code", {
                cause,
              }),
            ),
          );
        }

        const reconcileOnce = Effect.sync(reconcileSync);
        yield* reconcileOnce;
        yield* Effect.sleep(TUNNEL_RECONCILE_INTERVAL).pipe(
          Effect.andThen(reconcileOnce),
          Effect.forever,
          Effect.forkScoped,
        );
      }),
    );
  }),
);
