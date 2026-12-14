import type { ExecutionEnvironmentDescriptor } from "@t3tools/contracts";
import {
  extractE2eeFingerprintFromUrl,
  verifyE2eeIdentityBundle,
  type VerifiedE2eeIdentityBundle,
} from "@t3tools/shared/e2eeChannel";
import { isLocalLoopbackHost } from "@t3tools/shared/hostClassification";
import { readPairingAppLink } from "@t3tools/shared/remote";
import * as Context from "effect/Context";
import * as DateTime from "effect/DateTime";
import * as Effect from "effect/Effect";
import * as Option from "effect/Option";
import * as Ref from "effect/Ref";
import * as Schema from "effect/Schema";
import * as Semaphore from "effect/Semaphore";

import { ConnectionBlockedError } from "./model.ts";

export const E2eePinSource = Schema.Literals(["pairing", "tofu"]);
export type E2eePinSource = typeof E2eePinSource.Type;

export const E2eeFingerprintPin = Schema.Struct({
  fingerprint: Schema.String,
  pinnedAt: Schema.String,
  source: E2eePinSource,
});
export type E2eeFingerprintPin = typeof E2eeFingerprintPin.Type;

const isE2eeFingerprintPin = Schema.is(E2eeFingerprintPin);

export const E2eeFingerprintPinRecord = Schema.Record(Schema.String, E2eeFingerprintPin);
export type E2eeFingerprintPinRecord = typeof E2eeFingerprintPinRecord.Type;

export const E2EE_PIN_STORAGE_KEY_PREFIX = "t3code:e2ee-pin:";

export const E2EE_FINGERPRINT_MISMATCH_DETAIL =
  "Server E2EE identity fingerprint mismatch. Refusing connection to protect against MITM.";

export interface E2eePinStorageAdapter {
  readonly getSync: (environmentId: string) => E2eeFingerprintPin | null;
  readonly setSync: (environmentId: string, pin: E2eeFingerprintPin) => void;
  readonly removeSync: (environmentId: string) => void;
}

export interface E2eePinStoreService {
  readonly get: (environmentId: string) => Effect.Effect<Option.Option<E2eeFingerprintPin>>;
  readonly set: (environmentId: string, pin: E2eeFingerprintPin) => Effect.Effect<void>;
  readonly remove: (environmentId: string) => Effect.Effect<void>;
}

export function e2eeIdentityMismatchError(
  detail = E2EE_FINGERPRINT_MISMATCH_DETAIL,
  options?: { readonly via?: "relay" | "direct" },
): ConnectionBlockedError {
  return new ConnectionBlockedError({
    reason: "authentication",
    detail,
    hop: "server",
    ...(options?.via !== undefined ? { via: options.via } : {}),
  });
}

export function isLoopbackHttpBaseUrl(httpBaseUrl: string): boolean {
  try {
    return isLocalLoopbackHost(new URL(httpBaseUrl).hostname);
  } catch {
    return false;
  }
}

export function parsePairingUrlE2eeFingerprint(url: string): string | null {
  const trimmed = url.trim();
  if (trimmed.length === 0) {
    return null;
  }
  const unwrapped = readPairingAppLink(trimmed) ?? trimmed;
  return extractE2eeFingerprintFromUrl(unwrapped);
}

export function makeInMemoryE2eePinStore(
  initial?: ReadonlyMap<string, E2eeFingerprintPin>,
): E2eePinStoreService & E2eePinStorageAdapter {
  const pins = new Map<string, E2eeFingerprintPin>(initial);

  const getSync = (environmentId: string): E2eeFingerprintPin | null =>
    pins.get(environmentId) ?? null;

  const setSync = (environmentId: string, pin: E2eeFingerprintPin): void => {
    pins.set(environmentId, pin);
  };

  const removeSync = (environmentId: string): void => {
    pins.delete(environmentId);
  };

  return {
    getSync,
    setSync,
    removeSync,
    get: (environmentId) => Effect.sync(() => Option.fromNullishOr(getSync(environmentId))),
    set: (environmentId, pin) => Effect.sync(() => setSync(environmentId, pin)),
    remove: (environmentId) => Effect.sync(() => removeSync(environmentId)),
  };
}

export interface SyncKeyValueStorage {
  readonly getItem: (key: string) => string | null;
  readonly setItem: (key: string, value: string) => void;
  readonly removeItem: (key: string) => void;
}

function defaultBrowserLocalStorage(): SyncKeyValueStorage | null {
  try {
    if (typeof globalThis.localStorage !== "undefined") {
      return globalThis.localStorage;
    }
  } catch {
    // Storage access can throw in restricted browser contexts.
  }
  return null;
}

export function makeLocalStorageE2eePinStore(
  storage: SyncKeyValueStorage | null = defaultBrowserLocalStorage(),
  keyPrefix = E2EE_PIN_STORAGE_KEY_PREFIX,
): E2eePinStoreService & E2eePinStorageAdapter {
  const fallback = new Map<string, E2eeFingerprintPin>();

  const getSync = (environmentId: string): E2eeFingerprintPin | null => {
    const key = `${keyPrefix}${environmentId}`;
    if (storage !== null) {
      try {
        const raw = storage.getItem(key);
        if (raw === null) {
          return fallback.get(environmentId) ?? null;
        }
        const parsed: unknown = JSON.parse(raw);
        if (isE2eeFingerprintPin(parsed)) {
          fallback.set(environmentId, parsed);
          return parsed;
        }
      } catch {
        // Fall through to in-memory copy when storage is unavailable or corrupted.
      }
    }
    return fallback.get(environmentId) ?? null;
  };

  const setSync = (environmentId: string, pin: E2eeFingerprintPin): void => {
    fallback.set(environmentId, pin);
    if (storage !== null) {
      try {
        storage.setItem(`${keyPrefix}${environmentId}`, JSON.stringify(pin));
      } catch {
        // Keep in-memory pin even if browser quota/storage throws.
      }
    }
  };

  const removeSync = (environmentId: string): void => {
    fallback.delete(environmentId);
    if (storage !== null) {
      try {
        storage.removeItem(`${keyPrefix}${environmentId}`);
      } catch {
        // Ignore storage removal errors.
      }
    }
  };

  return {
    getSync,
    setSync,
    removeSync,
    get: (environmentId) => Effect.sync(() => Option.fromNullishOr(getSync(environmentId))),
    set: (environmentId, pin) => Effect.sync(() => setSync(environmentId, pin)),
    remove: (environmentId) => Effect.sync(() => removeSync(environmentId)),
  };
}

export function decodeE2eePinRecordJson(
  raw: string | null | undefined,
): Record<string, E2eeFingerprintPin> {
  if (!raw || raw.trim().length === 0) {
    return {};
  }
  try {
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null || Array.isArray(parsed)) {
      return {};
    }
    const result: Record<string, E2eeFingerprintPin> = {};
    for (const [key, value] of Object.entries(parsed)) {
      if (key.length > 0 && isE2eeFingerprintPin(value)) {
        result[key] = value;
      }
    }
    return result;
  } catch {
    return {};
  }
}

export const makeAsyncE2eePinStore = Effect.fn("clientRuntime.connection.makeAsyncE2eePinStore")(
  function* (backend: {
    readonly readRaw: Effect.Effect<string | null | undefined>;
    readonly writeRaw: (raw: string) => Effect.Effect<void>;
  }): Effect.fn.Return<E2eePinStoreService> {
    const cache = yield* Ref.make<Option.Option<Map<string, E2eeFingerprintPin>>>(Option.none());
    const lock = yield* Semaphore.make(1);

    const loadUnlocked = Effect.gen(function* () {
      const cached = yield* Ref.get(cache);
      if (Option.isSome(cached)) {
        return cached.value;
      }
      const raw = yield* backend.readRaw;
      const map = new Map<string, E2eeFingerprintPin>(Object.entries(decodeE2eePinRecordJson(raw)));
      yield* Ref.set(cache, Option.some(map));
      return map;
    });

    const persistUnlocked = (map: Map<string, E2eeFingerprintPin>) =>
      backend.writeRaw(JSON.stringify(Object.fromEntries(map.entries())));

    return {
      get: (environmentId) =>
        lock.withPermits(1)(
          loadUnlocked.pipe(Effect.map((map) => Option.fromNullishOr(map.get(environmentId)))),
        ),
      set: (environmentId, pin) =>
        lock.withPermits(1)(
          Effect.gen(function* () {
            const current = yield* loadUnlocked;
            const next = new Map(current);
            next.set(environmentId, pin);
            yield* persistUnlocked(next);
            yield* Ref.set(cache, Option.some(next));
          }),
        ),
      remove: (environmentId) =>
        lock.withPermits(1)(
          Effect.gen(function* () {
            const current = yield* loadUnlocked;
            if (!current.has(environmentId)) {
              return;
            }
            const next = new Map(current);
            next.delete(environmentId);
            yield* persistUnlocked(next);
            yield* Ref.set(cache, Option.some(next));
          }),
        ),
    };
  },
);

export class E2eePinStore extends Context.Reference<E2eePinStoreService>(
  "@t3tools/client-runtime/connection/E2eePinStore",
  {
    defaultValue: () => makeInMemoryE2eePinStore(),
  },
) {}

export const verifyAndPinDescriptorE2eeIdentity = Effect.fn(
  "clientRuntime.connection.verifyAndPinDescriptorE2eeIdentity",
)(function* (input: {
  readonly environmentId: string;
  readonly descriptor: Pick<ExecutionEnvironmentDescriptor, "e2eeIdentity">;
  readonly expectedPairingFingerprint?: string | undefined;
  readonly pinStore?: E2eePinStoreService | undefined;
  readonly via?: "relay" | "direct" | undefined;
  readonly now?: (() => string) | undefined;
}): Effect.fn.Return<VerifiedE2eeIdentityBundle | null, ConnectionBlockedError> {
  const store = input.pinStore ?? (yield* E2eePinStore);
  const existingPin = Option.getOrUndefined(yield* store.get(input.environmentId));
  const expectedPairingFingerprint = input.expectedPairingFingerprint?.trim() || undefined;
  const bundle = input.descriptor.e2eeIdentity;
  const resolveNowIso = input.now
    ? Effect.sync(input.now)
    : DateTime.now.pipe(Effect.map(DateTime.formatIso));
  const mismatchError = () =>
    e2eeIdentityMismatchError(
      E2EE_FINGERPRINT_MISMATCH_DETAIL,
      input.via !== undefined ? { via: input.via } : undefined,
    );

  if (existingPin !== undefined) {
    if (bundle === undefined) {
      return yield* mismatchError();
    }
    const verified = yield* Effect.try({
      try: () => {
        const matchedExisting = verifyE2eeIdentityBundle({
          bundle,
          environmentId: input.environmentId,
          expectedFingerprint: existingPin.fingerprint,
        });
        if (expectedPairingFingerprint !== undefined) {
          return verifyE2eeIdentityBundle({
            bundle,
            environmentId: input.environmentId,
            expectedFingerprint: expectedPairingFingerprint,
          });
        }
        return matchedExisting;
      },
      catch: mismatchError,
    });
    if (expectedPairingFingerprint !== undefined && existingPin.source !== "pairing") {
      yield* store.set(input.environmentId, {
        fingerprint: verified.fingerprint,
        pinnedAt: yield* resolveNowIso,
        source: "pairing",
      });
    }
    return verified;
  }

  if (expectedPairingFingerprint !== undefined) {
    if (bundle === undefined) {
      return yield* mismatchError();
    }
    const verified = yield* Effect.try({
      try: () =>
        verifyE2eeIdentityBundle({
          bundle,
          environmentId: input.environmentId,
          expectedFingerprint: expectedPairingFingerprint,
        }),
      catch: mismatchError,
    });
    yield* store.set(input.environmentId, {
      fingerprint: verified.fingerprint,
      pinnedAt: yield* resolveNowIso,
      source: "pairing",
    });
    return verified;
  }

  if (bundle === undefined) {
    return null;
  }

  const verified = yield* Effect.try({
    try: () =>
      verifyE2eeIdentityBundle({
        bundle,
        environmentId: input.environmentId,
      }),
    catch: mismatchError,
  });
  yield* store.set(input.environmentId, {
    fingerprint: verified.fingerprint,
    pinnedAt: yield* resolveNowIso,
    source: "tofu",
  });
  return verified;
});
