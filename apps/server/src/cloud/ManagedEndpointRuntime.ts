import type { RelayManagedEndpointRuntimeConfig } from "@t3tools/contracts/relay";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Semaphore from "effect/Semaphore";
import * as Stream from "effect/Stream";

export type CloudManagedEndpointRuntimeStatus =
  | {
      readonly status: "disabled";
    }
  | {
      readonly status: "failed";
      readonly providerKind: RelayManagedEndpointRuntimeConfig["providerKind"];
      readonly failure: "unsupported-platform" | "not-installed" | "spawn-failed";
      readonly reason: string;
      readonly tunnelId?: string;
      readonly tunnelName?: string;
    }
  | {
      readonly status: "running";
      readonly providerKind: "cloudflare_tunnel";
      readonly pid: number;
      readonly tunnelId?: string;
      readonly tunnelName?: string;
    }
  | {
      readonly status: "unsupported";
      readonly providerKind: RelayManagedEndpointRuntimeConfig["providerKind"];
    };

/** Runtime telemetry snapshot for an external tunnel connector (always `null` with built-in tunnel). */
export interface ConnectorFacts {
  readonly pid: number;
  readonly readyConnections: number | null;
  readonly hostname: string | null;
  readonly origin: string | null;
  readonly protocol: string | null;
}

export class CloudManagedEndpointRuntime extends Context.Service<
  CloudManagedEndpointRuntime,
  {
    readonly applyConfig: (
      config: RelayManagedEndpointRuntimeConfig | null,
    ) => Effect.Effect<CloudManagedEndpointRuntimeStatus>;
    /** `null` when no external connector process is running. */
    readonly inspectConnector: Effect.Effect<ConnectorFacts | null>;
    readonly readinessChanged: Stream.Stream<void>;
    readonly recoveryRequests: Stream.Stream<RelayManagedEndpointRuntimeConfig>;
    readonly requestRecovery: (config: RelayManagedEndpointRuntimeConfig) => Effect.Effect<void>;
    readonly restartConnector: (
      pid: number,
      stillDead: Effect.Effect<boolean>,
    ) => Effect.Effect<boolean>;
    readonly tunnelConnected: Stream.Stream<void>;
    readonly withLinkStateLock: <A, E, R>(effect: Effect.Effect<A, E, R>) => Effect.Effect<A, E, R>;
  }
>()("t3/cloud/ManagedEndpointRuntime/CloudManagedEndpointRuntime") {}

export const RELAY_CLIENT_LOG_FILE = "relay-client.ndjson";

export function isRetryableManagedEndpointRuntimeStatus(_status: unknown): boolean {
  return false;
}

/**
 * External tunnel connector runtime disabled: Backchat uses its built-in WSS tunnel
 * (`BackchatTunnelLayer`) and never downloads or spawns external tunnel binaries.
 */
const make = Effect.gen(function* () {
  const linkStateSemaphore = yield* Semaphore.make(1);

  return CloudManagedEndpointRuntime.of({
    applyConfig: Effect.fn("CloudManagedEndpointRuntime.applyConfig")(function* (config) {
      return yield* Effect.succeed(
        config === null
          ? ({ status: "disabled" } satisfies CloudManagedEndpointRuntimeStatus)
          : ({
              status: "unsupported",
              providerKind: config.providerKind,
            } satisfies CloudManagedEndpointRuntimeStatus),
      );
    }),
    inspectConnector: Effect.succeed(null),
    readinessChanged: Stream.empty,
    recoveryRequests: Stream.empty,
    requestRecovery: Effect.fn("CloudManagedEndpointRuntime.requestRecovery")(function* (_config) {
      return yield* Effect.void;
    }),
    restartConnector: Effect.fn("CloudManagedEndpointRuntime.restartConnector")(
      function* (_pid, _stillDead) {
        return yield* Effect.succeed(false);
      },
    ),
    tunnelConnected: Stream.empty,
    withLinkStateLock: linkStateSemaphore.withPermits(1),
  });
});

export const layer = Layer.effect(CloudManagedEndpointRuntime, make);
