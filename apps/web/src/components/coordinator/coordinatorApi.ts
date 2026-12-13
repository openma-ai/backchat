import { readDesktopPrimaryBearerToken } from "~/environments/primary/desktopAuth";
import { resolvePrimaryEnvironmentHttpUrl } from "~/environments/primary/target";

export interface CoordinatorThreadBindingDto {
  readonly projectId: string;
  readonly threadId: string;
}

export interface CoordinatorRouteTargetDto {
  readonly providerInstanceId: string;
  readonly model?: string;
}

export interface CoordinatorIssueMetaDto {
  readonly version: 1;
  readonly phase?: "spec" | "implement" | "review" | "test" | "fix-ci";
  readonly route?: CoordinatorRouteTargetDto;
  readonly branchFromDep?: string;
  readonly isolation?: "mabox" | "worktree";
  readonly verifyCmd?: string;
  readonly blocks?: ReadonlyArray<string>;
}

export interface CoordinatorNativeIssueRefDto {
  readonly tracker: string;
  readonly host: string;
  readonly scope: string;
  readonly key: string;
}

export interface CoordinatorLinkedThreadDto {
  readonly threadId: string;
  readonly title: string;
  readonly status: "running" | "needs_approval" | "needs_input" | "completed" | "failed" | "idle";
}

export interface CoordinatorLinkedPullRequestDto {
  readonly number: number;
  readonly repository: string;
  readonly host: string;
  readonly url: string;
  readonly state: "open" | "closed" | "merged" | null;
  readonly isDraft: boolean;
}

export interface CoordinatorPlannedIssueDto {
  readonly node: {
    readonly key: string;
    readonly title: string;
    readonly state: string;
    readonly labels: ReadonlyArray<string>;
    readonly url?: string | null;
    readonly milestone?: string | null;
    readonly threadId?: string | null;
    readonly prNumber?: number | null;
    readonly meta?: CoordinatorIssueMetaDto | null;
    readonly issueRef?: CoordinatorNativeIssueRefDto | null;
    readonly linkedThreads?: ReadonlyArray<CoordinatorLinkedThreadDto>;
    readonly linkedPullRequests?: ReadonlyArray<CoordinatorLinkedPullRequestDto>;
  };
  readonly lane:
    | "done"
    | "in_review"
    | "running"
    | "ready"
    | "blocked"
    | "blocked_by_failure"
    | "failed";
  readonly blockedBy: ReadonlyArray<string>;
  readonly blocks: ReadonlyArray<string>;
  readonly criticalPathDepth: number;
  readonly onCriticalPath: boolean;
}

export interface CoordinatorFrontierItemDto {
  readonly issue: CoordinatorPlannedIssueDto;
  readonly route: {
    readonly status: "ready" | "fallback" | "unavailable";
    readonly target: CoordinatorRouteTargetDto;
    readonly source: string;
    readonly reason?: string;
  };
  readonly isolation: "mabox" | "worktree";
  readonly branchFromDep: string | null;
}

export interface CoordinatorPulseDto {
  readonly projectId: string;
  readonly backend: "linear" | "github" | "gitlab" | "jira" | "local" | (string & {});
  readonly remoteSlug: string | null;
  readonly scratchpadDir: string;
  readonly config: {
    readonly coordinatorThreadId: string | null;
    readonly defaultTarget?: CoordinatorRouteTargetDto | null;
    readonly maxConcurrency: number;
    readonly autopilot: boolean;
    readonly maboxPreferred: boolean;
  };
  readonly plan: {
    readonly hasCycle: boolean;
    readonly cyclePath: ReadonlyArray<string>;
    readonly criticalPath: ReadonlyArray<string>;
    readonly issues: ReadonlyArray<CoordinatorPlannedIssueDto>;
    readonly readyFrontier: ReadonlyArray<CoordinatorPlannedIssueDto>;
    readonly counts: {
      readonly total: number;
      readonly done: number;
      readonly inReview: number;
      readonly running: number;
      readonly ready: number;
      readonly blocked: number;
      readonly failed: number;
      readonly blockedByFailure: number;
    };
  };
  readonly dispatchPlan: {
    readonly items: ReadonlyArray<CoordinatorFrontierItemDto>;
    readonly availableSlots: number;
    readonly maboxAvailable: boolean;
    readonly recommendMabox: boolean;
    readonly maboxRecommendationReason: string | null;
  };
  readonly needsYou: ReadonlyArray<{
    readonly threadId: string;
    readonly title: string;
    readonly issueKey?: string | null;
    readonly status: string;
    readonly pendingPrompt?: string | null;
  }>;
  readonly activeWorkers?: ReadonlyArray<{
    readonly threadId: string;
    readonly title: string;
    readonly issueKey?: string | null;
    readonly status: string;
    readonly pendingPrompt?: string | null;
  }>;
  readonly conflicts: ReadonlyArray<{
    readonly filePath: string;
    readonly threadIds: ReadonlyArray<string>;
  }>;
  readonly unreadEvents: ReadonlyArray<{
    readonly eventId: string;
    readonly kind: string;
    readonly summary: string;
    readonly createdAt: string;
  }>;
  readonly decision: "silent" | "wake";
}

async function fetchCoordinatorJson<T>(
  pathname: string,
  options?: {
    readonly searchParams?: Record<string, string>;
    readonly init?: RequestInit;
  },
): Promise<T> {
  const url = resolvePrimaryEnvironmentHttpUrl(pathname, options?.searchParams);
  const init = options?.init;
  const headers = new Headers(init?.headers);
  headers.set("accept", "application/json");
  if (init?.body && !headers.has("content-type")) {
    headers.set("content-type", "application/json");
  }

  let credentials: RequestCredentials = "include";
  if (typeof window !== "undefined" && window.desktopBridge !== undefined) {
    credentials = "omit";
    const token = await readDesktopPrimaryBearerToken();
    if (token) {
      headers.set("authorization", `Bearer ${token}`);
    }
  }

  const response = await fetch(url, {
    ...init,
    credentials,
    headers,
  });
  const payload = (await response.json().catch(() => ({}))) as T & {
    readonly error?: string;
    readonly message?: string;
  };
  if (!response.ok) {
    throw new Error(
      payload.error ?? payload.message ?? `Coordinator request failed (${response.status})`,
    );
  }
  return payload;
}

type CoordinatorBindingListener = (projectId: string, threadId: string | null) => void;

let coordinatorBindingListener: CoordinatorBindingListener | null = null;

export function setCoordinatorBindingListener(listener: CoordinatorBindingListener | null): void {
  coordinatorBindingListener = listener;
}

export async function fetchCoordinatorThreads(): Promise<{
  readonly threads: ReadonlyArray<CoordinatorThreadBindingDto>;
}> {
  const payload = await fetchCoordinatorJson<{
    readonly threads?: ReadonlyArray<CoordinatorThreadBindingDto>;
  }>("/api/coordinator/threads");
  if (!Array.isArray(payload.threads)) {
    throw new Error("Invalid coordinator threads response");
  }
  return { threads: payload.threads };
}

export async function ensureCoordinatorThread(input: {
  readonly projectId: string;
  readonly modelSelection?: { readonly instanceId: string; readonly model: string };
}): Promise<{
  readonly ok: boolean;
  readonly threadId: string;
  readonly created: boolean;
  readonly archived: boolean;
}> {
  const result = await fetchCoordinatorJson<{
    readonly ok: boolean;
    readonly threadId: string;
    readonly created: boolean;
    readonly archived: boolean;
  }>("/api/coordinator/thread/ensure", {
    init: {
      method: "POST",
      body: JSON.stringify(input),
    },
  });
  if (typeof result.threadId === "string" && result.threadId.trim().length > 0) {
    coordinatorBindingListener?.(input.projectId, result.threadId);
  }
  return result;
}

export function startCoordinatorIssueThread(input: {
  readonly projectId: string;
  readonly issueKey: string;
  readonly title: string;
  readonly url?: string | null;
  readonly issueRef?: CoordinatorNativeIssueRefDto | null;
  readonly modelSelection?: { readonly instanceId: string; readonly model: string };
}): Promise<{ readonly ok: boolean; readonly threadId: string }> {
  return fetchCoordinatorJson("/api/coordinator/issues/start-thread", {
    init: {
      method: "POST",
      body: JSON.stringify(input),
    },
  });
}

export async function fetchCoordinatorPulse(projectId: string): Promise<CoordinatorPulseDto> {
  const pulse = await fetchCoordinatorJson<CoordinatorPulseDto>("/api/coordinator/pulse", {
    searchParams: { projectId },
  });
  if (pulse?.config && "coordinatorThreadId" in pulse.config) {
    coordinatorBindingListener?.(projectId, pulse.config.coordinatorThreadId);
  }
  return pulse;
}

export function createCoordinatorIssue(input: {
  readonly projectId: string;
  readonly title: string;
  readonly labels?: ReadonlyArray<string>;
  readonly isolation?: "mabox" | "worktree";
  readonly providerInstanceId?: string;
  readonly model?: string;
}): Promise<{ readonly ok: boolean }> {
  return fetchCoordinatorJson<{ readonly ok: boolean }>("/api/coordinator/issues", {
    init: {
      method: "POST",
      body: JSON.stringify({
        projectId: input.projectId,
        title: input.title,
        ...(input.labels && input.labels.length > 0 ? { labels: input.labels } : {}),
        meta: {
          version: 1,
          ...(input.isolation ? { isolation: input.isolation } : {}),
          ...(input.providerInstanceId
            ? {
                route: {
                  providerInstanceId: input.providerInstanceId,
                  ...(input.model ? { model: input.model } : {}),
                },
              }
            : {}),
        },
      }),
    },
  });
}

export function updateCoordinatorIssueMeta(input: {
  readonly projectId: string;
  readonly issueKey: string;
  readonly meta: CoordinatorIssueMetaDto;
}): Promise<{ readonly ok: boolean }> {
  return fetchCoordinatorJson<{ readonly ok: boolean }>("/api/coordinator/issues/meta", {
    init: {
      method: "POST",
      body: JSON.stringify(input),
    },
  });
}

export function addCoordinatorBlockEdge(input: {
  readonly projectId: string;
  readonly fromKey: string;
  readonly toKey: string;
}): Promise<{ readonly ok: boolean }> {
  return fetchCoordinatorJson<{ readonly ok: boolean }>("/api/coordinator/blocks", {
    init: {
      method: "POST",
      body: JSON.stringify(input),
    },
  });
}

export function removeCoordinatorBlockEdge(input: {
  readonly projectId: string;
  readonly fromKey: string;
  readonly toKey: string;
}): Promise<{ readonly ok: boolean }> {
  return fetchCoordinatorJson<{ readonly ok: boolean }>("/api/coordinator/blocks", {
    init: {
      method: "DELETE",
      body: JSON.stringify(input),
    },
  });
}

export async function updateCoordinatorConfig(input: {
  readonly projectId: string;
  readonly coordinatorThreadId?: string | null;
  readonly defaultTarget?: CoordinatorRouteTargetDto | null;
  readonly maboxPreferred?: boolean;
  readonly autopilot?: boolean;
  readonly maxConcurrency?: number;
}): Promise<{ readonly ok: boolean }> {
  const result = await fetchCoordinatorJson<{ readonly ok: boolean }>("/api/coordinator/config", {
    init: {
      method: "POST",
      body: JSON.stringify(input),
    },
  });
  if (input.coordinatorThreadId !== undefined) {
    coordinatorBindingListener?.(input.projectId, input.coordinatorThreadId);
  }
  return result;
}
