// oxlint-disable-next-line effecttsgo/node-builtin-import -- Cross-verifies pure TS ChaCha20-Poly1305 against Node OpenSSL AEAD.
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
  createE2eeIdentityBundle,
  decodeBase64Url,
  deriveHttpX25519KeyPair,
  E2eeVerificationError,
  encodeBase64Url,
  extractE2eeFingerprintFromUrl,
  generateEd25519Identity,
  respondToE2eeHandshake,
  sealE2eeHttpRequest,
  sealE2eeHttpResponse,
  unsealE2eeHttpRequest,
  unsealE2eeHttpResponse,
  verifyE2eeIdentityBundle,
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

  it("supports TOFU handshake when expectedFingerprint is omitted and exposes verified peerFingerprint", () => {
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
      environmentId,
    });
    expect(clientSession.peerFingerprint).toBe(serverIdentity.fingerprint);

    const encrypted = clientSession.encryptText("tofu-ok");
    expect(serverSession.decryptText(encrypted)).toBe("tofu-ok");
  });
});

describe("e2eeChannel — signed identity bundle & 0-RTT sealed HTTP", () => {
  const environmentId = "env-http-e2ee-test";

  it("derives deterministic HTTP X25519 keypairs and signs/verifies identity bundles", () => {
    const serverIdentity = generateEd25519Identity();
    const kp1 = deriveHttpX25519KeyPair(serverIdentity.privateKey);
    const kp2 = deriveHttpX25519KeyPair(serverIdentity.privateKey);
    expect(kp1.privateKey.byteLength).toBe(32);
    expect(kp1.publicKey.byteLength).toBe(32);
    expect(kp1.privateKey).toEqual(kp2.privateKey);
    expect(kp1.publicKey).toEqual(kp2.publicKey);

    const bundle = createE2eeIdentityBundle({
      identityPrivateKey32: serverIdentity.privateKey,
      identityPublicKey32: serverIdentity.publicKey,
      environmentId,
    });
    expect(bundle.v).toBe(1);
    expect(bundle.fingerprint).toBe(serverIdentity.fingerprint);
    expect(decodeBase64Url(bundle.httpX25519Pub)).toEqual(kp1.publicKey);

    const verifiedPinned = verifyE2eeIdentityBundle({
      bundle,
      environmentId,
      expectedFingerprint: serverIdentity.fingerprint,
    });
    expect(verifiedPinned.fingerprint).toBe(serverIdentity.fingerprint);
    expect(verifiedPinned.identityPub).toEqual(serverIdentity.publicKey);
    expect(verifiedPinned.httpX25519Pub).toEqual(kp1.publicKey);

    const verifiedTofu = verifyE2eeIdentityBundle({
      bundle,
      environmentId,
    });
    expect(verifiedTofu.fingerprint).toBe(serverIdentity.fingerprint);
  });

  it("rejects tampered identity bundles, fingerprint mismatches, wrong environmentId, and all-zero X25519 keys", () => {
    const serverIdentity = generateEd25519Identity();
    const attackerIdentity = generateEd25519Identity();
    const bundle = createE2eeIdentityBundle({
      identityPrivateKey32: serverIdentity.privateKey,
      identityPublicKey32: serverIdentity.publicKey,
      environmentId,
    });

    // Wrong expectedFingerprint (MITM pin mismatch)
    try {
      verifyE2eeIdentityBundle({
        bundle,
        environmentId,
        expectedFingerprint: attackerIdentity.fingerprint,
      });
      expect.unreachable("Expected fingerprint_mismatch");
    } catch (error) {
      expect(error).toBeInstanceOf(E2eeVerificationError);
      expect((error as E2eeVerificationError).code).toBe("fingerprint_mismatch");
    }

    // Bundle fingerprint inconsistent with identityPub
    try {
      verifyE2eeIdentityBundle({
        bundle: { ...bundle, fingerprint: attackerIdentity.fingerprint },
        environmentId,
      });
      expect.unreachable("Expected fingerprint_mismatch");
    } catch (error) {
      expect(error).toBeInstanceOf(E2eeVerificationError);
      expect((error as E2eeVerificationError).code).toBe("fingerprint_mismatch");
    }

    // Tampered httpX25519Pub invalidates Ed25519 signature
    const attackerHttpKey = deriveHttpX25519KeyPair(attackerIdentity.privateKey);
    try {
      verifyE2eeIdentityBundle({
        bundle: { ...bundle, httpX25519Pub: encodeBase64Url(attackerHttpKey.publicKey) },
        environmentId,
        expectedFingerprint: serverIdentity.fingerprint,
      });
      expect.unreachable("Expected invalid_signature");
    } catch (error) {
      expect(error).toBeInstanceOf(E2eeVerificationError);
      expect((error as E2eeVerificationError).code).toBe("invalid_signature");
    }

    // Wrong environmentId invalidates signature
    try {
      verifyE2eeIdentityBundle({
        bundle,
        environmentId: "env-other",
        expectedFingerprint: serverIdentity.fingerprint,
      });
      expect.unreachable("Expected invalid_signature");
    } catch (error) {
      expect(error).toBeInstanceOf(E2eeVerificationError);
      expect((error as E2eeVerificationError).code).toBe("invalid_signature");
    }

    // All-zero httpX25519Pub rejected
    try {
      verifyE2eeIdentityBundle({
        bundle: { ...bundle, httpX25519Pub: encodeBase64Url(new Uint8Array(32)) },
        environmentId,
      });
      expect.unreachable("Expected invalid_handshake");
    } catch (error) {
      expect(error).toBeInstanceOf(E2eeVerificationError);
      expect((error as E2eeVerificationError).code).toBe("invalid_handshake");
    }
  });

  it("round-trips 0-RTT sealed HTTP requests and responses with header AAD binding", () => {
    const serverIdentity = generateEd25519Identity();
    const serverHttpKeys = deriveHttpX25519KeyPair(serverIdentity.privateKey);
    const bundle = createE2eeIdentityBundle({
      identityPrivateKey32: serverIdentity.privateKey,
      identityPublicKey32: serverIdentity.publicKey,
      environmentId,
    });
    const verified = verifyE2eeIdentityBundle({
      bundle,
      environmentId,
      expectedFingerprint: serverIdentity.fingerprint,
    });

    const requestPayload = {
      method: "POST",
      path: "/oauth/token?grant_type=refresh_token",
      headers: [
        ["authorization", "Bearer top-secret-token"],
        ["content-type", "application/json"],
      ] as const,
      bodyBase64: encodeBase64Url(utf8ToBytes(JSON.stringify({ secret: "hello 🔐" }))),
    };

    const sealedReq = sealE2eeHttpRequest({
      serverHttpX25519Pub32: verified.httpX25519Pub,
      environmentId,
      request: requestPayload,
    });
    expect(sealedReq.envelope[0]).toBe(1);
    expect(sealedReq.envelope[1]).toBe(1);
    expect(sealedReq.requestNonce.byteLength).toBe(16);

    const unsealedReq = unsealE2eeHttpRequest({
      envelope: sealedReq.envelope,
      serverHttpX25519Priv32: serverHttpKeys.privateKey,
      serverHttpX25519Pub32: serverHttpKeys.publicKey,
      environmentId,
    });
    expect(unsealedReq.request).toEqual(requestPayload);
    expect(unsealedReq.requestNonce).toEqual(sealedReq.requestNonce);
    expect(unsealedReq.requestNonceId).toBe(encodeBase64Url(sealedReq.requestNonce));

    const responsePayload = {
      status: 200,
      headers: [["content-type", "application/json"]] as const,
      bodyBase64: encodeBase64Url(utf8ToBytes('{"access_token":"opaque-secret"}')),
    };

    const sealedRes = sealE2eeHttpResponse({
      resKey: unsealedReq.resKey,
      resNonce: unsealedReq.resNonce,
      requestNonce: unsealedReq.requestNonce,
      response: responsePayload,
    });
    expect(sealedRes[0]).toBe(1);
    expect(sealedRes[1]).toBe(2);

    const unsealedRes = unsealE2eeHttpResponse({
      envelope: sealedRes,
      resKey: sealedReq.resKey,
      resNonce: sealedReq.resNonce,
      expectedRequestNonce: sealedReq.requestNonce,
    });
    expect(unsealedRes).toEqual(responsePayload);
  });

  it("rejects all-zero shared secrets, truncated envelopes, wrong kind, wrong nonce, wrong environmentId, and tampered ciphertexts", () => {
    const serverIdentity = generateEd25519Identity();
    const serverHttpKeys = deriveHttpX25519KeyPair(serverIdentity.privateKey);

    // 1. All-zero server public key produces all-zero X25519 shared secret -> rejected!
    try {
      sealE2eeHttpRequest({
        serverHttpX25519Pub32: new Uint8Array(32),
        environmentId,
        request: { method: "GET", path: "/api/status", headers: [] },
      });
      expect.unreachable("Expected all-zero shared secret rejection on seal");
    } catch (error) {
      expect(error).toBeInstanceOf(E2eeVerificationError);
      expect((error as E2eeVerificationError).code).toBe("invalid_handshake");
    }

    const sealedReq = sealE2eeHttpRequest({
      serverHttpX25519Pub32: serverHttpKeys.publicKey,
      environmentId,
      request: { method: "GET", path: "/api/status", headers: [] },
    });

    // 2. All-zero client ephemeral pubkey in request envelope -> rejected!
    const zeroClientPubEnv = sealedReq.envelope.slice();
    zeroClientPubEnv.fill(0, 2, 34);
    try {
      unsealE2eeHttpRequest({
        envelope: zeroClientPubEnv,
        serverHttpX25519Priv32: serverHttpKeys.privateKey,
        environmentId,
      });
      expect.unreachable("Expected all-zero shared secret rejection on unseal");
    } catch (error) {
      expect(error).toBeInstanceOf(E2eeVerificationError);
      expect((error as E2eeVerificationError).code).toBe("invalid_handshake");
    }

    // 3. Truncated request envelope
    try {
      unsealE2eeHttpRequest({
        envelope: sealedReq.envelope.subarray(0, 65),
        serverHttpX25519Priv32: serverHttpKeys.privateKey,
        environmentId,
      });
      expect.unreachable("Expected truncated request rejection");
    } catch (error) {
      expect((error as E2eeVerificationError).code).toBe("invalid_envelope");
    }

    // 4. Wrong kind on request envelope
    const wrongReqKind = sealedReq.envelope.slice();
    wrongReqKind[1] = 2;
    try {
      unsealE2eeHttpRequest({
        envelope: wrongReqKind,
        serverHttpX25519Priv32: serverHttpKeys.privateKey,
        environmentId,
      });
      expect.unreachable("Expected wrong kind rejection");
    } catch (error) {
      expect((error as E2eeVerificationError).code).toBe("invalid_envelope");
    }

    // 5. Tampered ciphertext & tampered requestNonce in request header AAD
    const tamperedReqCipher = sealedReq.envelope.slice();
    tamperedReqCipher[tamperedReqCipher.byteLength - 1] =
      tamperedReqCipher[tamperedReqCipher.byteLength - 1]! ^ 0x01;
    try {
      unsealE2eeHttpRequest({
        envelope: tamperedReqCipher,
        serverHttpX25519Priv32: serverHttpKeys.privateKey,
        environmentId,
      });
      expect.unreachable("Expected tampered ciphertext rejection");
    } catch (error) {
      expect((error as E2eeVerificationError).code).toBe("decryption_failed");
    }

    const tamperedReqNonce = sealedReq.envelope.slice();
    tamperedReqNonce[35] = tamperedReqNonce[35]! ^ 0x40;
    try {
      unsealE2eeHttpRequest({
        envelope: tamperedReqNonce,
        serverHttpX25519Priv32: serverHttpKeys.privateKey,
        environmentId,
      });
      expect.unreachable("Expected tampered requestNonce rejection");
    } catch (error) {
      expect((error as E2eeVerificationError).code).toBe("decryption_failed");
    }

    // 6. Wrong environmentId on request unseal
    try {
      unsealE2eeHttpRequest({
        envelope: sealedReq.envelope,
        serverHttpX25519Priv32: serverHttpKeys.privateKey,
        environmentId: "env-wrong",
      });
      expect.unreachable("Expected wrong environmentId rejection");
    } catch (error) {
      expect((error as E2eeVerificationError).code).toBe("decryption_failed");
    }

    // Unseal valid request and test response failure cases
    const unsealedReq = unsealE2eeHttpRequest({
      envelope: sealedReq.envelope,
      serverHttpX25519Priv32: serverHttpKeys.privateKey,
      environmentId,
    });
    const sealedRes = sealE2eeHttpResponse({
      resKey: unsealedReq.resKey,
      resNonce: unsealedReq.resNonce,
      requestNonce: unsealedReq.requestNonce,
      response: { status: 204, headers: [] },
    });

    // 7. Truncated response envelope
    try {
      unsealE2eeHttpResponse({
        envelope: sealedRes.subarray(0, 33),
        resKey: sealedReq.resKey,
        resNonce: sealedReq.resNonce,
        expectedRequestNonce: sealedReq.requestNonce,
      });
      expect.unreachable("Expected truncated response rejection");
    } catch (error) {
      expect((error as E2eeVerificationError).code).toBe("invalid_envelope");
    }

    // 8. Wrong kind on response envelope
    const wrongResKind = sealedRes.slice();
    wrongResKind[1] = 1;
    try {
      unsealE2eeHttpResponse({
        envelope: wrongResKind,
        resKey: sealedReq.resKey,
        resNonce: sealedReq.resNonce,
        expectedRequestNonce: sealedReq.requestNonce,
      });
      expect.unreachable("Expected wrong response kind rejection");
    } catch (error) {
      expect((error as E2eeVerificationError).code).toBe("invalid_envelope");
    }

    // 9. Wrong expectedRequestNonce (response swap attack)
    const otherNonce = sealedReq.requestNonce.slice();
    otherNonce[0] = otherNonce[0]! ^ 0xff;
    try {
      unsealE2eeHttpResponse({
        envelope: sealedRes,
        resKey: sealedReq.resKey,
        resNonce: sealedReq.resNonce,
        expectedRequestNonce: otherNonce,
      });
      expect.unreachable("Expected requestNonce mismatch rejection");
    } catch (error) {
      expect((error as E2eeVerificationError).code).toBe("invalid_envelope");
    }

    // 10. Tampered response tag
    const tamperedRes = sealedRes.slice();
    tamperedRes[tamperedRes.byteLength - 1] = tamperedRes[tamperedRes.byteLength - 1]! ^ 0x80;
    try {
      unsealE2eeHttpResponse({
        envelope: tamperedRes,
        resKey: sealedReq.resKey,
        resNonce: sealedReq.resNonce,
        expectedRequestNonce: sealedReq.requestNonce,
      });
      expect.unreachable("Expected tampered response rejection");
    } catch (error) {
      expect((error as E2eeVerificationError).code).toBe("decryption_failed");
    }
  });

  it("round-trips binary v2 E2EE HTTP envelopes without base64 bloat and authenticates version header", () => {
    const serverId = generateEd25519Identity();
    const serverHttpKeys = deriveHttpX25519KeyPair(serverId.privateKey);
    const binaryPayload = new Uint8Array(4096);
    for (let i = 0; i < binaryPayload.length; i += 1) {
      binaryPayload[i] = (i * 31) & 0xff;
    }

    const v1Req = sealE2eeHttpRequest({
      serverHttpX25519Pub32: serverHttpKeys.publicKey,
      environmentId: "env-v2-bin",
      version: 1,
      request: {
        method: "POST",
        path: "/api/assets/upload",
        headers: [["content-type", "application/octet-stream"]],
        bodyBytes: binaryPayload,
      },
    });
    const v2Req = sealE2eeHttpRequest({
      serverHttpX25519Pub32: serverHttpKeys.publicKey,
      environmentId: "env-v2-bin",
      version: 2,
      request: {
        method: "POST",
        path: "/api/assets/upload",
        headers: [["content-type", "application/octet-stream"]],
        bodyBytes: binaryPayload,
      },
    });

    // Binary v2 eliminates ~33% base64 expansion on request bodies.
    expect(v2Req.envelope[0]).toBe(2);
    expect(v2Req.envelope.byteLength).toBeLessThan(v1Req.envelope.byteLength - 1200);

    const unsealedReq = unsealE2eeHttpRequest({
      envelope: v2Req.envelope,
      serverHttpX25519Priv32: serverHttpKeys.privateKey,
      serverHttpX25519Pub32: serverHttpKeys.publicKey,
      environmentId: "env-v2-bin",
    });
    expect(unsealedReq.envelopeVersion).toBe(2);
    expect(unsealedReq.request.bodyBytes).toEqual(binaryPayload);
    expect(unsealedReq.request.bodyBase64).toBeUndefined();

    const v2Res = sealE2eeHttpResponse({
      resKey: unsealedReq.resKey,
      resNonce: unsealedReq.resNonce,
      requestNonce: unsealedReq.requestNonce,
      version: 2,
      response: {
        status: 200,
        headers: [["content-type", "image/png"]],
        bodyBytes: binaryPayload,
      },
    });
    expect(v2Res[0]).toBe(2);
    const unsealedRes = unsealE2eeHttpResponse({
      envelope: v2Res,
      resKey: v2Req.resKey,
      resNonce: v2Req.resNonce,
      expectedRequestNonce: v2Req.requestNonce,
    });
    expect(unsealedRes.status).toBe(200);
    expect(unsealedRes.bodyBytes).toEqual(binaryPayload);

    // Flipping version byte 2 -> 1 must fail AEAD authentication (header is AAD).
    const downgraded = v2Req.envelope.slice();
    downgraded[0] = 1;
    expect(() =>
      unsealE2eeHttpRequest({
        envelope: downgraded,
        serverHttpX25519Priv32: serverHttpKeys.privateKey,
        serverHttpX25519Pub32: serverHttpKeys.publicKey,
        environmentId: "env-v2-bin",
      }),
    ).toThrow(E2eeVerificationError);
  });
});
