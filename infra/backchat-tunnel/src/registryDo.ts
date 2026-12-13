/* oxlint-disable effecttsgo/global-date -- Cloudflare Durable Object runtime does not use Effect. */
import { handleOtaAdminRequest, handleOtaManifestRequest, initOtaSchema } from "./ota.ts";
import {
  NODE_POP_MAX_SKEW_MS,
  buildNodePopPayload,
  isValidBase64UrlKey32,
  isValidLocationHint,
  isValidSlug,
  randomBase64Url,
  randomSlug,
  sha256Hex,
  timingSafeEqualStrings,
  verifyEd25519PopSignature,
  type TunnelLocationHint,
} from "./protocol.ts";
import { handlePushInternalRequest, initPushSchema, type ApnsEnvConfig } from "./push.ts";

const DEFAULT_INVITE_TTL_SECONDS = 86_400;
const MIN_INVITE_TTL_SECONDS = 60;
const MAX_INVITE_TTL_SECONDS = 90 * 86_400;
const DEFAULT_MAX_ACTIVE_NODES = 500;
const DEFAULT_OPEN_BETA_PER_IP_PER_HOUR = 5;

type InviteCodeRow = {
  readonly code_hash: string;
  readonly code_hint: string;
  readonly label: string | null;
  readonly max_uses: number;
  readonly used_count: number;
  readonly created_at: number;
  readonly expires_at: number;
  readonly revoked_at: number | null;
};

type LegacyJoinCodeRow = {
  readonly code_hash: string;
  readonly label: string | null;
  readonly created_at: number;
  readonly expires_at: number;
  readonly used_at: number | null;
  readonly used_by_slug: string | null;
};

type NodeRow = {
  readonly slug: string;
  readonly environment_id: string;
  readonly label: string | null;
  readonly token_hash: string;
  readonly created_at: number;
  readonly last_connected_at: number | null;
  readonly revoked_at: number | null;
  readonly location_hint: string | null;
  readonly identity_pub_key: string | null;
  readonly webhook_enc_pub_key: string | null;
};

type SettingRow = {
  readonly key: string;
  readonly value: string;
};

export interface TunnelRegistryNodeSummary {
  readonly slug: string;
  readonly environmentId: string;
  readonly label: string | null;
  readonly locationHint: string | null;
  readonly createdAt: string;
  readonly lastConnectedAt: string | null;
  readonly revokedAt: string | null;
  readonly active: boolean;
}

export interface TunnelInviteCodeSummary {
  readonly codeHash: string;
  readonly codeHint: string;
  readonly label: string | null;
  readonly maxUses: number;
  readonly usedCount: number;
  readonly createdAt: string;
  readonly expiresAt: string;
  readonly revokedAt: string | null;
  readonly active: boolean;
}

export interface TunnelPolicySummary {
  readonly openBeta: boolean;
  readonly inviteRequired: boolean;
  readonly maxActiveNodes: number;
  readonly openBetaPerIpPerHour: number;
  readonly activeNodes: number;
}

function jsonResponse(body: unknown, status = 200): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      "content-type": "application/json; charset=utf-8",
      "cache-control": "no-store",
    },
  });
}

function normalizeLabel(value: unknown): string | null {
  if (typeof value !== "string") {
    return null;
  }
  const trimmed = value.trim();
  return trimmed.length > 0 ? trimmed.slice(0, 120) : null;
}

function normalizeLocationHint(value: unknown): TunnelLocationHint | null {
  if (typeof value !== "string") {
    return null;
  }
  const normalized = value.trim().toLowerCase();
  return isValidLocationHint(normalized) ? normalized : null;
}

function normalizeEnvironmentId(value: unknown): string | null {
  if (typeof value !== "string") {
    return null;
  }
  const trimmed = value.trim();
  if (trimmed.length < 4 || trimmed.length > 160 || /\s/.test(trimmed)) {
    return null;
  }
  return trimmed;
}

function normalizeCustomCode(value: unknown): string | null {
  if (typeof value !== "string") {
    return null;
  }
  const trimmed = value.trim();
  if (trimmed.length === 0) {
    return null;
  }
  if (!/^[A-Za-z0-9_-]{4,64}$/.test(trimmed)) {
    return null;
  }
  return trimmed;
}

function makeCodeHint(code: string): string {
  if (code.length <= 12) {
    return code;
  }
  return `${code.slice(0, 6)}...${code.slice(-4)}`;
}

export class TunnelRegistryDO {
  private readonly sql: SqlStorage;
  private readonly env: ApnsEnvConfig;

  constructor(ctx: DurableObjectState, env: ApnsEnvConfig = {}) {
    this.sql = ctx.storage.sql;
    this.env = env;
    this.initSchema();
  }

  private initSchema(): void {
    this.sql.exec(`
      CREATE TABLE IF NOT EXISTS join_codes (
        code_hash TEXT PRIMARY KEY,
        label TEXT,
        created_at INTEGER NOT NULL,
        expires_at INTEGER NOT NULL,
        used_at INTEGER,
        used_by_slug TEXT
      );
      CREATE TABLE IF NOT EXISTS invite_codes (
        code_hash TEXT PRIMARY KEY,
        code_hint TEXT NOT NULL,
        label TEXT,
        max_uses INTEGER NOT NULL,
        used_count INTEGER NOT NULL DEFAULT 0,
        created_at INTEGER NOT NULL,
        expires_at INTEGER NOT NULL,
        revoked_at INTEGER
      );
      CREATE TABLE IF NOT EXISTS settings (
        key TEXT PRIMARY KEY,
        value TEXT NOT NULL
      );
      CREATE TABLE IF NOT EXISTS ip_registrations (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        ip_hash TEXT NOT NULL,
        created_at INTEGER NOT NULL
      );
      CREATE INDEX IF NOT EXISTS idx_ip_registrations_lookup ON ip_registrations(ip_hash, created_at);
      CREATE TABLE IF NOT EXISTS nodes (
        slug TEXT PRIMARY KEY,
        environment_id TEXT NOT NULL,
        label TEXT,
        token_hash TEXT NOT NULL,
        created_at INTEGER NOT NULL,
        last_connected_at INTEGER,
        revoked_at INTEGER,
        location_hint TEXT,
        identity_pub_key TEXT,
        webhook_enc_pub_key TEXT
      );
      CREATE INDEX IF NOT EXISTS idx_nodes_environment_id ON nodes(environment_id);
      CREATE TABLE IF NOT EXISTS used_pop_nonces (
        slug TEXT NOT NULL,
        nonce TEXT NOT NULL,
        expires_at INTEGER NOT NULL,
        PRIMARY KEY (slug, nonce)
      );
      CREATE INDEX IF NOT EXISTS idx_used_pop_nonces_expires ON used_pop_nonces(expires_at);
      CREATE TABLE IF NOT EXISTS rotated_node_tokens (
        token_hash TEXT PRIMARY KEY,
        slug TEXT NOT NULL,
        rotated_at INTEGER NOT NULL
      );
      CREATE INDEX IF NOT EXISTS idx_rotated_node_tokens_slug ON rotated_node_tokens(slug);
    `);
    for (const ddl of [
      "ALTER TABLE nodes ADD COLUMN location_hint TEXT",
      "ALTER TABLE nodes ADD COLUMN identity_pub_key TEXT",
      "ALTER TABLE nodes ADD COLUMN webhook_enc_pub_key TEXT",
    ]) {
      try {
        this.sql.exec(ddl);
      } catch {
        // Column already exists on fresh or already-migrated DO SQLite instances.
      }
    }
    initOtaSchema(this.sql);
    initPushSchema(this.sql);
  }

  private getSetting(key: string): string | null {
    const row = this.sql
      .exec<SettingRow>("SELECT key, value FROM settings WHERE key = ?", key)
      .toArray()[0];
    return row?.value ?? null;
  }

  private setSetting(key: string, value: string): void {
    this.sql.exec(
      "INSERT INTO settings (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
      key,
      value,
    );
  }

  private readPolicy(): TunnelPolicySummary {
    const openBeta = this.getSetting("open_beta") === "true";
    const maxActiveNodes = Math.max(
      1,
      Number.parseInt(this.getSetting("max_active_nodes") ?? "", 10) || DEFAULT_MAX_ACTIVE_NODES,
    );
    const openBetaPerIpPerHour = Math.max(
      1,
      Number.parseInt(this.getSetting("open_beta_per_ip_per_hour") ?? "", 10) ||
        DEFAULT_OPEN_BETA_PER_IP_PER_HOUR,
    );
    const activeRow = this.sql
      .exec<{
        readonly count: number;
      }>("SELECT COUNT(*) AS count FROM nodes WHERE revoked_at IS NULL")
      .toArray()[0];
    return {
      openBeta,
      inviteRequired: !openBeta,
      maxActiveNodes,
      openBetaPerIpPerHour,
      activeNodes: activeRow?.count ?? 0,
    };
  }

  async fetch(request: Request): Promise<Response> {
    const url = new URL(request.url);
    const { pathname } = url;

    if (request.method === "GET" && pathname === "/internal/policy") {
      return jsonResponse(this.readPolicy());
    }
    if (request.method === "POST" && pathname === "/internal/policy") {
      return this.handleUpdatePolicy(request);
    }
    if (request.method === "POST" && pathname === "/internal/join-codes") {
      return this.handleMintInviteCode(request);
    }
    if (request.method === "GET" && pathname === "/internal/join-codes") {
      return this.handleListInviteCodes();
    }
    if (request.method === "DELETE" && pathname.startsWith("/internal/join-codes/")) {
      const codeHash = pathname.slice("/internal/join-codes/".length);
      return this.handleRevokeInviteCode(codeHash);
    }
    if (request.method === "POST" && pathname === "/internal/register") {
      return this.handleRegisterNode(request);
    }
    if (request.method === "POST" && pathname === "/internal/verify-connect") {
      return this.handleVerifyConnect(request);
    }
    if (request.method === "POST" && pathname === "/internal/rotate-token") {
      return this.handleRotateToken(request);
    }
    if (request.method === "GET" && pathname.startsWith("/internal/resolve/")) {
      const slug = pathname.slice("/internal/resolve/".length);
      return this.handleResolveSlug(slug);
    }
    if (request.method === "GET" && pathname === "/internal/nodes") {
      return this.handleListNodes();
    }
    if (request.method === "DELETE" && pathname.startsWith("/internal/nodes/")) {
      const slug = pathname.slice("/internal/nodes/".length);
      return this.handleRevokeNode(slug);
    }
    if (request.method === "GET" && pathname === "/internal/stats") {
      return this.handleStats();
    }
    if (request.method === "GET" && pathname === "/internal/ota/manifest") {
      return handleOtaManifestRequest(request, this.sql);
    }
    if (pathname.startsWith("/internal/ota/")) {
      return handleOtaAdminRequest(request, this.sql);
    }
    if (pathname.startsWith("/internal/push/")) {
      return handlePushInternalRequest(request, this.sql, this.env);
    }

    return jsonResponse({ error: "not_found" }, 404);
  }

  private async handleUpdatePolicy(request: Request): Promise<Response> {
    let body: Record<string, unknown>;
    try {
      body = (await request.json()) as Record<string, unknown>;
    } catch {
      return jsonResponse({ error: "invalid_json" }, 400);
    }

    if (typeof body.openBeta === "boolean") {
      this.setSetting("open_beta", body.openBeta ? "true" : "false");
    }
    if (typeof body.maxActiveNodes === "number" && Number.isFinite(body.maxActiveNodes)) {
      const clamped = Math.max(1, Math.min(100_000, Math.floor(body.maxActiveNodes)));
      this.setSetting("max_active_nodes", String(clamped));
    }
    if (
      typeof body.openBetaPerIpPerHour === "number" &&
      Number.isFinite(body.openBetaPerIpPerHour)
    ) {
      const clamped = Math.max(1, Math.min(100, Math.floor(body.openBetaPerIpPerHour)));
      this.setSetting("open_beta_per_ip_per_hour", String(clamped));
    }

    return jsonResponse(this.readPolicy());
  }

  private async handleMintInviteCode(request: Request): Promise<Response> {
    let body: Record<string, unknown> = {};
    try {
      const raw = await request.text();
      if (raw.trim().length > 0) {
        body = JSON.parse(raw) as Record<string, unknown>;
      }
    } catch {
      return jsonResponse({ error: "invalid_json" }, 400);
    }

    const rawTtl =
      typeof body.ttlSeconds === "number" ? body.ttlSeconds : DEFAULT_INVITE_TTL_SECONDS;
    const ttlSeconds = Math.max(
      MIN_INVITE_TTL_SECONDS,
      Math.min(MAX_INVITE_TTL_SECONDS, Math.floor(rawTtl)),
    );
    const rawMaxUses = typeof body.maxUses === "number" ? body.maxUses : 1;
    const maxUses = Math.max(1, Math.min(10_000, Math.floor(rawMaxUses)));
    const label = normalizeLabel(body.label);

    let joinCode: string;
    if (typeof body.customCode === "string" && body.customCode.trim().length > 0) {
      const normalized = normalizeCustomCode(body.customCode);
      if (!normalized) {
        return jsonResponse(
          {
            error: "invalid_custom_code",
            message: "Code must be 4-64 alphanumeric, - or _ chars.",
          },
          400,
        );
      }
      joinCode = normalized;
    } else {
      joinCode = `bcj_${randomBase64Url(12)}`;
    }

    const now = Date.now();
    const expiresAt = now + ttlSeconds * 1000;
    const codeHash = await sha256Hex(joinCode);
    const codeHint = makeCodeHint(joinCode);

    const existing = this.sql
      .exec<Pick<InviteCodeRow, "code_hash">>(
        "SELECT code_hash FROM invite_codes WHERE code_hash = ?",
        codeHash,
      )
      .toArray()[0];
    if (existing) {
      return jsonResponse(
        { error: "code_already_exists", message: "That invite code already exists." },
        409,
      );
    }

    this.sql.exec(
      "INSERT INTO invite_codes (code_hash, code_hint, label, max_uses, used_count, created_at, expires_at, revoked_at) VALUES (?, ?, ?, ?, 0, ?, ?, NULL)",
      codeHash,
      codeHint,
      label,
      maxUses,
      now,
      expiresAt,
    );

    return jsonResponse(
      {
        joinCode,
        codeHash,
        codeHint,
        label,
        maxUses,
        usedCount: 0,
        expiresAt: new Date(expiresAt).toISOString(),
        ttlSeconds,
      },
      201,
    );
  }

  private handleListInviteCodes(): Response {
    const now = Date.now();
    const rows = this.sql
      .exec<InviteCodeRow>(
        "SELECT code_hash, code_hint, label, max_uses, used_count, created_at, expires_at, revoked_at FROM invite_codes ORDER BY created_at DESC LIMIT 200",
      )
      .toArray();
    const codes: Array<TunnelInviteCodeSummary> = rows.map((row) => ({
      codeHash: row.code_hash,
      codeHint: row.code_hint,
      label: row.label,
      maxUses: row.max_uses,
      usedCount: row.used_count,
      createdAt: new Date(row.created_at).toISOString(),
      expiresAt: new Date(row.expires_at).toISOString(),
      revokedAt: row.revoked_at === null ? null : new Date(row.revoked_at).toISOString(),
      active: row.revoked_at === null && row.expires_at > now && row.used_count < row.max_uses,
    }));
    return jsonResponse({ codes });
  }

  private handleRevokeInviteCode(rawHash: string): Response {
    const codeHash = rawHash.trim().toLowerCase();
    if (!/^[a-f0-9]{64}$/.test(codeHash)) {
      return jsonResponse({ revoked: false }, 400);
    }
    const row = this.sql
      .exec<Pick<InviteCodeRow, "code_hash" | "revoked_at">>(
        "SELECT code_hash, revoked_at FROM invite_codes WHERE code_hash = ?",
        codeHash,
      )
      .toArray()[0];
    if (!row) {
      return jsonResponse({ revoked: false }, 404);
    }
    if (row.revoked_at === null) {
      this.sql.exec(
        "UPDATE invite_codes SET revoked_at = ? WHERE code_hash = ?",
        Date.now(),
        codeHash,
      );
    }
    return jsonResponse({ revoked: true, codeHash });
  }

  private async handleRegisterNode(request: Request): Promise<Response> {
    let body: Record<string, unknown>;
    try {
      body = (await request.json()) as Record<string, unknown>;
    } catch {
      return jsonResponse({ error: "invalid_json" }, 400);
    }

    const joinCode = typeof body.joinCode === "string" ? body.joinCode.trim() : "";
    const environmentId = normalizeEnvironmentId(body.environmentId);
    const requestedLabel = normalizeLabel(body.label);
    const locationHint = normalizeLocationHint(body.locationHint);
    const clientIpHash = typeof body.clientIpHash === "string" ? body.clientIpHash.trim() : "";
    const rawIdentityPubKey =
      typeof body.identityPubKey === "string" ? body.identityPubKey.trim() : "";
    const rawWebhookEncPubKey =
      typeof body.webhookEncPubKey === "string" ? body.webhookEncPubKey.trim() : "";
    const identityPubKey = rawIdentityPubKey.length > 0 ? rawIdentityPubKey : null;
    const webhookEncPubKey = rawWebhookEncPubKey.length > 0 ? rawWebhookEncPubKey : null;
    if (identityPubKey !== null && !isValidBase64UrlKey32(identityPubKey)) {
      return jsonResponse({ error: "invalid_identity_pub_key" }, 400);
    }
    if (webhookEncPubKey !== null && !isValidBase64UrlKey32(webhookEncPubKey)) {
      return jsonResponse({ error: "invalid_webhook_enc_pub_key" }, 400);
    }
    if (!environmentId) {
      return jsonResponse({ error: "environmentId is required" }, 400);
    }

    const now = Date.now();
    const policy = this.readPolicy();
    if (policy.activeNodes >= policy.maxActiveNodes) {
      return jsonResponse(
        {
          error: "relay_capacity_reached",
          message: "Backchat tunnel beta capacity is currently full.",
        },
        503,
      );
    }

    let resolvedLabel = requestedLabel;

    if (joinCode.length > 0) {
      const codeHash = await sha256Hex(joinCode);
      const inviteRow = this.sql
        .exec<InviteCodeRow>(
          "SELECT code_hash, code_hint, label, max_uses, used_count, created_at, expires_at, revoked_at FROM invite_codes WHERE code_hash = ?",
          codeHash,
        )
        .toArray()[0];

      if (inviteRow) {
        if (inviteRow.revoked_at !== null) {
          return jsonResponse(
            { error: "invite_code_revoked", message: "This invite code has been revoked." },
            401,
          );
        }
        if (inviteRow.expires_at <= now) {
          return jsonResponse(
            { error: "invite_code_expired", message: "This invite code has expired." },
            410,
          );
        }
        if (inviteRow.used_count >= inviteRow.max_uses) {
          return jsonResponse(
            {
              error: "join_code_already_used",
              message: "This invite code has reached its usage limit.",
            },
            409,
          );
        }
        this.sql.exec(
          "UPDATE invite_codes SET used_count = used_count + 1 WHERE code_hash = ? AND used_count < max_uses",
          codeHash,
        );
        resolvedLabel = resolvedLabel ?? inviteRow.label;
      } else {
        // Fallback for legacy single-use join_codes minted before upgrade.
        const legacyRow = this.sql
          .exec<LegacyJoinCodeRow>(
            "SELECT code_hash, label, created_at, expires_at, used_at, used_by_slug FROM join_codes WHERE code_hash = ?",
            codeHash,
          )
          .toArray()[0];
        if (!legacyRow) {
          return jsonResponse({ error: "invalid_join_code", message: "Invalid invite code." }, 401);
        }
        if (legacyRow.used_at !== null) {
          return jsonResponse(
            { error: "join_code_already_used", message: "This invite code was already used." },
            409,
          );
        }
        if (legacyRow.expires_at <= now) {
          return jsonResponse(
            { error: "join_code_expired", message: "This invite code has expired." },
            410,
          );
        }
        this.sql.exec(
          "UPDATE join_codes SET used_at = ? WHERE code_hash = ? AND used_at IS NULL",
          now,
          codeHash,
        );
        resolvedLabel = resolvedLabel ?? legacyRow.label;
      }
    } else {
      if (!policy.openBeta) {
        return jsonResponse(
          {
            error: "invite_code_required",
            message: "An invite code is required to enable Remote Access right now.",
          },
          401,
        );
      }

      // Open Beta mode (Mode B): enforce per-IP hourly registration rate limit.
      const oneHourAgo = now - 3_600_000;
      this.sql.exec("DELETE FROM ip_registrations WHERE created_at < ?", oneHourAgo);
      if (clientIpHash.length > 0) {
        const recent = this.sql
          .exec<{
            readonly count: number;
          }>(
            "SELECT COUNT(*) AS count FROM ip_registrations WHERE ip_hash = ? AND created_at >= ?",
            clientIpHash,
            oneHourAgo,
          )
          .toArray()[0];
        if ((recent?.count ?? 0) >= policy.openBetaPerIpPerHour) {
          return jsonResponse(
            {
              error: "rate_limit_exceeded",
              message:
                "Too many remote access setups from this network. Try again later or use an invite code.",
            },
            429,
          );
        }
        this.sql.exec(
          "INSERT INTO ip_registrations (ip_hash, created_at) VALUES (?, ?)",
          clientIpHash,
          now,
        );
      }
    }

    const slug = randomSlug(20);
    const nodeToken = `bcn_${randomBase64Url(32)}`;
    const tokenHash = await sha256Hex(nodeToken);

    this.sql.exec(
      "INSERT INTO nodes (slug, environment_id, label, token_hash, created_at, last_connected_at, revoked_at, location_hint, identity_pub_key, webhook_enc_pub_key) VALUES (?, ?, ?, ?, ?, NULL, NULL, ?, ?, ?)",
      slug,
      environmentId,
      resolvedLabel,
      tokenHash,
      now,
      locationHint,
      identityPubKey,
      webhookEncPubKey,
    );

    return jsonResponse(
      {
        slug,
        environmentId,
        label: resolvedLabel,
        locationHint,
        nodeToken,
        popBound: identityPubKey !== null,
        webhookSealed: webhookEncPubKey !== null,
        createdAt: new Date(now).toISOString(),
      },
      201,
    );
  }

  private async handleVerifyConnect(request: Request): Promise<Response> {
    let body: Record<string, unknown>;
    try {
      body = (await request.json()) as Record<string, unknown>;
    } catch {
      return jsonResponse({ ok: false, error: "invalid_json" }, 400);
    }

    const slug = typeof body.slug === "string" ? body.slug.trim().toLowerCase() : "";
    const environmentId = normalizeEnvironmentId(body.environmentId);
    const nodeToken = typeof body.nodeToken === "string" ? body.nodeToken.trim() : "";
    const requestedLocationHint = normalizeLocationHint(body.locationHint);

    if (!isValidSlug(slug) || !environmentId || !nodeToken) {
      return jsonResponse({ ok: false, error: "invalid_credentials" }, 401);
    }

    const row = this.sql
      .exec<NodeRow>(
        "SELECT slug, environment_id, label, token_hash, created_at, last_connected_at, revoked_at, location_hint, identity_pub_key, webhook_enc_pub_key FROM nodes WHERE slug = ?",
        slug,
      )
      .toArray()[0];

    if (!row || row.revoked_at !== null) {
      return jsonResponse({ ok: false, error: "node_not_active" }, 401);
    }
    if (row.environment_id !== environmentId) {
      return jsonResponse({ ok: false, error: "environment_mismatch" }, 403);
    }

    const presentedHash = await sha256Hex(nodeToken);
    const matches = await timingSafeEqualStrings(presentedHash, row.token_hash);
    if (!matches) {
      const reused = this.sql
        .exec<{ readonly slug: string }>(
          "SELECT slug FROM rotated_node_tokens WHERE token_hash = ? AND slug = ?",
          presentedHash,
          slug,
        )
        .toArray()[0];
      if (reused) {
        this.sql.exec("UPDATE nodes SET revoked_at = ? WHERE slug = ?", Date.now(), slug);
        return jsonResponse({ ok: false, error: "token_reuse_revoked", revoked: true, slug }, 401);
      }
      return jsonResponse({ ok: false, error: "invalid_token" }, 401);
    }

    const now = Date.now();
    const rawIdentityPubKey =
      typeof body.identityPubKey === "string" ? body.identityPubKey.trim() : "";
    const rawWebhookEncPubKey =
      typeof body.webhookEncPubKey === "string" ? body.webhookEncPubKey.trim() : "";
    const candidateIdentityPubKey = rawIdentityPubKey.length > 0 ? rawIdentityPubKey : null;
    const candidateWebhookEncPubKey = rawWebhookEncPubKey.length > 0 ? rawWebhookEncPubKey : null;

    if (
      row.identity_pub_key === null &&
      candidateIdentityPubKey !== null &&
      !isValidBase64UrlKey32(candidateIdentityPubKey)
    ) {
      return jsonResponse({ ok: false, error: "invalid_identity_pub_key" }, 400);
    }
    if (
      row.webhook_enc_pub_key === null &&
      candidateWebhookEncPubKey !== null &&
      !isValidBase64UrlKey32(candidateWebhookEncPubKey)
    ) {
      return jsonResponse({ ok: false, error: "invalid_webhook_enc_pub_key" }, 400);
    }

    const popVerifyKey = row.identity_pub_key ?? candidateIdentityPubKey;
    let effectiveIdentityPubKey = row.identity_pub_key;
    let effectiveWebhookEncPubKey = row.webhook_enc_pub_key;
    let keysBound = false;

    if (popVerifyKey !== null) {
      const popMethod = typeof body.popMethod === "string" ? body.popMethod.trim() : "";
      const popPath = typeof body.popPath === "string" ? body.popPath.trim() : "";
      const popTsRaw = body.popTs;
      const popTs =
        typeof popTsRaw === "number"
          ? popTsRaw
          : typeof popTsRaw === "string"
            ? Number.parseInt(popTsRaw, 10)
            : Number.NaN;
      const popNonce = typeof body.popNonce === "string" ? body.popNonce.trim() : "";
      const popSig = typeof body.popSig === "string" ? body.popSig.trim() : "";
      const instanceId = typeof body.instanceId === "string" ? body.instanceId.trim() : "";

      if (
        !popMethod ||
        !popPath ||
        !Number.isFinite(popTs) ||
        popNonce.length < 8 ||
        popNonce.length > 128 ||
        !popSig
      ) {
        return jsonResponse({ ok: false, error: "pop_required" }, 401);
      }
      if (Math.abs(now - popTs) > NODE_POP_MAX_SKEW_MS) {
        return jsonResponse({ ok: false, error: "pop_expired" }, 401);
      }

      this.sql.exec("DELETE FROM used_pop_nonces WHERE expires_at <= ?", now);
      const existingNonce = this.sql
        .exec<{ readonly nonce: string }>(
          "SELECT nonce FROM used_pop_nonces WHERE slug = ? AND nonce = ?",
          slug,
          popNonce,
        )
        .toArray()[0];
      if (existingNonce) {
        return jsonResponse({ ok: false, error: "pop_replay" }, 401);
      }

      const payload = buildNodePopPayload({
        method: popMethod,
        path: popPath,
        slug,
        environmentId,
        ts: popTs,
        nonce: popNonce,
        instanceId,
      });
      const validSig = await verifyEd25519PopSignature({
        publicKeyBase64Url: popVerifyKey,
        payload,
        signatureBase64Url: popSig,
      });
      if (!validSig) {
        return jsonResponse({ ok: false, error: "invalid_pop_signature" }, 401);
      }
      this.sql.exec(
        "INSERT INTO used_pop_nonces (slug, nonce, expires_at) VALUES (?, ?, ?)",
        slug,
        popNonce,
        now + NODE_POP_MAX_SKEW_MS * 2,
      );

      // One-time in-place upgrade for legacy unbound nodes (keys are immutable once bound).
      if (row.identity_pub_key === null && candidateIdentityPubKey !== null) {
        if (candidateWebhookEncPubKey !== null) {
          this.sql.exec(
            "UPDATE nodes SET identity_pub_key = ?, webhook_enc_pub_key = COALESCE(webhook_enc_pub_key, ?) WHERE slug = ? AND identity_pub_key IS NULL",
            candidateIdentityPubKey,
            candidateWebhookEncPubKey,
            slug,
          );
        } else {
          this.sql.exec(
            "UPDATE nodes SET identity_pub_key = ? WHERE slug = ? AND identity_pub_key IS NULL",
            candidateIdentityPubKey,
            slug,
          );
        }
        const bound = this.sql
          .exec<Pick<NodeRow, "identity_pub_key" | "webhook_enc_pub_key">>(
            "SELECT identity_pub_key, webhook_enc_pub_key FROM nodes WHERE slug = ?",
            slug,
          )
          .toArray()[0];
        if (!bound || bound.identity_pub_key !== candidateIdentityPubKey) {
          return jsonResponse({ ok: false, error: "invalid_pop_signature" }, 401);
        }
        effectiveIdentityPubKey = bound.identity_pub_key;
        effectiveWebhookEncPubKey = bound.webhook_enc_pub_key;
        keysBound = true;
      } else if (row.webhook_enc_pub_key === null && candidateWebhookEncPubKey !== null) {
        this.sql.exec(
          "UPDATE nodes SET webhook_enc_pub_key = ? WHERE slug = ? AND webhook_enc_pub_key IS NULL",
          candidateWebhookEncPubKey,
          slug,
        );
        const bound = this.sql
          .exec<Pick<NodeRow, "webhook_enc_pub_key">>(
            "SELECT webhook_enc_pub_key FROM nodes WHERE slug = ?",
            slug,
          )
          .toArray()[0];
        effectiveWebhookEncPubKey = bound?.webhook_enc_pub_key ?? null;
        if (effectiveWebhookEncPubKey !== null) {
          keysBound = true;
        }
      }
    }

    const nextLocationHint = requestedLocationHint ?? row.location_hint ?? null;
    if (requestedLocationHint !== null) {
      this.sql.exec(
        "UPDATE nodes SET last_connected_at = ?, location_hint = ? WHERE slug = ?",
        now,
        requestedLocationHint,
        slug,
      );
    } else {
      this.sql.exec("UPDATE nodes SET last_connected_at = ? WHERE slug = ?", now, slug);
    }
    return jsonResponse({
      ok: true,
      slug: row.slug,
      environmentId: row.environment_id,
      label: row.label,
      locationHint: nextLocationHint,
      identityPubKey: effectiveIdentityPubKey ?? null,
      webhookEncPubKey: effectiveWebhookEncPubKey ?? null,
      keysBound,
    });
  }

  private async handleRotateToken(request: Request): Promise<Response> {
    let body: Record<string, unknown>;
    try {
      body = (await request.json()) as Record<string, unknown>;
    } catch {
      return jsonResponse({ ok: false, error: "invalid_json" }, 400);
    }

    const slug = typeof body.slug === "string" ? body.slug.trim().toLowerCase() : "";
    const environmentId = normalizeEnvironmentId(body.environmentId);
    if (!isValidSlug(slug) || !environmentId) {
      return jsonResponse({ ok: false, error: "invalid_credentials" }, 400);
    }

    const row = this.sql
      .exec<
        Pick<
          NodeRow,
          | "slug"
          | "environment_id"
          | "token_hash"
          | "revoked_at"
          | "identity_pub_key"
          | "webhook_enc_pub_key"
        >
      >(
        "SELECT slug, environment_id, token_hash, revoked_at, identity_pub_key, webhook_enc_pub_key FROM nodes WHERE slug = ?",
        slug,
      )
      .toArray()[0];
    if (!row || row.revoked_at !== null || row.environment_id !== environmentId) {
      return jsonResponse({ ok: false, error: "node_not_active" }, 401);
    }

    const now = Date.now();
    const nextToken = `bcn_${randomBase64Url(32)}`;
    const nextHash = await sha256Hex(nextToken);

    this.sql.exec(
      "INSERT OR REPLACE INTO rotated_node_tokens (token_hash, slug, rotated_at) VALUES (?, ?, ?)",
      row.token_hash,
      slug,
      now,
    );
    this.sql.exec("UPDATE nodes SET token_hash = ? WHERE slug = ?", nextHash, slug);

    return jsonResponse({
      ok: true,
      slug,
      nodeToken: nextToken,
      popBound: row.identity_pub_key !== null,
      webhookSealed: row.webhook_enc_pub_key !== null,
      rotatedAt: new Date(now).toISOString(),
    });
  }

  private handleResolveSlug(rawSlug: string): Response {
    const slug = rawSlug.trim().toLowerCase();
    if (!isValidSlug(slug)) {
      return jsonResponse({ active: false });
    }
    const row = this.sql
      .exec<
        Pick<
          NodeRow,
          "slug" | "environment_id" | "revoked_at" | "location_hint" | "webhook_enc_pub_key"
        >
      >(
        "SELECT slug, environment_id, revoked_at, location_hint, webhook_enc_pub_key FROM nodes WHERE slug = ?",
        slug,
      )
      .toArray()[0];
    if (!row || row.revoked_at !== null) {
      return jsonResponse({ active: false });
    }
    return jsonResponse({
      active: true,
      environmentId: row.environment_id,
      locationHint: row.location_hint ?? null,
      ...(row.webhook_enc_pub_key ? { webhookEncPubKey: row.webhook_enc_pub_key } : {}),
    });
  }

  private handleListNodes(): Response {
    const rows = this.sql
      .exec<NodeRow>(
        "SELECT slug, environment_id, label, token_hash, created_at, last_connected_at, revoked_at, location_hint FROM nodes ORDER BY created_at DESC LIMIT 500",
      )
      .toArray();
    const nodes: Array<TunnelRegistryNodeSummary> = rows.map((row) => ({
      slug: row.slug,
      environmentId: row.environment_id,
      label: row.label,
      locationHint: row.location_hint ?? null,
      createdAt: new Date(row.created_at).toISOString(),
      lastConnectedAt:
        row.last_connected_at === null ? null : new Date(row.last_connected_at).toISOString(),
      revokedAt: row.revoked_at === null ? null : new Date(row.revoked_at).toISOString(),
      active: row.revoked_at === null,
    }));
    return jsonResponse({ nodes });
  }

  private handleRevokeNode(rawSlug: string): Response {
    const slug = rawSlug.trim().toLowerCase();
    if (!isValidSlug(slug)) {
      return jsonResponse({ revoked: false }, 404);
    }
    const row = this.sql
      .exec<Pick<NodeRow, "slug" | "revoked_at">>(
        "SELECT slug, revoked_at FROM nodes WHERE slug = ?",
        slug,
      )
      .toArray()[0];
    if (!row) {
      return jsonResponse({ revoked: false }, 404);
    }
    if (row.revoked_at === null) {
      this.sql.exec("UPDATE nodes SET revoked_at = ? WHERE slug = ?", Date.now(), slug);
    }
    return jsonResponse({ revoked: true, slug });
  }

  private handleStats(): Response {
    const policy = this.readPolicy();
    const totalRow = this.sql
      .exec<{ readonly count: number }>("SELECT COUNT(*) AS count FROM nodes")
      .toArray()[0];
    return jsonResponse({
      activeNodes: policy.activeNodes,
      totalNodes: totalRow?.count ?? 0,
      openBeta: policy.openBeta,
    });
  }
}
