/**
 * Self-hosted Expo Updates Protocol v1 server module for Backchat.
 *
 * Implements https://docs.expo.dev/technical-specs/expo-updates-1/ with zero
 * external dependencies, backed by Cloudflare Durable Object `SqlStorage`.
 */

export type OtaPlatform = "ios" | "android";

export interface OtaAsset {
  readonly hash: string;
  readonly key: string;
  readonly contentType: string;
  readonly fileExtension?: string;
  readonly url: string;
  readonly metadata?: Readonly<Record<string, unknown>>;
  readonly mainBundleFilename?: string;
  readonly embeddedAssetFilename?: string;
}

export interface OtaManifest {
  readonly id: string;
  readonly createdAt: string;
  readonly runtimeVersion: string;
  readonly launchAsset: OtaAsset;
  readonly assets: readonly OtaAsset[];
  readonly metadata: Readonly<Record<string, unknown>>;
  readonly extra: Readonly<Record<string, unknown>>;
}

export interface OtaReleaseSummary {
  readonly id: string;
  readonly channel: string;
  readonly platform: OtaPlatform;
  readonly runtimeVersion: string;
  readonly createdAt: string;
  readonly message: string | null;
  readonly gitSha: string | null;
  readonly active: boolean;
  readonly rolledBack: boolean;
  readonly assetCount: number;
}

type OtaReleaseRow = {
  readonly id: string;
  readonly channel: string;
  readonly platform: string;
  readonly runtime_version: string;
  readonly created_at: string;
  readonly message: string | null;
  readonly git_sha: string | null;
  readonly manifest_json: string;
  readonly active: number;
  readonly rolled_back: number;
  readonly created_at_ms: number;
};

const UUID_PATTERN = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;
const CHANNEL_PATTERN = /^[a-zA-Z0-9._-]{1,64}$/;
const DEFAULT_CHANNEL = "production";
const DEFAULT_RELEASE_LIMIT = 50;
const MAX_RELEASE_LIMIT = 200;
const CRLF = "\r\n";

const EXPO_PROTOCOL_HEADERS: Readonly<Record<string, string>> = {
  "expo-protocol-version": "1",
  "expo-sfv-version": "0",
  "cache-control": "private, max-age=0",
};

function isPlainRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === "object" && value !== null && !Array.isArray(value);
}

function jsonResponse(
  body: unknown,
  status = 200,
  extraHeaders: Record<string, string> = {},
): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      "content-type": "application/json; charset=utf-8",
      "cache-control": "no-store",
      ...extraHeaders,
    },
  });
}

function normalizePlatform(value: unknown): OtaPlatform | null {
  if (typeof value !== "string") {
    return null;
  }
  const normalized = value.trim().toLowerCase();
  if (normalized === "ios" || normalized === "android") {
    return normalized;
  }
  return null;
}

function normalizeChannel(value: unknown, fallback?: string): string | null {
  if (value === undefined || value === null) {
    return fallback ?? null;
  }
  if (typeof value !== "string") {
    return null;
  }
  const trimmed = value.trim();
  if (trimmed.length === 0) {
    return fallback ?? null;
  }
  return CHANNEL_PATTERN.test(trimmed) ? trimmed : null;
}

function normalizeRuntimeVersion(value: unknown): string | null {
  if (typeof value !== "string") {
    return null;
  }
  const trimmed = value.trim();
  if (trimmed.length === 0 || trimmed.length > 128 || /\s/.test(trimmed)) {
    return null;
  }
  return trimmed;
}

function normalizeUuid(value: unknown): string | null {
  if (typeof value !== "string") {
    return null;
  }
  const trimmed = value.trim();
  return UUID_PATTERN.test(trimmed) ? trimmed.toLowerCase() : null;
}

function normalizeOptionalString(value: unknown, maxLength: number): string | null {
  if (typeof value !== "string") {
    return null;
  }
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed.slice(0, maxLength) : null;
}

function isValidHttpUrl(value: string): boolean {
  try {
    const parsed = new URL(value);
    return parsed.protocol === "https:" || parsed.protocol === "http:";
  } catch {
    return false;
  }
}

function validateAsset(
  raw: unknown,
  label: string,
  requireFileExtension: boolean,
):
  | { readonly ok: true; readonly asset: OtaAsset }
  | { readonly ok: false; readonly error: string } {
  if (!isPlainRecord(raw)) {
    return { ok: false, error: `${label} must be an object` };
  }

  const hash = typeof raw.hash === "string" ? raw.hash.trim() : "";
  const key = typeof raw.key === "string" ? raw.key.trim() : "";
  const contentType = typeof raw.contentType === "string" ? raw.contentType.trim() : "";
  const url = typeof raw.url === "string" ? raw.url.trim() : "";
  const fileExtension =
    typeof raw.fileExtension === "string" ? raw.fileExtension.trim() : undefined;

  if (!hash) {
    return { ok: false, error: `${label}.hash is required` };
  }
  if (!key) {
    return { ok: false, error: `${label}.key is required` };
  }
  if (!contentType) {
    return { ok: false, error: `${label}.contentType is required` };
  }
  if (!url || !isValidHttpUrl(url)) {
    return { ok: false, error: `${label}.url must be a valid http(s) URL` };
  }
  if (requireFileExtension && (!fileExtension || fileExtension.length === 0)) {
    return { ok: false, error: `${label}.fileExtension is required` };
  }
  if (raw.fileExtension !== undefined && typeof raw.fileExtension !== "string") {
    return { ok: false, error: `${label}.fileExtension must be a string` };
  }
  if (raw.metadata !== undefined && !isPlainRecord(raw.metadata)) {
    return { ok: false, error: `${label}.metadata must be an object` };
  }
  if (raw.mainBundleFilename !== undefined && typeof raw.mainBundleFilename !== "string") {
    return { ok: false, error: `${label}.mainBundleFilename must be a string` };
  }
  if (raw.embeddedAssetFilename !== undefined && typeof raw.embeddedAssetFilename !== "string") {
    return { ok: false, error: `${label}.embeddedAssetFilename must be a string` };
  }

  const asset: OtaAsset = {
    hash,
    key,
    contentType,
    ...(fileExtension ? { fileExtension } : {}),
    url,
    ...(isPlainRecord(raw.metadata) ? { metadata: raw.metadata } : {}),
    ...(typeof raw.mainBundleFilename === "string"
      ? { mainBundleFilename: raw.mainBundleFilename }
      : {}),
    ...(typeof raw.embeddedAssetFilename === "string"
      ? { embeddedAssetFilename: raw.embeddedAssetFilename }
      : {}),
  };

  return { ok: true, asset };
}

function prefersMultipartResponse(request: Request): boolean {
  const accept = request.headers.get("accept")?.toLowerCase() ?? "";
  if (accept.includes("multipart/mixed")) {
    return true;
  }
  if (accept.includes("application/json") || accept.includes("application/expo+json")) {
    return false;
  }
  return request.headers.get("expo-protocol-version") === "1" && !accept.includes("*/*");
}

interface MultipartPart {
  readonly name: string;
  readonly contentType: string;
  readonly body: string;
}

function buildMultipartMixedResponse(parts: readonly MultipartPart[]): Response {
  const boundary = `backchat-ota-${crypto.randomUUID().replaceAll("-", "")}`;
  const chunks: string[] = [];

  for (const part of parts) {
    chunks.push(
      `--${boundary}${CRLF}` +
        `content-disposition: form-data; name="${part.name}"${CRLF}` +
        `content-type: ${part.contentType}${CRLF}` +
        `${CRLF}` +
        `${part.body}${CRLF}`,
    );
  }
  chunks.push(`--${boundary}--${CRLF}`);

  return new Response(chunks.join(""), {
    status: 200,
    headers: {
      ...EXPO_PROTOCOL_HEADERS,
      "content-type": `multipart/mixed; boundary=${boundary}`,
    },
  });
}

function buildDirectiveResponse(
  directive: Record<string, unknown>,
  useMultipart: boolean,
  jsonStatus: number,
): Response {
  if (useMultipart) {
    return buildMultipartMixedResponse([
      {
        name: "directive",
        contentType: "application/json; charset=utf-8",
        body: JSON.stringify(directive),
      },
    ]);
  }
  if (jsonStatus === 204) {
    return new Response(null, {
      status: 204,
      headers: { ...EXPO_PROTOCOL_HEADERS },
    });
  }
  return new Response(JSON.stringify(directive), {
    status: jsonStatus,
    headers: {
      ...EXPO_PROTOCOL_HEADERS,
      "content-type": "application/json; charset=utf-8",
    },
  });
}

function buildManifestResponse(
  manifestJson: string,
  useMultipart: boolean,
  extensions: Record<string, unknown> = { assetRequestHeaders: {} },
): Response {
  if (useMultipart) {
    return buildMultipartMixedResponse([
      {
        name: "manifest",
        contentType: "application/json; charset=utf-8",
        body: manifestJson,
      },
      {
        name: "extensions",
        contentType: "application/json; charset=utf-8",
        body: JSON.stringify(extensions),
      },
    ]);
  }
  return new Response(manifestJson, {
    status: 200,
    headers: {
      ...EXPO_PROTOCOL_HEADERS,
      "content-type": "application/json; charset=utf-8",
    },
  });
}

function countManifestAssets(manifestJson: string): number {
  try {
    const parsed = JSON.parse(manifestJson) as { assets?: unknown };
    return Array.isArray(parsed.assets) ? parsed.assets.length : 0;
  } catch {
    return 0;
  }
}

function toReleaseSummary(row: OtaReleaseRow): OtaReleaseSummary {
  return {
    id: row.id,
    channel: row.channel,
    platform: row.platform === "android" ? "android" : "ios",
    runtimeVersion: row.runtime_version,
    createdAt: row.created_at,
    message: row.message,
    gitSha: row.git_sha,
    active: row.active === 1,
    rolledBack: row.rolled_back === 1,
    assetCount: countManifestAssets(row.manifest_json),
  };
}

/**
 * Initialize the SQLite schema for OTA releases inside `TunnelRegistryDO`.
 */
export function initOtaSchema(sql: SqlStorage): void {
  sql.exec(`
    CREATE TABLE IF NOT EXISTS ota_releases (
      id TEXT PRIMARY KEY,
      channel TEXT NOT NULL,
      platform TEXT NOT NULL,
      runtime_version TEXT NOT NULL,
      created_at TEXT NOT NULL,
      message TEXT,
      git_sha TEXT,
      manifest_json TEXT NOT NULL,
      active INTEGER NOT NULL DEFAULT 1,
      rolled_back INTEGER NOT NULL DEFAULT 0,
      created_at_ms INTEGER NOT NULL
    );
    CREATE INDEX IF NOT EXISTS idx_ota_lookup
      ON ota_releases(channel, platform, runtime_version, active, created_at_ms DESC);
  `);
}

/**
 * Handle a public Expo Updates Protocol v1 manifest request from `expo-updates`
 * or curl/browser inspection tools.
 */
export async function handleOtaManifestRequest(
  request: Request,
  sql: SqlStorage,
): Promise<Response> {
  if (request.method !== "GET" && request.method !== "HEAD") {
    return jsonResponse({ error: "method_not_allowed" }, 405, { ...EXPO_PROTOCOL_HEADERS });
  }

  const url = new URL(request.url);
  const platform = normalizePlatform(
    request.headers.get("expo-platform") ?? url.searchParams.get("platform"),
  );
  if (!platform) {
    return jsonResponse(
      {
        error: "invalid_platform",
        message: "Header 'expo-platform' (or query '?platform=') must be 'ios' or 'android'.",
      },
      400,
      { ...EXPO_PROTOCOL_HEADERS },
    );
  }

  const runtimeVersion = normalizeRuntimeVersion(
    request.headers.get("expo-runtime-version") ??
      url.searchParams.get("runtime-version") ??
      url.searchParams.get("runtimeVersion"),
  );
  if (!runtimeVersion) {
    return jsonResponse(
      {
        error: "invalid_runtime_version",
        message: "Header 'expo-runtime-version' (or query '?runtime-version=') is required.",
      },
      400,
      { ...EXPO_PROTOCOL_HEADERS },
    );
  }

  const channel = normalizeChannel(
    request.headers.get("expo-channel-name") ?? url.searchParams.get("channel"),
    DEFAULT_CHANNEL,
  );
  if (!channel) {
    return jsonResponse(
      {
        error: "invalid_channel",
        message: "Channel name must match [a-zA-Z0-9._-]{1,64}.",
      },
      400,
      { ...EXPO_PROTOCOL_HEADERS },
    );
  }

  const currentUpdateId = request.headers.get("expo-current-update-id")?.trim() || null;
  const embeddedUpdateId = request.headers.get("expo-embedded-update-id")?.trim() || null;
  const useMultipart = prefersMultipartResponse(request);

  const latest = sql
    .exec<OtaReleaseRow>(
      `SELECT id, channel, platform, runtime_version, created_at, message, git_sha, manifest_json, active, rolled_back, created_at_ms
       FROM ota_releases
       WHERE channel = ? AND platform = ? AND runtime_version = ? AND active = 1 AND rolled_back = 0
       ORDER BY created_at_ms DESC
       LIMIT 1`,
      channel,
      platform,
      runtimeVersion,
    )
    .toArray()[0];

  if (!latest) {
    const latestRolledBack = sql
      .exec<{ readonly created_at_ms: number }>(
        `SELECT created_at_ms
         FROM ota_releases
         WHERE channel = ? AND platform = ? AND runtime_version = ? AND rolled_back = 1
         ORDER BY created_at_ms DESC
         LIMIT 1`,
        channel,
        platform,
        runtimeVersion,
      )
      .toArray()[0];

    const clientRunningNonEmbeddedUpdate =
      currentUpdateId !== null &&
      (!embeddedUpdateId || currentUpdateId.toLowerCase() !== embeddedUpdateId.toLowerCase());

    if (latestRolledBack && clientRunningNonEmbeddedUpdate) {
      // Ensure commitTime is strictly newer than the rolled-back release so expo-updates'
      // LoaderSelectionPolicy accepts the rollBackToEmbedded directive.
      const commitTime = new Date(
        Math.max(Date.now(), latestRolledBack.created_at_ms + 1000),
      ).toISOString();
      return buildDirectiveResponse(
        {
          type: "rollBackToEmbedded",
          parameters: { commitTime },
        },
        useMultipart,
        200,
      );
    }

    return buildDirectiveResponse({ type: "noUpdateAvailable" }, useMultipart, 204);
  }

  if (currentUpdateId && latest.id.toLowerCase() === currentUpdateId.toLowerCase()) {
    return buildDirectiveResponse({ type: "noUpdateAvailable" }, useMultipart, 204);
  }

  return buildManifestResponse(latest.manifest_json, useMultipart);
}

/** Handle internal/admin OTA release & rollback endpoints inside `TunnelRegistryDO`. */
export async function handleOtaAdminRequest(request: Request, sql: SqlStorage): Promise<Response> {
  const url = new URL(request.url);
  const { pathname } = url;

  if (request.method === "GET" && pathname === "/internal/ota/releases") {
    return handleListReleases(url, sql);
  }

  if (request.method === "GET" && pathname.startsWith("/internal/ota/releases/")) {
    const id = decodeURIComponent(pathname.slice("/internal/ota/releases/".length));
    return handleGetRelease(id, sql);
  }

  if (request.method === "POST" && pathname === "/internal/ota/releases") {
    return handlePublishRelease(request, sql);
  }

  if (request.method === "POST" && pathname === "/internal/ota/rollback") {
    return handleRollbackRelease(request, sql);
  }

  if (request.method === "DELETE" && pathname.startsWith("/internal/ota/releases/")) {
    const id = decodeURIComponent(pathname.slice("/internal/ota/releases/".length));
    return handleDeleteRelease(id, url, sql);
  }

  return jsonResponse({ error: "not_found" }, 404);
}

function handleListReleases(url: URL, sql: SqlStorage): Response {
  const channelFilter = url.searchParams.get("channel")?.trim() || null;
  const platformFilter = url.searchParams.get("platform")?.trim().toLowerCase() || null;
  const runtimeVersionFilter =
    url.searchParams.get("runtimeVersion")?.trim() ||
    url.searchParams.get("runtime-version")?.trim() ||
    null;

  const parsedLimit = Number.parseInt(url.searchParams.get("limit") ?? "", 10);
  const limit = Number.isFinite(parsedLimit)
    ? Math.max(1, Math.min(MAX_RELEASE_LIMIT, parsedLimit))
    : DEFAULT_RELEASE_LIMIT;

  const clauses: string[] = [];
  const params: unknown[] = [];

  if (channelFilter) {
    clauses.push("channel = ?");
    params.push(channelFilter);
  }
  if (platformFilter) {
    clauses.push("platform = ?");
    params.push(platformFilter);
  }
  if (runtimeVersionFilter) {
    clauses.push("runtime_version = ?");
    params.push(runtimeVersionFilter);
  }

  const whereSql = clauses.length > 0 ? `WHERE ${clauses.join(" AND ")}` : "";
  params.push(limit);

  const rows = sql
    .exec<OtaReleaseRow>(
      `SELECT id, channel, platform, runtime_version, created_at, message, git_sha, manifest_json, active, rolled_back, created_at_ms
       FROM ota_releases
       ${whereSql}
       ORDER BY created_at_ms DESC
       LIMIT ?`,
      ...params,
    )
    .toArray();

  return jsonResponse({
    releases: rows.map(toReleaseSummary),
  });
}

function handleGetRelease(rawId: string, sql: SqlStorage): Response {
  const id = normalizeUuid(rawId);
  if (!id) {
    return jsonResponse({ error: "invalid_release_id" }, 400);
  }
  const row = sql
    .exec<OtaReleaseRow>(
      `SELECT id, channel, platform, runtime_version, created_at, message, git_sha, manifest_json, active, rolled_back, created_at_ms
       FROM ota_releases
       WHERE id = ?`,
      id,
    )
    .toArray()[0];

  if (!row) {
    return jsonResponse({ error: "release_not_found" }, 404);
  }

  return jsonResponse({
    release: toReleaseSummary(row),
    manifest: JSON.parse(row.manifest_json) as OtaManifest,
  });
}

async function handlePublishRelease(request: Request, sql: SqlStorage): Promise<Response> {
  let rawBody: unknown;
  try {
    rawBody = await request.json();
  } catch {
    return jsonResponse({ error: "invalid_json" }, 400);
  }

  if (!isPlainRecord(rawBody)) {
    return jsonResponse({ error: "invalid_payload", message: "Body must be a JSON object." }, 400);
  }

  // Support both flat payload and nested `{ manifest: { ... }, channel, platform, message, gitSha }`.
  const nestedManifest = isPlainRecord(rawBody.manifest) ? rawBody.manifest : null;

  const id = normalizeUuid(rawBody.id ?? nestedManifest?.id);
  if (!id) {
    return jsonResponse({ error: "invalid_id", message: "'id' must be a valid UUID string." }, 400);
  }

  const channel = normalizeChannel(rawBody.channel);
  if (!channel) {
    return jsonResponse(
      { error: "invalid_channel", message: "'channel' must match [a-zA-Z0-9._-]{1,64}." },
      400,
    );
  }

  const platform = normalizePlatform(rawBody.platform);
  if (!platform) {
    return jsonResponse(
      { error: "invalid_platform", message: "'platform' must be 'ios' or 'android'." },
      400,
    );
  }

  const runtimeVersion = normalizeRuntimeVersion(
    rawBody.runtimeVersion ?? nestedManifest?.runtimeVersion,
  );
  if (!runtimeVersion) {
    return jsonResponse(
      {
        error: "invalid_runtime_version",
        message: "'runtimeVersion' is required and cannot contain whitespace.",
      },
      400,
    );
  }

  const rawCreatedAt = rawBody.createdAt ?? nestedManifest?.createdAt;
  let createdAt: string;
  let createdAtMs: number;
  if (rawCreatedAt === undefined) {
    createdAtMs = Date.now();
    createdAt = new Date(createdAtMs).toISOString();
  } else if (typeof rawCreatedAt === "string" && Number.isFinite(Date.parse(rawCreatedAt))) {
    createdAtMs = Date.parse(rawCreatedAt);
    createdAt = new Date(createdAtMs).toISOString();
  } else {
    return jsonResponse(
      { error: "invalid_created_at", message: "'createdAt' must be a valid ISO 8601 timestamp." },
      400,
    );
  }

  const launchAssetResult = validateAsset(
    rawBody.launchAsset ?? nestedManifest?.launchAsset,
    "launchAsset",
    false,
  );
  if (!launchAssetResult.ok) {
    return jsonResponse({ error: "invalid_launch_asset", message: launchAssetResult.error }, 400);
  }

  const rawAssets = rawBody.assets ?? nestedManifest?.assets;
  if (rawAssets !== undefined && !Array.isArray(rawAssets)) {
    return jsonResponse({ error: "invalid_assets", message: "'assets' must be an array." }, 400);
  }

  const validatedAssets: OtaAsset[] = [];
  for (let i = 0; i < (rawAssets?.length ?? 0); i++) {
    const assetResult = validateAsset(rawAssets?.[i], `assets[${i}]`, true);
    if (!assetResult.ok) {
      return jsonResponse({ error: "invalid_assets", message: assetResult.error }, 400);
    }
    validatedAssets.push(assetResult.asset);
  }

  const rawMetadata = rawBody.metadata ?? nestedManifest?.metadata;
  if (rawMetadata !== undefined && !isPlainRecord(rawMetadata)) {
    return jsonResponse(
      { error: "invalid_metadata", message: "'metadata' must be a JSON object." },
      400,
    );
  }

  const rawExtra = rawBody.extra ?? nestedManifest?.extra;
  if (rawExtra !== undefined && !isPlainRecord(rawExtra)) {
    return jsonResponse({ error: "invalid_extra", message: "'extra' must be a JSON object." }, 400);
  }

  const message = normalizeOptionalString(rawBody.message, 500);
  const gitSha = normalizeOptionalString(rawBody.gitSha, 64);

  const existing = sql
    .exec<{ readonly id: string }>("SELECT id FROM ota_releases WHERE id = ?", id)
    .toArray()[0];
  if (existing) {
    return jsonResponse(
      { error: "release_already_exists", message: `Release '${id}' already exists.` },
      409,
    );
  }

  const manifest: OtaManifest = {
    id,
    createdAt,
    runtimeVersion,
    launchAsset: launchAssetResult.asset,
    assets: validatedAssets,
    metadata: rawMetadata ?? {},
    extra: rawExtra ?? {},
  };
  const manifestJson = JSON.stringify(manifest);

  sql.exec(
    `INSERT INTO ota_releases (
       id, channel, platform, runtime_version, created_at, message, git_sha, manifest_json, active, rolled_back, created_at_ms
     ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, 1, 0, ?)`,
    id,
    channel,
    platform,
    runtimeVersion,
    createdAt,
    message,
    gitSha,
    manifestJson,
    createdAtMs,
  );

  const summary: OtaReleaseSummary = {
    id,
    channel,
    platform,
    runtimeVersion,
    createdAt,
    message,
    gitSha,
    active: true,
    rolledBack: false,
    assetCount: validatedAssets.length,
  };

  return jsonResponse({ ok: true, release: summary, manifest }, 201);
}

async function handleRollbackRelease(request: Request, sql: SqlStorage): Promise<Response> {
  let rawBody: unknown;
  try {
    rawBody = await request.json();
  } catch {
    return jsonResponse({ error: "invalid_json" }, 400);
  }

  if (!isPlainRecord(rawBody)) {
    return jsonResponse({ error: "invalid_payload", message: "Body must be a JSON object." }, 400);
  }

  const channel = normalizeChannel(rawBody.channel);
  if (!channel) {
    return jsonResponse(
      { error: "invalid_channel", message: "'channel' must match [a-zA-Z0-9._-]{1,64}." },
      400,
    );
  }

  const platform = normalizePlatform(rawBody.platform);
  if (!platform) {
    return jsonResponse(
      { error: "invalid_platform", message: "'platform' must be 'ios' or 'android'." },
      400,
    );
  }

  const runtimeVersion = normalizeRuntimeVersion(rawBody.runtimeVersion);
  if (!runtimeVersion) {
    return jsonResponse(
      {
        error: "invalid_runtime_version",
        message: "'runtimeVersion' is required and cannot contain whitespace.",
      },
      400,
    );
  }

  const hasTargetReleaseId =
    rawBody.targetReleaseId !== undefined &&
    rawBody.targetReleaseId !== null &&
    rawBody.targetReleaseId !== "";

  if (hasTargetReleaseId) {
    const targetReleaseId = normalizeUuid(rawBody.targetReleaseId);
    if (!targetReleaseId) {
      return jsonResponse(
        { error: "invalid_target_release_id", message: "'targetReleaseId' must be a valid UUID." },
        400,
      );
    }

    const targetRow = sql
      .exec<OtaReleaseRow>(
        `SELECT id, channel, platform, runtime_version, created_at, message, git_sha, manifest_json, active, rolled_back, created_at_ms
         FROM ota_releases
         WHERE id = ? AND channel = ? AND platform = ? AND runtime_version = ?`,
        targetReleaseId,
        channel,
        platform,
        runtimeVersion,
      )
      .toArray()[0];

    if (!targetRow) {
      return jsonResponse(
        {
          error: "release_not_found",
          message: `Target release '${targetReleaseId}' not found for ${channel}/${platform}/${runtimeVersion}.`,
        },
        404,
      );
    }

    const maxRow = sql
      .exec<{ readonly max_ms: number | null }>(
        `SELECT MAX(created_at_ms) AS max_ms
         FROM ota_releases
         WHERE channel = ? AND platform = ? AND runtime_version = ?`,
        channel,
        platform,
        runtimeVersion,
      )
      .toArray()[0];

    const promotedMs = Math.max(Date.now(), (maxRow?.max_ms ?? 0) + 1000);
    const promotedAt = new Date(promotedMs).toISOString();
    const promotedId = crypto.randomUUID().toLowerCase();

    const parsedTargetManifest = JSON.parse(targetRow.manifest_json) as OtaManifest;
    const promotedManifest: OtaManifest = {
      ...parsedTargetManifest,
      id: promotedId,
      createdAt: promotedAt,
    };

    const promotedMessage = targetRow.message
      ? `Rollback to ${targetReleaseId.slice(0, 8)}: ${targetRow.message}`.slice(0, 500)
      : `Rollback to ${targetReleaseId.slice(0, 8)}`;

    sql.exec(
      `INSERT INTO ota_releases (
         id, channel, platform, runtime_version, created_at, message, git_sha, manifest_json, active, rolled_back, created_at_ms
       ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, 1, 0, ?)`,
      promotedId,
      channel,
      platform,
      runtimeVersion,
      promotedAt,
      promotedMessage,
      targetRow.git_sha,
      JSON.stringify(promotedManifest),
      promotedMs,
    );

    const promotedSummary: OtaReleaseSummary = {
      id: promotedId,
      channel,
      platform,
      runtimeVersion,
      createdAt: promotedAt,
      message: promotedMessage,
      gitSha: targetRow.git_sha,
      active: true,
      rolledBack: false,
      assetCount: promotedManifest.assets.length,
    };

    return jsonResponse({
      ok: true,
      action: "promoted",
      targetReleaseId,
      release: promotedSummary,
      activeRelease: promotedSummary,
    });
  }

  // Without targetReleaseId: deactivate the current latest active release so clients
  // fall back to the previous active release (or embedded bundle if none remains).
  const currentLatest = sql
    .exec<OtaReleaseRow>(
      `SELECT id, channel, platform, runtime_version, created_at, message, git_sha, manifest_json, active, rolled_back, created_at_ms
       FROM ota_releases
       WHERE channel = ? AND platform = ? AND runtime_version = ? AND active = 1 AND rolled_back = 0
       ORDER BY created_at_ms DESC
       LIMIT 1`,
      channel,
      platform,
      runtimeVersion,
    )
    .toArray()[0];

  if (!currentLatest) {
    return jsonResponse(
      {
        error: "no_active_release",
        message: `No active release found for ${channel}/${platform}/${runtimeVersion}.`,
      },
      404,
    );
  }

  sql.exec("UPDATE ota_releases SET active = 0, rolled_back = 1 WHERE id = ?", currentLatest.id);

  const fallbackRow = sql
    .exec<OtaReleaseRow>(
      `SELECT id, channel, platform, runtime_version, created_at, message, git_sha, manifest_json, active, rolled_back, created_at_ms
       FROM ota_releases
       WHERE channel = ? AND platform = ? AND runtime_version = ? AND active = 1 AND rolled_back = 0
       ORDER BY created_at_ms DESC
       LIMIT 1`,
      channel,
      platform,
      runtimeVersion,
    )
    .toArray()[0];

  return jsonResponse({
    ok: true,
    action: fallbackRow ? "rolled_back_to_previous" : "rolled_back_to_embedded",
    rolledBackReleaseId: currentLatest.id,
    activeRelease: fallbackRow ? toReleaseSummary(fallbackRow) : null,
  });
}

function handleDeleteRelease(rawId: string, url: URL, sql: SqlStorage): Response {
  const id = normalizeUuid(rawId);
  if (!id) {
    return jsonResponse({ error: "invalid_release_id" }, 400);
  }

  const existing = sql
    .exec<{ readonly id: string }>("SELECT id FROM ota_releases WHERE id = ?", id)
    .toArray()[0];
  if (!existing) {
    return jsonResponse({ error: "release_not_found" }, 404);
  }

  const hardDelete =
    url.searchParams.get("hard") === "1" || url.searchParams.get("permanent") === "1";

  if (hardDelete) {
    sql.exec("DELETE FROM ota_releases WHERE id = ?", id);
  } else {
    sql.exec("UPDATE ota_releases SET active = 0 WHERE id = ?", id);
  }

  return jsonResponse({
    ok: true,
    id,
    active: false,
    deleted: hardDelete,
  });
}
