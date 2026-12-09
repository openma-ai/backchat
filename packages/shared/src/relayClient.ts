import type {
  RelayClientInstallProgressEvent,
  RelayClientInstallProgressStage,
} from "@t3tools/contracts";
import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Schema from "effect/Schema";

export const BUILTIN_RELAY_CLIENT_VERSION = "builtin";
export const BUILTIN_RELAY_CLIENT_PATH = "builtin:backchat-tunnel";

export type RelayClientExecutableSource = "override" | "managed" | "path";

export type RelayClientStatus =
  | {
      readonly status: "available";
      readonly executablePath: string;
      readonly source: RelayClientExecutableSource;
      readonly version: string;
    }
  | {
      readonly status: "missing";
      readonly version: string;
    }
  | {
      readonly status: "unsupported";
      readonly platform: NodeJS.Platform;
      readonly arch: string;
      readonly version: string;
    };

export type AvailableRelayClient = Extract<RelayClientStatus, { readonly status: "available" }>;

export class RelayClientInstallError extends Schema.TaggedError<RelayClientInstallError>()(
  "RelayClientInstallError",
  {
    reason: Schema.Literals([
      "download_failed",
      "invalid_checksum",
      "install_locked",
      "managed_by_policy",
      "override_missing",
      "unsupported_platform",
      "validation_failed",
      "write_failed",
    ]),
    message: Schema.String,
    cause: Schema.optional(Schema.Defect()),
  },
) {}

export interface RelayClientShape {
  readonly resolve: Effect.Effect<RelayClientStatus>;
  readonly install: Effect.Effect<AvailableRelayClient, RelayClientInstallError>;
  readonly installWithProgress: (
    onProgress?: (event: RelayClientInstallProgressEvent) => Effect.Effect<void>,
  ) => Effect.Effect<AvailableRelayClient, RelayClientInstallError>;
  readonly pruneManagedVersions: Effect.Effect<void>;
}

export class RelayClient extends Context.Service<RelayClient, RelayClientShape>()(
  "@t3tools/shared/relayClient",
) {}

const BUILTIN_AVAILABLE: AvailableRelayClient = {
  status: "available",
  executablePath: BUILTIN_RELAY_CLIENT_PATH,
  source: "managed",
  version: BUILTIN_RELAY_CLIENT_VERSION,
};

/**
 * Built-in Backchat Tunnel relay client.
 * Backchat carries all remote traffic over its native WSS tunnel without downloading
 * or spawning any external tunnel binary.
 */
const makeBuiltinRelayClient: RelayClientShape = {
  resolve: Effect.succeed(BUILTIN_AVAILABLE),
  install: Effect.succeed(BUILTIN_AVAILABLE),
  installWithProgress: Effect.fn("RelayClient.installWithProgress")(function* (onProgress) {
    if (onProgress) {
      const stage: RelayClientInstallProgressStage = "activating";
      yield* onProgress({ type: "progress", stage });
    }
    return BUILTIN_AVAILABLE;
  }),
  pruneManagedVersions: Effect.void,
};

export const layerBuiltin = Layer.succeed(RelayClient, makeBuiltinRelayClient);
