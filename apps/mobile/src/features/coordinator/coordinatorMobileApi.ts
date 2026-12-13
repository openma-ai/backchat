import type { SavedRemoteConnection } from "../../lib/connection";

export type CoordinatorBackendKind = "linear" | "github" | "gitlab" | "local";

export interface CoordinatorMobileThreadBinding {
  readonly projectId: string;
  readonly threadId: string;
}

export interface CoordinatorMobilePulse {
  readonly projectId: string;
  readonly backend: CoordinatorBackendKind;
  readonly remoteSlug: string | null;
  readonly scratchpadDir: string;
  readonly config: {
    readonly projectId: string;
    readonly coordinatorThreadId: string | null;
    readonly maxConcurrency: number;
    readonly autopilot: boolean;
    readonly maboxPreferred: boolean;
  };
  readonly plan: {
    readonly total: number;
    readonly counts: {
      readonly ready: number;
      readonly running: number;
      readonly inReview: number;
      readonly blocked: number;
      readonly blockedByFailure: number;
      readonly done: number;
      readonly failed: number;
    };
    readonly criticalPath: ReadonlyArray<string>;
  };
  readonly dispatchPlan: {
    readonly maboxAvailable: boolean;
    readonly availableSlots: number;
    readonly recommendMabox: boolean;
    readonly maboxRecommendationReason: string | null;
    readonly items: ReadonlyArray<{
      readonly issue: {
        readonly node: {
          readonly key: string;
          readonly title: string;
          readonly labels: ReadonlyArray<string>;
        };
        readonly onCriticalPath: boolean;
      };
      readonly route: {
        readonly status: "resolved" | "unavailable";
        readonly target: {
          readonly providerInstanceId: string;
          readonly model?: string;
        };
        readonly reason: string;
      };
      readonly isolation: "mabox" | "worktree";
      readonly branchFromDep: string | null;
    }>;
  };
  readonly needsYou: ReadonlyArray<{
    readonly threadId: string;
    readonly title: string;
    readonly issueKey?: string | null;
    readonly status: string;
    readonly pendingPrompt?: string | null;
    readonly providerInstanceId?: string | null;
    readonly model?: string | null;
  }>;
  readonly activeWorkers: ReadonlyArray<{
    readonly threadId: string;
    readonly title: string;
    readonly issueKey?: string | null;
    readonly status: string;
    readonly dirtyFiles?: ReadonlyArray<string>;
    readonly providerInstanceId?: string | null;
    readonly model?: string | null;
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
  readonly wakeReasons: ReadonlyArray<string>;
}

const STEWARD_TONES = [
  "bg-primary/15 text-primary",
  "bg-success/15 text-success-foreground",
  "bg-warning/20 text-warning-foreground",
  "bg-danger/15 text-danger-foreground",
  "bg-subtle-strong text-foreground",
  "bg-foreground/10 text-foreground",
] as const;

/** Deterministic Grok-Bot-style geometric avatar badge derived from a project's identity. */
export function stewardAvatarBadge(name: string): {
  readonly letters: string;
  readonly surfaceClass: string;
  readonly textClass: string;
} {
  const cleaned = name.trim() || "Project";
  const words = cleaned.split(/[\s/_-]+/).filter((part) => part.length > 0);
  const letters =
    words.length >= 2
      ? `${words[0]![0]!}${words[1]![0]!}`.toUpperCase()
      : cleaned.slice(0, 2).toUpperCase();
  let hash = 0;
  for (let idx = 0; idx < cleaned.length; idx++) {
    hash = (hash * 31 + cleaned.charCodeAt(idx)) >>> 0;
  }
  const pair = STEWARD_TONES[hash % STEWARD_TONES.length] ?? STEWARD_TONES[0];
  const [surfaceClass = "bg-primary/15", textClass = "text-primary"] = pair.split(" ");
  return { letters, surfaceClass, textClass };
}

export function buildCoordinatorEndpointUrl(baseUrl: string, path: string): string {
  const normalizedBase = baseUrl.trim().replace(/\/+$/, "");
  const normalizedPath = path.startsWith("/") ? path : `/${path}`;
  return `${normalizedBase}${normalizedPath}`;
}

async function signMobileDpopProof(input: {
  readonly method: string;
  readonly url: string;
  readonly accessToken: string;
}): Promise<string> {
  const [{ DpopProof }, Effect, { loadOrCreateProofKey }, { runtime }] = await Promise.all([
    import("@t3tools/client-runtime/relay"),
    import("effect/Effect"),
    import("../cloud/dpop"),
    import("../../lib/runtime"),
  ]);
  return runtime.runPromise(
    Effect.gen(function* () {
      const key = yield* loadOrCreateProofKey();
      return yield* DpopProof.createProof({
        method: input.method,
        url: input.url,
        accessToken: input.accessToken,
        key,
      });
    }),
  );
}

export async function buildCoordinatorAuthHeaders(
  connection: Pick<SavedRemoteConnection, "bearerToken" | "dpopAccessToken">,
  options?: {
    readonly method?: string;
    readonly url?: string;
    readonly signDpopProof?: (input: {
      readonly method: string;
      readonly url: string;
      readonly accessToken: string;
    }) => Promise<string>;
  },
): Promise<Record<string, string>> {
  const headers: Record<string, string> = { "content-type": "application/json" };
  if (connection.bearerToken) {
    headers.authorization = `Bearer ${connection.bearerToken}`;
  } else if (connection.dpopAccessToken) {
    const sign = options?.signDpopProof ?? signMobileDpopProof;
    if (options?.url) {
      headers.authorization = `DPoP ${connection.dpopAccessToken}`;
      headers.dpop = await sign({
        method: (options.method ?? "GET").toUpperCase(),
        url: options.url,
        accessToken: connection.dpopAccessToken,
      });
    } else {
      headers.authorization = `DPoP ${connection.dpopAccessToken}`;
    }
  }
  return headers;
}

async function requestJson<T>(
  connection: SavedRemoteConnection,
  path: string,
  init?: RequestInit,
): Promise<T> {
  const url = buildCoordinatorEndpointUrl(connection.httpBaseUrl, path);
  const method = (init?.method ?? "GET").toUpperCase();
  const authHeaders = await buildCoordinatorAuthHeaders(connection, { method, url });
  const response = await fetch(url, {
    ...init,
    method,
    headers: {
      ...authHeaders,
      ...(init?.headers as Record<string, string> | undefined),
    },
  });
  const payload = (await response.json().catch(() => ({}))) as { error?: string } & T;
  if (!response.ok) {
    throw new Error(payload.error || `Request failed (${response.status})`);
  }
  return payload;
}

export async function fetchMobileCoordinatorThreads(
  connection: SavedRemoteConnection,
): Promise<{ readonly threads: ReadonlyArray<CoordinatorMobileThreadBinding> }> {
  const payload = await requestJson<{
    readonly threads?: ReadonlyArray<CoordinatorMobileThreadBinding>;
  }>(connection, "/api/coordinator/threads", { method: "GET" });
  if (!Array.isArray(payload.threads)) {
    throw new Error("Invalid coordinator threads response");
  }
  return { threads: payload.threads };
}

export function ensureMobileCoordinatorThread(
  connection: SavedRemoteConnection,
  input: { readonly projectId: string },
): Promise<{
  readonly ok: boolean;
  readonly threadId: string;
  readonly created: boolean;
  readonly archived: boolean;
}> {
  return requestJson(connection, "/api/coordinator/thread/ensure", {
    method: "POST",
    body: JSON.stringify(input),
  });
}

export function fetchMobileCoordinatorPulse(
  connection: SavedRemoteConnection,
  projectId: string,
): Promise<CoordinatorMobilePulse> {
  return requestJson<CoordinatorMobilePulse>(
    connection,
    `/api/coordinator/pulse?projectId=${encodeURIComponent(projectId)}`,
    { method: "GET" },
  );
}

export function createMobileCoordinatorIssue(
  connection: SavedRemoteConnection,
  input: {
    readonly projectId: string;
    readonly title: string;
    readonly labels: ReadonlyArray<string>;
    readonly isolation: "mabox" | "worktree";
  },
): Promise<{ readonly ok: true }> {
  return requestJson(connection, "/api/coordinator/issues", {
    method: "POST",
    body: JSON.stringify({
      projectId: input.projectId,
      title: input.title,
      labels: input.labels,
      meta: { version: 1, isolation: input.isolation },
    }),
  });
}

export function addMobileCoordinatorBlockEdge(
  connection: SavedRemoteConnection,
  input: { readonly projectId: string; readonly fromKey: string; readonly toKey: string },
): Promise<{ readonly ok: true }> {
  return requestJson(connection, "/api/coordinator/blocks", {
    method: "POST",
    body: JSON.stringify(input),
  });
}

export function updateMobileCoordinatorConfig(
  connection: SavedRemoteConnection,
  input: { readonly projectId: string; readonly maboxPreferred?: boolean },
): Promise<{ readonly ok: true }> {
  return requestJson(connection, "/api/coordinator/config", {
    method: "POST",
    body: JSON.stringify(input),
  });
}
