import {
  isValidSlug,
  randomBase64Url,
  randomSlug,
  sha256Hex,
  timingSafeEqualStrings,
} from "./protocol.ts";

const DEFAULT_JOIN_CODE_TTL_SECONDS = 120;
const MIN_JOIN_CODE_TTL_SECONDS = 30;
const MAX_JOIN_CODE_TTL_SECONDS = 900;

type JoinCodeRow = {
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
};

export interface TunnelRegistryNodeSummary {
  readonly slug: string;
  readonly environmentId: string;
  readonly label: string | null;
  readonly createdAt: string;
  readonly lastConnectedAt: string | null;
  readonly revokedAt: string | null;
  readonly active: boolean;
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

export class TunnelRegistryDO {
  private readonly sql: SqlStorage;

  constructor(ctx: DurableObjectState) {
    this.sql = ctx.storage.sql;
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
      CREATE TABLE IF NOT EXISTS nodes (
        slug TEXT PRIMARY KEY,
        environment_id TEXT NOT NULL,
        label TEXT,
        token_hash TEXT NOT NULL,
        created_at INTEGER NOT NULL,
        last_connected_at INTEGER,
        revoked_at INTEGER
      );
      CREATE INDEX IF NOT EXISTS idx_nodes_environment_id ON nodes(environment_id);
    `);
  }

  async fetch(request: Request): Promise<Response> {
    const url = new URL(request.url);
    const { pathname } = url;

    if (request.method === "POST" && pathname === "/internal/join-codes") {
      return this.handleMintJoinCode(request);
    }
    if (request.method === "POST" && pathname === "/internal/register") {
      return this.handleRegisterNode(request);
    }
    if (request.method === "POST" && pathname === "/internal/verify-connect") {
      return this.handleVerifyConnect(request);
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

    return jsonResponse({ error: "not_found" }, 404);
  }

  private async handleMintJoinCode(request: Request): Promise<Response> {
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
      typeof body.ttlSeconds === "number" ? body.ttlSeconds : DEFAULT_JOIN_CODE_TTL_SECONDS;
    const ttlSeconds = Math.max(
      MIN_JOIN_CODE_TTL_SECONDS,
      Math.min(MAX_JOIN_CODE_TTL_SECONDS, Math.floor(rawTtl)),
    );
    const label = normalizeLabel(body.label);
    const now = Date.now();
    const expiresAt = now + ttlSeconds * 1000;
    const joinCode = `bcj_${randomBase64Url(12)}`;
    const codeHash = await sha256Hex(joinCode);

    // Opportunistically prune expired join codes.
    this.sql.exec("DELETE FROM join_codes WHERE expires_at < ? AND used_at IS NULL", now - 60_000);
    this.sql.exec(
      "INSERT INTO join_codes (code_hash, label, created_at, expires_at, used_at, used_by_slug) VALUES (?, ?, ?, ?, NULL, NULL)",
      codeHash,
      label,
      now,
      expiresAt,
    );

    return jsonResponse(
      {
        joinCode,
        label,
        expiresAt: new Date(expiresAt).toISOString(),
        ttlSeconds,
      },
      201,
    );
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
    if (!joinCode || !environmentId) {
      return jsonResponse({ error: "joinCode and environmentId are required" }, 400);
    }

    const codeHash = await sha256Hex(joinCode);
    const now = Date.now();
    const joinRow = this.sql
      .exec<JoinCodeRow>(
        "SELECT code_hash, label, created_at, expires_at, used_at, used_by_slug FROM join_codes WHERE code_hash = ?",
        codeHash,
      )
      .toArray()[0];

    if (!joinRow) {
      return jsonResponse({ error: "invalid_join_code" }, 401);
    }
    if (joinRow.used_at !== null) {
      return jsonResponse({ error: "join_code_already_used" }, 409);
    }
    if (joinRow.expires_at <= now) {
      return jsonResponse({ error: "join_code_expired" }, 410);
    }

    const slug = randomSlug(20);
    const nodeToken = `bcn_${randomBase64Url(32)}`;
    const tokenHash = await sha256Hex(nodeToken);
    const finalLabel = requestedLabel ?? joinRow.label;

    this.sql.exec(
      "UPDATE join_codes SET used_at = ?, used_by_slug = ? WHERE code_hash = ? AND used_at IS NULL",
      now,
      slug,
      codeHash,
    );
    this.sql.exec(
      "INSERT INTO nodes (slug, environment_id, label, token_hash, created_at, last_connected_at, revoked_at) VALUES (?, ?, ?, ?, ?, NULL, NULL)",
      slug,
      environmentId,
      finalLabel,
      tokenHash,
      now,
    );

    return jsonResponse(
      {
        slug,
        environmentId,
        label: finalLabel,
        nodeToken,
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

    if (!isValidSlug(slug) || !environmentId || !nodeToken) {
      return jsonResponse({ ok: false, error: "invalid_credentials" }, 401);
    }

    const row = this.sql
      .exec<NodeRow>(
        "SELECT slug, environment_id, label, token_hash, created_at, last_connected_at, revoked_at FROM nodes WHERE slug = ?",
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
      return jsonResponse({ ok: false, error: "invalid_token" }, 401);
    }

    this.sql.exec("UPDATE nodes SET last_connected_at = ? WHERE slug = ?", Date.now(), slug);
    return jsonResponse({
      ok: true,
      slug: row.slug,
      environmentId: row.environment_id,
      label: row.label,
    });
  }

  private handleResolveSlug(rawSlug: string): Response {
    const slug = rawSlug.trim().toLowerCase();
    if (!isValidSlug(slug)) {
      return jsonResponse({ active: false });
    }
    const row = this.sql
      .exec<Pick<NodeRow, "slug" | "environment_id" | "revoked_at">>(
        "SELECT slug, environment_id, revoked_at FROM nodes WHERE slug = ?",
        slug,
      )
      .toArray()[0];
    if (!row || row.revoked_at !== null) {
      return jsonResponse({ active: false });
    }
    return jsonResponse({ active: true, environmentId: row.environment_id });
  }

  private handleListNodes(): Response {
    const rows = this.sql
      .exec<NodeRow>(
        "SELECT slug, environment_id, label, token_hash, created_at, last_connected_at, revoked_at FROM nodes ORDER BY created_at DESC",
      )
      .toArray();
    const nodes: Array<TunnelRegistryNodeSummary> = rows.map((row) => ({
      slug: row.slug,
      environmentId: row.environment_id,
      label: row.label,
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
    const activeRow = this.sql
      .exec<{ readonly count: number }>(
        "SELECT COUNT(*) AS count FROM nodes WHERE revoked_at IS NULL",
      )
      .toArray()[0];
    const totalRow = this.sql
      .exec<{ readonly count: number }>("SELECT COUNT(*) AS count FROM nodes")
      .toArray()[0];
    return jsonResponse({
      activeNodes: activeRow?.count ?? 0,
      totalNodes: totalRow?.count ?? 0,
    });
  }
}
