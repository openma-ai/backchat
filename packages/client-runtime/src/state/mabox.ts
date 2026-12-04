import { WS_METHODS } from "@t3tools/contracts";
import { Atom } from "effect/reactivity";

import { createEnvironmentRpcCommand } from "./runtime.ts";
import type { EnvironmentRegistry } from "../connection/registry.ts";
import * as Persistence from "../platform/persistence.ts";
import { invalidateCachedVcsRefs } from "./vcsRefInvalidation.ts";

export function createMaboxEnvironmentAtoms<R, E>(
  runtime: Atom.AtomRuntime<EnvironmentRegistry | Persistence.EnvironmentCacheStore | R, E>,
) {
  return {
    status: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:mabox:status",
      tag: WS_METHODS.maboxStatus,
    }),
    diff: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:mabox:diff",
      tag: WS_METHODS.maboxDiff,
    }),
    step: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:mabox:step",
      tag: WS_METHODS.maboxStep,
    }),
    rollback: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:mabox:rollback",
      tag: WS_METHODS.maboxRollback,
    }),
    publish: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:mabox:publish",
      tag: WS_METHODS.maboxPublish,
      onSettled: ({ environmentId, input }, registry) =>
        invalidateCachedVcsRefs(registry, { environmentId, cwd: input.cwd }),
    }),
    preview: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:mabox:preview",
      tag: WS_METHODS.maboxPreview,
    }),
  };
}
