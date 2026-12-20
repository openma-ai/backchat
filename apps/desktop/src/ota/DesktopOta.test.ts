// oxlint-disable effecttsgo/node-builtin-import -- Tests Desktop OTA Ed25519 verification and staging on temp directories.
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeZlib from "node:zlib";
import { afterEach, describe, expect, it } from "vite-plus/test";

import {
  canonicalizeDesktopOtaPayload,
  confirmActiveDesktopOtaSync,
  resolveActiveDesktopOtaSync,
  signDesktopOtaManifest,
  syncDesktopOtaUpdate,
  verifyDesktopOtaManifestSignature,
  type DesktopOtaSignedManifest,
} from "./DesktopOta.ts";

const tempDirs: Array<string> = [];

function makeTempDir(prefix: string): string {
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), prefix));
  tempDirs.push(dir);
  return dir;
}

function sha256Hex(content: string | Uint8Array): string {
  return NodeCrypto.createHash("sha256").update(content).digest("hex");
}

function writeFile(root: string, relPath: string, content: string): void {
  const target = NodePath.join(root, relPath);
  NodeFS.mkdirSync(NodePath.dirname(target), { recursive: true });
  NodeFS.writeFileSync(target, content, "utf8");
}

function makeKeypair() {
  const { publicKey, privateKey } = NodeCrypto.generateKeyPairSync("ed25519");
  return {
    publicKeyPem: publicKey.export({ type: "spki", format: "pem" }).toString(),
    privateKeyPem: privateKey.export({ type: "pkcs8", format: "pem" }).toString(),
  };
}

function makeMockFetch(
  manifest: DesktopOtaSignedManifest | null,
  blobsBySha: ReadonlyMap<string, Buffer>,
  requestedBlobs: Array<string>,
): typeof fetch {
  return (async (input: string | URL | Request) => {
    const url = typeof input === "string" ? input : input instanceof URL ? input.href : input.url;
    if (url.includes("/api/desktop-ota/manifest")) {
      if (!manifest) {
        return new Response(null, { status: 204 });
      }
      return new Response(JSON.stringify(manifest), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }
    if (url.includes("/api/desktop-ota/blobs/")) {
      const sha = url.split("/api/desktop-ota/blobs/")[1]!;
      requestedBlobs.push(sha);
      const raw = blobsBySha.get(sha);
      if (!raw) {
        return new Response("not found", { status: 404 });
      }
      return new Response(NodeZlib.gzipSync(raw), {
        status: 200,
        headers: { "x-backchat-blob-encoding": "gzip" },
      });
    }
    return new Response("unexpected", { status: 404 });
  }) as typeof fetch;
}

afterEach(() => {
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop()!;
    NodeFS.rmSync(dir, { recursive: true, force: true });
  }
});

describe("DesktopOta", () => {
  it("canonicalizes manifest keys deterministically and verifies Ed25519 signatures", () => {
    const { publicKeyPem, privateKeyPem } = makeKeypair();
    const binContent = "console.log('ota-v1');";
    const htmlContent = "<html>ota-v1</html>";
    const manifestA = signDesktopOtaManifest(
      {
        schemaVersion: 1,
        id: "ota-20261209-abc",
        nativeVersion: "0.1.22",
        channel: "production",
        createdAt: "2026-12-09T00:00:00.000Z",
        files: {
          "apps/server/dist/client/index.html": {
            sha256: sha256Hex(htmlContent),
            size: Buffer.byteLength(htmlContent),
          },
          "apps/server/dist/bin.mjs": {
            sha256: sha256Hex(binContent),
            size: Buffer.byteLength(binContent),
          },
        },
      },
      privateKeyPem,
    );
    const reordered: DesktopOtaSignedManifest = {
      ...manifestA,
      files: {
        "apps/server/dist/bin.mjs": manifestA.files["apps/server/dist/bin.mjs"]!,
        "apps/server/dist/client/index.html":
          manifestA.files["apps/server/dist/client/index.html"]!,
      },
    };

    expect(canonicalizeDesktopOtaPayload(manifestA)).toBe(canonicalizeDesktopOtaPayload(reordered));
    expect(verifyDesktopOtaManifestSignature(manifestA, publicKeyPem)).toBe(true);
    expect(verifyDesktopOtaManifestSignature(reordered, publicKeyPem)).toBe(true);

    // Tampering with any field must fail closed.
    const tampered: DesktopOtaSignedManifest = {
      ...manifestA,
      nativeVersion: "0.1.23",
    };
    expect(verifyDesktopOtaManifestSignature(tampered, publicKeyPem)).toBe(false);

    // Wrong public key must fail closed.
    const otherKeys = makeKeypair();
    expect(verifyDesktopOtaManifestSignature(manifestA, otherKeys.publicKeyPem)).toBe(false);
  });

  it("stages delta OTA skipping unchanged app.asar assets, verifies readiness, and auto-rolls back crash loops", async () => {
    const { publicKeyPem, privateKeyPem } = makeKeypair();
    const stateDir = makeTempDir("backchat-ota-state-");
    const builtInRoot = makeTempDir("backchat-ota-builtin-");

    // Seed built-in app.asar files.
    const unchangedWasm = "WASM-BINARY-CONTENT-165MB-SIM";
    const unchangedServerChunk = "export const unchangedChunk = 42;";
    const newBin = "console.log('ota-new-server');";
    const newIndex = "<html>ota-new-ui</html>";
    const newClientJs = "console.log('ota-new-js');";

    writeFile(builtInRoot, "apps/server/dist/bin.mjs", "console.log('builtin');");
    writeFile(builtInRoot, "apps/server/dist/chunk.mjs", unchangedServerChunk);
    writeFile(builtInRoot, "apps/server/dist/client/index.html", "<html>builtin</html>");
    writeFile(builtInRoot, "apps/server/dist/client/assets/docx-12345678.wasm", unchangedWasm);

    const files = {
      "apps/server/dist/bin.mjs": {
        sha256: sha256Hex(newBin),
        size: Buffer.byteLength(newBin),
      },
      "apps/server/dist/chunk.mjs": {
        sha256: sha256Hex(unchangedServerChunk),
        size: Buffer.byteLength(unchangedServerChunk),
      },
      "apps/server/dist/client/index.html": {
        sha256: sha256Hex(newIndex),
        size: Buffer.byteLength(newIndex),
      },
      "apps/server/dist/client/assets/docx-12345678.wasm": {
        sha256: sha256Hex(unchangedWasm),
        size: Buffer.byteLength(unchangedWasm),
      },
      "apps/server/dist/client/assets/app-abcdef12.js": {
        sha256: sha256Hex(newClientJs),
        size: Buffer.byteLength(newClientJs),
      },
    };
    const manifest = signDesktopOtaManifest(
      {
        schemaVersion: 1,
        id: "ota-rel-1",
        nativeVersion: "0.1.22",
        channel: "production",
        createdAt: "2026-12-09T00:00:00.000Z",
        files,
      },
      privateKeyPem,
    );

    const blobsBySha = new Map<string, Buffer>([
      [sha256Hex(newBin), Buffer.from(newBin, "utf8")],
      [sha256Hex(newIndex), Buffer.from(newIndex, "utf8")],
      [sha256Hex(newClientJs), Buffer.from(newClientJs, "utf8")],
    ]);
    const requestedBlobs: Array<string> = [];
    const mockFetch = makeMockFetch(manifest, blobsBySha, requestedBlobs);

    const syncResult = await syncDesktopOtaUpdate({
      stateDir,
      nativeVersion: "0.1.22",
      channel: "production",
      builtInServerRoot: builtInRoot,
      activeReleaseId: null,
      baseUrl: "https://api.example.test",
      publicKeyPem,
      fetchImpl: mockFetch,
    });

    expect(syncResult.status).toBe("staged");
    if (syncResult.status !== "staged") return;
    expect(syncResult.releaseId).toBe("ota-rel-1");
    expect(syncResult.downloadedFiles).toBe(3);
    expect(syncResult.reusedFiles).toBe(1);
    expect(syncResult.skippedBuiltInAssets).toBe(1);
    expect(requestedBlobs).toHaveLength(3);

    // Boot 1 (unconfirmed): activates OTA and increments bootAttempts to 1.
    const boot1 = resolveActiveDesktopOtaSync({
      stateDir,
      nativeVersion: "0.1.22",
      channel: "production",
      publicKeyPem,
    });
    expect(boot1?.releaseId).toBe("ota-rel-1");
    expect(
      NodeFS.existsSync(NodePath.join(boot1!.clientAssetsDir, "assets/docx-12345678.wasm")),
    ).toBe(false);
    expect(
      NodeFS.readFileSync(NodePath.join(boot1!.releaseDir, "apps/server/dist/chunk.mjs"), "utf8"),
    ).toBe(unchangedServerChunk);

    // Boot 2 (still unconfirmed): still allowed once more (bootAttempts -> 2).
    const boot2 = resolveActiveDesktopOtaSync({
      stateDir,
      nativeVersion: "0.1.22",
      channel: "production",
      publicKeyPem,
    });
    expect(boot2?.releaseId).toBe("ota-rel-1");

    // Boot 3 (never confirmed across 2 launches): automatically rolls back to built-in app.asar!
    const boot3 = resolveActiveDesktopOtaSync({
      stateDir,
      nativeVersion: "0.1.22",
      channel: "production",
      publicKeyPem,
    });
    expect(boot3).toBeNull();

    // Syncing again refuses to re-stage the previously failed release.
    const retryResult = await syncDesktopOtaUpdate({
      stateDir,
      nativeVersion: "0.1.22",
      channel: "production",
      builtInServerRoot: builtInRoot,
      activeReleaseId: null,
      baseUrl: "https://api.example.test",
      publicKeyPem,
      fetchImpl: mockFetch,
    });
    expect(retryResult).toEqual({ status: "rejected", reason: "previously_failed_release" });
  });

  it("keeps confirmed releases active across unlimited boots and drops them on native version upgrade", async () => {
    const { publicKeyPem, privateKeyPem } = makeKeypair();
    const stateDir = makeTempDir("backchat-ota-confirmed-");
    const builtInRoot = makeTempDir("backchat-ota-builtin-2-");
    const bin = "console.log('confirmed');";
    const html = "<html>confirmed</html>";

    const manifest = signDesktopOtaManifest(
      {
        schemaVersion: 1,
        id: "ota-rel-2",
        nativeVersion: "0.1.22",
        channel: "production",
        createdAt: "2026-12-09T00:00:00.000Z",
        files: {
          "apps/server/dist/bin.mjs": { sha256: sha256Hex(bin), size: Buffer.byteLength(bin) },
          "apps/server/dist/client/index.html": {
            sha256: sha256Hex(html),
            size: Buffer.byteLength(html),
          },
        },
      },
      privateKeyPem,
    );

    const blobs = new Map<string, Buffer>([
      [sha256Hex(bin), Buffer.from(bin, "utf8")],
      [sha256Hex(html), Buffer.from(html, "utf8")],
    ]);
    const sync = await syncDesktopOtaUpdate({
      stateDir,
      nativeVersion: "0.1.22",
      channel: "production",
      builtInServerRoot: builtInRoot,
      activeReleaseId: null,
      baseUrl: "https://api.example.test",
      publicKeyPem,
      fetchImpl: makeMockFetch(manifest, blobs, []),
    });
    expect(sync.status).toBe("staged");

    const first = resolveActiveDesktopOtaSync({
      stateDir,
      nativeVersion: "0.1.22",
      channel: "production",
      publicKeyPem,
    });
    expect(first?.releaseId).toBe("ota-rel-2");
    expect(confirmActiveDesktopOtaSync({ stateDir, releaseId: "ota-rel-2" })).toBe(true);

    // Subsequent boots remain active cleanly.
    for (let i = 0; i < 4; i += 1) {
      const next = resolveActiveDesktopOtaSync({
        stateDir,
        nativeVersion: "0.1.22",
        channel: "production",
        publicKeyPem,
      });
      expect(next?.releaseId).toBe("ota-rel-2");
    }

    // Upgrading native app to 0.1.23 immediately discards 0.1.22 OTA.
    const upgraded = resolveActiveDesktopOtaSync({
      stateDir,
      nativeVersion: "0.1.23",
      channel: "production",
      publicKeyPem,
    });
    expect(upgraded).toBeNull();
  });

  it("rejects corrupted blob contents whose SHA-256 does not match the signed manifest", async () => {
    const { publicKeyPem, privateKeyPem } = makeKeypair();
    const stateDir = makeTempDir("backchat-ota-corrupt-");
    const builtInRoot = makeTempDir("backchat-ota-builtin-3-");
    const expectedBin = "console.log('good');";
    const expectedHtml = "<html>good</html>";

    const manifest = signDesktopOtaManifest(
      {
        schemaVersion: 1,
        id: "ota-corrupt",
        nativeVersion: "0.1.22",
        channel: "production",
        createdAt: "2026-12-09T00:00:00.000Z",
        files: {
          "apps/server/dist/bin.mjs": {
            sha256: sha256Hex(expectedBin),
            size: Buffer.byteLength(expectedBin),
          },
          "apps/server/dist/client/index.html": {
            sha256: sha256Hex(expectedHtml),
            size: Buffer.byteLength(expectedHtml),
          },
        },
      },
      privateKeyPem,
    );

    const poisonedBlobs = new Map<string, Buffer>([
      [sha256Hex(expectedBin), Buffer.from("console.log('POISONED');", "utf8")],
      [sha256Hex(expectedHtml), Buffer.from(expectedHtml, "utf8")],
    ]);
    const sync = await syncDesktopOtaUpdate({
      stateDir,
      nativeVersion: "0.1.22",
      channel: "production",
      builtInServerRoot: builtInRoot,
      activeReleaseId: null,
      baseUrl: "https://api.example.test",
      publicKeyPem,
      fetchImpl: makeMockFetch(manifest, poisonedBlobs, []),
    });
    expect(sync.status).toBe("rejected");
    if (sync.status === "rejected") {
      expect(sync.reason).toContain("SHA-256 mismatch");
    }
    expect(
      resolveActiveDesktopOtaSync({
        stateDir,
        nativeVersion: "0.1.22",
        channel: "production",
        publicKeyPem,
      }),
    ).toBeNull();
  });
});
