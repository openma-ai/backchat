// oxlint-disable effecttsgo/node-builtin-import -- Checks bundled mabox binary existence on the local host.
import * as NodeFS from "node:fs";

import type { ProjectId, ThreadId } from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";

import * as ServerConfig from "../config.ts";
import * as ProjectService from "../project/ProjectService.ts";
import * as ProviderRegistry from "../provider/ProviderRegistry.ts";
import type { CoordinatorRouteTarget } from "./IssueDagCore.ts";
import { getSharedCoordinatorStore } from "./IssueGraphBackend.ts";
import { resolveNativeIssueGraphBackend } from "./NativeIssueGraph.ts";
import {
  buildCoordinatorSystemPrompt,
  evaluateCoordinatorPulse,
} from "./ProjectCoordinatorService.ts";
import { resolveProjectWorkers } from "./http.ts";

export interface CoordinatorAppContextEntry {
  readonly key: string;
  readonly text: string;
  readonly updatedAt: string;
}

/**
 * Resolves invisible server-side Steward instructions & live DAG snapshot for a
 * project's bound Coordinator thread (`config.coordinatorThreadId === threadId`).
 * Returns `null` immediately for all ordinary threads.
 */
export const resolveCoordinatorStewardAppContext = Effect.fn(
  "CoordinatorTurnContext.resolveCoordinatorStewardAppContext",
)(function* (input: { readonly projectId: ProjectId; readonly threadId: ThreadId }) {
  const configOpt = yield* Effect.serviceOption(ServerConfig.ServerConfig);
  if (Option.isNone(configOpt)) return null;

  const config = configOpt.value;
  const store = getSharedCoordinatorStore(config.stateDir);
  const projectConfig = store.getProjectConfig(input.projectId);
  if (projectConfig.coordinatorThreadId !== input.threadId) {
    return null;
  }

  let repoCwd = config.cwd;
  let projectName: string = input.projectId;
  const projectServiceOpt = yield* Effect.serviceOption(ProjectService.ProjectService);
  if (Option.isSome(projectServiceOpt)) {
    const project = yield* projectServiceOpt.value.getById(input.projectId).pipe(Effect.option);
    if (Option.isSome(project) && Option.isSome(project.value)) {
      repoCwd = project.value.value.workspaceRoot || config.cwd;
      projectName = project.value.value.title || input.projectId;
    }
  }

  const availableProviders = new Set<string>();
  let defaultProviderId = "codex";
  const registryOpt = yield* Effect.serviceOption(ProviderRegistry.ProviderRegistry);
  if (Option.isSome(registryOpt)) {
    const providers = yield* registryOpt.value.getProviders.pipe(Effect.orElseSucceed(() => []));
    for (const provider of providers) {
      if (provider.enabled && provider.installed && provider.status === "ready") {
        availableProviders.add(provider.instanceId);
        if (defaultProviderId === "codex" && !availableProviders.has("codex")) {
          defaultProviderId = provider.instanceId;
        }
      }
    }
    if (availableProviders.size > 0 && !availableProviders.has(defaultProviderId)) {
      defaultProviderId = [...availableProviders][0]!;
    }
  }
  const fallbackDefaultTarget: CoordinatorRouteTarget = { providerInstanceId: defaultProviderId };
  const maboxAvailable = Boolean(config.maboxBinPath && NodeFS.existsSync(config.maboxBinPath));
  const nowIso = DateTime.formatIso(yield* DateTime.now);
  const workers = yield* resolveProjectWorkers(input.projectId, projectConfig.coordinatorThreadId);
  const { backend } = yield* resolveNativeIssueGraphBackend({
    projectId: input.projectId,
    store,
    workers,
  });

  return yield* Effect.tryPromise({
    try: async (): Promise<CoordinatorAppContextEntry> => {
      const pulse = await evaluateCoordinatorPulse({
        stateDir: config.stateDir,
        projectId: input.projectId,
        store,
        backend,
        workers,
        availableProviders,
        fallbackDefaultTarget,
        maboxAvailable,
        nowIso,
      });
      const text = buildCoordinatorSystemPrompt({
        projectName,
        repoPath: repoCwd,
        pulse,
      });
      return {
        key: `coordinator_steward_${input.projectId}`,
        text,
        updatedAt: nowIso,
      };
    },
    catch: () => null,
  }).pipe(Effect.orElseSucceed(() => null));
});
