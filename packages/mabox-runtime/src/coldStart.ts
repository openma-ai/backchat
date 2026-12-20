// oxlint-disable effecttsgo/node-builtin-import -- cold-start detection inspects host repo marker files synchronously.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

import * as Clock from "effect/Clock";
import * as DateTime from "effect/DateTime";
import * as Deferred from "effect/Deferred";
import * as Effect from "effect/Effect";
import type * as Scope from "effect/Scope";

import type { MaboxWorkspaceAnchor } from "./anchor.ts";
import type { MaboxGuestAgentKind } from "./guestAgents.ts";

export type MaboxColdStartPhase = "runtime" | "base-image" | "guest-agent" | "boot-vm";

export type MaboxProjectWarmState = "idle" | "warming" | "ready" | "failed";

export interface MaboxProjectWarmStatus {
  readonly repoRoot: string;
  readonly state: MaboxProjectWarmState;
  readonly detail: string | null;
  readonly baseRef: string | null;
  readonly checkedOutCommit: string | null;
  readonly updatedAt: string | null;
}

export interface MaboxWarmProjectInput {
  readonly repoRoot: string;
  readonly baseRef?: string | undefined;
  readonly startFromOrigin?: boolean | undefined;
  readonly force?: boolean | undefined;
}

/**
 * Maps a T3 Code provider driver kind (and optional instance id) to the
 * corresponding in-VM Linux guest agent kind, or null when the driver runs on the host.
 */
export function resolveMaboxGuestAgentForDriver(
  driverKind: string | null | undefined,
  instanceId?: string | null | undefined,
): MaboxGuestAgentKind | null {
  switch (driverKind) {
    case "antigravity":
      return "antigravity";
    case "pi":
      return "pi";
    case "claudeAgent":
    case "claude":
      return "claude";
    case "codex":
      return "codex";
    case "acpRegistry":
      return instanceId && /droid/i.test(instanceId) ? "droid" : null;
    default:
      return null;
  }
}

/**
 * Infers safe `[runtime].base_exclude` patterns for `mabox wt init` without using
 * `--preset`, which would also populate `[network].allow_hosts` and flip default
 * microVM egress from Allow to Deny.
 */
export function detectDefaultMaboxBaseExcludes(repoRoot: string): ReadonlyArray<string> {
  const excludes = new Set<string>();
  const exists = (rel: string) => {
    try {
      return NodeFS.existsSync(NodePath.join(repoRoot, rel));
    } catch {
      return false;
    }
  };

  if (exists("package.json")) {
    excludes.add("**/node_modules");
    excludes.add("**/.turbo");
    excludes.add("**/.next");
    excludes.add("**/dist");
    excludes.add("**/out");
    excludes.add("**/release");
  }
  if (exists("Cargo.toml")) {
    excludes.add("target");
  }
  if (exists("pyproject.toml") || exists("requirements.txt") || exists("uv.lock")) {
    excludes.add(".venv");
    excludes.add("**/__pycache__");
    excludes.add("**/.pytest_cache");
    excludes.add("**/.mypy_cache");
  }
  return [...excludes];
}

function stripTomlLineComment(line: string): string {
  let inDoubleQuote = false;
  let inSingleQuote = false;
  let escaped = false;
  for (let i = 0; i < line.length; i += 1) {
    const ch = line[i];
    if (inDoubleQuote) {
      if (escaped) {
        escaped = false;
      } else if (ch === "\\") {
        escaped = true;
      } else if (ch === '"') {
        inDoubleQuote = false;
      }
      continue;
    }
    if (inSingleQuote) {
      if (ch === "'") {
        inSingleQuote = false;
      }
      continue;
    }
    if (ch === '"') {
      inDoubleQuote = true;
    } else if (ch === "'") {
      inSingleQuote = true;
    } else if (ch === "#") {
      return line.slice(0, i);
    }
  }
  return line;
}

export function workspaceConfigDefinesBaseExclude(contents: string): boolean {
  let currentSection: string | null = null;
  for (const rawLine of contents.split(/\r?\n/)) {
    const line = stripTomlLineComment(rawLine).trim();
    if (line.length === 0) continue;

    if (
      line.startsWith("[[") &&
      line.endsWith("]]") &&
      !line.includes(",") &&
      !line.includes("=")
    ) {
      currentSection = line;
      continue;
    }
    const sectionMatch = /^\[\s*([A-Za-z0-9_.-]+(?:\s*\.\s*[A-Za-z0-9_.-]+)*)\s*\]$/.exec(line);
    if (sectionMatch) {
      currentSection = sectionMatch[1]!.replace(/\s+/g, "");
      continue;
    }
    const quotedSectionMatch = /^\[\s*"([^"]+)"\s*\]$/.exec(line);
    if (quotedSectionMatch) {
      currentSection = quotedSectionMatch[1]!;
      continue;
    }

    if (currentSection === "runtime" && /^base_exclude\s*=/.test(line)) {
      return true;
    }
    if (currentSection === null && /^runtime\s*\.\s*base_exclude\s*=/.test(line)) {
      return true;
    }
  }
  return false;
}

// Mabox's default `idle_evict_secs` is 120s; re-verify sandbox liveness after 60s of inactivity.
const SANDBOX_WARM_TTL_MS = 60_000;
const SANDBOX_BOOT_TIMEOUT_MS = 180_000;
// First-time golden snapshot baking (e.g. 2vCPU/2048MiB) can exceed 30s on cold hosts.
const SANDBOX_BOOT_GUEST_TIMEOUT_MS = 120_000;
const BASE_REFRESH_TIMEOUT_MS = 10 * 60_000;

interface RefreshBaseCliPayload {
  readonly backend?: unknown;
  readonly checked_out_commit?: unknown;
  readonly rebuilt?: unknown;
  readonly incremental_updated?: unknown;
}

function parseRefreshBasePayload(stdout: string): RefreshBaseCliPayload | null {
  const trimmed = stdout.trim();
  if (!trimmed) return null;
  try {
    const parsed = JSON.parse(trimmed) as unknown;
    return parsed && typeof parsed === "object" ? (parsed as RefreshBaseCliPayload) : null;
  } catch {
    return null;
  }
}

export interface MaboxColdStartDeps<
  TForkInput,
  TForkResult,
  TError extends { readonly detail: string },
> {
  readonly scope: Scope.Scope;
  readonly getEndpoint: () => string;
  readonly resolveTargetEndpoint: (anchor: MaboxWorkspaceAnchor) => string;
  readonly ensureDaemon: () => Effect.Effect<void, TError>;
  readonly getDaemonGeneration: () => number;
  readonly makeError: (input: {
    readonly operation: string;
    readonly exitCode?: number | null | undefined;
    readonly detail: string;
  }) => TError;
  readonly runCli: (input: {
    readonly operation: string;
    readonly args: ReadonlyArray<string>;
    readonly cwd: string;
    readonly timeoutMs?: number | undefined;
    readonly allowNonZeroExit?: boolean | undefined;
  }) => Effect.Effect<
    { readonly exitCode: number | null; readonly stdout: string; readonly stderr: string },
    TError
  >;
  readonly forkWorktree: (
    input: TForkInput & { readonly eager?: boolean | undefined },
  ) => Effect.Effect<TForkResult, TError>;
  readonly getForkAnchor: (result: TForkResult) => MaboxWorkspaceAnchor;
  readonly isForkRunning: (result: TForkResult) => boolean;
  readonly isGuestAgentInstalled: (kind: MaboxGuestAgentKind) => boolean;
  readonly ensureGuestAgent: (
    kind: MaboxGuestAgentKind,
    options?: { readonly force?: boolean | undefined },
  ) => Effect.Effect<string, TError>;
}

interface InFlightProjectWarm<TError> {
  readonly baseRef: string | null;
  readonly startFromOrigin: boolean;
  readonly deferred: Deferred.Deferred<MaboxProjectWarmStatus, TError>;
}

interface SandboxWarmRecord {
  readonly daemonGeneration: number;
  readonly confirmedAtMs: number;
}

/** Single-flight Effect coordinator for Mabox runtime, project base image, and sandbox cold starts. */
export function createMaboxColdStartCoordinator<
  TForkInput extends {
    readonly repoRoot: string;
    readonly baseRef: string;
    readonly startFromOrigin?: boolean | undefined;
  },
  TForkResult,
  TError extends { readonly detail: string },
>(deps: MaboxColdStartDeps<TForkInput, TForkResult, TError>) {
  let runtimeWarmInFlight: Deferred.Deferred<void, TError> | null = null;
  const projectStatuses = new Map<string, MaboxProjectWarmStatus>();
  const projectWarmsInFlight = new Map<string, InFlightProjectWarm<TError>>();
  const warmedRepoGenerations = new Map<string, number>();
  const backfilledConfigRoots = new Set<string>();
  const sandboxWarmRecords = new Map<string, SandboxWarmRecord>();
  const sandboxBootsInFlight = new Map<string, Deferred.Deferred<void, TError>>();

  const canonicalRepoRoot = (repoRoot: string): string => NodePath.resolve(repoRoot);
  const sandboxKey = (anchorDir: string): string => NodePath.resolve(anchorDir);

  const warmRuntime = Effect.fn("MaboxColdStart.warmRuntime")(function* () {
    if (runtimeWarmInFlight !== null) {
      return yield* Deferred.await(runtimeWarmInFlight);
    }

    const deferred = Deferred.makeUnsafe<void, TError>();
    runtimeWarmInFlight = deferred;

    // Fork into the runtime scope so interrupting one waiter never aborts daemon startup for others.
    yield* deps.ensureDaemon().pipe(
      Effect.onExit((exit) =>
        Effect.sync(() => {
          if (runtimeWarmInFlight === deferred) {
            runtimeWarmInFlight = null;
          }
        }).pipe(Effect.andThen(Deferred.done(deferred, exit))),
      ),
      Effect.forkIn(deps.scope),
    );

    return yield* Deferred.await(deferred);
  });

  const ensureWorkspaceConfig = Effect.fn("MaboxColdStart.ensureWorkspaceConfig")(function* (
    repoRoot: string,
  ) {
    const key = canonicalRepoRoot(repoRoot);
    const workspaceConfigPath = NodePath.join(key, ".mabox", "workspace.toml");
    const baseExcludes = detectDefaultMaboxBaseExcludes(key);

    if (NodeFS.existsSync(workspaceConfigPath)) {
      const contents = yield* Effect.try({
        try: () => NodeFS.readFileSync(workspaceConfigPath, "utf8"),
        catch: () => null,
      }).pipe(Effect.option);
      if (
        contents._tag === "None" ||
        workspaceConfigDefinesBaseExclude(contents.value) ||
        baseExcludes.length === 0 ||
        backfilledConfigRoots.has(key)
      ) {
        return;
      }
    } else {
      backfilledConfigRoots.delete(key);
    }

    const args: string[] = ["wt", "init", "--endpoint", deps.getEndpoint(), "--no-warmup"];
    for (const exclude of baseExcludes) {
      args.push("--base-exclude", exclude);
    }
    args.push("--json");
    yield* deps.runCli({
      operation: "wt.init",
      args,
      cwd: key,
      timeoutMs: 30_000,
    });
    if (baseExcludes.length > 0) {
      backfilledConfigRoots.add(key);
    }
  });

  const projectWarmStatus = (repoRoot: string): MaboxProjectWarmStatus => {
    const key = canonicalRepoRoot(repoRoot);
    return (
      projectStatuses.get(key) ?? {
        repoRoot: key,
        state: "idle",
        detail: null,
        baseRef: null,
        checkedOutCommit: null,
        updatedAt: null,
      }
    );
  };

  const warmProject = Effect.fn("MaboxColdStart.warmProject")(function* (
    input: MaboxWarmProjectInput,
  ): Effect.fn.Return<MaboxProjectWarmStatus, TError> {
    const repoRoot = canonicalRepoRoot(input.repoRoot);
    const requestedBaseRef = input.baseRef?.trim() || null;
    const requestedFetch = input.startFromOrigin === true;
    const force = input.force === true;

    while (true) {
      const existingInFlight = projectWarmsInFlight.get(repoRoot);
      if (existingInFlight === undefined) break;

      const canCoalesce =
        !force &&
        (requestedBaseRef === null || existingInFlight.baseRef === requestedBaseRef) &&
        (!requestedFetch || existingInFlight.startFromOrigin);
      if (canCoalesce) {
        return yield* Deferred.await(existingInFlight.deferred);
      }
      // Serialize behind the active build so two refresh-base processes do not contend on the repo lock.
      yield* Deferred.await(existingInFlight.deferred).pipe(Effect.ignore);
    }

    const deferred = Deferred.makeUnsafe<MaboxProjectWarmStatus, TError>();
    const entry: InFlightProjectWarm<TError> = {
      baseRef: requestedBaseRef,
      startFromOrigin: requestedFetch,
      deferred,
    };
    projectWarmsInFlight.set(repoRoot, entry);

    const runWarm = Effect.gen(function* () {
      const startedAt = DateTime.formatIso(yield* DateTime.now);
      projectStatuses.set(repoRoot, {
        repoRoot,
        state: "warming",
        detail: "Preparing repository base image…",
        baseRef: requestedBaseRef,
        checkedOutCommit: projectStatuses.get(repoRoot)?.checkedOutCommit ?? null,
        updatedAt: startedAt,
      });

      yield* warmRuntime();
      yield* ensureWorkspaceConfig(repoRoot);

      const refreshArgs: string[] = ["wt", "refresh-base", "--endpoint", deps.getEndpoint()];
      if (requestedBaseRef !== null) {
        refreshArgs.push("--base", requestedBaseRef);
      }
      if (requestedFetch) {
        refreshArgs.push("--fetch");
      }
      if (force) {
        refreshArgs.push("--force");
      }
      refreshArgs.push("--json");

      const out = yield* deps.runCli({
        operation: "wt.refresh-base",
        args: refreshArgs,
        cwd: repoRoot,
        timeoutMs: BASE_REFRESH_TIMEOUT_MS,
      });

      const payload = parseRefreshBasePayload(out.stdout);
      const checkedOutCommit =
        typeof payload?.checked_out_commit === "string" && payload.checked_out_commit.length > 0
          ? payload.checked_out_commit
          : null;
      const detail =
        payload?.rebuilt === true
          ? "Base disk image built."
          : payload?.incremental_updated === true
            ? "Base disk image updated."
            : "Base disk image is ready.";
      const finishedAt = DateTime.formatIso(yield* DateTime.now);
      const readyStatus: MaboxProjectWarmStatus = {
        repoRoot,
        state: "ready",
        detail,
        baseRef: requestedBaseRef,
        checkedOutCommit,
        updatedAt: finishedAt,
      };
      projectStatuses.set(repoRoot, readyStatus);
      warmedRepoGenerations.set(repoRoot, deps.getDaemonGeneration());
      return readyStatus;
    }).pipe(
      Effect.tapError((error) =>
        Effect.gen(function* () {
          const failedAt = DateTime.formatIso(yield* DateTime.now);
          projectStatuses.set(repoRoot, {
            repoRoot,
            state: "failed",
            detail: error.detail,
            baseRef: requestedBaseRef,
            checkedOutCommit: projectStatuses.get(repoRoot)?.checkedOutCommit ?? null,
            updatedAt: failedAt,
          });
        }),
      ),
      Effect.onExit((exit) =>
        Effect.sync(() => {
          if (projectWarmsInFlight.get(repoRoot) === entry) {
            projectWarmsInFlight.delete(repoRoot);
          }
        }).pipe(Effect.andThen(Deferred.done(deferred, exit))),
      ),
    );

    yield* Effect.forkIn(runWarm, deps.scope);
    return yield* Deferred.await(deferred);
  });

  const markSandboxWarm = (anchorDir: string, nowMs: number) => {
    sandboxWarmRecords.set(sandboxKey(anchorDir), {
      daemonGeneration: deps.getDaemonGeneration(),
      confirmedAtMs: nowMs,
    });
  };

  const invalidateSandbox = (anchorDir: string) => {
    sandboxWarmRecords.delete(sandboxKey(anchorDir));
  };

  const ensureSandboxRunning = Effect.fn("MaboxColdStart.ensureSandboxRunning")(function* (
    anchor: MaboxWorkspaceAnchor,
    options?: { readonly force?: boolean | undefined },
  ) {
    const key = sandboxKey(anchor.anchorDir);
    const nowMs = yield* Clock.currentTimeMillis;

    if (!options?.force) {
      const cached = sandboxWarmRecords.get(key);
      if (
        cached !== undefined &&
        cached.daemonGeneration === deps.getDaemonGeneration() &&
        nowMs - cached.confirmedAtMs < SANDBOX_WARM_TTL_MS
      ) {
        return;
      }
    }

    const existingBoot = sandboxBootsInFlight.get(key);
    if (existingBoot !== undefined) {
      return yield* Deferred.await(existingBoot);
    }

    const deferred = Deferred.makeUnsafe<void, TError>();
    sandboxBootsInFlight.set(key, deferred);

    const runBoot = Effect.gen(function* () {
      const initialTargetEndpoint = deps.resolveTargetEndpoint(anchor);
      const isManagedLocal = initialTargetEndpoint === deps.getEndpoint();
      if (isManagedLocal) {
        yield* warmRuntime();
        const repoKey = canonicalRepoRoot(anchor.repoRoot);
        if (
          options?.force === true ||
          projectWarmsInFlight.has(repoKey) ||
          warmedRepoGenerations.get(repoKey) !== deps.getDaemonGeneration()
        ) {
          // Omit baseRef so concurrent sibling worktrees coalesce into one base-image warm
          // and deleted historical baseRefs cannot break cold boot.
          yield* warmProject({ repoRoot: anchor.repoRoot });
        }
      }
      // Re-resolve after warmRuntime() in case a busy default port fell back to an ephemeral port.
      const targetEndpoint = deps.resolveTargetEndpoint(anchor);
      const out = yield* deps.runCli({
        operation: "wt.boot",
        args: [
          "wt",
          "exec",
          anchor.worktreeName,
          "--endpoint",
          targetEndpoint,
          "--cwd",
          anchor.mountPath || "/repo",
          "--timeout-ms",
          String(SANDBOX_BOOT_GUEST_TIMEOUT_MS),
          "--",
          "true",
        ],
        cwd: anchor.repoRoot,
        timeoutMs: SANDBOX_BOOT_TIMEOUT_MS,
        allowNonZeroExit: true,
      });
      if (out.exitCode !== 0) {
        return yield* Effect.fail(
          deps.makeError({
            operation: "ensureSandboxRunning",
            exitCode: out.exitCode,
            detail:
              out.stderr.trim() ||
              out.stdout.trim() ||
              `Failed to materialize Mabox microVM '${anchor.worktreeName}'.`,
          }),
        );
      }
      markSandboxWarm(anchor.anchorDir, yield* Clock.currentTimeMillis);
    }).pipe(
      Effect.onExit((exit) =>
        Effect.sync(() => {
          if (sandboxBootsInFlight.get(key) === deferred) {
            sandboxBootsInFlight.delete(key);
          }
        }).pipe(Effect.andThen(Deferred.done(deferred, exit))),
      ),
    );

    yield* Effect.forkIn(runBoot, deps.scope);
    return yield* Deferred.await(deferred);
  });

  const prepareWorkspace = Effect.fn("MaboxColdStart.prepareWorkspace")(function* (
    input: TForkInput & {
      readonly agentKind?: MaboxGuestAgentKind | null | undefined;
      readonly onPhase?:
        | ((phase: MaboxColdStartPhase, detail?: string) => Effect.Effect<void>)
        | undefined;
    },
  ): Effect.fn.Return<TForkResult, TError> {
    const emitPhase = (phase: MaboxColdStartPhase, detail?: string) =>
      input.onPhase ? input.onPhase(phase, detail).pipe(Effect.ignore) : Effect.void;

    yield* emitPhase("runtime", "Starting Mabox daemon");
    yield* warmRuntime();

    const needsAgentInstall =
      input.agentKind != null && !deps.isGuestAgentInstalled(input.agentKind);
    yield* emitPhase(
      "base-image",
      needsAgentInstall
        ? `Preparing base image & ${input.agentKind} runtime`
        : "Preparing repository base image",
    );

    const warmBase = warmProject({
      repoRoot: input.repoRoot,
      baseRef: input.baseRef,
      startFromOrigin: input.startFromOrigin,
    });

    if (input.agentKind) {
      const agentKind = input.agentKind;
      yield* Effect.all(
        [
          warmBase,
          needsAgentInstall
            ? emitPhase("guest-agent", `Preparing base image & ${agentKind} runtime`).pipe(
                Effect.andThen(deps.ensureGuestAgent(agentKind)),
              )
            : deps.ensureGuestAgent(agentKind),
        ],
        { concurrency: "unbounded" },
      );
    } else {
      yield* warmBase;
    }

    yield* emitPhase("boot-vm", "Booting microVM");
    const forked = yield* deps.forkWorktree({
      ...input,
      eager: true,
    });
    const anchor = deps.getForkAnchor(forked);
    if (deps.isForkRunning(forked)) {
      markSandboxWarm(anchor.anchorDir, yield* Clock.currentTimeMillis);
    } else {
      yield* ensureSandboxRunning(anchor, { force: true });
    }
    return forked;
  });

  return {
    warmRuntime,
    ensureWorkspaceConfig,
    projectWarmStatus,
    warmProject,
    ensureSandboxRunning,
    markSandboxWarm,
    invalidateSandbox,
    prepareWorkspace,
  };
}
