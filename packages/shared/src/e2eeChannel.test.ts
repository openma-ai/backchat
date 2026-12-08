// @effect-diagnostics nodeBuiltinImport:off - Cross-verifies pure TS ChaCha20-Poly1305 against Node OpenSSL AEAD.
import * as NodeCrypto from "node:crypto";
import { bytesToHex, hexToBytes, utf8ToBytes } from "@noble/hashes/utils";
import { describe, expect, it } from "vite-plus/test";

import {
  appendE2eeFingerprintToUrl,
  chacha20Poly1305Open,
  chacha20Poly1305Seal,
  completeE2eeHandshake,
  computeIdentityFingerprint,
  createE2eeClientHandshake,
  decodeBase64Url,
  E2eeVerificationError,
  encodeBase64Url,
  extractE2eeFingerprintFromUrl,
  generateEd25519Identity,
  respondToE2eeHandshake,
} from "./e2eeChannel.ts";

describe("e2eeChannel — RFC 8439 ChaCha20-Poly1305 AEAD", () => {
  it("matches the official RFC 8439 Section 2.8.2 test vector byte-for-byte", () => {
    const plaintext = utf8ToBytes(
      "Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.",
    );
    const aad = hexToBytes("50515253c0c1c2c3c4c5c6c7");
    const key = hexToBytes("808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f");
    const nonce = hexToBytes("070000004041424344454647");

    const expectedCiphertext =
      "d31a8d34648e60db7b86afbc53ef7ec2" +
      "a4aded51296e08fea9e2b5a736ee62d6" +
      "3dbea45e8ca9671282fafb69da92728b" +
      "1a71de0a9e060b2905d6a5b67ecd3b36" +
      "92ddbd7f2d778b8c9803aee328091b58" +
      "fab324e4fad675945585808b4831d7bc" +
      "3ff4def08e4b7a9de576d26586cec64b" +
      "6116";
    const expectedTag = "1ae10b594f09e26a7e902ecbd0600691";

    const sealed = chacha20Poly1305Seal(key, nonce, plaintext, aad);
    expect(sealed.byteLength).toBe(plaintext.byteLength + 16);
    expect(bytesToHex(sealed.subarray(0, plaintext.byteLength))).toBe(expectedCiphertext);
    expect(bytesToHex(sealed.subarray(plaintext.byteLength))).toBe(expectedTag);

    const opened = chacha20Poly1305Open(key, nonce, sealed, aad);
    expect(opened).not.toBeNull();
    expect(opened).toEqual(plaintext);
  });

  it("matches Node OpenSSL chacha20-poly1305 across varied payload and AAD sizes", () => {
    const sizes = [0, 1, 15, 16, 17, 63, 64, 65, 255, 1024, 4099];
    for (const size of sizes) {
      const key = NodeCrypto.randomBytes(32);
      const nonce = NodeCrypto.randomBytes(12);
      const plaintext = NodeCrypto.randomBytes(size);
      const aad = NodeCrypto.randomBytes(size % 37);

      const cipher = NodeCrypto.createCipheriv("chacha20-poly1305", key, nonce, {
        authTagLength: 16,
      });
      cipher.setAAD(aad, { plaintextLength: plaintext.byteLength });
      const nodeCiphertext = Buffer.concat([cipher.update(plaintext), cipher.final()]);
      const nodeTag = cipher.getAuthTag();
      const expectedSealed = Uint8Array.from(Buffer.concat([nodeCiphertext, nodeTag]));

      const actualSealed = chacha20Poly1305Seal(key, nonce, plaintext, aad);
      expect(actualSealed).toEqual(expectedSealed);

      const opened = chacha20Poly1305Open(key, nonce, expectedSealed, aad);
      expect(opened).toEqual(Uint8Array.from(plaintext));
    }
  });

  it("rejects tampered ciphertext, tag, AAD, nonce, key, and truncated inputs", () => {
    const key = NodeCrypto.randomBytes(32);
    const nonce = NodeCrypto.randomBytes(12);
    const aad = utf8ToBytes("header-aad");
    const plaintext = utf8ToBytes("top secret payload");
    const sealed = chacha20Poly1305Seal(key, nonce, plaintext, aad);

    // Flip ciphertext byte
    const badCiphertext = sealed.slice();
    badCiphertext[0] = badCiphertext[0]! ^ 0x01;
    expect(chacha20Poly1305Open(key, nonce, badCiphertext, aad)).toBeNull();

    // Flip tag byte
    const badTag = sealed.slice();
    badTag[badTag.byteLength - 1] = badTag[badTag.byteLength - 1]! ^ 0x80;
    expect(chacha20Poly1305Open(key, nonce, badTag, aad)).toBeNull();

    // Flip AAD byte
    const badAad = aad.slice();
    badAad[0] = badAad[0]! ^ 0x01;
    expect(chacha20Poly1305Open(key, nonce, sealed, badAad)).toBeNull();

    // Wrong key / nonce
    const wrongKey = Uint8Array.from(key);
    wrongKey[0] = wrongKey[0]! ^ 0x01;
    expect(chacha20Poly1305Open(wrongKey, nonce, sealed, aad)).toBeNull();

    const wrongNonce = Uint8Array.from(nonce);
    wrongNonce[11] = wrongNonce[11]! ^ 0x01;
    expect(chacha20Poly1305Open(key, wrongNonce, sealed, aad)).toBeNull();

    // Truncated (< 16 bytes)
    expect(chacha20Poly1305Open(key, nonce, new Uint8Array(15), aad)).toBeNull();
  });
});

describe("e2eeChannel — identity fingerprint & #e2ee URL fragment helpers", () => {
  it("generates Ed25519 identities with deterministic 43-char base64url fingerprints", () => {
    const identity = generateEd25519Identity();
    expect(identity.privateKey.byteLength).toBe(32);
    expect(identity.publicKey.byteLength).toBe(32);
    expect(identity.fingerprint).toHaveLength(43);
    expect(identity.fingerprint).toBe(computeIdentityFingerprint(identity.publicKey));
    expect(encodeBase64Url(decodeBase64Url(identity.fingerprint))).toBe(identity.fingerprint);
  });

  it("round-trips #e2ee= in URL fragment while keeping query string completely clean", () => {
    const { fingerprint } = generateEd25519Identity();

    const plainUrl = "https://bc-abcdef1234567890abcd.openma.ai";
    const withFp = appendE2eeFingerprintToUrl(plainUrl, fingerprint);
    const parsedPlain = new URL(withFp);
    expect(parsedPlain.search).toBe("");
    expect(parsedPlain.hash).toBe(`#e2ee=${fingerprint}`);
    expect(extractE2eeFingerprintFromUrl(withFp)).toBe(fingerprint);

    // Preserves existing query params and existing fragment params
    const complexUrl = "https://bc-node.openma.ai/connect?token=abc#tab=chat&mode=mobile";
    const withComplexFp = appendE2eeFingerprintToUrl(complexUrl, fingerprint);
    const parsedComplex = new URL(withComplexFp);
    expect(parsedComplex.search).toBe("?token=abc");
    expect(parsedComplex.hash).toContain("tab=chat");
    expect(parsedComplex.hash).toContain("mode=mobile");
    expect(extractE2eeFingerprintFromUrl(withComplexFp)).toBe(fingerprint);

    // Replaces any prior e2ee fragment param cleanly
    const secondFp = generateEd25519Identity().fingerprint;
    const replaced = appendE2eeFingerprintToUrl(withComplexFp, secondFp);
    expect(extractE2eeFingerprintFromUrl(replaced)).toBe(secondFp);
    expect(new URL(replaced).hash.split("e2ee=")).toHaveLength(2);
    expect(new URL(replaced).search).toBe("?token=abc");

    expect(
      extractE2eeFingerprintFromUrl("https://bc-node.openma.ai/?e2ee=not-in-fragment"),
    ).toBeNull();
  });
});

describe("e2eeChannel — X25519 + Ed25519 handshake, directional encryption & anti-replay", () => {
  const environmentId = "env-local-test-01";

  it("completes authenticated handshake and round-trips bidirectional binary & text messages", () => {
    const serverIdentity = generateEd25519Identity();
    const clientHandshake = createE2eeClientHandshake();

    const { serverHello, session: serverSession } = respondToE2eeHandshake({
      clientHello: clientHandshake.clientHello,
      identityPrivateKey32: serverIdentity.privateKey,
      identityPublicKey32: serverIdentity.publicKey,
      environmentId,
    });

    const clientSession = completeE2eeHandshake({
      handshake: clientHandshake,
      serverHello,
      expectedFingerprint: serverIdentity.fingerprint,
      environmentId,
    });

    // Client -> Server text
    const c2sText = "Hello zero-knowledge tunnel 🔐 你好世界";
    const c2sEnv = clientSession.encryptText(c2sText);
    expect(serverSession.decryptText(c2sEnv)).toBe(c2sText);

    // Server -> Client text
    const s2cText = JSON.stringify({ type: "thread.delta", delta: "Streaming token" });
    const s2cEnv = serverSession.encryptText(s2cText);
    expect(clientSession.decryptText(s2cEnv)).toBe(s2cText);

    // Binary + flags + empty payload
    const binaryPayload = NodeCrypto.randomBytes(2048);
    const binEnv = clientSession.encrypt(binaryPayload, 0x2a);
    const binDecrypted = serverSession.decrypt(binEnv);
    expect(binDecrypted.plaintext).toEqual(Uint8Array.from(binaryPayload));
    expect(binDecrypted.flags).toBe(0x2a);
    expect(binDecrypted.counter).toBe(2);

    const emptyEnv = serverSession.encrypt(new Uint8Array(0), 0x07);
    const emptyDecrypted = clientSession.decrypt(emptyEnv);
    expect(emptyDecrypted.plaintext.byteLength).toBe(0);
    expect(emptyDecrypted.flags).toBe(0x07);
    expect(emptyDecrypted.counter).toBe(2);

    // Directional isolation: client cannot decrypt its own outgoing envelope
    const ownEnv = clientSession.encryptText("self reflection test");
    expect(() => clientSession.decrypt(ownEnv)).toThrow(E2eeVerificationError);
    try {
      clientSession.decrypt(ownEnv);
    } catch (error) {
      expect(error).toBeInstanceOf(E2eeVerificationError);
      expect((error as E2eeVerificationError).code).toBe("decryption_failed");
    }
  });

  it("rejects MITM attacks with wrong Ed25519 identity fingerprint (fail-closed)", () => {
    const legitimateServer = generateEd25519Identity();
    const mitmAttacker = generateEd25519Identity();
    const clientHandshake = createE2eeClientHandshake();

    const { serverHello: attackerHello } = respondToE2eeHandshake({
      clientHello: clientHandshake.clientHello,
      identityPrivateKey32: mitmAttacker.privateKey,
      identityPublicKey32: mitmAttacker.publicKey,
      environmentId,
    });

    let caught: unknown = null;
    try {
      completeE2eeHandshake({
        handshake: clientHandshake,
        serverHello: attackerHello,
        expectedFingerprint: legitimateServer.fingerprint,
        environmentId,
      });
    } catch (error) {
      caught = error;
    }

    expect(caught).toBeInstanceOf(E2eeVerificationError);
    expect((caught as E2eeVerificationError).code).toBe("fingerprint_mismatch");
  });

  it("rejects forged Ed25519 signatures and tampered handshake transcripts", () => {
    const serverIdentity = generateEd25519Identity();
    const attackerIdentity = generateEd25519Identity();
    const clientHandshake = createE2eeClientHandshake();

    const { serverHello } = respondToE2eeHandshake({
      clientHello: clientHandshake.clientHello,
      identityPrivateKey32: serverIdentity.privateKey,
      identityPublicKey32: serverIdentity.publicKey,
      environmentId,
    });

    // 1. Flip a bit in the Ed25519 signature
    const sigBytes = decodeBase64Url(serverHello.signature);
    sigBytes[0] = sigBytes[0]! ^ 0xff;
    const forgedSigHello = { ...serverHello, signature: encodeBase64Url(sigBytes) };

    expect(() =>
      completeE2eeHandshake({
        handshake: clientHandshake,
        serverHello: forgedSigHello,
        expectedFingerprint: serverIdentity.fingerprint,
        environmentId,
      }),
    ).toThrow(E2eeVerificationError);

    try {
      completeE2eeHandshake({
        handshake: clientHandshake,
        serverHello: forgedSigHello,
        expectedFingerprint: serverIdentity.fingerprint,
        environmentId,
      });
    } catch (error) {
      expect((error as E2eeVerificationError).code).toBe("invalid_signature");
    }

    // 2. Attacker keeps victim identityPub but substitutes own ephemeral X25519 key & own signature
    const attackerAttempt = respondToE2eeHandshake({
      clientHello: clientHandshake.clientHello,
      identityPrivateKey32: attackerIdentity.privateKey,
      identityPublicKey32: serverIdentity.publicKey,
      environmentId,
    });
    try {
      completeE2eeHandshake({
        handshake: clientHandshake,
        serverHello: attackerAttempt.serverHello,
        expectedFingerprint: serverIdentity.fingerprint,
        environmentId,
      });
      expect.unreachable("Expected forged signature to throw");
    } catch (error) {
      expect(error).toBeInstanceOf(E2eeVerificationError);
      expect((error as E2eeVerificationError).code).toBe("invalid_signature");
    }

    // 3. Mismatched environmentId invalidates transcript signature
    try {
      completeE2eeHandshake({
        handshake: clientHandshake,
        serverHello,
        expectedFingerprint: serverIdentity.fingerprint,
        environmentId: "env-different-id",
      });
      expect.unreachable("Expected environmentId mismatch to throw");
    } catch (error) {
      expect(error).toBeInstanceOf(E2eeVerificationError);
      expect((error as E2eeVerificationError).code).toBe("invalid_signature");
    }
  });

  it("rejects ciphertext, AAD/flags, and counter tampering without poisoning replay state", () => {
    const serverIdentity = generateEd25519Identity();
    const clientHandshake = createE2eeClientHandshake();
    const { serverHello, session: serverSession } = respondToE2eeHandshake({
      clientHello: clientHandshake.clientHello,
      identityPrivateKey32: serverIdentity.privateKey,
      identityPublicKey32: serverIdentity.publicKey,
      environmentId,
    });
    const clientSession = completeE2eeHandshake({
      handshake: clientHandshake,
      serverHello,
      expectedFingerprint: serverIdentity.fingerprint,
      environmentId,
    });

    const validEnv = clientSession.encryptText("authentic message");

    // Tamper ciphertext byte
    const tamperedCiphertext = validEnv.slice();
    tamperedCiphertext[12] = tamperedCiphertext[12]! ^ 0x01;
    try {
      serverSession.decrypt(tamperedCiphertext);
      expect.unreachable("Expected tampered ciphertext to fail");
    } catch (error) {
      expect((error as E2eeVerificationError).code).toBe("decryption_failed");
    }

    // Tamper flags byte in AAD header
    const tamperedFlags = validEnv.slice();
    tamperedFlags[1] = tamperedFlags[1]! ^ 0x04;
    try {
      serverSession.decrypt(tamperedFlags);
      expect.unreachable("Expected tampered flags AAD to fail");
    } catch (error) {
      expect((error as E2eeVerificationError).code).toBe("decryption_failed");
    }

    // Tamper counter byte to a huge future counter (must fail auth and NOT advance replay window)
    const tamperedCounter = validEnv.slice();
    tamperedCounter[5] = 0x7f;
    try {
      serverSession.decrypt(tamperedCounter);
      expect.unreachable("Expected tampered counter AAD to fail");
    } catch (error) {
      expect((error as E2eeVerificationError).code).toBe("decryption_failed");
    }

    // Original legitimate envelope still decrypts cleanly because forged packet did not poison window!
    expect(serverSession.decryptText(validEnv)).toBe("authentic message");
  });

  it("enforces 64-message sliding anti-replay window (duplicates, out-of-order, and too-old)", () => {
    const serverIdentity = generateEd25519Identity();
    const clientHandshake = createE2eeClientHandshake();
    const { serverHello, session: serverSession } = respondToE2eeHandshake({
      clientHello: clientHandshake.clientHello,
      identityPrivateKey32: serverIdentity.privateKey,
      identityPublicKey32: serverIdentity.publicKey,
      environmentId,
    });
    const clientSession = completeE2eeHandshake({
      handshake: clientHandshake,
      serverHello,
      expectedFingerprint: serverIdentity.fingerprint,
      environmentId,
    });

    // Generate 70 consecutive envelopes (counters 1..70)
    const envelopes: Array<Uint8Array> = [];
    for (let i = 1; i <= 70; i += 1) {
      envelopes.push(clientSession.encryptText(`msg-${i}`));
    }

    // Deliver counter 1, then reject immediate replay of counter 1
    expect(serverSession.decryptText(envelopes[0]!)).toBe("msg-1");
    try {
      serverSession.decrypt(envelopes[0]!);
      expect.unreachable("Expected duplicate counter 1 to be rejected");
    } catch (error) {
      expect(error).toBeInstanceOf(E2eeVerificationError);
      expect((error as E2eeVerificationError).code).toBe("replay_detected");
    }

    // Jump ahead to counter 66 (envelopes[65]); window now covers counters [3..66] (size 64)
    expect(serverSession.decryptText(envelopes[65]!)).toBe("msg-66");

    // Counter 2 is diff = 64 >= 64 -> too old, rejected!
    try {
      serverSession.decrypt(envelopes[1]!);
      expect.unreachable("Expected expired counter 2 to be rejected");
    } catch (error) {
      expect((error as E2eeVerificationError).code).toBe("replay_detected");
    }

    // Counter 3 is diff = 63 < 64 (boundary of 64-message window) -> accepted once, then rejected!
    expect(serverSession.decryptText(envelopes[2]!)).toBe("msg-3");
    try {
      serverSession.decrypt(envelopes[2]!);
      expect.unreachable("Expected replayed counter 3 to be rejected");
    } catch (error) {
      expect((error as E2eeVerificationError).code).toBe("replay_detected");
    }

    // Counter 34 (diff = 32, crosses lo/hi 32-bit mask boundary) -> accepted once, then rejected!
    expect(serverSession.decryptText(envelopes[33]!)).toBe("msg-34");
    try {
      serverSession.decrypt(envelopes[33]!);
      expect.unreachable("Expected replayed counter 34 to be rejected");
    } catch (error) {
      expect((error as E2eeVerificationError).code).toBe("replay_detected");
    }

    // Counter 65 (diff = 1, in lo mask) -> accepted once, then rejected!
    expect(serverSession.decryptText(envelopes[64]!)).toBe("msg-65");
    try {
      serverSession.decrypt(envelopes[64]!);
      expect.unreachable("Expected replayed counter 65 to be rejected");
    } catch (error) {
      expect((error as E2eeVerificationError).code).toBe("replay_detected");
    }
  });
});
