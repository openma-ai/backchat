import { WS_METHODS } from "@t3tools/contracts";
import { Atom } from "effect/reactivity";

import { createEnvironmentRpcCommand } from "./runtime.ts";
import type { EnvironmentRegistry } from "../connection/registry.ts";
import * as Persistence from "../platform/persistence.ts";

export function createControlHubEnvironmentAtoms<R, E>(
  runtime: Atom.AtomRuntime<EnvironmentRegistry | Persistence.EnvironmentCacheStore | R, E>,
) {
  return {
    getState: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:controlHub:getState",
      tag: WS_METHODS.controlHubGetState,
    }),
    updateConfig: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:controlHub:updateConfig",
      tag: WS_METHODS.controlHubUpdateConfig,
    }),
    pair: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:controlHub:pair",
      tag: WS_METHODS.controlHubPair,
    }),
    disconnect: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:controlHub:disconnect",
      tag: WS_METHODS.controlHubDisconnect,
    }),
    clearAudit: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:controlHub:clearAudit",
      tag: WS_METHODS.controlHubClearAudit,
    }),
  };
}
