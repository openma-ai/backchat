import { e2eeFetch } from "@t3tools/client-runtime/rpc";
import Constants from "expo-constants";
import * as Notifications from "expo-notifications";
import { Platform } from "react-native";
import type {
  RelayAgentActivitySnapshotResponse,
  RelayDeviceRegistrationRequest,
  RelayLiveActivityRegistrationRequest,
} from "@t3tools/contracts/relay";

import { loadOrCreateAgentAwarenessDeviceId, loadPreferences } from "../../persistence/imperative";
import type { Preferences } from "../../persistence/mobile-preferences";
import { getAgentLiveActivities } from "./agentLiveActivity";
import { supportsAgentAwarenessPush } from "./capabilities";
import { makeRelayDeviceRegistrationRequest, resolveApsEnvironment } from "./registrationPayload";

const DEFAULT_BACKCHAT_IOS_BUNDLE_ID = "ai.openma.backchat";
const DEFAULT_PUSH_REQUEST_TIMEOUT_MS = 10_000;

export interface BackchatPushSyncResult {
  readonly ok: boolean;
  readonly status: number;
  readonly skipped?: boolean;
  readonly error?: string;
}

export interface BackchatPushEnvironmentTarget {
  readonly environmentId?: string;
  readonly environmentUrl: string;
  readonly authHeader: string;
}

export interface BackchatEnvironmentPushRegistrationOutcome {
  readonly environmentId?: string;
  readonly environmentUrl: string;
  readonly device: BackchatPushSyncResult;
  readonly liveActivitiesRegistered: number;
}

export interface BackchatMultiEnvironmentPushRegistrationSummary {
  readonly skipped: boolean;
  readonly reason?: string;
  readonly deviceId: string | null;
  readonly pushToken: string | null;
  readonly results: ReadonlyArray<BackchatEnvironmentPushRegistrationOutcome>;
}

function normalizeEnvironmentBaseUrl(environmentUrl: string): string {
  return environmentUrl.trim().replace(/\/+$/, "");
}

function iosMajorVersion(): number {
  const version = Platform.Version;
  if (typeof version === "number") {
    return Math.floor(version);
  }
  const major = Number.parseInt(version.split(".")[0] ?? "", 10);
  return Number.isFinite(major) ? major : 18;
}

async function fetchWithTimeout(
  url: string,
  init: RequestInit,
  fetchFn: typeof fetch = e2eeFetch,
  timeoutMs = DEFAULT_PUSH_REQUEST_TIMEOUT_MS,
): Promise<Response> {
  const controller = new AbortController();
  const timer = setTimeout(() => controller.abort(), timeoutMs);
  try {
    return await fetchFn(url, { ...init, signal: controller.signal });
  } finally {
    clearTimeout(timer);
  }
}

export async function syncBackchatDevicePushRegistration(input: {
  readonly environmentUrl: string;
  readonly authHeader: string;
  readonly device: RelayDeviceRegistrationRequest;
  readonly fetchFn?: typeof fetch;
}): Promise<BackchatPushSyncResult> {
  const baseUrl = normalizeEnvironmentBaseUrl(input.environmentUrl);
  try {
    const response = await fetchWithTimeout(
      `${baseUrl}/api/tunnel/push/devices`,
      {
        method: "POST",
        headers: {
          authorization: input.authHeader,
          "content-type": "application/json",
          accept: "application/json",
        },
        body: JSON.stringify(input.device),
      },
      input.fetchFn,
    );
    if (response.status === 404 || response.status === 503) {
      return { ok: false, status: response.status, skipped: true };
    }
    return {
      ok: response.ok,
      status: response.status,
      ...(!response.ok ? { error: `http_${response.status}` } : {}),
    };
  } catch (error) {
    return {
      ok: false,
      status: 0,
      skipped: true,
      error: error instanceof Error ? error.message : String(error),
    };
  }
}

export async function syncBackchatLiveActivityRegistration(input: {
  readonly environmentUrl: string;
  readonly authHeader: string;
  readonly registration: RelayLiveActivityRegistrationRequest;
  readonly fetchFn?: typeof fetch;
}): Promise<BackchatPushSyncResult> {
  const baseUrl = normalizeEnvironmentBaseUrl(input.environmentUrl);
  try {
    const response = await fetchWithTimeout(
      `${baseUrl}/api/tunnel/push/live-activities`,
      {
        method: "POST",
        headers: {
          authorization: input.authHeader,
          "content-type": "application/json",
          accept: "application/json",
        },
        body: JSON.stringify(input.registration),
      },
      input.fetchFn,
    );
    if (response.status === 404 || response.status === 503) {
      return { ok: false, status: response.status, skipped: true };
    }
    return {
      ok: response.ok,
      status: response.status,
      ...(!response.ok ? { error: `http_${response.status}` } : {}),
    };
  } catch (error) {
    return {
      ok: false,
      status: 0,
      skipped: true,
      error: error instanceof Error ? error.message : String(error),
    };
  }
}

export async function unregisterBackchatDevicePush(input: {
  readonly environmentUrl: string;
  readonly authHeader: string;
  readonly deviceId: string;
  readonly fetchFn?: typeof fetch;
}): Promise<BackchatPushSyncResult> {
  const baseUrl = normalizeEnvironmentBaseUrl(input.environmentUrl);
  try {
    const response = await fetchWithTimeout(
      `${baseUrl}/api/tunnel/push/devices/${encodeURIComponent(input.deviceId)}`,
      {
        method: "DELETE",
        headers: {
          authorization: input.authHeader,
          accept: "application/json",
        },
      },
      input.fetchFn,
    );
    if (response.status === 404 || response.status === 503) {
      return { ok: false, status: response.status, skipped: true };
    }
    return {
      ok: response.ok,
      status: response.status,
      ...(!response.ok ? { error: `http_${response.status}` } : {}),
    };
  } catch (error) {
    return {
      ok: false,
      status: 0,
      skipped: true,
      error: error instanceof Error ? error.message : String(error),
    };
  }
}

export async function fetchBackchatActivitySnapshot(input: {
  readonly environmentUrl: string;
  readonly authHeader: string;
  readonly fetchFn?: typeof fetch;
}): Promise<RelayAgentActivitySnapshotResponse | null> {
  const baseUrl = normalizeEnvironmentBaseUrl(input.environmentUrl);
  try {
    const response = await fetchWithTimeout(
      `${baseUrl}/api/tunnel/push/snapshot`,
      {
        method: "GET",
        headers: {
          authorization: input.authHeader,
          accept: "application/json",
        },
      },
      input.fetchFn,
    );
    if (!response.ok) {
      return null;
    }
    const payload = (await response.json().catch(() => null)) as {
      aggregate?: RelayAgentActivitySnapshotResponse["aggregate"];
    } | null;
    if (!payload || !("aggregate" in payload)) {
      return null;
    }
    return { aggregate: payload.aggregate ?? null };
  } catch {
    return null;
  }
}

async function collectNativePushState(observedPushToken?: string): Promise<{
  readonly notificationsEnabled: boolean;
  readonly pushToken: string | null;
  readonly notificationPermissionGranted: boolean;
}> {
  if ((Platform.OS !== "ios" && Platform.OS !== "android") || !supportsAgentAwarenessPush()) {
    return {
      notificationsEnabled: false,
      pushToken: null,
      notificationPermissionGranted: false,
    };
  }

  let permissionGranted = false;
  try {
    const permissions = await Notifications.getPermissionsAsync();
    permissionGranted = permissions.granted;
  } catch {
    permissionGranted = false;
  }

  if (!permissionGranted && Platform.OS !== "android") {
    return {
      notificationsEnabled: false,
      pushToken: null,
      notificationPermissionGranted: false,
    };
  }

  if (observedPushToken && observedPushToken.trim().length > 0) {
    return {
      notificationsEnabled: permissionGranted,
      pushToken: observedPushToken.trim(),
      notificationPermissionGranted: permissionGranted,
    };
  }

  let pushToken: string | null = null;
  try {
    const nativeToken = await Notifications.getDevicePushTokenAsync();
    if (
      nativeToken?.type === Platform.OS &&
      typeof nativeToken.data === "string" &&
      nativeToken.data.trim().length > 0
    ) {
      pushToken = nativeToken.data.trim();
    }
  } catch {
    pushToken = null;
  }

  return {
    notificationsEnabled: permissionGranted,
    pushToken,
    notificationPermissionGranted: permissionGranted,
  };
}

async function collectActiveLiveActivityTokens(): Promise<ReadonlyArray<string>> {
  if (Platform.OS !== "ios") {
    return [];
  }
  try {
    const activities = getAgentLiveActivities();
    const tokens = await Promise.all(
      activities.map(async (activity) => {
        try {
          const token = await activity.getPushToken();
          return typeof token === "string" && token.trim().length > 0 ? token.trim() : null;
        } catch {
          return null;
        }
      }),
    );
    return Array.from(new Set(tokens.filter((token): token is string => token !== null)));
  } catch {
    return [];
  }
}

export async function registerBackchatPushForEnvironments(input: {
  readonly environments: ReadonlyArray<BackchatPushEnvironmentTarget>;
  readonly observedPushToken?: string;
  readonly pushToStartToken?: string;
  readonly preferencesOverride?: Partial<Preferences>;
  readonly fetchFn?: typeof fetch;
}): Promise<BackchatMultiEnvironmentPushRegistrationSummary> {
  if (input.environments.length === 0) {
    return {
      skipped: true,
      reason: "no_environments",
      deviceId: null,
      pushToken: null,
      results: [],
    };
  }
  if ((Platform.OS !== "ios" && Platform.OS !== "android") || !supportsAgentAwarenessPush()) {
    return {
      skipped: true,
      reason: "push_unsupported",
      deviceId: null,
      pushToken: null,
      results: [],
    };
  }

  const [deviceId, storedPreferences, pushState, liveActivityTokens] = await Promise.all([
    loadOrCreateAgentAwarenessDeviceId(),
    loadPreferences(),
    collectNativePushState(input.observedPushToken),
    collectActiveLiveActivityTokens(),
  ]);

  const preferences: Preferences = {
    ...storedPreferences,
    ...input.preferencesOverride,
  };
  const bundleId =
    Platform.OS === "android"
      ? Constants.expoConfig?.android?.package?.trim()
      : Constants.expoConfig?.ios?.bundleIdentifier?.trim() || DEFAULT_BACKCHAT_IOS_BUNDLE_ID;

  const device = makeRelayDeviceRegistrationRequest({
    deviceId,
    label:
      Constants.deviceName?.trim() ||
      // oxlint-disable-next-line t3code/no-untranslated-copy -- device label stored on relay
      (Platform.OS === "android" ? "Android device" : "iOS device"),
    ...(Platform.OS === "android"
      ? {
          platform: "android" as const,
          androidApiLevel: Number(Platform.Version),
          notificationPermissionGranted: pushState.notificationPermissionGranted,
        }
      : {
          platform: "ios" as const,
          iosMajorVersion: iosMajorVersion(),
          apsEnvironment: resolveApsEnvironment(Constants.expoConfig?.extra?.appVariant),
        }),
    appVersion: Constants.expoConfig?.version,
    ...(bundleId ? { bundleId } : {}),
    ...(pushState.pushToken ? { pushToken: pushState.pushToken } : {}),
    ...(Platform.OS === "ios" && input.pushToStartToken?.trim()
      ? { pushToStartToken: input.pushToStartToken.trim() }
      : {}),
    notificationsEnabled: pushState.notificationsEnabled,
    preferences,
  });

  const results = await Promise.all(
    input.environments.map(async (env): Promise<BackchatEnvironmentPushRegistrationOutcome> => {
      const deviceResult = await syncBackchatDevicePushRegistration({
        environmentUrl: env.environmentUrl,
        authHeader: env.authHeader,
        device,
        ...(input.fetchFn ? { fetchFn: input.fetchFn } : {}),
      });

      let liveActivitiesRegistered = 0;
      if (deviceResult.ok && liveActivityTokens.length > 0) {
        const laResults = await Promise.all(
          liveActivityTokens.map((activityPushToken) =>
            syncBackchatLiveActivityRegistration({
              environmentUrl: env.environmentUrl,
              authHeader: env.authHeader,
              registration: { deviceId, activityPushToken },
              ...(input.fetchFn ? { fetchFn: input.fetchFn } : {}),
            }),
          ),
        );
        liveActivitiesRegistered = laResults.filter((result) => result.ok).length;
      }

      return {
        ...(env.environmentId ? { environmentId: env.environmentId } : {}),
        environmentUrl: env.environmentUrl,
        device: deviceResult,
        liveActivitiesRegistered,
      };
    }),
  );

  return {
    skipped: false,
    deviceId,
    pushToken: pushState.pushToken,
    results,
  };
}
