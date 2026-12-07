// @effect-diagnostics globalDate:off globalFetch:off nodeBuiltinImport:off -- pure Node App Store Connect REST API v1 client (zero Fastlane/Ruby).
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";

export interface AppStoreConnectCredentials {
  readonly keyId: string;
  readonly issuerId: string;
  readonly privateKeyPem: string;
  readonly teamId?: string | undefined;
}

export interface AscPreflightResult {
  readonly ok: boolean;
  readonly status: number;
  readonly detail: string;
  readonly appCount?: number | undefined;
}

function base64UrlEncode(input: Buffer | string): string {
  const buf = typeof input === "string" ? Buffer.from(input, "utf8") : input;
  return buf.toString("base64").replaceAll("+", "-").replaceAll("/", "_").replaceAll("=", "");
}

export function normalizeAscPrivateKeyPem(raw: string): string {
  const trimmed = raw.trim();
  if (trimmed.includes("-----BEGIN PRIVATE KEY-----")) {
    return `${trimmed}\n`;
  }
  const decoded = Buffer.from(trimmed, "base64").toString("utf8").trim();
  if (decoded.includes("-----BEGIN PRIVATE KEY-----")) {
    return `${decoded}\n`;
  }
  throw new Error("APPLE_API_KEY_BASE64 / private key is neither PEM nor base64-encoded PEM.");
}

export function loadAscCredentialsFromEnv(
  env: Readonly<Record<string, string | undefined>> = process.env,
): AppStoreConnectCredentials | null {
  const keyId = env.APPLE_API_KEY_ID?.trim();
  const issuerId = env.APPLE_API_ISSUER?.trim();
  const rawKey = env.APPLE_API_KEY_BASE64?.trim() || env.APPLE_API_KEY_PEM?.trim();
  const keyFile = env.APPLE_API_KEY_PATH?.trim();

  if (!keyId || !issuerId) return null;

  let pem: string | null = null;
  if (rawKey) {
    pem = normalizeAscPrivateKeyPem(rawKey);
  } else if (keyFile && NodeFS.existsSync(keyFile)) {
    pem = normalizeAscPrivateKeyPem(NodeFS.readFileSync(keyFile, "utf8"));
  }
  if (!pem) return null;

  return {
    keyId,
    issuerId,
    privateKeyPem: pem,
    teamId: env.APPLE_TEAM_ID?.trim(),
  };
}

/**
 * Generates an ES256 App Store Connect API JWT (`aud: appstoreconnect-v1`)
 * using IEEE P1363 raw (R || S) signature encoding required by JWS RFC 7515.
 */
export function createAscJwt(
  creds: AppStoreConnectCredentials,
  nowSeconds: number = Math.floor(Date.now() / 1000),
  lifetimeSeconds = 900,
): string {
  const header = base64UrlEncode(
    JSON.stringify({
      alg: "ES256",
      kid: creds.keyId,
      typ: "JWT",
    }),
  );
  const payload = base64UrlEncode(
    JSON.stringify({
      iss: creds.issuerId,
      iat: nowSeconds,
      exp: nowSeconds + Math.min(1200, Math.max(60, lifetimeSeconds)),
      aud: "appstoreconnect-v1",
    }),
  );
  const signingInput = `${header}.${payload}`;
  const signature = NodeCrypto.sign("sha256", Buffer.from(signingInput, "utf8"), {
    key: creds.privateKeyPem,
    dsaEncoding: "ieee-p1363",
  });
  return `${signingInput}.${base64UrlEncode(signature)}`;
}

async function ascRequest<T>(
  creds: AppStoreConnectCredentials,
  method: "GET" | "POST" | "PATCH",
  path: string,
  body?: unknown,
  fetchImpl: typeof fetch = fetch,
): Promise<{ readonly status: number; readonly data: T | null; readonly rawError?: string }> {
  const token = createAscJwt(creds);
  const res = await fetchImpl(`https://api.appstoreconnect.apple.com${path}`, {
    method,
    headers: {
      authorization: `Bearer ${token}`,
      ...(body !== undefined ? { "content-type": "application/json" } : {}),
    },
    ...(body !== undefined ? { body: JSON.stringify(body) } : {}),
  });
  const text = await res.text();
  if (!res.ok) {
    return { status: res.status, data: null, rawError: text.slice(0, 600) };
  }
  return {
    status: res.status,
    data: text ? (JSON.parse(text) as T) : null,
  };
}

export async function preflightAscCredentials(
  creds: AppStoreConnectCredentials,
  fetchImpl: typeof fetch = fetch,
): Promise<AscPreflightResult> {
  const res = await ascRequest<{ readonly data?: ReadonlyArray<unknown> }>(
    creds,
    "GET",
    "/v1/apps?limit=5",
    undefined,
    fetchImpl,
  );
  if (res.status >= 200 && res.status < 300) {
    const certRes = await ascRequest<{ readonly data?: ReadonlyArray<unknown> }>(
      creds,
      "GET",
      "/v1/certificates?limit=1",
      undefined,
      fetchImpl,
    );
    if (certRes.status < 200 || certRes.status >= 300) {
      const roleHint =
        certRes.status === 403
          ? " Cloud signing requires an App Store Connect Team API Key with the 'Admin' role."
          : "";
      return {
        ok: false,
        status: certRes.status,
        detail: `App Store Connect certificate permission preflight failed (HTTP ${certRes.status}): ${certRes.rawError ?? "unknown error"}.${roleHint}`,
      };
    }
    return {
      ok: true,
      status: res.status,
      appCount: res.data?.data?.length ?? 0,
      detail: `App Store Connect API reachable (${res.data?.data?.length ?? 0} app(s) visible, cloud certificate access verified).`,
    };
  }
  const agreementHint =
    res.rawError && /agreement|contract|403/iu.test(res.rawError)
      ? " Check App Store Connect -> Business / Agreements and accept any pending Apple Developer Program agreement."
      : "";
  return {
    ok: false,
    status: res.status,
    detail: `App Store Connect preflight failed (HTTP ${res.status}): ${res.rawError ?? "unknown error"}.${agreementHint}`,
  };
}

/**
 * Attaches an already-uploaded build (matched by bundleId + buildNumber) to a
 * named TestFlight beta group and optionally sets "What to Test" release notes.
 */
export async function distributeTestFlightBuild(
  creds: AppStoreConnectCredentials,
  input: {
    readonly bundleId: string;
    readonly buildNumber: string;
    readonly groupName?: string | undefined;
    readonly changelog?: string | undefined;
  },
  fetchImpl: typeof fetch = fetch,
): Promise<{ readonly distributed: boolean; readonly detail: string }> {
  const appsRes = await ascRequest<{
    readonly data?: ReadonlyArray<{ readonly id: string }>;
  }>(
    creds,
    "GET",
    `/v1/apps?filter[bundleId]=${encodeURIComponent(input.bundleId)}`,
    undefined,
    fetchImpl,
  );
  const appId = appsRes.data?.data?.[0]?.id;
  if (!appId) {
    return {
      distributed: false,
      detail: `App '${input.bundleId}' not found in App Store Connect yet.`,
    };
  }

  const buildsRes = await ascRequest<{
    readonly data?: ReadonlyArray<{
      readonly id: string;
      readonly attributes?: { readonly processingState?: string };
    }>;
  }>(
    creds,
    "GET",
    `/v1/builds?filter[app]=${encodeURIComponent(appId)}&filter[version]=${encodeURIComponent(input.buildNumber)}&limit=1`,
    undefined,
    fetchImpl,
  );
  const build = buildsRes.data?.data?.[0];
  if (!build) {
    return {
      distributed: false,
      detail: `Build ${input.buildNumber} has not appeared in App Store Connect yet (still processing).`,
    };
  }

  if (input.changelog?.trim()) {
    await ascRequest(
      creds,
      "POST",
      "/v1/betaBuildLocalizations",
      {
        data: {
          type: "betaBuildLocalizations",
          attributes: {
            locale: "en-US",
            whatsNew: input.changelog.trim().slice(0, 4000),
          },
          relationships: {
            build: { data: { type: "builds", id: build.id } },
          },
        },
      },
      fetchImpl,
    );
  }

  if (!input.groupName?.trim()) {
    return {
      distributed: true,
      detail: `Build ${input.buildNumber} found (state=${build.attributes?.processingState ?? "unknown"}); internal testers receive automatic updates.`,
    };
  }

  const requestedGroups = input.groupName
    .split(",")
    .map((name) => name.trim())
    .filter((name) => name.length > 0);

  const groupsRes = await ascRequest<{
    readonly data?: ReadonlyArray<{
      readonly id: string;
      readonly attributes?: {
        readonly name?: string;
        readonly isInternalGroup?: boolean;
        readonly publicLink?: string | null;
      };
    }>;
  }>(creds, "GET", `/v1/apps/${encodeURIComponent(appId)}/betaGroups`, undefined, fetchImpl);
  const existingGroups = groupsRes.data?.data ?? [];

  const summaryParts: string[] = [];
  let attachedCount = 0;
  let needsExternalReview = false;

  for (const targetName of requestedGroups) {
    let group = existingGroups.find(
      (g) => g.attributes?.name?.toLowerCase() === targetName.toLowerCase(),
    );

    if (!group && targetName.toLowerCase() !== "internal") {
      const created = await ascRequest<{
        readonly data?: {
          readonly id: string;
          readonly attributes?: {
            readonly name?: string;
            readonly isInternalGroup?: boolean;
            readonly publicLink?: string | null;
          };
        };
      }>(
        creds,
        "POST",
        "/v1/betaGroups",
        {
          data: {
            type: "betaGroups",
            attributes: {
              name: targetName,
              isInternalGroup: false,
              publicLinkEnabled: true,
              feedbackEnabled: true,
            },
            relationships: {
              app: { data: { type: "apps", id: appId } },
            },
          },
        },
        fetchImpl,
      );
      if (created.status >= 200 && created.status < 300 && created.data?.data) {
        group = created.data.data;
        summaryParts.push(`created external group '${targetName}'`);
      }
    }

    if (!group) {
      summaryParts.push(`group '${targetName}' not found`);
      continue;
    }

    const attachRes = await ascRequest(
      creds,
      "POST",
      `/v1/betaGroups/${encodeURIComponent(group.id)}/relationships/builds`,
      { data: [{ type: "builds", id: build.id }] },
      fetchImpl,
    );
    if (attachRes.status >= 200 && attachRes.status < 300) {
      attachedCount += 1;
      const publicLink = group.attributes?.publicLink;
      summaryParts.push(
        publicLink
          ? `attached to '${targetName}' (publicLink=${publicLink})`
          : `attached to '${targetName}'`,
      );
      if (group.attributes?.isInternalGroup === false) {
        needsExternalReview = true;
      }
    } else {
      summaryParts.push(`failed to attach '${targetName}' (HTTP ${attachRes.status})`);
    }
  }

  if (needsExternalReview) {
    const reviewRes = await ascRequest(
      creds,
      "POST",
      "/v1/betaAppReviewSubmissions",
      {
        data: {
          type: "betaAppReviewSubmissions",
          relationships: {
            build: { data: { type: "builds", id: build.id } },
          },
        },
      },
      fetchImpl,
    );
    if (reviewRes.status >= 200 && reviewRes.status < 300) {
      summaryParts.push("submitted for Beta App Review");
    } else if (reviewRes.status === 409) {
      summaryParts.push("Beta App Review already submitted");
    } else {
      summaryParts.push(`Beta App Review submission returned HTTP ${reviewRes.status}`);
    }
  }

  return {
    distributed: attachedCount > 0,
    detail: `Build ${input.buildNumber}: ${summaryParts.join("; ")}.`,
  };
}
