// oxlint-disable effecttsgo/node-builtin-import -- Tests Ed25519 identity persistence and 0600 permissions on disk.
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import {
  completeE2eeHandshake,
  createE2eeClientHandshake,
  extractE2eeFingerprintFromUrl,
} from "@t3tools/shared/e2eeChannel";
import * as HostProcess from "@t3tools/shared/HostProcess";
import { afterEach, describe, expect, it } from "vite-plus/test";

import {
  buildE2eePairingUrl,
  createServerE2eeSession,
  getBackchatIdentityFilePath,
  getOrCreateBackchatE2eeIdentity,
} from "./BackchatE2eeIdentity.ts";

const tempDirs: Array<string> = [];

function createTempStateDir(): string {
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "backchat-e2ee-identity-"));
  tempDirs.push(dir);
  return dir;
}

describe("BackchatE2eeIdentity", () => {
  afterEach(() => {
    while (tempDirs.length > 0) {
      const dir = tempDirs.pop()!;
      NodeFS.rmSync(dir, { recursive: true, force: true });
    }
  });

  it("persists unified Ed25519 identity atomically with 0600 permissions and reloads idempotently", () => {
    const stateDir = createTempStateDir();
    const created = getOrCreateBackchatE2eeIdentity(stateDir);
    const expectedPath = getBackchatIdentityFilePath(stateDir);

    expect(created.filePath).toBe(expectedPath);
    expect(created.version).toBe(1);
    expect(created.privateKey.byteLength).toBe(32);
    expect(created.publicKey.byteLength).toBe(32);
    expect(created.fingerprint).toHaveLength(43);

    // Verify JSON schema on disk matches Rust/Node shared format
    const rawJson = JSON.parse(NodeFS.readFileSync(expectedPath, "utf8")) as Record<
      string,
      unknown
    >;
    expect(rawJson).toEqual({
      version: 1,
      privateKeyBase64Url: created.privateKeyBase64Url,
      publicKeyBase64Url: created.publicKeyBase64Url,
      fingerprint: created.fingerprint,
      createdAt: created.createdAt,
    });

    // Verify 0600 permissions on POSIX platforms
    if (HostProcess.Platform.defaultValue() !== "win32") {
      const mode = NodeFS.statSync(expectedPath).mode & 0o777;
      expect(mode).toBe(0o600);
    }

    // Idempotent reload returns identical identity
    const reloaded = getOrCreateBackchatE2eeIdentity(stateDir);
    expect(reloaded.privateKeyBase64Url).toBe(created.privateKeyBase64Url);
    expect(reloaded.publicKeyBase64Url).toBe(created.publicKeyBase64Url);
    expect(reloaded.fingerprint).toBe(created.fingerprint);
    expect(reloaded.createdAt).toBe(created.createdAt);
    expect(reloaded.privateKey).toEqual(created.privateKey);
    expect(reloaded.publicKey).toEqual(created.publicKey);
  });

  it("builds pairing URLs with #e2ee= fragment and completes full E2EE handshake using persisted identity", () => {
    const stateDir = createTempStateDir();
    const environmentId = "env-macbook-studio";
    const pairingUrl = buildE2eePairingUrl("https://bc-abcdef1234567890abcd.openma.ai", stateDir);

    const parsed = new URL(pairingUrl);
    expect(parsed.search).toBe("");
    const extractedFingerprint = extractE2eeFingerprintFromUrl(pairingUrl);
    expect(extractedFingerprint).not.toBeNull();

    // Client initiates handshake and verifies server using out-of-band pairing URL fingerprint
    const clientHandshake = createE2eeClientHandshake();
    const { serverHello, session: serverSession } = createServerE2eeSession(
      stateDir,
      environmentId,
      clientHandshake.clientHello,
    );

    const clientSession = completeE2eeHandshake({
      handshake: clientHandshake,
      serverHello,
      expectedFingerprint: extractedFingerprint!,
      environmentId,
    });

    const encryptedRequest = clientSession.encryptText("rpc:thread.send");
    expect(serverSession.decryptText(encryptedRequest)).toBe("rpc:thread.send");

    const encryptedReply = serverSession.encryptText("rpc:thread.ack");
    expect(clientSession.decryptText(encryptedReply)).toBe("rpc:thread.ack");
  });

  it("fails closed when the persisted identity file is corrupted or tampered", () => {
    const stateDir = createTempStateDir();
    const identity = getOrCreateBackchatE2eeIdentity(stateDir);

    // Tamper fingerprint on disk
    const tampered = {
      version: 1,
      privateKeyBase64Url: identity.privateKeyBase64Url,
      publicKeyBase64Url: identity.publicKeyBase64Url,
      fingerprint: "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA",
      createdAt: identity.createdAt,
    };
    NodeFS.writeFileSync(identity.filePath, JSON.stringify(tampered), "utf8");

    expect(() => getOrCreateBackchatE2eeIdentity(stateDir)).toThrow(/fingerprint mismatch/i);
  });
});
