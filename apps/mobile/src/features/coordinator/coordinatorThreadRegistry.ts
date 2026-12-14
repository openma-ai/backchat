import { useEffect, useEffectEvent, useSyncExternalStore } from "react";

import type { SavedRemoteConnection } from "../../lib/connection";
import {
  fetchMobileCoordinatorThreads,
  type CoordinatorMobileThreadBinding,
} from "./coordinatorMobileApi";

const EMPTY_KEYS: ReadonlySet<string> = new Set();

const listeners = new Set<() => void>();
const bindingsByEnvironment = new Map<string, Map<string, string>>();
let boundKeysSnapshot: ReadonlySet<string> = EMPTY_KEYS;
const inFlightByEnvironment = new Map<string, Promise<void>>();
const syncedSignatureByEnvironment = new Map<string, string>();

function scopedCoordinatorThreadKey(environmentId: string, threadId: string): string {
  return `${environmentId}:${threadId}`;
}

function sameKeySet(left: ReadonlySet<string>, right: ReadonlySet<string>): boolean {
  if (left.size !== right.size) return false;
  for (const key of right) {
    if (!left.has(key)) return false;
  }
  return true;
}

function rebuildSnapshot(): boolean {
  const next = new Set<string>();
  for (const [environmentId, projects] of bindingsByEnvironment) {
    for (const threadId of projects.values()) {
      next.add(scopedCoordinatorThreadKey(environmentId, threadId));
    }
  }
  const resolved: ReadonlySet<string> = next.size === 0 ? EMPTY_KEYS : next;
  if (sameKeySet(boundKeysSnapshot, resolved)) {
    return false;
  }
  boundKeysSnapshot = resolved;
  return true;
}

function emitChange(): void {
  for (const listener of listeners) {
    listener();
  }
}

function subscribe(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function getSnapshot(): ReadonlySet<string> {
  return boundKeysSnapshot;
}

export function getMobileCoordinatorThreadId(
  environmentId: string,
  projectId: string,
): string | null {
  const normalizedEnvId = environmentId.trim();
  const normalizedProjectId = projectId.trim();
  if (normalizedEnvId.length === 0 || normalizedProjectId.length === 0) return null;
  return bindingsByEnvironment.get(normalizedEnvId)?.get(normalizedProjectId) ?? null;
}

export function useMobileCoordinatorThreadId(
  environmentId: string,
  projectId: string,
): string | null {
  return useSyncExternalStore(
    subscribe,
    () => getMobileCoordinatorThreadId(environmentId, projectId),
    () => null,
  );
}

export function setMobileCoordinatorThreads(
  environmentId: string,
  entries: ReadonlyArray<CoordinatorMobileThreadBinding>,
): void {
  const normalizedEnvId = environmentId.trim();
  if (normalizedEnvId.length === 0) return;

  const next = new Map<string, string>();
  for (const entry of entries) {
    const projectId = typeof entry.projectId === "string" ? entry.projectId.trim() : "";
    const threadId = typeof entry.threadId === "string" ? entry.threadId.trim() : "";
    if (projectId.length > 0 && threadId.length > 0) {
      next.set(projectId, threadId);
    }
  }

  const previous = bindingsByEnvironment.get(normalizedEnvId);
  let changed = (previous?.size ?? 0) !== next.size;
  if (!changed && previous) {
    for (const [projectId, threadId] of next) {
      if (previous.get(projectId) !== threadId) {
        changed = true;
        break;
      }
    }
  }
  if (!changed) return;

  if (next.size === 0) {
    bindingsByEnvironment.delete(normalizedEnvId);
  } else {
    bindingsByEnvironment.set(normalizedEnvId, next);
  }
  rebuildSnapshot();
  emitChange();
}

export function recordMobileCoordinatorThread(
  environmentId: string,
  projectId: string,
  threadId: string | null | undefined,
): void {
  const normalizedEnvId = environmentId.trim();
  const normalizedProjectId = projectId.trim();
  if (normalizedEnvId.length === 0 || normalizedProjectId.length === 0) return;

  const normalizedThreadId =
    typeof threadId === "string" && threadId.trim().length > 0 ? threadId.trim() : null;
  const projects = bindingsByEnvironment.get(normalizedEnvId);

  if (normalizedThreadId === null) {
    if (!projects || !projects.has(normalizedProjectId)) return;
    projects.delete(normalizedProjectId);
    if (projects.size === 0) {
      bindingsByEnvironment.delete(normalizedEnvId);
    }
  } else {
    if (projects?.get(normalizedProjectId) === normalizedThreadId) return;
    if (projects) {
      projects.set(normalizedProjectId, normalizedThreadId);
    } else {
      bindingsByEnvironment.set(
        normalizedEnvId,
        new Map([[normalizedProjectId, normalizedThreadId]]),
      );
    }
  }

  rebuildSnapshot();
  emitChange();
}

export function resetMobileCoordinatorThreadRegistryForTests(): void {
  bindingsByEnvironment.clear();
  inFlightByEnvironment.clear();
  syncedSignatureByEnvironment.clear();
  if (boundKeysSnapshot !== EMPTY_KEYS) {
    boundKeysSnapshot = EMPTY_KEYS;
    emitChange();
  }
}

export function getMobileCoordinatorThreadKeysForTests(): ReadonlySet<string> {
  return getSnapshot();
}

function connectionSyncSignature(connection: SavedRemoteConnection): string {
  return `${connection.httpBaseUrl.trim()}|${connection.bearerToken ?? ""}|${connection.dpopAccessToken ?? ""}`;
}

function syncConnectionCoordinatorThreads(connection: SavedRemoteConnection): void {
  const environmentId = connection.environmentId;
  const httpBaseUrl = connection.httpBaseUrl?.trim() ?? "";
  if (httpBaseUrl.length === 0) return;

  const signature = connectionSyncSignature(connection);
  if (
    inFlightByEnvironment.has(environmentId) ||
    syncedSignatureByEnvironment.get(environmentId) === signature
  ) {
    return;
  }

  const pending = fetchMobileCoordinatorThreads(connection)
    .then(({ threads }) => {
      setMobileCoordinatorThreads(environmentId, threads);
      syncedSignatureByEnvironment.set(environmentId, signature);
    })
    .catch(() => {
      // Best-effort while offline, unauthenticated, or against servers without coordinator routes.
    })
    .finally(() => {
      if (inFlightByEnvironment.get(environmentId) === pending) {
        inFlightByEnvironment.delete(environmentId);
      }
    });
  inFlightByEnvironment.set(environmentId, pending);
}

export function syncMobileCoordinatorConnections(
  connections: ReadonlyArray<SavedRemoteConnection>,
  connectedEnvironmentIds?: ReadonlySet<string> | ReadonlyArray<string>,
): void {
  const connectedSet =
    connectedEnvironmentIds === undefined
      ? null
      : connectedEnvironmentIds instanceof Set
        ? connectedEnvironmentIds
        : new Set(connectedEnvironmentIds);
  for (const connection of connections) {
    if (!connection.httpBaseUrl?.trim()) continue;
    if (connectedSet !== null && !connectedSet.has(connection.environmentId)) {
      syncedSignatureByEnvironment.delete(connection.environmentId);
      continue;
    }
    syncConnectionCoordinatorThreads(connection);
  }
}

export function useMobileCoordinatorThreadKeys(
  connections:
    | Readonly<Record<string, SavedRemoteConnection>>
    | ReadonlyArray<SavedRemoteConnection>,
  connectedEnvironmentIds?: ReadonlySet<string> | ReadonlyArray<string>,
): ReadonlySet<string> {
  const hiddenKeys = useSyncExternalStore(subscribe, getSnapshot, getSnapshot);
  const connectionList = Array.isArray(connections) ? connections : Object.values(connections);
  const syncableConnections = connectionList.filter(
    (connection): connection is SavedRemoteConnection =>
      Boolean(connection && connection.httpBaseUrl?.trim()),
  );
  const connectedSet =
    connectedEnvironmentIds === undefined
      ? null
      : connectedEnvironmentIds instanceof Set
        ? connectedEnvironmentIds
        : new Set(connectedEnvironmentIds);
  const syncKey = syncableConnections
    .map((connection) => {
      const connected = connectedSet === null || connectedSet.has(connection.environmentId);
      return `${connection.environmentId}:${connected ? "1" : "0"}:${connectionSyncSignature(connection)}`;
    })
    .sort()
    .join("\n");

  const syncAll = useEffectEvent(() => {
    syncMobileCoordinatorConnections(syncableConnections, connectedSet ?? undefined);
  });

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- hydrates bound coordinator thread IDs from each connected environment server
  useEffect(() => {
    if (syncKey.length === 0) return;
    syncAll();
  }, [syncKey]);

  return hiddenKeys;
}

export function filterOutMobileCoordinatorThreads<
  T extends { readonly environmentId: string; readonly id: string },
>(threads: readonly T[], hiddenKeys: ReadonlySet<string>): readonly T[] {
  if (hiddenKeys.size === 0 || threads.length === 0) {
    return threads;
  }
  let filtered: T[] | null = null;
  for (let index = 0; index < threads.length; index += 1) {
    const thread = threads[index]!;
    if (hiddenKeys.has(scopedCoordinatorThreadKey(thread.environmentId, thread.id))) {
      if (filtered === null) {
        filtered = threads.slice(0, index);
      }
    } else if (filtered !== null) {
      filtered.push(thread);
    }
  }
  return filtered ?? threads;
}
