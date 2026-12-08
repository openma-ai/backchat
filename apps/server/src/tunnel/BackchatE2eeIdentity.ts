// @effect-diagnostics nodeBuiltinImport:off globalDate:off - Persists owner-only Ed25519 E2EE identity synchronously outside Effect runtime.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

import {
  appendE2eeFingerprintToUrl,
  computeIdentityFingerprint,
  constantTimeEqual,
  decodeBase64Url,
  deriveEd25519PublicKey,
  type E2eeClientHello,
  type E2eeServerHello,
  type E2eeSession,
  encodeBase64Url,
  generateEd25519Identity,
  respondToE2eeHandshake,
} from "@t3tools/shared/e2eeChannel";

const BACKCHAT_IDENTITY_FILENAME = "backchat-identity.json";
const BACKCHAT_IDENTITY_VERSION = 1 as const;

export interface PersistedBackchatE2eeIdentity {
  readonly version: 1;
  readonly privateKeyBase64Url: string;
  readonly publicKeyBase64Url: string;
  readonly fingerprint: string;
  readonly createdAt: string;
}

export interface BackchatE2eeIdentityRecord extends PersistedBackchatE2eeIdentity {
  readonly privateKey: Uint8Array;
  readonly publicKey: Uint8Array;
  readonly filePath: string;
}

export function getBackchatIdentityFilePath(stateDir: string): string {
  return NodePath.join(stateDir, BACKCHAT_IDENTITY_FILENAME);
}

function parsePersistedIdentity(raw: string, filePath: string): BackchatE2eeIdentityRecord {
  let parsed: Partial<PersistedBackchatE2eeIdentity>;
  try {
    parsed = JSON.parse(raw) as Partial<PersistedBackchatE2eeIdentity>;
  } catch (cause) {
    throw new Error(`Invalid JSON in Backchat E2EE identity file (${filePath}).`, { cause });
  }

  if (
    parsed.version !== BACKCHAT_IDENTITY_VERSION ||
    typeof parsed.privateKeyBase64Url !== "string" ||
    typeof parsed.publicKeyBase64Url !== "string" ||
    typeof parsed.fingerprint !== "string" ||
    typeof parsed.createdAt !== "string" ||
    parsed.createdAt.trim().length === 0
  ) {
    throw new Error(`Malformed Backchat E2EE identity file (${filePath}).`);
  }

  const privateKey = decodeBase64Url(parsed.privateKeyBase64Url.trim());
  const publicKey = decodeBase64Url(parsed.publicKeyBase64Url.trim());
  if (privateKey.byteLength !== 32 || publicKey.byteLength !== 32) {
    throw new Error(`Invalid Ed25519 key length in Backchat E2EE identity file (${filePath}).`);
  }

  const derivedPublicKey = deriveEd25519PublicKey(privateKey);
  if (!constantTimeEqual(derivedPublicKey, publicKey)) {
    throw new Error(
      `Ed25519 public key does not match private key in Backchat E2EE identity file (${filePath}).`,
    );
  }

  const expectedFingerprint = computeIdentityFingerprint(publicKey);
  if (parsed.fingerprint.trim() !== expectedFingerprint) {
    throw new Error(`Ed25519 fingerprint mismatch in Backchat E2EE identity file (${filePath}).`);
  }

  return {
    version: BACKCHAT_IDENTITY_VERSION,
    privateKeyBase64Url: encodeBase64Url(privateKey),
    publicKeyBase64Url: encodeBase64Url(publicKey),
    fingerprint: expectedFingerprint,
    createdAt: parsed.createdAt,
    privateKey,
    publicKey,
    filePath,
  };
}

function readExistingIdentity(filePath: string): BackchatE2eeIdentityRecord | null {
  try {
    const raw = NodeFS.readFileSync(filePath, "utf8");
    return parsePersistedIdentity(raw, filePath);
  } catch (error) {
    const code = (error as NodeJS.ErrnoException | undefined)?.code;
    if (code === "ENOENT") {
      return null;
    }
    throw error;
  }
}

function writeIdentityAtomically(
  stateDir: string,
  filePath: string,
  payload: PersistedBackchatE2eeIdentity,
): "created" | "exists" {
  NodeFS.mkdirSync(stateDir, { recursive: true, mode: 0o700 });
  const suffix = `${process.pid}.${Date.now()}.${Math.random().toString(36).slice(2, 10)}`;
  const tmpPath = `${filePath}.tmp.${suffix}`;
  const serialized = `${JSON.stringify(payload, null, 2)}\n`;

  try {
    const fd = NodeFS.openSync(tmpPath, "wx", 0o600);
    try {
      NodeFS.writeFileSync(fd, serialized, "utf8");
      NodeFS.fsyncSync(fd);
    } finally {
      NodeFS.closeSync(fd);
    }

    try {
      NodeFS.chmodSync(tmpPath, 0o600);
    } catch {
      // Best-effort on platforms without POSIX chmod semantics.
    }

    try {
      NodeFS.linkSync(tmpPath, filePath);
      NodeFS.unlinkSync(tmpPath);
    } catch (error) {
      const code = (error as NodeJS.ErrnoException | undefined)?.code;
      if (code === "EEXIST") {
        return "exists";
      }
      // Fall back to atomic rename on filesystems that do not support hard links.
      NodeFS.renameSync(tmpPath, filePath);
    }

    try {
      NodeFS.chmodSync(filePath, 0o600);
    } catch {
      // Best-effort on platforms without POSIX chmod semantics.
    }
    return "created";
  } finally {
    try {
      NodeFS.unlinkSync(tmpPath);
    } catch {
      // Already moved or unlinked.
    }
  }
}

export function getOrCreateBackchatE2eeIdentity(stateDir: string): BackchatE2eeIdentityRecord {
  const filePath = getBackchatIdentityFilePath(stateDir);
  const existing = readExistingIdentity(filePath);
  if (existing !== null) {
    return existing;
  }

  const generated = generateEd25519Identity();
  const persisted: PersistedBackchatE2eeIdentity = {
    version: BACKCHAT_IDENTITY_VERSION,
    privateKeyBase64Url: encodeBase64Url(generated.privateKey),
    publicKeyBase64Url: encodeBase64Url(generated.publicKey),
    fingerprint: generated.fingerprint,
    createdAt: new Date().toISOString(),
  };

  const outcome = writeIdentityAtomically(stateDir, filePath, persisted);
  if (outcome === "exists") {
    const raced = readExistingIdentity(filePath);
    if (raced !== null) {
      return raced;
    }
  }

  return {
    ...persisted,
    privateKey: generated.privateKey,
    publicKey: generated.publicKey,
    filePath,
  };
}

export function buildE2eePairingUrl(publicUrl: string, stateDir: string): string {
  const identity = getOrCreateBackchatE2eeIdentity(stateDir);
  return appendE2eeFingerprintToUrl(publicUrl, identity.fingerprint);
}

export function createServerE2eeSession(
  stateDir: string,
  environmentId: string,
  clientHello: E2eeClientHello,
): { readonly serverHello: E2eeServerHello; readonly session: E2eeSession } {
  const identity = getOrCreateBackchatE2eeIdentity(stateDir);
  return respondToE2eeHandshake({
    clientHello,
    identityPrivateKey32: identity.privateKey,
    identityPublicKey32: identity.publicKey,
    environmentId,
  });
}
