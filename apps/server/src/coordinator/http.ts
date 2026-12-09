// @effect-diagnostics nodeBuiltinImport:off - Opens the per-stateDir SQLite coordinator store, probes git worktrees, and checks bundled/PATH mabox binary.
import * as NodeChildProcess from "node:child_process";
import * as NodeFS from "node:fs";
import * as NodeUtil from "node:util";

import {
  AuthOrchestrationOperateScope,
  AuthOrchestrationReadScope,
  type OrchestrationV2ThreadShell,
  type ProjectId,
} from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Result from "effect/Result";
import * as Schema from "effect/Schema";
import { HttpRouter, HttpServerRequest, HttpServerResponse } from "effect/http";

import * as EnvironmentAuth from "../auth/EnvironmentAuth.ts";
import * as ServerConfig from "../config.ts";
import * as ThreadManagementService from "../orchestration-v2/ThreadManagementService.ts";
import * as ProjectService from "../project/ProjectService.ts";
import * as ProviderRegistry from "../provider/ProviderRegistry.ts";
import {
  BackchatIssueMetaV1,
  CoordinatorRouteTarget,
  CoordinatorRoutingRule,
} from "./IssueDagCore.ts";
import {
  getSharedCoordinatorStore,
  makeLocalSqliteIssueGraphBackend,
  resolveProjectIssueGraphBackend,
} from "./IssueGraphBackend.ts";
import {
  buildCoordinatorSystemPrompt,
  evaluateCoordinatorPulse,
  type ActiveWorkerSnapshot,
} from "./ProjectCoordinatorService.ts";

const NO_STORE = { "cache-control": "no-store" } as const;
const execFileAsync = NodeUtil.promisify(NodeChildProcess.execFile);

const getCoordinatorStore = getSharedCoordinatorStore;

const json = (body: unknown, status = 200) =>
  HttpServerResponse.jsonUnsafe(body, { status, headers: NO_STORE });

const authenticate = Effect.fn("CoordinatorHttp.authenticate")(function* (
  requiredScope: typeof AuthOrchestrationReadScope | typeof AuthOrchestrationOperateScope,
) {
  const request = yield* HttpServerRequest.HttpServerRequest;
  const auth = yield* EnvironmentAuth.EnvironmentAuth;
  const session = yield* auth.authenticateHttpRequest(request).pipe(Effect.option);
  if (Option.isNone(session)) {
    return { ok: false as const, response: json({ error: "unauthorized" }, 401) };
  }
  if (!session.value.scopes.includes(requiredScope)) {
    return { ok: false as const, response: json({ error: "insufficient_scope" }, 403) };
  }
  return { ok: true as const, session: session.value };
});

function isMaboxBinaryAvailable(maboxBinPath: string | undefined): boolean {
  if (maboxBinPath && NodeFS.existsSync(maboxBinPath)) return true;
  return false;
}

const resolveProjectCwd = Effect.fn("CoordinatorHttp.resolveProjectCwd")(function* (
  projectId: string,
) {
  const projectServiceOpt = yield* Effect.serviceOption(ProjectService.ProjectService);
  if (Option.isNone(projectServiceOpt)) {
    return { cwd: "", name: projectId };
  }
  const project = yield* projectServiceOpt.value
    .getById(projectId as ProjectId)
    .pipe(Effect.option);
  if (Option.isNone(project) || Option.isNone(project.value)) {
    return { cwd: "", name: projectId };
  }
  return {
    cwd: project.value.value.workspaceRoot,
    name: project.value.value.title || projectId,
  };
});

const resolveProviderSnapshot = Effect.fn("CoordinatorHttp.resolveProviderSnapshot")(function* () {
  const registryOpt = yield* Effect.serviceOption(ProviderRegistry.ProviderRegistry);
  if (Option.isNone(registryOpt)) {
    return {
      availableProviders: new Set<string>(),
      defaultTarget: { providerInstanceId: "codex" } satisfies CoordinatorRouteTarget,
    };
  }
  const providers = yield* registryOpt.value.getProviders.pipe(Effect.orElseSucceed(() => []));
  const available = new Set<string>();
  let fallbackProviderId = "codex";
  for (const provider of providers) {
    if (provider.enabled && provider.installed && provider.status === "ready") {
      available.add(provider.instanceId);
      if (fallbackProviderId === "codex" && !available.has("codex")) {
        fallbackProviderId = provider.instanceId;
      }
    }
  }
  if (available.size > 0 && !available.has(fallbackProviderId)) {
    fallbackProviderId = [...available][0]!;
  }
  return {
    availableProviders: available,
    defaultTarget: { providerInstanceId: fallbackProviderId } satisfies CoordinatorRouteTarget,
  };
});

async function listDirtyWorktreeFiles(worktreePath: string): Promise<ReadonlyArray<string>> {
  if (!NodeFS.existsSync(worktreePath)) return [];
  try {
    const { stdout } = await execFileAsync("git", ["status", "--porcelain"], {
      cwd: worktreePath,
      timeout: 3000,
      maxBuffer: 512 * 1024,
    });
    return stdout
      .split(/\r?\n/)
      .map((line) => line.slice(3).trim())
      .filter((entry) => entry.length > 0);
  } catch {
    return [];
  }
}

function mapThreadShellStatus(shell: OrchestrationV2ThreadShell): ActiveWorkerSnapshot["status"] {
  if (shell.pendingRuntimeRequest) {
    return shell.pendingRuntimeRequest.kind === "user_input" ? "needs_input" : "needs_approval";
  }
  switch (shell.status) {
    case "queued":
    case "preparing":
    case "starting":
    case "running":
    case "waiting":
      return "running";
    case "failed":
      return "failed";
    case "completed":
      return "completed";
    default:
      return "idle";
  }
}

const resolveProjectWorkers = Effect.fn("CoordinatorHttp.resolveProjectWorkers")(function* (
  projectId: string,
  coordinatorThreadId: string | null,
) {
  const threadManagementOpt = yield* Effect.serviceOption(
    ThreadManagementService.ThreadManagementService,
  );
  if (Option.isNone(threadManagementOpt)) {
    return [] as ReadonlyArray<ActiveWorkerSnapshot>;
  }
  const snapshot = yield* threadManagementOpt.value
    .getShellSnapshot({
      location: "active",
      projectId: projectId as ProjectId,
    })
    .pipe(
      Effect.orElseSucceed(() => ({ threads: [] as ReadonlyArray<OrchestrationV2ThreadShell> })),
    );

  const candidateShells = snapshot.threads.filter(
    (shell) => shell.deletedAt === null && shell.id !== coordinatorThreadId,
  );

  return yield* Effect.tryPromise({
    try: async () => {
      const dirtyByWorktree = new Map<string, ReadonlyArray<string>>();
      const uniqueWorktrees = new Set<string>();
      for (const shell of candidateShells) {
        const status = mapThreadShellStatus(shell);
        if (
          shell.worktreePath &&
          (status === "running" || status === "needs_approval" || status === "needs_input")
        ) {
          uniqueWorktrees.add(shell.worktreePath);
        }
      }
      await Promise.all(
        [...uniqueWorktrees].map(async (wt) => {
          dirtyByWorktree.set(wt, await listDirtyWorktreeFiles(wt));
        }),
      );

      return candidateShells.map((shell): ActiveWorkerSnapshot => {
        const status = mapThreadShellStatus(shell);
        const linkedIssueKey = shell.issues?.[0]?.key ?? null;
        return {
          threadId: shell.id,
          title: shell.title,
          issueKey: linkedIssueKey,
          status,
          worktreePath: shell.worktreePath,
          dirtyFiles: shell.worktreePath ? (dirtyByWorktree.get(shell.worktreePath) ?? []) : [],
          pendingPrompt: shell.pendingRuntimeRequest
            ? `${shell.pendingRuntimeRequest.kind} request`
            : (shell.lastError ?? null),
          providerInstanceId: shell.providerInstanceId,
          model: shell.modelSelection.model,
        };
      });
    },
    catch: () => [] as ReadonlyArray<ActiveWorkerSnapshot>,
  }).pipe(Effect.orElseSucceed(() => [] as ReadonlyArray<ActiveWorkerSnapshot>));
});

const CreateIssueBodySchema = Schema.Struct({
  projectId: Schema.String,
  title: Schema.String,
  body: Schema.optionalKey(Schema.String),
  labels: Schema.optionalKey(Schema.Array(Schema.String)),
  paths: Schema.optionalKey(Schema.Array(Schema.String)),
  milestoneId: Schema.optionalKey(Schema.NullOr(Schema.String)),
  priority: Schema.optionalKey(Schema.Number),
  meta: Schema.optionalKey(Schema.NullOr(BackchatIssueMetaV1)),
});
const decodeCreateIssueBody = Schema.decodeUnknownOption(CreateIssueBodySchema);

const AddBlockEdgeBodySchema = Schema.Struct({
  projectId: Schema.String,
  fromKey: Schema.String,
  toKey: Schema.String,
});
const decodeAddBlockEdgeBody = Schema.decodeUnknownOption(AddBlockEdgeBodySchema);

const UpdateMetaBodySchema = Schema.Struct({
  projectId: Schema.String,
  issueKey: Schema.String,
  meta: BackchatIssueMetaV1,
});
const decodeUpdateMetaBody = Schema.decodeUnknownOption(UpdateMetaBodySchema);

const UpdateConfigBodySchema = Schema.Struct({
  projectId: Schema.String,
  coordinatorThreadId: Schema.optionalKey(Schema.NullOr(Schema.String)),
  routingRules: Schema.optionalKey(Schema.Array(CoordinatorRoutingRule)),
  defaultTarget: Schema.optionalKey(Schema.NullOr(CoordinatorRouteTarget)),
  maxConcurrency: Schema.optionalKey(Schema.Number),
  autopilot: Schema.optionalKey(Schema.Boolean),
  maboxPreferred: Schema.optionalKey(Schema.Boolean),
});
const decodeUpdateConfigBody = Schema.decodeUnknownOption(UpdateConfigBodySchema);

const AckEventBodySchema = Schema.Struct({
  projectId: Schema.String,
  eventId: Schema.String,
});
const decodeAckEventBody = Schema.decodeUnknownOption(AckEventBodySchema);

const pulseRoute = HttpRouter.add(
  "GET",
  "/api/coordinator/pulse",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthOrchestrationReadScope);
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const url = new URL(request.url, "http://127.0.0.1");
    const projectId = url.searchParams.get("projectId")?.trim() ?? "";
    const milestoneId = url.searchParams.get("milestoneId")?.trim() || null;
    if (!projectId) {
      return json({ error: "projectId query parameter is required" }, 400);
    }

    const config = yield* ServerConfig.ServerConfig;
    const store = getCoordinatorStore(config.stateDir);
    const projectConfig = store.getProjectConfig(projectId);
    const { cwd } = yield* resolveProjectCwd(projectId);
    const { availableProviders, defaultTarget } = yield* resolveProviderSnapshot();
    const workers = yield* resolveProjectWorkers(projectId, projectConfig.coordinatorThreadId);
    const maboxAvailable = isMaboxBinaryAvailable(config.maboxBinPath);

    const pulse = yield* Effect.tryPromise({
      try: async () => {
        const backend = await resolveProjectIssueGraphBackend({
          repoCwd: cwd || config.cwd,
          store,
        });
        try {
          return await evaluateCoordinatorPulse({
            stateDir: config.stateDir,
            projectId,
            store,
            backend,
            workers,
            availableProviders,
            fallbackDefaultTarget: defaultTarget,
            maboxAvailable,
            milestoneId,
          });
        } catch {
          if (backend.kind === "local") throw new Error("Local issue graph unavailable");
          return await evaluateCoordinatorPulse({
            stateDir: config.stateDir,
            projectId,
            store,
            backend: makeLocalSqliteIssueGraphBackend(store),
            workers,
            availableProviders,
            fallbackDefaultTarget: defaultTarget,
            maboxAvailable,
            milestoneId,
          });
        }
      },
      catch: (error) => (error instanceof Error ? error.message : String(error)),
    }).pipe(Effect.result);

    if (Result.isFailure(pulse)) {
      return json({ error: pulse.failure }, 500);
    }
    return json(pulse.success);
  }),
);

const promptRoute = HttpRouter.add(
  "GET",
  "/api/coordinator/prompt",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthOrchestrationReadScope);
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const url = new URL(request.url, "http://127.0.0.1");
    const projectId = url.searchParams.get("projectId")?.trim() ?? "";
    if (!projectId) {
      return json({ error: "projectId query parameter is required" }, 400);
    }

    const config = yield* ServerConfig.ServerConfig;
    const store = getCoordinatorStore(config.stateDir);
    const projectConfig = store.getProjectConfig(projectId);
    const { cwd, name } = yield* resolveProjectCwd(projectId);
    const { availableProviders, defaultTarget } = yield* resolveProviderSnapshot();
    const workers = yield* resolveProjectWorkers(projectId, projectConfig.coordinatorThreadId);
    const maboxAvailable = isMaboxBinaryAvailable(config.maboxBinPath);

    const result = yield* Effect.tryPromise({
      try: async () => {
        const backend = await resolveProjectIssueGraphBackend({
          repoCwd: cwd || config.cwd,
          store,
        });
        const pulse = await evaluateCoordinatorPulse({
          stateDir: config.stateDir,
          projectId,
          store,
          backend,
          workers,
          availableProviders,
          fallbackDefaultTarget: defaultTarget,
          maboxAvailable,
        });
        return {
          projectId,
          scratchpadDir: pulse.scratchpadDir,
          systemPrompt: buildCoordinatorSystemPrompt({
            projectName: name,
            repoPath: cwd || config.cwd,
            pulse,
          }),
          pulse,
        };
      },
      catch: (error) => (error instanceof Error ? error.message : String(error)),
    }).pipe(Effect.result);

    if (Result.isFailure(result)) {
      return json({ error: result.failure }, 500);
    }
    return json(result.success);
  }),
);

const createIssueRoute = HttpRouter.add(
  "POST",
  "/api/coordinator/issues",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthOrchestrationOperateScope);
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const rawBody = yield* request.json.pipe(Effect.orElseSucceed(() => null));
    const parsed = decodeCreateIssueBody(rawBody);
    if (Option.isNone(parsed)) {
      return json({ error: "Invalid create issue payload" }, 400);
    }

    const config = yield* ServerConfig.ServerConfig;
    const store = getCoordinatorStore(config.stateDir);
    const { cwd } = yield* resolveProjectCwd(parsed.value.projectId);

    const created = yield* Effect.tryPromise({
      try: async () => {
        const backend = await resolveProjectIssueGraphBackend({
          repoCwd: cwd || config.cwd,
          store,
        });
        return backend.createIssue(parsed.value);
      },
      catch: (error) => (error instanceof Error ? error.message : String(error)),
    }).pipe(Effect.result);

    if (Result.isFailure(created)) {
      return json({ error: created.failure }, 500);
    }
    return json({ ok: true, issue: created.success });
  }),
);

const addBlockEdgeRoute = HttpRouter.add(
  "POST",
  "/api/coordinator/blocks",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthOrchestrationOperateScope);
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const rawBody = yield* request.json.pipe(Effect.orElseSucceed(() => null));
    const parsed = decodeAddBlockEdgeBody(rawBody);
    if (Option.isNone(parsed)) {
      return json({ error: "Invalid block edge payload" }, 400);
    }

    const config = yield* ServerConfig.ServerConfig;
    const store = getCoordinatorStore(config.stateDir);
    const { cwd } = yield* resolveProjectCwd(parsed.value.projectId);

    const outcome = yield* Effect.tryPromise({
      try: async () => {
        const backend = await resolveProjectIssueGraphBackend({
          repoCwd: cwd || config.cwd,
          store,
        });
        await backend.addBlockEdge(parsed.value);
      },
      catch: (error) => (error instanceof Error ? error.message : String(error)),
    }).pipe(Effect.result);

    if (Result.isFailure(outcome)) {
      return json({ error: outcome.failure }, 409);
    }
    return json({ ok: true });
  }),
);

const updateMetaRoute = HttpRouter.add(
  "POST",
  "/api/coordinator/issues/meta",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthOrchestrationOperateScope);
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const rawBody = yield* request.json.pipe(Effect.orElseSucceed(() => null));
    const parsed = decodeUpdateMetaBody(rawBody);
    if (Option.isNone(parsed)) {
      return json({ error: "Invalid issue metadata payload" }, 400);
    }

    const config = yield* ServerConfig.ServerConfig;
    const store = getCoordinatorStore(config.stateDir);
    const { cwd } = yield* resolveProjectCwd(parsed.value.projectId);

    const outcome = yield* Effect.tryPromise({
      try: async () => {
        const backend = await resolveProjectIssueGraphBackend({
          repoCwd: cwd || config.cwd,
          store,
        });
        await backend.updateIssueMeta(parsed.value);
      },
      catch: (error) => (error instanceof Error ? error.message : String(error)),
    }).pipe(Effect.result);

    if (Result.isFailure(outcome)) {
      return json({ error: outcome.failure }, 500);
    }
    return json({ ok: true });
  }),
);

const updateConfigRoute = HttpRouter.add(
  "POST",
  "/api/coordinator/config",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthOrchestrationOperateScope);
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const rawBody = yield* request.json.pipe(Effect.orElseSucceed(() => null));
    const parsed = decodeUpdateConfigBody(rawBody);
    if (Option.isNone(parsed)) {
      return json({ error: "Invalid coordinator config payload" }, 400);
    }

    const config = yield* ServerConfig.ServerConfig;
    const store = getCoordinatorStore(config.stateDir);
    const { projectId, ...patch } = parsed.value;
    const now = yield* DateTime.now;
    const updated = store.upsertProjectConfig(projectId, patch, DateTime.formatIso(now));
    return json({ ok: true, config: updated });
  }),
);

const ackEventRoute = HttpRouter.add(
  "POST",
  "/api/coordinator/events/ack",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthOrchestrationOperateScope);
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const rawBody = yield* request.json.pipe(Effect.orElseSucceed(() => null));
    const parsed = decodeAckEventBody(rawBody);
    if (Option.isNone(parsed)) {
      return json({ error: "Invalid event ack payload" }, 400);
    }

    const config = yield* ServerConfig.ServerConfig;
    const store = getCoordinatorStore(config.stateDir);
    store.acknowledgeProactiveEvent(parsed.value.projectId, parsed.value.eventId);
    return json({ ok: true });
  }),
);

export const layer = Layer.mergeAll(
  pulseRoute,
  promptRoute,
  createIssueRoute,
  addBlockEdgeRoute,
  updateMetaRoute,
  updateConfigRoute,
  ackEventRoute,
);
