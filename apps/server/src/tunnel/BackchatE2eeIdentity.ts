// oxlint-disable effecttsgo/node-builtin-import, effecttsgo/global-date -- Persists owner-only Ed25519 E2EE identity synchronously outside Effect runtime.
import * as NodeCrypto from "node:crypto";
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
  const suffix = `${process.pid}.${Date.now()}.${NodeCrypto.randomBytes(6).toString("hex")}`;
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

const ED25519_PKCS8_PREFIX = Buffer.from("302e020100300506032b657004220420", "hex");
const X25519_PKCS8_PREFIX = Buffer.from("302e020100300506032b656e04220420", "hex");
const X25519_SPKI_PREFIX = Buffer.from("302a300506032b656e032100", "hex");
const WEBHOOK_X25519_DOMAIN_PREFIX = "backchat-webhook-x25519-v1:";
const NODE_POP_DOMAIN = "backchat-node-pop-v1";
const SEALED_WEBHOOK_HKDF_INFO = "backchat-sealed-webhook-v1";

function deriveWebhookX25519Seed(identityPrivateKey32: Uint8Array): Buffer {
  return NodeCrypto.createHash("sha256")
    .update(WEBHOOK_X25519_DOMAIN_PREFIX)
    .update(identityPrivateKey32)
    .digest();
}

export function deriveWebhookEncryptionPublicKey(identityPrivateKey32: Uint8Array): {
  readonly publicKey: Uint8Array;
  readonly publicKeyBase64Url: string;
} {
  const xSeed = deriveWebhookX25519Seed(identityPrivateKey32);
  const xPriv = NodeCrypto.createPrivateKey({
    key: Buffer.concat([X25519_PKCS8_PREFIX, xSeed]),
    format: "der",
    type: "pkcs8",
  });
  const xPubDer = NodeCrypto.createPublicKey(xPriv).export({ format: "der", type: "spki" });
  const publicKey = new Uint8Array(xPubDer.subarray(xPubDer.length - 32));
  return {
    publicKey,
    publicKeyBase64Url: encodeBase64Url(publicKey),
  };
}

export function signBackchatNodePopHeaders(input: {
  readonly identityPrivateKey32: Uint8Array;
  readonly method: string;
  readonly path: string;
  readonly slug: string;
  readonly environmentId: string;
  readonly instanceId?: string;
  readonly ts?: number;
  readonly nonce?: string;
}): Record<string, string> {
  const ts = input.ts ?? Date.now();
  const nonce = input.nonce ?? encodeBase64Url(NodeCrypto.randomBytes(16));
  const instanceId = input.instanceId ?? "";
  const payload = Buffer.from(
    [
      NODE_POP_DOMAIN,
      input.method.toUpperCase(),
      input.path,
      input.slug,
      input.environmentId,
      String(ts),
      nonce,
      instanceId,
    ].join("\n"),
    "utf8",
  );
  const edPriv = NodeCrypto.createPrivateKey({
    key: Buffer.concat([ED25519_PKCS8_PREFIX, Buffer.from(input.identityPrivateKey32)]),
    format: "der",
    type: "pkcs8",
  });
  const signature = NodeCrypto.sign(null, payload, edPriv);
  return {
    "x-backchat-pop-ts": String(ts),
    "x-backchat-pop-nonce": nonce,
    "x-backchat-pop-sig": encodeBase64Url(new Uint8Array(signature)),
    ...(instanceId.length > 0 ? { "x-backchat-instance-id": instanceId } : {}),
  };
}

export interface UnsealedWebhookPayload {
  readonly headers: ReadonlyArray<readonly [string, string]>;
  readonly bodyBytes: Uint8Array;
}

export function unsealWebhookEnvelope(input: {
  readonly identityPrivateKey32: Uint8Array;
  readonly slug: string;
  readonly method: string;
  readonly path: string;
  readonly envelopeJson: string;
}): UnsealedWebhookPayload | null {
  let parsed: { v?: unknown; epk?: unknown; iv?: unknown; ct?: unknown };
  try {
    parsed = JSON.parse(input.envelopeJson) as {
      v?: unknown;
      epk?: unknown;
      iv?: unknown;
      ct?: unknown;
    };
  } catch {
    return null;
  }
  if (
    parsed.v !== 1 ||
    typeof parsed.epk !== "string" ||
    typeof parsed.iv !== "string" ||
    typeof parsed.ct !== "string"
  ) {
    return null;
  }
  try {
    const epkRaw = decodeBase64Url(parsed.epk);
    const iv = decodeBase64Url(parsed.iv);
    const ct = decodeBase64Url(parsed.ct);
    if (epkRaw.byteLength !== 32 || iv.byteLength !== 12 || ct.byteLength < 16) {
      return null;
    }

    const xSeed = deriveWebhookX25519Seed(input.identityPrivateKey32);
    const xPriv = NodeCrypto.createPrivateKey({
      key: Buffer.concat([X25519_PKCS8_PREFIX, xSeed]),
      format: "der",
      type: "pkcs8",
    });
    const ephPub = NodeCrypto.createPublicKey({
      key: Buffer.concat([X25519_SPKI_PREFIX, Buffer.from(epkRaw)]),
      format: "der",
      type: "spki",
    });
    const sharedSecret = NodeCrypto.diffieHellman({ privateKey: xPriv, publicKey: ephPub });
    const aesKey = Buffer.from(
      NodeCrypto.hkdfSync(
        "sha256",
        sharedSecret,
        Buffer.from(epkRaw),
        Buffer.from(SEALED_WEBHOOK_HKDF_INFO, "utf8"),
        32,
      ),
    );
    const aad = Buffer.from(`${input.slug}\n${input.method.toUpperCase()}\n${input.path}`, "utf8");
    const decipher = NodeCrypto.createDecipheriv("aes-256-gcm", aesKey, iv);
    decipher.setAAD(aad);
    decipher.setAuthTag(ct.subarray(ct.byteLength - 16));
    const decrypted = Buffer.concat([
      decipher.update(ct.subarray(0, ct.byteLength - 16)),
      decipher.final(),
    ]);
    const inner = JSON.parse(decrypted.toString("utf8")) as {
      headers?: unknown;
      bodyB64Url?: unknown;
    };
    if (!Array.isArray(inner.headers) || typeof inner.bodyB64Url !== "string") {
      return null;
    }
    const headers: Array<readonly [string, string]> = [];
    for (const entry of inner.headers) {
      if (
        Array.isArray(entry) &&
        entry.length === 2 &&
        typeof entry[0] === "string" &&
        typeof entry[1] === "string"
      ) {
        headers.push([entry[0], entry[1]]);
      }
    }
    const bodyBytes =
      inner.bodyB64Url.length === 0 ? new Uint8Array(0) : decodeBase64Url(inner.bodyB64Url);
    return { headers, bodyBytes };
  } catch {
    return null;
  }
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
