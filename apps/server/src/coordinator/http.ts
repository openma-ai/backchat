// oxlint-disable effecttsgo/node-builtin-import -- Opens the per-stateDir SQLite coordinator store, probes git worktrees, generates UUIDs, and checks bundled mabox binary.
import * as NodeChildProcess from "node:child_process";
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodeUtil from "node:util";

import {
  AuthOrchestrationOperateScope,
  AuthOrchestrationReadScope,
  CommandId,
  isListedThreadLineage,
  IssueTrackerKind,
  type OrchestrationV2ThreadShell,
  type ProjectId,
  ProviderInstanceId,
  ThreadId,
  TrimmedNonEmptyString,
} from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Result from "effect/Result";
import * as Schema from "effect/Schema";
import * as Semaphore from "effect/Semaphore";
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
import { getSharedCoordinatorStore } from "./IssueGraphBackend.ts";
import {
  createNativeCoordinatorIssue,
  resolveNativeIssueGraphBackend,
} from "./NativeIssueGraph.ts";
import {
  buildCoordinatorSystemPrompt,
  evaluateCoordinatorPulse,
  type ActiveWorkerSnapshot,
} from "./ProjectCoordinatorService.ts";

const NO_STORE = { "cache-control": "no-store" } as const;
const execFileAsync = NodeUtil.promisify(NodeChildProcess.execFile);

const getCoordinatorStore = getSharedCoordinatorStore;
const ensureThreadGates = new Map<string, Semaphore.Semaphore>();

function ensureGateForProject(projectId: string): Semaphore.Semaphore {
  let gate = ensureThreadGates.get(projectId);
  if (!gate) {
    gate = Semaphore.makeUnsafe(1);
    ensureThreadGates.set(projectId, gate);
  }
  return gate;
}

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
      providers: [] as ReadonlyArray<{
        readonly instanceId: ProviderInstanceId;
        readonly enabled: boolean;
        readonly installed: boolean;
        readonly status: string;
        readonly models: ReadonlyArray<{ readonly slug: string; readonly isDefault?: boolean }>;
      }>,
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
    providers,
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

function hasInteractivePendingRequest(
  request: OrchestrationV2ThreadShell["pendingRuntimeRequest"],
): request is NonNullable<OrchestrationV2ThreadShell["pendingRuntimeRequest"]> {
  return request !== null && request.kind !== "auth_refresh";
}

function mapThreadShellStatus(shell: OrchestrationV2ThreadShell): ActiveWorkerSnapshot["status"] {
  if (hasInteractivePendingRequest(shell.pendingRuntimeRequest)) {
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

export const resolveProjectWorkers = Effect.fn("CoordinatorHttp.resolveProjectWorkers")(function* (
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

  const candidateShells = snapshot.threads.filter((shell) => {
    if (
      shell.deletedAt !== null ||
      shell.archivedAt !== null ||
      shell.settledOverride === "settled" ||
      shell.id === coordinatorThreadId
    ) {
      return false;
    }
    if (
      !isListedThreadLineage(shell.lineage) &&
      !hasInteractivePendingRequest(shell.pendingRuntimeRequest)
    ) {
      return false;
    }
    return true;
  });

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
  const dirtyEntries = yield* Effect.forEach(
    [...uniqueWorktrees],
    (wt) =>
      Effect.promise(() => listDirtyWorktreeFiles(wt)).pipe(
        Effect.map((files) => [wt, files] as const),
      ),
    { concurrency: 4 },
  );
  const dirtyByWorktree = new Map<string, ReadonlyArray<string>>(dirtyEntries);

  return candidateShells.map((shell): ActiveWorkerSnapshot => {
    const status = mapThreadShellStatus(shell);
    const linkedIssueKey = shell.issues?.[0]?.displayKey ?? shell.issues?.[0]?.key ?? null;
    const activePullRequests = (shell.pullRequests ?? []).filter(
      (pr) => pr.source !== "stack-dismissed",
    );
    return {
      threadId: shell.id,
      title: shell.title,
      issueKey: linkedIssueKey,
      issues: shell.issues ?? [],
      pullRequests: activePullRequests,
      status,
      worktreePath: shell.worktreePath,
      dirtyFiles: shell.worktreePath ? (dirtyByWorktree.get(shell.worktreePath) ?? []) : [],
      pendingPrompt: hasInteractivePendingRequest(shell.pendingRuntimeRequest)
        ? `${shell.pendingRuntimeRequest.kind} request`
        : (shell.lastError ?? null),
      providerInstanceId: shell.providerInstanceId,
      model: shell.modelSelection.model,
    };
  });
});

const EnsureThreadBodySchema = Schema.Struct({
  projectId: Schema.String,
  modelSelection: Schema.optionalKey(
    Schema.Struct({
      instanceId: Schema.String,
      model: Schema.String,
    }),
  ),
});
const decodeEnsureThreadBody = Schema.decodeUnknownOption(EnsureThreadBodySchema);

const StartIssueThreadBodySchema = Schema.Struct({
  projectId: Schema.String,
  issueKey: Schema.String,
  title: Schema.String,
  url: Schema.optionalKey(Schema.NullOr(Schema.String)),
  issueRef: Schema.optionalKey(
    Schema.NullOr(
      Schema.Struct({
        tracker: Schema.String,
        host: Schema.String,
        scope: Schema.String,
        key: Schema.String,
      }),
    ),
  ),
  modelSelection: Schema.optionalKey(
    Schema.Struct({
      instanceId: Schema.String,
      model: Schema.String,
    }),
  ),
});
const decodeStartIssueThreadBody = Schema.decodeUnknownOption(StartIssueThreadBodySchema);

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

const BlockEdgeBodySchema = Schema.Struct({
  projectId: Schema.String,
  fromKey: Schema.String,
  toKey: Schema.String,
});
const decodeBlockEdgeBody = Schema.decodeUnknownOption(BlockEdgeBodySchema);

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

const listThreadsRoute = HttpRouter.add(
  "GET",
  "/api/coordinator/threads",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthOrchestrationReadScope);
    if (!authResult.ok) return authResult.response;

    const config = yield* ServerConfig.ServerConfig;
    const store = getCoordinatorStore(config.stateDir);
    return json({ threads: store.listCoordinatorThreads() });
  }),
);

const ensureThreadRoute = HttpRouter.add(
  "POST",
  "/api/coordinator/thread/ensure",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthOrchestrationOperateScope);
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const rawBody = yield* request.json.pipe(Effect.orElseSucceed(() => null));
    const parsed = decodeEnsureThreadBody(rawBody);
    if (Option.isNone(parsed) || parsed.value.projectId.trim().length === 0) {
      return json({ error: "Invalid ensure thread payload" }, 400);
    }

    const projectId = parsed.value.projectId.trim() as ProjectId;
    const config = yield* ServerConfig.ServerConfig;
    const store = getCoordinatorStore(config.stateDir);
    const threadManagementOpt = yield* Effect.serviceOption(
      ThreadManagementService.ThreadManagementService,
    );
    if (Option.isNone(threadManagementOpt)) {
      return json({ error: "ThreadManagementService unavailable" }, 503);
    }
    const threadManagement = threadManagementOpt.value;
    const ensureEffect = Effect.gen(function* () {
      const projectConfig = store.getProjectConfig(projectId);

      // Verify existing bound thread directly on the server (including archived/settled/snoozed threads).
      if (projectConfig.coordinatorThreadId) {
        const existingShell = yield* threadManagement
          .getThreadShell(ThreadId.make(projectConfig.coordinatorThreadId))
          .pipe(Effect.orElseSucceed(() => null));
        if (
          existingShell !== null &&
          existingShell.deletedAt === null &&
          existingShell.projectId === projectId
        ) {
          return json({
            ok: true,
            threadId: existingShell.id,
            created: false,
            archived: existingShell.archivedAt !== null,
          });
        }
      }

      // Create a dedicated server thread so ordinary user drafts are never hijacked or reused.
      const { name: projectName } = yield* resolveProjectCwd(projectId);
      const { providers, defaultTarget } = yield* resolveProviderSnapshot();
      const readyProviders = providers.filter(
        (provider) => provider.enabled && provider.installed && provider.status === "ready",
      );
      const preferredInstanceId =
        parsed.value.modelSelection?.instanceId ??
        projectConfig.defaultTarget?.providerInstanceId ??
        defaultTarget.providerInstanceId;
      const matchedProvider =
        readyProviders.find((provider) => provider.instanceId === preferredInstanceId) ??
        readyProviders[0] ??
        providers[0];
      const resolvedInstanceId =
        matchedProvider?.instanceId ?? ProviderInstanceId.make(preferredInstanceId);
      const resolvedModel =
        (parsed.value.modelSelection?.instanceId === resolvedInstanceId
          ? parsed.value.modelSelection.model.trim()
          : "") ||
        (projectConfig.defaultTarget?.providerInstanceId === resolvedInstanceId
          ? (projectConfig.defaultTarget.model?.trim() ?? "")
          : "") ||
        matchedProvider?.models.find((model) => model.isDefault)?.slug ||
        matchedProvider?.models[0]?.slug ||
        "gpt-5-codex";

      const threadId = ThreadId.make(NodeCrypto.randomUUID());
      const commandId = CommandId.make(`coordinator:ensure:${NodeCrypto.randomUUID()}`);
      const title = TrimmedNonEmptyString.make(`${projectName.trim() || projectId} Coordinator`);

      const createdResult = yield* threadManagement
        .dispatch({
          type: "thread.create",
          commandId,
          threadId,
          projectId,
          title,
          titleRenamed: true,
          modelSelection: {
            instanceId: resolvedInstanceId,
            model: resolvedModel,
          },
          runtimeMode: "full-access",
          interactionMode: "default",
          branch: null,
          worktreePath: null,
          createdBy: "user",
          creationSource: "web",
        })
        .pipe(Effect.result);

      if (Result.isFailure(createdResult)) {
        return json(
          {
            error:
              createdResult.failure instanceof Error
                ? createdResult.failure.message
                : String(createdResult.failure),
          },
          500,
        );
      }

      const now = yield* DateTime.now;
      store.upsertProjectConfig(
        projectId,
        { coordinatorThreadId: threadId },
        DateTime.formatIso(now),
      );
      return json({
        ok: true,
        threadId,
        created: true,
        archived: false,
      });
    });

    return yield* ensureGateForProject(projectId).withPermits(1)(ensureEffect);
  }),
);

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
    const { availableProviders, defaultTarget } = yield* resolveProviderSnapshot();
    const workers = yield* resolveProjectWorkers(projectId, projectConfig.coordinatorThreadId);
    const maboxAvailable = isMaboxBinaryAvailable(config.maboxBinPath);
    const { backend } = yield* resolveNativeIssueGraphBackend({
      projectId: projectId as ProjectId,
      store,
      workers,
    });

    const pulse = yield* Effect.tryPromise({
      try: () =>
        evaluateCoordinatorPulse({
          stateDir: config.stateDir,
          projectId,
          store,
          backend,
          workers,
          availableProviders,
          fallbackDefaultTarget: defaultTarget,
          maboxAvailable,
          milestoneId,
        }),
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
    const { backend } = yield* resolveNativeIssueGraphBackend({
      projectId: projectId as ProjectId,
      store,
      workers,
    });

    const result = yield* Effect.tryPromise({
      try: async () => {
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

const startIssueThreadRoute = HttpRouter.add(
  "POST",
  "/api/coordinator/issues/start-thread",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthOrchestrationOperateScope);
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const rawBody = yield* request.json.pipe(Effect.orElseSucceed(() => null));
    const parsed = decodeStartIssueThreadBody(rawBody);
    if (
      Option.isNone(parsed) ||
      parsed.value.projectId.trim().length === 0 ||
      parsed.value.issueKey.trim().length === 0 ||
      parsed.value.title.trim().length === 0
    ) {
      return json({ error: "Invalid start issue thread payload" }, 400);
    }

    const threadManagementOpt = yield* Effect.serviceOption(
      ThreadManagementService.ThreadManagementService,
    );
    if (Option.isNone(threadManagementOpt)) {
      return json({ error: "ThreadManagementService unavailable" }, 503);
    }
    const threadManagement = threadManagementOpt.value;
    const projectId = parsed.value.projectId.trim() as ProjectId;
    const issueKey = parsed.value.issueKey.trim();
    const issueTitle = parsed.value.title.trim();

    const config = yield* ServerConfig.ServerConfig;
    const store = getCoordinatorStore(config.stateDir);
    const projectConfig = store.getProjectConfig(projectId);
    const { providers, defaultTarget } = yield* resolveProviderSnapshot();
    const readyProviders = providers.filter(
      (provider) => provider.enabled && provider.installed && provider.status === "ready",
    );
    const preferredInstanceId =
      parsed.value.modelSelection?.instanceId ??
      projectConfig.defaultTarget?.providerInstanceId ??
      defaultTarget.providerInstanceId;
    const matchedProvider =
      readyProviders.find((provider) => provider.instanceId === preferredInstanceId) ??
      readyProviders[0] ??
      providers[0];
    const resolvedInstanceId =
      matchedProvider?.instanceId ?? ProviderInstanceId.make(preferredInstanceId);
    const resolvedModel =
      (parsed.value.modelSelection?.instanceId === resolvedInstanceId
        ? parsed.value.modelSelection.model.trim()
        : "") ||
      (projectConfig.defaultTarget?.providerInstanceId === resolvedInstanceId
        ? (projectConfig.defaultTarget.model?.trim() ?? "")
        : "") ||
      matchedProvider?.models.find((model) => model.isDefault)?.slug ||
      matchedProvider?.models[0]?.slug ||
      "gpt-5-codex";

    const threadId = ThreadId.make(NodeCrypto.randomUUID());
    const threadTitle = TrimmedNonEmptyString.make(`${issueKey}: ${issueTitle}`.slice(0, 120));

    const createdResult = yield* threadManagement
      .dispatch({
        type: "thread.create",
        commandId: CommandId.make(`coordinator:issue-thread:${NodeCrypto.randomUUID()}`),
        threadId,
        projectId,
        title: threadTitle,
        modelSelection: {
          instanceId: resolvedInstanceId,
          model: resolvedModel,
        },
        runtimeMode: "full-access",
        interactionMode: "default",
        branch: null,
        worktreePath: null,
        createdBy: "user",
        creationSource: "web",
      })
      .pipe(Effect.result);

    if (Result.isFailure(createdResult)) {
      return json(
        {
          error:
            createdResult.failure instanceof Error
              ? createdResult.failure.message
              : String(createdResult.failure),
        },
        500,
      );
    }

    const issueRef = parsed.value.issueRef;
    const url = parsed.value.url?.trim() ?? "";
    if (issueRef && url.length > 0) {
      yield* threadManagement
        .dispatch({
          type: "thread.issue.link",
          commandId: CommandId.make(`coordinator:issue-link:${NodeCrypto.randomUUID()}`),
          threadId,
          tracker: IssueTrackerKind.make(issueRef.tracker),
          host: TrimmedNonEmptyString.make(issueRef.host),
          scope: TrimmedNonEmptyString.make(issueRef.scope),
          key: TrimmedNonEmptyString.make(issueRef.key),
          projectId,
          url: TrimmedNonEmptyString.make(url),
          displayKey: TrimmedNonEmptyString.make(issueKey),
          title: TrimmedNonEmptyString.make(issueTitle),
          source: "manual",
        })
        .pipe(Effect.ignore);
    }

    return json({ ok: true, threadId });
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
    const created = yield* createNativeCoordinatorIssue({
      store,
      create: parsed.value,
    }).pipe(Effect.result);

    if (Result.isFailure(created)) {
      return json(
        {
          error:
            created.failure instanceof Error ? created.failure.message : String(created.failure),
        },
        500,
      );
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
    const parsed = decodeBlockEdgeBody(rawBody);
    if (Option.isNone(parsed)) {
      return json({ error: "Invalid block edge payload" }, 400);
    }

    const config = yield* ServerConfig.ServerConfig;
    const store = getCoordinatorStore(config.stateDir);
    const { backend } = yield* resolveNativeIssueGraphBackend({
      projectId: parsed.value.projectId as ProjectId,
      store,
      workers: [],
    });

    const outcome = yield* Effect.tryPromise({
      try: () => backend.addBlockEdge(parsed.value),
      catch: (error) => (error instanceof Error ? error.message : String(error)),
    }).pipe(Effect.result);

    if (Result.isFailure(outcome)) {
      return json({ error: outcome.failure }, 409);
    }
    return json({ ok: true });
  }),
);

const removeBlockEdgeRoute = HttpRouter.add(
  "DELETE",
  "/api/coordinator/blocks",
  Effect.gen(function* () {
    const authResult = yield* authenticate(AuthOrchestrationOperateScope);
    if (!authResult.ok) return authResult.response;

    const request = yield* HttpServerRequest.HttpServerRequest;
    const rawBody = yield* request.json.pipe(Effect.orElseSucceed(() => null));
    const parsed = decodeBlockEdgeBody(rawBody);
    if (Option.isNone(parsed)) {
      return json({ error: "Invalid block edge payload" }, 400);
    }

    const config = yield* ServerConfig.ServerConfig;
    const store = getCoordinatorStore(config.stateDir);
    store.removeLocalBlockEdge(parsed.value.projectId, parsed.value.fromKey, parsed.value.toKey);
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
    const nowIso = DateTime.formatIso(yield* DateTime.now);
    store.upsertLocalIssueMeta(
      parsed.value.projectId,
      parsed.value.issueKey,
      parsed.value.meta,
      nowIso,
    );
    // Keep local fallback issue rows in sync when running without a native external tracker.
    store.updateLocalIssueMeta(
      parsed.value.projectId,
      parsed.value.issueKey,
      parsed.value.meta,
      nowIso,
    );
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
  listThreadsRoute,
  ensureThreadRoute,
  startIssueThreadRoute,
  pulseRoute,
  promptRoute,
  createIssueRoute,
  addBlockEdgeRoute,
  removeBlockEdgeRoute,
  updateMetaRoute,
  updateConfigRoute,
  ackEventRoute,
);
