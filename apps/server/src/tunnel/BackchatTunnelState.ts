// oxlint-disable effecttsgo/node-builtin-import, effecttsgo/global-date, effecttsgo/global-fetch -- Persists owner-only tunnel credentials and registers via HTTP outside Effect runtime.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

import {
  deriveWebhookEncryptionPublicKey,
  getOrCreateBackchatE2eeIdentity,
  signBackchatNodePopHeaders,
} from "./BackchatE2eeIdentity.ts";

export const DEFAULT_BACKCHAT_TUNNEL_RELAY_URL = "https://api.backchat.openma.ai";
const LEGACY_BACKCHAT_TUNNEL_RELAY_ORIGIN = "https://relay.backchat.openma.ai";
const BACKCHAT_TUNNEL_CONFIG_FILENAME = "backchat-tunnel.json";

export interface BackchatTunnelPolicy {
  readonly openBeta: boolean;
  readonly inviteRequired: boolean;
  readonly tunnelDomain: string;
  readonly subdomainPrefix: string;
}

export interface PersistedBackchatTunnelConfig {
  readonly relayUrl: string;
  readonly slug: string;
  readonly publicUrl: string;
  readonly nodeToken: string;
  readonly environmentId: string;
  readonly label?: string;
  readonly popBound?: boolean;
  readonly webhookSealed?: boolean;
  readonly strictE2eeOnly?: boolean;
  readonly registeredAt: string;
}

export function backchatTunnelConfigPath(stateDir: string): string {
  return NodePath.join(stateDir, BACKCHAT_TUNNEL_CONFIG_FILENAME);
}

function normalizeRelayUrl(raw: string): string {
  const trimmed = raw.trim();
  const parsed = new URL(trimmed);
  if (parsed.protocol !== "https:" && parsed.protocol !== "http:") {
    throw new Error(`Unsupported tunnel relay protocol: ${parsed.protocol}`);
  }
  if (parsed.origin.toLowerCase() === LEGACY_BACKCHAT_TUNNEL_RELAY_ORIGIN) {
    return DEFAULT_BACKCHAT_TUNNEL_RELAY_URL;
  }
  return parsed.origin;
}

export function readPersistedTunnelConfig(stateDir: string): PersistedBackchatTunnelConfig | null {
  const filePath = backchatTunnelConfigPath(stateDir);
  try {
    const raw = NodeFS.readFileSync(filePath, "utf8");
    const parsed = JSON.parse(raw) as Partial<PersistedBackchatTunnelConfig>;
    if (
      typeof parsed.relayUrl !== "string" ||
      typeof parsed.slug !== "string" ||
      typeof parsed.publicUrl !== "string" ||
      typeof parsed.nodeToken !== "string" ||
      typeof parsed.environmentId !== "string" ||
      typeof parsed.registeredAt !== "string"
    ) {
      return null;
    }
    if (
      parsed.relayUrl.trim().length === 0 ||
      parsed.slug.trim().length === 0 ||
      parsed.publicUrl.trim().length === 0 ||
      parsed.nodeToken.trim().length === 0 ||
      parsed.environmentId.trim().length === 0
    ) {
      return null;
    }
    const normalizedRelayUrl = normalizeRelayUrl(parsed.relayUrl);
    const config: PersistedBackchatTunnelConfig = {
      relayUrl: normalizedRelayUrl,
      slug: parsed.slug.trim().toLowerCase(),
      publicUrl: new URL(parsed.publicUrl).origin,
      nodeToken: parsed.nodeToken.trim(),
      environmentId: parsed.environmentId.trim(),
      ...(typeof parsed.label === "string" && parsed.label.trim().length > 0
        ? { label: parsed.label.trim() }
        : {}),
      ...(typeof parsed.popBound === "boolean" ? { popBound: parsed.popBound } : {}),
      ...(typeof parsed.webhookSealed === "boolean" ? { webhookSealed: parsed.webhookSealed } : {}),
      ...(typeof parsed.strictE2eeOnly === "boolean"
        ? { strictE2eeOnly: parsed.strictE2eeOnly }
        : {}),
      registeredAt: parsed.registeredAt,
    };
    if (parsed.relayUrl.trim() !== normalizedRelayUrl) {
      try {
        writePersistedTunnelConfig(stateDir, config);
      } catch {
        // Best-effort on-disk migration from legacy relay host; never fail config reads.
      }
    }
    return config;
  } catch {
    return null;
  }
}

export function writePersistedTunnelConfig(
  stateDir: string,
  config: PersistedBackchatTunnelConfig,
): string {
  NodeFS.mkdirSync(stateDir, { recursive: true, mode: 0o700 });
  const filePath = backchatTunnelConfigPath(stateDir);
  const tmpPath = `${filePath}.tmp.${process.pid}.${Date.now()}`;
  NodeFS.writeFileSync(tmpPath, `${JSON.stringify(config, null, 2)}\n`, {
    encoding: "utf8",
    mode: 0o600,
  });
  NodeFS.renameSync(tmpPath, filePath);
  try {
    NodeFS.chmodSync(filePath, 0o600);
  } catch {}
  return filePath;
}

export function removePersistedTunnelConfig(stateDir: string): boolean {
  const filePath = backchatTunnelConfigPath(stateDir);
  try {
    NodeFS.unlinkSync(filePath);
    return true;
  } catch {
    return false;
  }
}

const POLICY_CACHE_TTL_MS = 5 * 60_000;
const POLICY_ERROR_CACHE_TTL_MS = 30_000;
const policyCacheByRelay = new Map<
  string,
  { readonly policy: BackchatTunnelPolicy | null; readonly expiresAt: number }
>();
const inFlightPolicyByRelay = new Map<string, Promise<BackchatTunnelPolicy | null>>();

export function resetBackchatTunnelPolicyCacheForTest(): void {
  policyCacheByRelay.clear();
  inFlightPolicyByRelay.clear();
}

export async function fetchBackchatTunnelPolicy(
  relayUrl: string = DEFAULT_BACKCHAT_TUNNEL_RELAY_URL,
  options?: { readonly forceRefresh?: boolean },
): Promise<BackchatTunnelPolicy | null> {
  let normalized: string;
  try {
    normalized = normalizeRelayUrl(relayUrl);
  } catch {
    return null;
  }

  const now = Date.now();
  if (!options?.forceRefresh) {
    const cached = policyCacheByRelay.get(normalized);
    if (cached && cached.expiresAt > now) {
      return cached.policy;
    }
    const existing = inFlightPolicyByRelay.get(normalized);
    if (existing) {
      return existing;
    }
  }

  const request = (async (): Promise<BackchatTunnelPolicy | null> => {
    try {
      let response = await fetch(`${normalized}/api/v1/config`, {
        headers: { accept: "application/json" },
      });
      if (response.status === 404) {
        response = await fetch(`${normalized}/api/tunnel/policy`, {
          headers: { accept: "application/json" },
        });
      }
      if (!response.ok) {
        policyCacheByRelay.set(normalized, {
          policy: null,
          expiresAt: Date.now() + POLICY_ERROR_CACHE_TTL_MS,
        });
        return null;
      }
      const payload = (await response.json()) as Partial<BackchatTunnelPolicy>;
      if (typeof payload.openBeta !== "boolean") {
        policyCacheByRelay.set(normalized, {
          policy: null,
          expiresAt: Date.now() + POLICY_ERROR_CACHE_TTL_MS,
        });
        return null;
      }
      const policy: BackchatTunnelPolicy = {
        openBeta: payload.openBeta,
        inviteRequired: payload.inviteRequired ?? !payload.openBeta,
        tunnelDomain: typeof payload.tunnelDomain === "string" ? payload.tunnelDomain : "openma.ai",
        subdomainPrefix:
          typeof payload.subdomainPrefix === "string" ? payload.subdomainPrefix : "bc-",
      };
      policyCacheByRelay.set(normalized, {
        policy,
        expiresAt: Date.now() + POLICY_CACHE_TTL_MS,
      });
      return policy;
    } catch {
      policyCacheByRelay.set(normalized, {
        policy: null,
        expiresAt: Date.now() + POLICY_ERROR_CACHE_TTL_MS,
      });
      return null;
    } finally {
      inFlightPolicyByRelay.delete(normalized);
    }
  })();

  inFlightPolicyByRelay.set(normalized, request);
  return request;
}

export async function registerWithBackchatTunnel(input: {
  readonly relayUrl: string;
  readonly joinCode?: string;
  readonly environmentId: string;
  readonly label?: string;
  readonly stateDir?: string;
  readonly identityPubKey?: string;
  readonly webhookEncPubKey?: string;
}): Promise<PersistedBackchatTunnelConfig> {
  const relayUrl = normalizeRelayUrl(input.relayUrl);
  const trimmedCode = input.joinCode?.trim() ?? "";
  let identityPubKey = input.identityPubKey?.trim() || "";
  let webhookEncPubKey = input.webhookEncPubKey?.trim() || "";
  if (input.stateDir && (!identityPubKey || !webhookEncPubKey)) {
    const identity = getOrCreateBackchatE2eeIdentity(input.stateDir);
    if (!identityPubKey) {
      identityPubKey = identity.publicKeyBase64Url;
    }
    if (!webhookEncPubKey) {
      webhookEncPubKey = deriveWebhookEncryptionPublicKey(identity.privateKey).publicKeyBase64Url;
    }
  }
  const body = JSON.stringify({
    ...(trimmedCode.length > 0 ? { joinCode: trimmedCode } : {}),
    environmentId: input.environmentId.trim(),
    ...(input.label && input.label.trim().length > 0 ? { label: input.label.trim() } : {}),
    ...(identityPubKey.length > 0 ? { identityPubKey } : {}),
    ...(webhookEncPubKey.length > 0 ? { webhookEncPubKey } : {}),
  });
  const init: RequestInit = {
    method: "POST",
    headers: {
      "content-type": "application/json",
      accept: "application/json",
    },
    body,
  };
  let response = await fetch(`${relayUrl}/api/v1/devices/register`, init);
  if (response.status === 404) {
    response = await fetch(`${relayUrl}/api/nodes/register`, init);
  }

  const payload = (await response.json().catch(() => ({}))) as {
    slug?: string;
    publicUrl?: string;
    nodeToken?: string;
    environmentId?: string;
    label?: string | null;
    popBound?: boolean;
    webhookSealed?: boolean;
    createdAt?: string;
    error?: string;
    message?: string;
  };

  if (!response.ok) {
    throw new Error(
      `Tunnel registration failed (${response.status}): ${payload.message ?? payload.error ?? response.statusText}`,
    );
  }
  if (
    typeof payload.slug !== "string" ||
    typeof payload.publicUrl !== "string" ||
    typeof payload.nodeToken !== "string" ||
    typeof payload.environmentId !== "string"
  ) {
    throw new Error("Tunnel relay returned an incomplete registration payload.");
  }

  return {
    relayUrl,
    slug: payload.slug.trim().toLowerCase(),
    publicUrl: new URL(payload.publicUrl).origin,
    nodeToken: payload.nodeToken.trim(),
    environmentId: payload.environmentId.trim(),
    ...(typeof payload.label === "string" && payload.label.trim().length > 0
      ? { label: payload.label.trim() }
      : {}),
    ...(typeof payload.popBound === "boolean" ? { popBound: payload.popBound } : {}),
    ...(typeof payload.webhookSealed === "boolean" ? { webhookSealed: payload.webhookSealed } : {}),
    registeredAt: payload.createdAt ?? new Date().toISOString(),
  };
}

export async function rotateBackchatTunnelToken(
  stateDir: string,
  config: PersistedBackchatTunnelConfig,
): Promise<PersistedBackchatTunnelConfig> {
  const relayUrl = normalizeRelayUrl(config.relayUrl);
  const path = "/api/v1/devices/rotate-token";
  const identity = getOrCreateBackchatE2eeIdentity(stateDir);
  const webhookEncPubKey = deriveWebhookEncryptionPublicKey(identity.privateKey).publicKeyBase64Url;
  const popHeaders = signBackchatNodePopHeaders({
    identityPrivateKey32: identity.privateKey,
    method: "POST",
    path,
    slug: config.slug,
    environmentId: config.environmentId,
  });
  const response = await fetch(`${relayUrl}${path}`, {
    method: "POST",
    headers: {
      authorization: `Bearer ${config.nodeToken}`,
      "x-backchat-slug": config.slug,
      "x-backchat-environment-id": config.environmentId,
      "x-backchat-identity-pubkey": identity.publicKeyBase64Url,
      "x-backchat-webhook-enc-pubkey": webhookEncPubKey,
      accept: "application/json",
      ...popHeaders,
    },
  });
  const payload = (await response.json().catch(() => ({}))) as {
    nodeToken?: string;
    popBound?: boolean;
    webhookSealed?: boolean;
    error?: string;
    message?: string;
  };
  if (
    !response.ok ||
    typeof payload.nodeToken !== "string" ||
    payload.nodeToken.trim().length === 0
  ) {
    throw new Error(
      `Tunnel token rotation failed (${response.status}): ${payload.message ?? payload.error ?? response.statusText}`,
    );
  }
  const updated: PersistedBackchatTunnelConfig = {
    ...config,
    nodeToken: payload.nodeToken.trim(),
    ...(typeof payload.popBound === "boolean" ? { popBound: payload.popBound } : {}),
    ...(typeof payload.webhookSealed === "boolean" ? { webhookSealed: payload.webhookSealed } : {}),
  };
  writePersistedTunnelConfig(stateDir, updated);
  return updated;
}
