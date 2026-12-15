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
    init: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:mabox:init",
      tag: WS_METHODS.maboxInit,
    }),
    list: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:mabox:list",
      tag: WS_METHODS.maboxList,
    }),
    remove: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:mabox:remove",
      tag: WS_METHODS.maboxRemove,
    }),
    diff: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:mabox:diff",
      tag: WS_METHODS.maboxDiff,
    }),
    step: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:mabox:step",
      tag: WS_METHODS.maboxStep,
    }),
    log: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:mabox:log",
      tag: WS_METHODS.maboxLog,
    }),
    rollback: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:mabox:rollback",
      tag: WS_METHODS.maboxRollback,
      onSettled: ({ environmentId, input }, registry) =>
        invalidateCachedVcsRefs(registry, { environmentId, cwd: input.cwd }),
    }),
    forkFrom: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:mabox:forkFrom",
      tag: WS_METHODS.maboxForkFrom,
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
    previewList: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:mabox:previewList",
      tag: WS_METHODS.maboxPreviewList,
    }),
    previewStop: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:mabox:previewStop",
      tag: WS_METHODS.maboxPreviewStop,
    }),
    provisionAgent: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:mabox:provisionAgent",
      tag: WS_METHODS.maboxProvisionAgent,
    }),
    warmProject: createEnvironmentRpcCommand(runtime, {
      label: "environment-data:mabox:warmProject",
      tag: WS_METHODS.maboxWarmProject,
    }),
  };
}
