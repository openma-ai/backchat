import type { EnvironmentId } from "@t3tools/contracts";
import { useEffect, useSyncExternalStore } from "react";

import {
  fetchCoordinatorThreads,
  setCoordinatorBindingListener,
  type CoordinatorThreadBindingDto,
} from "./coordinatorApi";

const STORAGE_KEY = "backchat:coordinator-thread-ids";
const EMPTY_THREAD_IDS: ReadonlySet<string> = new Set();

const listeners = new Set<() => void>();
const threadIdByProjectId = new Map<string, string>();
let boundThreadIdsSnapshot: ReadonlySet<string> = EMPTY_THREAD_IDS;
let hydratedFromStorage = false;
let inFlightSync: Promise<void> | null = null;
let syncedKey: string | null = null;

function readStorage(): Storage | null {
  try {
    if (typeof window === "undefined") return null;
    const storage = window.localStorage;
    if (
      storage === undefined ||
      typeof storage.getItem !== "function" ||
      typeof storage.setItem !== "function" ||
      typeof storage.removeItem !== "function"
    ) {
      return null;
    }
    return storage;
  } catch {
    return null;
  }
}

function sameThreadIdSet(left: ReadonlySet<string>, right: ReadonlySet<string>): boolean {
  if (left.size !== right.size) return false;
  for (const id of right) {
    if (!left.has(id)) return false;
  }
  return true;
}

function rebuildSnapshot(): boolean {
  const next: ReadonlySet<string> =
    threadIdByProjectId.size === 0 ? EMPTY_THREAD_IDS : new Set(threadIdByProjectId.values());
  if (sameThreadIdSet(boundThreadIdsSnapshot, next)) {
    return false;
  }
  boundThreadIdsSnapshot = next;
  return true;
}

function persistMap(): void {
  const storage = readStorage();
  if (storage === null) return;
  try {
    if (threadIdByProjectId.size === 0) {
      storage.removeItem(STORAGE_KEY);
    } else {
      storage.setItem(STORAGE_KEY, JSON.stringify(Object.fromEntries(threadIdByProjectId)));
    }
  } catch {
    // Ignore storage quota or private-mode failures.
  }
}

function emitChange(): void {
  for (const listener of listeners) {
    listener();
  }
}

function ensureHydrated(): void {
  if (hydratedFromStorage) return;
  hydratedFromStorage = true;
  const storage = readStorage();
  if (storage === null) return;
  try {
    const raw = storage.getItem(STORAGE_KEY);
    if (!raw) return;
    const parsed: unknown = JSON.parse(raw);
    if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) return;
    for (const [projectId, threadId] of Object.entries(parsed as Record<string, unknown>)) {
      const normalizedProjectId = projectId.trim();
      const normalizedThreadId = typeof threadId === "string" ? threadId.trim() : "";
      if (normalizedProjectId.length > 0 && normalizedThreadId.length > 0) {
        threadIdByProjectId.set(normalizedProjectId, normalizedThreadId);
      }
    }
    rebuildSnapshot();
  } catch {
    // Ignore corrupt persisted entries.
  }
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function getThreadIdsSnapshot(): ReadonlySet<string> {
  ensureHydrated();
  return boundThreadIdsSnapshot;
}

function getServerSnapshot(): ReadonlySet<string> {
  return EMPTY_THREAD_IDS;
}

export function setCoordinatorThreads(entries: ReadonlyArray<CoordinatorThreadBindingDto>): void {
  hydratedFromStorage = true;
  const next = new Map<string, string>();
  for (const entry of entries) {
    const projectId = typeof entry.projectId === "string" ? entry.projectId.trim() : "";
    const threadId = typeof entry.threadId === "string" ? entry.threadId.trim() : "";
    if (projectId.length > 0 && threadId.length > 0) {
      next.set(projectId, threadId);
    }
  }

  let mapChanged = next.size !== threadIdByProjectId.size;
  if (!mapChanged) {
    for (const [projectId, threadId] of next) {
      if (threadIdByProjectId.get(projectId) !== threadId) {
        mapChanged = true;
        break;
      }
    }
  }
  if (!mapChanged) return;

  threadIdByProjectId.clear();
  for (const [projectId, threadId] of next) {
    threadIdByProjectId.set(projectId, threadId);
  }
  persistMap();
  rebuildSnapshot();
  emitChange();
}

export function recordCoordinatorThread(
  projectId: string,
  threadId: string | null | undefined,
): void {
  ensureHydrated();
  const normalizedProjectId = projectId.trim();
  if (normalizedProjectId.length === 0) return;
  const normalizedThreadId =
    typeof threadId === "string" && threadId.trim().length > 0 ? threadId.trim() : null;

  if (normalizedThreadId === null) {
    if (!threadIdByProjectId.has(normalizedProjectId)) return;
    threadIdByProjectId.delete(normalizedProjectId);
  } else {
    if (threadIdByProjectId.get(normalizedProjectId) === normalizedThreadId) return;
    threadIdByProjectId.set(normalizedProjectId, normalizedThreadId);
  }

  persistMap();
  rebuildSnapshot();
  emitChange();
}

export function resetCoordinatorThreadRegistryForTests(): void {
  threadIdByProjectId.clear();
  hydratedFromStorage = false;
  inFlightSync = null;
  syncedKey = null;
  const storage = readStorage();
  if (storage !== null) {
    try {
      storage.removeItem(STORAGE_KEY);
    } catch {
      // Ignore storage failures in tests.
    }
  }
  if (boundThreadIdsSnapshot !== EMPTY_THREAD_IDS) {
    boundThreadIdsSnapshot = EMPTY_THREAD_IDS;
    emitChange();
  }
}

export function getCoordinatorThreadIdsForTests(): ReadonlySet<string> {
  return getThreadIdsSnapshot();
}

function triggerCoordinatorThreadsSync(key: string): void {
  if (inFlightSync !== null || syncedKey === key) return;
  const pending = fetchCoordinatorThreads()
    .then(({ threads }) => {
      setCoordinatorThreads(threads);
      syncedKey = key;
    })
    .catch(() => {
      // Best-effort while offline, unauthenticated, or in unit tests without the coordinator API.
    })
    .finally(() => {
      if (inFlightSync === pending) {
        inFlightSync = null;
      }
    });
  inFlightSync = pending;
}

setCoordinatorBindingListener(recordCoordinatorThread);

export function useCoordinatorThreadIds(options?: {
  readonly sync?: boolean;
  readonly syncKey?: string;
}): ReadonlySet<string> {
  const shouldSync = options?.sync ?? true;
  const syncKey = options?.syncKey ?? "default";
  const threadIds = useSyncExternalStore(subscribe, getThreadIdsSnapshot, getServerSnapshot);

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- hydrates bound coordinator thread IDs from the primary server HTTP endpoint
  useEffect(() => {
    if (!shouldSync) return;
    triggerCoordinatorThreadsSync(syncKey);
  }, [shouldSync, syncKey]);

  return threadIds;
}

export function useCoordinatorThreadId(projectId: string): string | null {
  return useSyncExternalStore(
    subscribe,
    () => {
      ensureHydrated();
      return threadIdByProjectId.get(projectId) ?? null;
    },
    () => null,
  );
}

export function isCoordinatorThreadForEnvironment(
  thread: { readonly environmentId: EnvironmentId; readonly id: string },
  primaryEnvironmentId: EnvironmentId | null,
  coordinatorThreadIds: ReadonlySet<string>,
): boolean {
  return (
    primaryEnvironmentId !== null &&
    thread.environmentId === primaryEnvironmentId &&
    coordinatorThreadIds.has(thread.id)
  );
}

export function filterOutCoordinatorThreads<
  T extends { readonly environmentId: EnvironmentId; readonly id: string },
>(
  threads: readonly T[],
  primaryEnvironmentId: EnvironmentId | null,
  coordinatorThreadIds: ReadonlySet<string>,
): readonly T[] {
  if (primaryEnvironmentId === null || coordinatorThreadIds.size === 0 || threads.length === 0) {
    return threads;
  }
  let filtered: T[] | null = null;
  for (let index = 0; index < threads.length; index += 1) {
    const thread = threads[index]!;
    if (isCoordinatorThreadForEnvironment(thread, primaryEnvironmentId, coordinatorThreadIds)) {
      if (filtered === null) {
        filtered = threads.slice(0, index);
      }
    } else if (filtered !== null) {
      filtered.push(thread);
    }
  }
  return filtered ?? threads;
}
