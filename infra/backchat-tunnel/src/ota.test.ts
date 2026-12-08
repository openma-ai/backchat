import * as NodeSqlite from "node:sqlite";
import { describe, expect, it } from "vite-plus/test";
import {
  handleOtaAdminRequest,
  handleOtaManifestRequest,
  initOtaSchema,
  type OtaManifest,
  type OtaReleaseSummary,
} from "./ota.ts";

/**
 * Minimal real-SQLite `SqlStorage` adapter backed by `node:sqlite` for testing
 * Durable Object SQL queries and schema definitions without mocks.
 */
function createInMemorySqlStorage(): SqlStorage {
  const db = new NodeSqlite.DatabaseSync(":memory:");

  const sql = {
    exec<T extends Record<string, SqlStorageValue>>(
      query: string,
      ...bindings: unknown[]
    ): SqlStorageCursor<T> {
      const trimmed = query.trim();
      const isSelect = /^SELECT\b/i.test(trimmed);
      let rows: T[] = [];

      if (bindings.length === 0 && !isSelect && trimmed.includes(";")) {
        db.exec(trimmed);
      } else if (isSelect) {
        const stmt = db.prepare(trimmed);
        rows = stmt.all(...(bindings as NodeSqlite.SQLInputValue[])) as unknown as T[];
      } else {
        const stmt = db.prepare(trimmed);
        stmt.run(...(bindings as NodeSqlite.SQLInputValue[]));
      }

      return {
        toArray: () => rows,
        one: () => {
          if (rows.length !== 1) {
            throw new Error(`Expected 1 row, got ${rows.length}`);
          }
          return rows[0]!;
        },
        raw: () => rows.map((row) => Object.values(row))[Symbol.iterator](),
        columnNames: rows[0] ? Object.keys(rows[0]) : [],
        rowsRead: rows.length,
        rowsWritten: isSelect ? 0 : 1,
        [Symbol.iterator]: () => rows[Symbol.iterator](),
        next: () => ({ done: true as const, value: undefined }),
      } as unknown as SqlStorageCursor<T>;
    },
    get databaseSize(): number {
      return 0;
    },
  };

  return sql as unknown as SqlStorage;
}

interface ParsedMultipartPart {
  readonly name: string | null;
  readonly headers: Record<string, string>;
  readonly body: string;
}

function parseStrictMultipartMixed(
  contentType: string | null,
  rawBody: string,
): { readonly boundary: string; readonly parts: readonly ParsedMultipartPart[] } {
  expect(contentType).not.toBeNull();
  const match = contentType?.match(/^multipart\/mixed;\s*boundary=([A-Za-z0-9'()+_,\-./:=?]+)$/i);
  expect(match).not.toBeNull();
  const boundary = match![1]!;

  // Verify strict RFC 2046 CRLF framing.
  expect(rawBody.startsWith(`--${boundary}\r\n`)).toBe(true);
  expect(rawBody.endsWith(`\r\n--${boundary}--\r\n`)).toBe(true);

  const withoutClosing = rawBody.slice(0, -`\r\n--${boundary}--\r\n`.length);
  const rawParts = withoutClosing.split(`--${boundary}\r\n`).slice(1);
  expect(rawParts.length).toBeGreaterThan(0);

  const parts: ParsedMultipartPart[] = rawParts.map((chunk, idx) => {
    // Non-final parts end with a CRLF delimiter before the next `--boundary\r\n`.
    const normalizedChunk = idx < rawParts.length - 1 ? chunk.replace(/\r\n$/, "") : chunk;
    const headerEnd = normalizedChunk.indexOf("\r\n\r\n");
    expect(headerEnd).toBeGreaterThan(0);

    const headerBlock = normalizedChunk.slice(0, headerEnd);
    const body = normalizedChunk.slice(headerEnd + 4);
    const headers: Record<string, string> = {};
    for (const line of headerBlock.split("\r\n")) {
      const colon = line.indexOf(":");
      expect(colon).toBeGreaterThan(0);
      headers[line.slice(0, colon).trim().toLowerCase()] = line.slice(colon + 1).trim();
    }

    const disposition = headers["content-disposition"] ?? "";
    const nameMatch = disposition.match(/name="([^"]+)"/);
    return {
      name: nameMatch?.[1] ?? null,
      headers,
      body,
    };
  });

  return { boundary, parts };
}

function makeReleasePayload(overrides: Partial<Record<string, unknown>> = {}) {
  return {
    id: crypto.randomUUID(),
    channel: "production",
    platform: "ios",
    runtimeVersion: "2.4.2",
    createdAt: "2026-12-08T01:00:00.000Z",
    message: "Fix chat scroll jitter",
    gitSha: "abc1234def56",
    launchAsset: {
      hash: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
      key: "0123456789abcdef0123456789abcdef",
      contentType: "application/javascript",
      fileExtension: ".hbc",
      url: "https://github.com/openma-ai/backchat/releases/download/ota-ios-2.4.2-11111111/0123456789abcdef0123456789abcdef.hbc",
    },
    assets: [
      {
        hash: "BBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBBB",
        key: "fedcba9876543210fedcba9876543210",
        contentType: "image/png",
        fileExtension: ".png",
        url: "https://github.com/openma-ai/backchat/releases/download/ota-ios-2.4.2-11111111/fedcba9876543210fedcba9876543210.png",
      },
    ],
    metadata: { branchName: "main" },
    extra: { expoClient: { name: "T3 Code", slug: "t3-code", version: "2.4.2" } },
    ...overrides,
  };
}

async function publishRelease(sql: SqlStorage, overrides: Partial<Record<string, unknown>> = {}) {
  const payload = makeReleasePayload(overrides);
  const res = await handleOtaAdminRequest(
    new Request("https://registry.internal/internal/ota/releases", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(payload),
    }),
    sql,
  );
  return { res, payload };
}

describe("backchat-tunnel Expo Updates Protocol v1 OTA server", () => {
  it("publishes a release and serves a valid multipart/mixed Expo Updates v1 manifest", async () => {
    const sql = createInMemorySqlStorage();
    initOtaSchema(sql);

    const { res: publishRes, payload } = await publishRelease(sql);
    expect(publishRes.status).toBe(201);

    const manifestRes = await handleOtaManifestRequest(
      new Request("https://relay.backchat.openma.ai/api/ota/manifest", {
        method: "GET",
        headers: {
          "expo-platform": "ios",
          "expo-runtime-version": "2.4.2",
          "expo-channel-name": "production",
          "expo-protocol-version": "1",
          accept: "multipart/mixed,application/expo+json,application/json",
        },
      }),
      sql,
    );

    expect(manifestRes.status).toBe(200);
    expect(manifestRes.headers.get("expo-protocol-version")).toBe("1");
    expect(manifestRes.headers.get("expo-sfv-version")).toBe("0");
    expect(manifestRes.headers.get("cache-control")).toBe("private, max-age=0");

    const rawBody = await manifestRes.text();
    const { parts } = parseStrictMultipartMixed(manifestRes.headers.get("content-type"), rawBody);

    const manifestPart = parts.find((part) => part.name === "manifest");
    const extensionsPart = parts.find((part) => part.name === "extensions");
    expect(manifestPart).toBeDefined();
    expect(extensionsPart).toBeDefined();
    expect(manifestPart?.headers["content-type"]).toBe("application/json; charset=utf-8");

    const manifest = JSON.parse(manifestPart!.body) as OtaManifest;
    expect(manifest.id).toBe(payload.id);
    expect(manifest.runtimeVersion).toBe("2.4.2");
    expect(manifest.createdAt).toBe("2026-12-08T01:00:00.000Z");
    expect(manifest.launchAsset.key).toBe(payload.launchAsset.key);
    expect(manifest.launchAsset.hash).toBe(payload.launchAsset.hash);
    expect(manifest.assets).toHaveLength(1);
    expect(manifest.extra).toEqual(payload.extra);

    const extensions = JSON.parse(extensionsPart!.body) as Record<string, unknown>;
    expect(extensions).toEqual({ assetRequestHeaders: {} });
  });

  it("returns noUpdateAvailable directive when expo-current-update-id matches latest or no release exists", async () => {
    const sql = createInMemorySqlStorage();
    initOtaSchema(sql);

    // 1. No release exists for runtimeVersion 2.4.2 (multipart client)
    const missingMultipart = await handleOtaManifestRequest(
      new Request("https://relay.backchat.openma.ai/api/ota/manifest", {
        headers: {
          "expo-platform": "ios",
          "expo-runtime-version": "2.4.2",
          "expo-channel-name": "production",
          accept: "multipart/mixed,application/expo+json,application/json",
        },
      }),
      sql,
    );
    expect(missingMultipart.status).toBe(200);
    expect(missingMultipart.headers.get("expo-protocol-version")).toBe("1");
    expect(missingMultipart.headers.get("expo-sfv-version")).toBe("0");
    const missingParsed = parseStrictMultipartMixed(
      missingMultipart.headers.get("content-type"),
      await missingMultipart.text(),
    );
    expect(missingParsed.parts).toHaveLength(1);
    expect(missingParsed.parts[0]?.name).toBe("directive");
    expect(JSON.parse(missingParsed.parts[0]!.body)).toEqual({ type: "noUpdateAvailable" });

    // 2. No release exists (JSON-only client -> 204)
    const missingJson = await handleOtaManifestRequest(
      new Request("https://relay.backchat.openma.ai/api/ota/manifest", {
        headers: {
          "expo-platform": "ios",
          "expo-runtime-version": "2.4.2",
          accept: "application/json",
        },
      }),
      sql,
    );
    expect(missingJson.status).toBe(204);
    expect(missingJson.headers.get("expo-protocol-version")).toBe("1");

    // 3. Publish a release, then query with matching expo-current-update-id
    const { payload } = await publishRelease(sql);

    const sameIdMultipart = await handleOtaManifestRequest(
      new Request("https://relay.backchat.openma.ai/api/ota/manifest", {
        headers: {
          "expo-platform": "ios",
          "expo-runtime-version": "2.4.2",
          "expo-channel-name": "production",
          "expo-current-update-id": String(payload.id),
          accept: "multipart/mixed",
        },
      }),
      sql,
    );
    expect(sameIdMultipart.status).toBe(200);
    const sameIdParsed = parseStrictMultipartMixed(
      sameIdMultipart.headers.get("content-type"),
      await sameIdMultipart.text(),
    );
    expect(sameIdParsed.parts[0]?.name).toBe("directive");
    expect(JSON.parse(sameIdParsed.parts[0]!.body)).toEqual({ type: "noUpdateAvailable" });

    const sameIdJson = await handleOtaManifestRequest(
      new Request("https://relay.backchat.openma.ai/api/ota/manifest", {
        headers: {
          "expo-platform": "ios",
          "expo-runtime-version": "2.4.2",
          "expo-current-update-id": String(payload.id),
          accept: "application/json",
        },
      }),
      sql,
    );
    expect(sameIdJson.status).toBe(204);
  });

  it("supports application/json fallback and query-parameter debugging", async () => {
    const sql = createInMemorySqlStorage();
    initOtaSchema(sql);

    const { payload } = await publishRelease(sql, {
      channel: "preview",
      platform: "android",
      runtimeVersion: "2.4.2",
    });

    const res = await handleOtaManifestRequest(
      new Request(
        "https://relay.backchat.openma.ai/api/ota/manifest?platform=android&runtime-version=2.4.2&channel=preview",
        {
          headers: { accept: "application/json" },
        },
      ),
      sql,
    );

    expect(res.status).toBe(200);
    expect(res.headers.get("content-type")).toBe("application/json; charset=utf-8");
    expect(res.headers.get("expo-protocol-version")).toBe("1");
    expect(res.headers.get("expo-sfv-version")).toBe("0");
    const manifest = (await res.json()) as OtaManifest;
    expect(manifest.id).toBe(payload.id);
    expect(manifest.runtimeVersion).toBe("2.4.2");
  });

  it("isolates releases across channel, platform, and runtimeVersion", async () => {
    const sql = createInMemorySqlStorage();
    initOtaSchema(sql);

    const prodIos = await publishRelease(sql, {
      channel: "production",
      platform: "ios",
      runtimeVersion: "2.4.2",
      createdAt: "2026-12-08T01:00:00.000Z",
    });
    const previewIos = await publishRelease(sql, {
      channel: "preview",
      platform: "ios",
      runtimeVersion: "2.4.2",
      createdAt: "2026-12-08T02:00:00.000Z",
    });
    const prodAndroid = await publishRelease(sql, {
      channel: "production",
      platform: "android",
      runtimeVersion: "2.4.2",
      createdAt: "2026-12-08T03:00:00.000Z",
    });
    const prodIosNext = await publishRelease(sql, {
      channel: "production",
      platform: "ios",
      runtimeVersion: "2.5.0",
      createdAt: "2026-12-08T04:00:00.000Z",
    });

    const queryJson = async (channel: string, platform: string, runtimeVersion: string) => {
      const r = await handleOtaManifestRequest(
        new Request("https://relay.backchat.openma.ai/api/ota/manifest", {
          headers: {
            "expo-channel-name": channel,
            "expo-platform": platform,
            "expo-runtime-version": runtimeVersion,
            accept: "application/json",
          },
        }),
        sql,
      );
      return r.status === 200 ? ((await r.json()) as OtaManifest).id : null;
    };

    expect(await queryJson("production", "ios", "2.4.2")).toBe(prodIos.payload.id);
    expect(await queryJson("preview", "ios", "2.4.2")).toBe(previewIos.payload.id);
    expect(await queryJson("production", "android", "2.4.2")).toBe(prodAndroid.payload.id);
    expect(await queryJson("production", "ios", "2.5.0")).toBe(prodIosNext.payload.id);
    expect(await queryJson("preview", "android", "2.4.2")).toBeNull();
  });

  it("rolls back to the previous active release and supports promoting a targetReleaseId", async () => {
    const sql = createInMemorySqlStorage();
    initOtaSchema(sql);

    const r1 = await publishRelease(sql, {
      createdAt: "2026-12-08T01:00:00.000Z",
      message: "Release 1 (good)",
    });
    const r2 = await publishRelease(sql, {
      createdAt: "2026-12-08T02:00:00.000Z",
      message: "Release 2 (regression)",
    });

    // Latest should be R2.
    const beforeRes = await handleOtaManifestRequest(
      new Request("https://relay.backchat.openma.ai/api/ota/manifest", {
        headers: {
          "expo-platform": "ios",
          "expo-runtime-version": "2.4.2",
          "expo-channel-name": "production",
          accept: "application/json",
        },
      }),
      sql,
    );
    expect(((await beforeRes.json()) as OtaManifest).id).toBe(r2.payload.id);

    // Roll back without targetReleaseId -> deactivates R2, falls back to R1.
    const rollbackRes = await handleOtaAdminRequest(
      new Request("https://registry.internal/internal/ota/rollback", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          channel: "production",
          platform: "ios",
          runtimeVersion: "2.4.2",
        }),
      }),
      sql,
    );
    expect(rollbackRes.status).toBe(200);
    const rollbackBody = (await rollbackRes.json()) as {
      ok: boolean;
      action: string;
      rolledBackReleaseId: string;
      activeRelease: OtaReleaseSummary | null;
    };
    expect(rollbackBody.ok).toBe(true);
    expect(rollbackBody.action).toBe("rolled_back_to_previous");
    expect(rollbackBody.rolledBackReleaseId).toBe(r2.payload.id);
    expect(rollbackBody.activeRelease?.id).toBe(r1.payload.id);

    const afterRollbackRes = await handleOtaManifestRequest(
      new Request("https://relay.backchat.openma.ai/api/ota/manifest", {
        headers: {
          "expo-platform": "ios",
          "expo-runtime-version": "2.4.2",
          "expo-channel-name": "production",
          accept: "application/json",
        },
      }),
      sql,
    );
    expect(((await afterRollbackRes.json()) as OtaManifest).id).toBe(r1.payload.id);

    // Promote R1 explicitly by targetReleaseId -> gets a fresh UUID and newer createdAt (> R2).
    const promoteRes = await handleOtaAdminRequest(
      new Request("https://registry.internal/internal/ota/rollback", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          channel: "production",
          platform: "ios",
          runtimeVersion: "2.4.2",
          targetReleaseId: r1.payload.id,
        }),
      }),
      sql,
    );
    expect(promoteRes.status).toBe(200);
    const promoteBody = (await promoteRes.json()) as {
      ok: boolean;
      action: string;
      release: OtaReleaseSummary;
    };
    expect(promoteBody.action).toBe("promoted");
    expect(promoteBody.release.id).not.toBe(r1.payload.id);
    expect(Date.parse(promoteBody.release.createdAt)).toBeGreaterThan(
      Date.parse(String(r2.payload.createdAt)),
    );

    const afterPromoteRes = await handleOtaManifestRequest(
      new Request("https://relay.backchat.openma.ai/api/ota/manifest", {
        headers: {
          "expo-platform": "ios",
          "expo-runtime-version": "2.4.2",
          "expo-channel-name": "production",
          accept: "application/json",
        },
      }),
      sql,
    );
    const promotedManifest = (await afterPromoteRes.json()) as OtaManifest;
    expect(promotedManifest.id).toBe(promoteBody.release.id);
    expect(promotedManifest.launchAsset.key).toBe(r1.payload.launchAsset.key);
  });

  it("rolls back to embedded bundle when no active release remains", async () => {
    const sql = createInMemorySqlStorage();
    initOtaSchema(sql);

    const embeddedId = crypto.randomUUID();
    const { payload: r1 } = await publishRelease(sql, {
      createdAt: "2026-12-08T01:00:00.000Z",
      message: "Only release (broken)",
    });

    const rollbackRes = await handleOtaAdminRequest(
      new Request("https://registry.internal/internal/ota/rollback", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          channel: "production",
          platform: "ios",
          runtimeVersion: "2.4.2",
        }),
      }),
      sql,
    );
    expect(rollbackRes.status).toBe(200);
    const rollbackBody = (await rollbackRes.json()) as {
      action: string;
      activeRelease: OtaReleaseSummary | null;
    };
    expect(rollbackBody.action).toBe("rolled_back_to_embedded");
    expect(rollbackBody.activeRelease).toBeNull();

    // Client currently running the rolled-back OTA receives a rollBackToEmbedded directive.
    const clientOnOtaRes = await handleOtaManifestRequest(
      new Request("https://relay.backchat.openma.ai/api/ota/manifest", {
        headers: {
          "expo-platform": "ios",
          "expo-runtime-version": "2.4.2",
          "expo-channel-name": "production",
          "expo-current-update-id": String(r1.id),
          "expo-embedded-update-id": embeddedId,
          accept: "multipart/mixed,application/expo+json,application/json",
        },
      }),
      sql,
    );
    expect(clientOnOtaRes.status).toBe(200);
    const parsedOtaDirective = parseStrictMultipartMixed(
      clientOnOtaRes.headers.get("content-type"),
      await clientOnOtaRes.text(),
    );
    expect(parsedOtaDirective.parts[0]?.name).toBe("directive");
    const directive = JSON.parse(parsedOtaDirective.parts[0]!.body) as {
      type: string;
      parameters?: { commitTime?: string };
    };
    expect(directive.type).toBe("rollBackToEmbedded");
    expect(directive.parameters?.commitTime).toBeDefined();
    expect(Date.parse(directive.parameters!.commitTime!)).toBeGreaterThan(
      Date.parse(String(r1.createdAt)),
    );

    // Client already on embedded bundle receives noUpdateAvailable.
    const clientOnEmbeddedRes = await handleOtaManifestRequest(
      new Request("https://relay.backchat.openma.ai/api/ota/manifest", {
        headers: {
          "expo-platform": "ios",
          "expo-runtime-version": "2.4.2",
          "expo-channel-name": "production",
          "expo-current-update-id": embeddedId,
          "expo-embedded-update-id": embeddedId,
          accept: "multipart/mixed",
        },
      }),
      sql,
    );
    const parsedEmbeddedDirective = parseStrictMultipartMixed(
      clientOnEmbeddedRes.headers.get("content-type"),
      await clientOnEmbeddedRes.text(),
    );
    expect(JSON.parse(parsedEmbeddedDirective.parts[0]!.body)).toEqual({
      type: "noUpdateAvailable",
    });
  });

  it("lists, deletes, and validates releases via admin endpoints", async () => {
    const sql = createInMemorySqlStorage();
    initOtaSchema(sql);

    // Invalid UUID should be rejected
    const badRes = await handleOtaAdminRequest(
      new Request("https://registry.internal/internal/ota/releases", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(makeReleasePayload({ id: "not-a-uuid" })),
      }),
      sql,
    );
    expect(badRes.status).toBe(400);

    const { payload } = await publishRelease(sql);

    // Duplicate ID should return 409
    const dupRes = await handleOtaAdminRequest(
      new Request("https://registry.internal/internal/ota/releases", {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify(payload),
      }),
      sql,
    );
    expect(dupRes.status).toBe(409);

    // List releases
    const listRes = await handleOtaAdminRequest(
      new Request("https://registry.internal/internal/ota/releases", { method: "GET" }),
      sql,
    );
    expect(listRes.status).toBe(200);
    const listBody = (await listRes.json()) as { releases: OtaReleaseSummary[] };
    expect(listBody.releases).toHaveLength(1);
    expect(listBody.releases[0]).toMatchObject({
      id: payload.id,
      channel: "production",
      platform: "ios",
      runtimeVersion: "2.4.2",
      active: true,
      rolledBack: false,
      assetCount: 1,
    });

    // Deactivate via DELETE
    const delRes = await handleOtaAdminRequest(
      new Request(`https://registry.internal/internal/ota/releases/${payload.id}`, {
        method: "DELETE",
      }),
      sql,
    );
    expect(delRes.status).toBe(200);

    // Deactivated release should no longer be served
    const manifestAfterDel = await handleOtaManifestRequest(
      new Request("https://relay.backchat.openma.ai/api/ota/manifest", {
        headers: {
          "expo-platform": "ios",
          "expo-runtime-version": "2.4.2",
          accept: "application/json",
        },
      }),
      sql,
    );
    expect(manifestAfterDel.status).toBe(204);
  });
});
