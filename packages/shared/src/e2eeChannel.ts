import { ed25519, x25519 } from "@noble/curves/ed25519";
import { hkdf } from "@noble/hashes/hkdf";
import { sha256 } from "@noble/hashes/sha2";
import { bytesToUtf8, concatBytes, randomBytes, utf8ToBytes } from "@noble/hashes/utils";

const E2EE_PROTOCOL_VERSION = 1 as const;
const E2EE_HTTP_BINARY_VERSION = 2 as const;
const E2EE_TRANSCRIPT_DOMAIN = "backchat-e2ee-v1";
const E2EE_HKDF_INFO = "backchat-e2ee-v1-keys";
const E2EE_HTTP_X25519_DERIVE_DOMAIN = "backchat-http-x25519-v1:";
const E2EE_IDENTITY_BUNDLE_DOMAIN = "backchat-e2ee-identity-v1";
const E2EE_HTTP_SALT_DOMAIN = "backchat-e2ee-http-v1";
const E2EE_HTTP_HKDF_INFO = "backchat-e2ee-http-v1-keys";
const E2EE_HTTP_KIND_REQUEST = 1;
const E2EE_HTTP_KIND_RESPONSE = 2;
const E2EE_HTTP_REQUEST_HEADER_BYTES = 50;
const E2EE_HTTP_RESPONSE_HEADER_BYTES = 18;
const E2EE_ENVELOPE_HEADER_BYTES = 10;
const E2EE_AEAD_TAG_BYTES = 16;
const E2EE_MIN_ENVELOPE_BYTES = E2EE_ENVELOPE_HEADER_BYTES + E2EE_AEAD_TAG_BYTES;
const E2EE_MIN_HTTP_REQUEST_ENVELOPE_BYTES = E2EE_HTTP_REQUEST_HEADER_BYTES + E2EE_AEAD_TAG_BYTES;
const E2EE_MIN_HTTP_RESPONSE_ENVELOPE_BYTES = E2EE_HTTP_RESPONSE_HEADER_BYTES + E2EE_AEAD_TAG_BYTES;
const E2EE_REPLAY_WINDOW_SIZE = 64;

const EMPTY_BYTES = new Uint8Array(0);
const TRANSCRIPT_DOMAIN_BYTES = utf8ToBytes(E2EE_TRANSCRIPT_DOMAIN);
const HKDF_INFO_BYTES = utf8ToBytes(E2EE_HKDF_INFO);
const HTTP_X25519_DERIVE_DOMAIN_BYTES = utf8ToBytes(E2EE_HTTP_X25519_DERIVE_DOMAIN);
const IDENTITY_BUNDLE_DOMAIN_BYTES = utf8ToBytes(E2EE_IDENTITY_BUNDLE_DOMAIN);
const HTTP_SALT_DOMAIN_BYTES = utf8ToBytes(E2EE_HTTP_SALT_DOMAIN);
const HTTP_HKDF_INFO_BYTES = utf8ToBytes(E2EE_HTTP_HKDF_INFO);

const CHACHA20_CONSTANTS: readonly [number, number, number, number] = [
  0x61707865, 0x3320646e, 0x79622d32, 0x6b206574,
];

const BASE64URL_ALPHABET = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
const BASE64URL_DECODE_TABLE = (() => {
  const table = new Int16Array(128);
  table.fill(-1);
  for (let i = 0; i < BASE64URL_ALPHABET.length; i += 1) {
    table[BASE64URL_ALPHABET.charCodeAt(i)] = i;
  }
  return table;
})();

const E2EE_FINGERPRINT_PATTERN = /^[A-Za-z0-9_-]+$/;

export type E2eeVerificationErrorCode =
  | "fingerprint_mismatch"
  | "invalid_signature"
  | "invalid_handshake"
  | "invalid_envelope"
  | "decryption_failed"
  | "replay_detected"
  | "counter_overflow";

// oxlint-disable-next-line effecttsgo/extends-native-error -- Cross-runtime error class for Node, Browser, Cloudflare Workers, and React Native Hermes.
export class E2eeVerificationError extends Error {
  readonly code: E2eeVerificationErrorCode;

  constructor(code: E2eeVerificationErrorCode, message?: string) {
    super(message ?? defaultErrorMessage(code));
    this.name = "E2eeVerificationError";
    this.code = code;
  }
}

function defaultErrorMessage(code: E2eeVerificationErrorCode): string {
  switch (code) {
    case "fingerprint_mismatch":
      return "Peer Ed25519 identity fingerprint does not match expected pairing fingerprint.";
    case "invalid_signature":
      return "Peer Ed25519 handshake transcript signature verification failed.";
    case "invalid_handshake":
      return "Malformed E2EE handshake message.";
    case "invalid_envelope":
      return "Malformed E2EE encrypted envelope.";
    case "decryption_failed":
      return "E2EE envelope authentication or decryption failed.";
    case "replay_detected":
      return "E2EE envelope counter rejected by anti-replay window.";
    case "counter_overflow":
      return "E2EE envelope counter exceeded safe range.";
  }
}

export function encodeBase64Url(bytes: Uint8Array): string {
  const len = bytes.byteLength;
  if (len === 0) {
    return "";
  }
  const chunks: Array<string> = [];
  let i = 0;
  for (; i + 2 < len; i += 3) {
    const n = ((bytes[i]! << 16) | (bytes[i + 1]! << 8) | bytes[i + 2]!) >>> 0;
    chunks.push(
      BASE64URL_ALPHABET[(n >>> 18) & 0x3f]! +
        BASE64URL_ALPHABET[(n >>> 12) & 0x3f]! +
        BASE64URL_ALPHABET[(n >>> 6) & 0x3f]! +
        BASE64URL_ALPHABET[n & 0x3f]!,
    );
  }
  const remaining = len - i;
  if (remaining === 1) {
    const n = bytes[i]!;
    chunks.push(BASE64URL_ALPHABET[(n >>> 2) & 0x3f]! + BASE64URL_ALPHABET[(n << 4) & 0x3f]!);
  } else if (remaining === 2) {
    const n = (bytes[i]! << 8) | bytes[i + 1]!;
    chunks.push(
      BASE64URL_ALPHABET[(n >>> 10) & 0x3f]! +
        BASE64URL_ALPHABET[(n >>> 4) & 0x3f]! +
        BASE64URL_ALPHABET[(n << 2) & 0x3f]!,
    );
  }
  return chunks.join("");
}

export function decodeBase64Url(input: string): Uint8Array {
  if (input.length === 0) {
    return new Uint8Array(0);
  }
  const mod = input.length % 4;
  if (mod === 1) {
    throw new RangeError("Invalid base64url string length.");
  }

  const fullGroups = Math.floor(input.length / 4);
  const outLen = fullGroups * 3 + (mod === 2 ? 1 : mod === 3 ? 2 : 0);
  const out = new Uint8Array(outLen);

  let inIdx = 0;
  let outIdx = 0;
  for (let g = 0; g < fullGroups; g += 1) {
    const a = decodeBase64UrlChar(input, inIdx);
    const b = decodeBase64UrlChar(input, inIdx + 1);
    const c = decodeBase64UrlChar(input, inIdx + 2);
    const d = decodeBase64UrlChar(input, inIdx + 3);
    inIdx += 4;
    const n = (a << 18) | (b << 12) | (c << 6) | d;
    out[outIdx++] = (n >>> 16) & 0xff;
    out[outIdx++] = (n >>> 8) & 0xff;
    out[outIdx++] = n & 0xff;
  }

  if (mod === 2) {
    const a = decodeBase64UrlChar(input, inIdx);
    const b = decodeBase64UrlChar(input, inIdx + 1);
    if ((b & 0x0f) !== 0) {
      throw new RangeError("Non-canonical trailing bits in base64url string.");
    }
    out[outIdx] = ((a << 2) | (b >>> 4)) & 0xff;
  } else if (mod === 3) {
    const a = decodeBase64UrlChar(input, inIdx);
    const b = decodeBase64UrlChar(input, inIdx + 1);
    const c = decodeBase64UrlChar(input, inIdx + 2);
    if ((c & 0x03) !== 0) {
      throw new RangeError("Non-canonical trailing bits in base64url string.");
    }
    const n = (a << 10) | (b << 4) | (c >>> 2);
    out[outIdx++] = (n >>> 8) & 0xff;
    out[outIdx] = n & 0xff;
  }

  return out;
}

function decodeBase64UrlChar(str: string, index: number): number {
  const code = str.charCodeAt(index);
  if (code >= 128) {
    throw new RangeError("Invalid base64url character.");
  }
  const value = BASE64URL_DECODE_TABLE[code]!;
  if (value < 0) {
    throw new RangeError("Invalid base64url character.");
  }
  return value;
}

export function constantTimeEqual(a: Uint8Array, b: Uint8Array): boolean {
  let diff = a.byteLength ^ b.byteLength;
  const len = Math.min(a.byteLength, b.byteLength);
  for (let i = 0; i < len; i += 1) {
    diff |= a[i]! ^ b[i]!;
  }
  return diff === 0;
}

function isAllZero(bytes: Uint8Array): boolean {
  let acc = 0;
  for (let i = 0; i < bytes.byteLength; i += 1) {
    acc |= bytes[i]!;
  }
  return acc === 0;
}

function readU32LE(bytes: Uint8Array, offset: number): number {
  return (
    (bytes[offset]! |
      (bytes[offset + 1]! << 8) |
      (bytes[offset + 2]! << 16) |
      (bytes[offset + 3]! << 24)) >>>
    0
  );
}

function writeU32LE(out: Uint8Array, offset: number, value: number): void {
  out[offset] = value & 0xff;
  out[offset + 1] = (value >>> 8) & 0xff;
  out[offset + 2] = (value >>> 16) & 0xff;
  out[offset + 3] = (value >>> 24) & 0xff;
}

function chacha20Block(
  key32: Uint8Array,
  counter: number,
  nonce12: Uint8Array,
  out64: Uint8Array,
): void {
  const s0 = CHACHA20_CONSTANTS[0];
  const s1 = CHACHA20_CONSTANTS[1];
  const s2 = CHACHA20_CONSTANTS[2];
  const s3 = CHACHA20_CONSTANTS[3];
  const s4 = readU32LE(key32, 0);
  const s5 = readU32LE(key32, 4);
  const s6 = readU32LE(key32, 8);
  const s7 = readU32LE(key32, 12);
  const s8 = readU32LE(key32, 16);
  const s9 = readU32LE(key32, 20);
  const s10 = readU32LE(key32, 24);
  const s11 = readU32LE(key32, 28);
  const s12 = counter >>> 0;
  const s13 = readU32LE(nonce12, 0);
  const s14 = readU32LE(nonce12, 4);
  const s15 = readU32LE(nonce12, 8);

  let x0 = s0;
  let x1 = s1;
  let x2 = s2;
  let x3 = s3;
  let x4 = s4;
  let x5 = s5;
  let x6 = s6;
  let x7 = s7;
  let x8 = s8;
  let x9 = s9;
  let x10 = s10;
  let x11 = s11;
  let x12 = s12;
  let x13 = s13;
  let x14 = s14;
  let x15 = s15;

  for (let round = 0; round < 10; round += 1) {
    // Column rounds
    x0 = (x0 + x4) | 0;
    x12 ^= x0;
    x12 = (x12 << 16) | (x12 >>> 16);
    x8 = (x8 + x12) | 0;
    x4 ^= x8;
    x4 = (x4 << 12) | (x4 >>> 20);
    x0 = (x0 + x4) | 0;
    x12 ^= x0;
    x12 = (x12 << 8) | (x12 >>> 24);
    x8 = (x8 + x12) | 0;
    x4 ^= x8;
    x4 = (x4 << 7) | (x4 >>> 25);

    x1 = (x1 + x5) | 0;
    x13 ^= x1;
    x13 = (x13 << 16) | (x13 >>> 16);
    x9 = (x9 + x13) | 0;
    x5 ^= x9;
    x5 = (x5 << 12) | (x5 >>> 20);
    x1 = (x1 + x5) | 0;
    x13 ^= x1;
    x13 = (x13 << 8) | (x13 >>> 24);
    x9 = (x9 + x13) | 0;
    x5 ^= x9;
    x5 = (x5 << 7) | (x5 >>> 25);

    x2 = (x2 + x6) | 0;
    x14 ^= x2;
    x14 = (x14 << 16) | (x14 >>> 16);
    x10 = (x10 + x14) | 0;
    x6 ^= x10;
    x6 = (x6 << 12) | (x6 >>> 20);
    x2 = (x2 + x6) | 0;
    x14 ^= x2;
    x14 = (x14 << 8) | (x14 >>> 24);
    x10 = (x10 + x14) | 0;
    x6 ^= x10;
    x6 = (x6 << 7) | (x6 >>> 25);

    x3 = (x3 + x7) | 0;
    x15 ^= x3;
    x15 = (x15 << 16) | (x15 >>> 16);
    x11 = (x11 + x15) | 0;
    x7 ^= x11;
    x7 = (x7 << 12) | (x7 >>> 20);
    x3 = (x3 + x7) | 0;
    x15 ^= x3;
    x15 = (x15 << 8) | (x15 >>> 24);
    x11 = (x11 + x15) | 0;
    x7 ^= x11;
    x7 = (x7 << 7) | (x7 >>> 25);

    // Diagonal rounds
    x0 = (x0 + x5) | 0;
    x15 ^= x0;
    x15 = (x15 << 16) | (x15 >>> 16);
    x10 = (x10 + x15) | 0;
    x5 ^= x10;
    x5 = (x5 << 12) | (x5 >>> 20);
    x0 = (x0 + x5) | 0;
    x15 ^= x0;
    x15 = (x15 << 8) | (x15 >>> 24);
    x10 = (x10 + x15) | 0;
    x5 ^= x10;
    x5 = (x5 << 7) | (x5 >>> 25);

    x1 = (x1 + x6) | 0;
    x12 ^= x1;
    x12 = (x12 << 16) | (x12 >>> 16);
    x11 = (x11 + x12) | 0;
    x6 ^= x11;
    x6 = (x6 << 12) | (x6 >>> 20);
    x1 = (x1 + x6) | 0;
    x12 ^= x1;
    x12 = (x12 << 8) | (x12 >>> 24);
    x11 = (x11 + x12) | 0;
    x6 ^= x11;
    x6 = (x6 << 7) | (x6 >>> 25);

    x2 = (x2 + x7) | 0;
    x13 ^= x2;
    x13 = (x13 << 16) | (x13 >>> 16);
    x8 = (x8 + x13) | 0;
    x7 ^= x8;
    x7 = (x7 << 12) | (x7 >>> 20);
    x2 = (x2 + x7) | 0;
    x13 ^= x2;
    x13 = (x13 << 8) | (x13 >>> 24);
    x8 = (x8 + x13) | 0;
    x7 ^= x8;
    x7 = (x7 << 7) | (x7 >>> 25);

    x3 = (x3 + x4) | 0;
    x14 ^= x3;
    x14 = (x14 << 16) | (x14 >>> 16);
    x9 = (x9 + x14) | 0;
    x4 ^= x9;
    x4 = (x4 << 12) | (x4 >>> 20);
    x3 = (x3 + x4) | 0;
    x14 ^= x3;
    x14 = (x14 << 8) | (x14 >>> 24);
    x9 = (x9 + x14) | 0;
    x4 ^= x9;
    x4 = (x4 << 7) | (x4 >>> 25);
  }

  writeU32LE(out64, 0, (x0 + s0) >>> 0);
  writeU32LE(out64, 4, (x1 + s1) >>> 0);
  writeU32LE(out64, 8, (x2 + s2) >>> 0);
  writeU32LE(out64, 12, (x3 + s3) >>> 0);
  writeU32LE(out64, 16, (x4 + s4) >>> 0);
  writeU32LE(out64, 20, (x5 + s5) >>> 0);
  writeU32LE(out64, 24, (x6 + s6) >>> 0);
  writeU32LE(out64, 28, (x7 + s7) >>> 0);
  writeU32LE(out64, 32, (x8 + s8) >>> 0);
  writeU32LE(out64, 36, (x9 + s9) >>> 0);
  writeU32LE(out64, 40, (x10 + s10) >>> 0);
  writeU32LE(out64, 44, (x11 + s11) >>> 0);
  writeU32LE(out64, 48, (x12 + s12) >>> 0);
  writeU32LE(out64, 52, (x13 + s13) >>> 0);
  writeU32LE(out64, 56, (x14 + s14) >>> 0);
  writeU32LE(out64, 60, (x15 + s15) >>> 0);
}

function chacha20XorInto(
  key32: Uint8Array,
  initialCounter: number,
  nonce12: Uint8Array,
  input: Uint8Array,
  output: Uint8Array,
): void {
  const block = new Uint8Array(64);
  let counter = initialCounter;
  let offset = 0;
  const totalLen = input.byteLength;

  while (offset < totalLen) {
    if (counter > 0xffffffff) {
      throw new RangeError("ChaCha20 block counter overflow.");
    }
    chacha20Block(key32, counter, nonce12, block);
    const remaining = totalLen - offset;
    const take = remaining < 64 ? remaining : 64;
    for (let i = 0; i < take; i += 1) {
      output[offset + i] = input[offset + i]! ^ block[i]!;
    }
    offset += take;
    counter += 1;
  }

  block.fill(0);
}

/**
 * Constant-time Poly1305 using 10 limbs of 13 bits (10 * 13 = 130 bits exact).
 * Every intermediate sum stays below 2^34, well within JS float64 exact integer range (2^53).
 */
class Poly1305State {
  private readonly r0: number;
  private readonly r1: number;
  private readonly r2: number;
  private readonly r3: number;
  private readonly r4: number;
  private readonly r5: number;
  private readonly r6: number;
  private readonly r7: number;
  private readonly r8: number;
  private readonly r9: number;

  private readonly s1: number;
  private readonly s2: number;
  private readonly s3: number;
  private readonly s4: number;
  private readonly s5: number;
  private readonly s6: number;
  private readonly s7: number;
  private readonly s8: number;
  private readonly s9: number;

  private readonly pad: Uint8Array;
  private readonly blockBuf = new Uint8Array(17);

  private h0 = 0;
  private h1 = 0;
  private h2 = 0;
  private h3 = 0;
  private h4 = 0;
  private h5 = 0;
  private h6 = 0;
  private h7 = 0;
  private h8 = 0;
  private h9 = 0;

  constructor(otk32: Uint8Array) {
    const rc = new Uint8Array(16);
    rc.set(otk32.subarray(0, 16));
    rc[3] = rc[3]! & 15;
    rc[7] = rc[7]! & 15;
    rc[11] = rc[11]! & 15;
    rc[15] = rc[15]! & 15;
    rc[4] = rc[4]! & 252;
    rc[8] = rc[8]! & 252;
    rc[12] = rc[12]! & 252;

    this.r0 = (rc[0]! | (rc[1]! << 8)) & 0x1fff;
    this.r1 = ((rc[1]! >>> 5) | (rc[2]! << 3) | (rc[3]! << 11)) & 0x1fff;
    this.r2 = ((rc[3]! >>> 2) | (rc[4]! << 6)) & 0x1fff;
    this.r3 = ((rc[4]! >>> 7) | (rc[5]! << 1) | (rc[6]! << 9)) & 0x1fff;
    this.r4 = ((rc[6]! >>> 4) | (rc[7]! << 4) | (rc[8]! << 12)) & 0x1fff;
    this.r5 = ((rc[8]! >>> 1) | (rc[9]! << 7)) & 0x1fff;
    this.r6 = ((rc[9]! >>> 6) | (rc[10]! << 2) | (rc[11]! << 10)) & 0x1fff;
    this.r7 = ((rc[11]! >>> 3) | (rc[12]! << 5)) & 0x1fff;
    this.r8 = (rc[13]! | (rc[14]! << 8)) & 0x1fff;
    this.r9 = ((rc[14]! >>> 5) | (rc[15]! << 3)) & 0x1fff;

    this.s1 = this.r1 * 5;
    this.s2 = this.r2 * 5;
    this.s3 = this.r3 * 5;
    this.s4 = this.r4 * 5;
    this.s5 = this.r5 * 5;
    this.s6 = this.r6 * 5;
    this.s7 = this.r7 * 5;
    this.s8 = this.r8 * 5;
    this.s9 = this.r9 * 5;

    this.pad = otk32.slice(16, 32);
    rc.fill(0);
  }

  private processBlock(buf: Uint8Array, blockLen: number): void {
    const b = this.blockBuf;
    b.fill(0);
    for (let i = 0; i < blockLen; i += 1) {
      b[i] = buf[i]!;
    }
    b[blockLen] = 1;

    const h0 = this.h0 + ((b[0]! | (b[1]! << 8)) & 0x1fff);
    const h1 = this.h1 + (((b[1]! >>> 5) | (b[2]! << 3) | (b[3]! << 11)) & 0x1fff);
    const h2 = this.h2 + (((b[3]! >>> 2) | (b[4]! << 6)) & 0x1fff);
    const h3 = this.h3 + (((b[4]! >>> 7) | (b[5]! << 1) | (b[6]! << 9)) & 0x1fff);
    const h4 = this.h4 + (((b[6]! >>> 4) | (b[7]! << 4) | (b[8]! << 12)) & 0x1fff);
    const h5 = this.h5 + (((b[8]! >>> 1) | (b[9]! << 7)) & 0x1fff);
    const h6 = this.h6 + (((b[9]! >>> 6) | (b[10]! << 2) | (b[11]! << 10)) & 0x1fff);
    const h7 = this.h7 + (((b[11]! >>> 3) | (b[12]! << 5)) & 0x1fff);
    const h8 = this.h8 + ((b[13]! | (b[14]! << 8)) & 0x1fff);
    const h9 = this.h9 + (((b[14]! >>> 5) | (b[15]! << 3) | (b[16]! << 11)) & 0x1fff);

    const { r0, r1, r2, r3, r4, r5, r6, r7, r8, r9, s1, s2, s3, s4, s5, s6, s7, s8, s9 } = this;

    const d0 =
      h0 * r0 +
      h1 * s9 +
      h2 * s8 +
      h3 * s7 +
      h4 * s6 +
      h5 * s5 +
      h6 * s4 +
      h7 * s3 +
      h8 * s2 +
      h9 * s1;
    let d1 =
      h0 * r1 +
      h1 * r0 +
      h2 * s9 +
      h3 * s8 +
      h4 * s7 +
      h5 * s6 +
      h6 * s5 +
      h7 * s4 +
      h8 * s3 +
      h9 * s2;
    let d2 =
      h0 * r2 +
      h1 * r1 +
      h2 * r0 +
      h3 * s9 +
      h4 * s8 +
      h5 * s7 +
      h6 * s6 +
      h7 * s5 +
      h8 * s4 +
      h9 * s3;
    let d3 =
      h0 * r3 +
      h1 * r2 +
      h2 * r1 +
      h3 * r0 +
      h4 * s9 +
      h5 * s8 +
      h6 * s7 +
      h7 * s6 +
      h8 * s5 +
      h9 * s4;
    let d4 =
      h0 * r4 +
      h1 * r3 +
      h2 * r2 +
      h3 * r1 +
      h4 * r0 +
      h5 * s9 +
      h6 * s8 +
      h7 * s7 +
      h8 * s6 +
      h9 * s5;
    let d5 =
      h0 * r5 +
      h1 * r4 +
      h2 * r3 +
      h3 * r2 +
      h4 * r1 +
      h5 * r0 +
      h6 * s9 +
      h7 * s8 +
      h8 * s7 +
      h9 * s6;
    let d6 =
      h0 * r6 +
      h1 * r5 +
      h2 * r4 +
      h3 * r3 +
      h4 * r2 +
      h5 * r1 +
      h6 * r0 +
      h7 * s9 +
      h8 * s8 +
      h9 * s7;
    let d7 =
      h0 * r7 +
      h1 * r6 +
      h2 * r5 +
      h3 * r4 +
      h4 * r3 +
      h5 * r2 +
      h6 * r1 +
      h7 * r0 +
      h8 * s9 +
      h9 * s8;
    let d8 =
      h0 * r8 +
      h1 * r7 +
      h2 * r6 +
      h3 * r5 +
      h4 * r4 +
      h5 * r3 +
      h6 * r2 +
      h7 * r1 +
      h8 * r0 +
      h9 * s9;
    let d9 =
      h0 * r9 +
      h1 * r8 +
      h2 * r7 +
      h3 * r6 +
      h4 * r5 +
      h5 * r4 +
      h6 * r3 +
      h7 * r2 +
      h8 * r1 +
      h9 * r0;

    let c = Math.floor(d0 / 8192);
    let nh0 = d0 - c * 8192;
    d1 += c;
    c = Math.floor(d1 / 8192);
    let nh1 = d1 - c * 8192;
    d2 += c;
    c = Math.floor(d2 / 8192);
    const nh2 = d2 - c * 8192;
    d3 += c;
    c = Math.floor(d3 / 8192);
    const nh3 = d3 - c * 8192;
    d4 += c;
    c = Math.floor(d4 / 8192);
    const nh4 = d4 - c * 8192;
    d5 += c;
    c = Math.floor(d5 / 8192);
    const nh5 = d5 - c * 8192;
    d6 += c;
    c = Math.floor(d6 / 8192);
    const nh6 = d6 - c * 8192;
    d7 += c;
    c = Math.floor(d7 / 8192);
    const nh7 = d7 - c * 8192;
    d8 += c;
    c = Math.floor(d8 / 8192);
    const nh8 = d8 - c * 8192;
    d9 += c;
    c = Math.floor(d9 / 8192);
    const nh9 = d9 - c * 8192;

    nh0 += c * 5;
    c = Math.floor(nh0 / 8192);
    nh0 -= c * 8192;
    nh1 += c;

    this.h0 = nh0;
    this.h1 = nh1;
    this.h2 = nh2;
    this.h3 = nh3;
    this.h4 = nh4;
    this.h5 = nh5;
    this.h6 = nh6;
    this.h7 = nh7;
    this.h8 = nh8;
    this.h9 = nh9;
  }

  /** Feeds data followed by zero padding up to a 16-byte boundary (RFC 8439 Section 2.8). */
  updatePadded16(data: Uint8Array): void {
    const len = data.byteLength;
    let offset = 0;
    while (offset + 16 <= len) {
      this.processBlock(data.subarray(offset, offset + 16), 16);
      offset += 16;
    }
    const rem = len - offset;
    if (rem > 0) {
      const padded = new Uint8Array(16);
      padded.set(data.subarray(offset));
      this.processBlock(padded, 16);
    }
  }

  updateBlock16(block16: Uint8Array): void {
    this.processBlock(block16, 16);
  }

  finish(): Uint8Array {
    // Full carry propagation so every limb is in [0, 8191] and h < 2^130.
    let { h0, h1, h2, h3, h4, h5, h6, h7, h8, h9 } = this;
    for (let pass = 0; pass < 2; pass += 1) {
      let c = h0 >>> 13;
      h0 &= 0x1fff;
      h1 += c;
      c = h1 >>> 13;
      h1 &= 0x1fff;
      h2 += c;
      c = h2 >>> 13;
      h2 &= 0x1fff;
      h3 += c;
      c = h3 >>> 13;
      h3 &= 0x1fff;
      h4 += c;
      c = h4 >>> 13;
      h4 &= 0x1fff;
      h5 += c;
      c = h5 >>> 13;
      h5 &= 0x1fff;
      h6 += c;
      c = h6 >>> 13;
      h6 &= 0x1fff;
      h7 += c;
      c = h7 >>> 13;
      h7 &= 0x1fff;
      h8 += c;
      c = h8 >>> 13;
      h8 &= 0x1fff;
      h9 += c;
      c = h9 >>> 13;
      h9 &= 0x1fff;
      h0 += c * 5;
    }

    // Constant-time conditional subtraction of p = 2^130 - 5 (compute g = h + 5).
    let g0 = h0 + 5;
    let gc = g0 >>> 13;
    g0 &= 0x1fff;
    let g1 = h1 + gc;
    gc = g1 >>> 13;
    g1 &= 0x1fff;
    let g2 = h2 + gc;
    gc = g2 >>> 13;
    g2 &= 0x1fff;
    let g3 = h3 + gc;
    gc = g3 >>> 13;
    g3 &= 0x1fff;
    let g4 = h4 + gc;
    gc = g4 >>> 13;
    g4 &= 0x1fff;
    let g5 = h5 + gc;
    gc = g5 >>> 13;
    g5 &= 0x1fff;
    let g6 = h6 + gc;
    gc = g6 >>> 13;
    g6 &= 0x1fff;
    let g7 = h7 + gc;
    gc = g7 >>> 13;
    g7 &= 0x1fff;
    let g8 = h8 + gc;
    gc = g8 >>> 13;
    g8 &= 0x1fff;
    let g9 = h9 + gc;
    gc = g9 >>> 13;
    g9 &= 0x1fff;

    const mask = -gc;
    const nmask = ~mask;
    h0 = (h0 & nmask) | (g0 & mask);
    h1 = (h1 & nmask) | (g1 & mask);
    h2 = (h2 & nmask) | (g2 & mask);
    h3 = (h3 & nmask) | (g3 & mask);
    h4 = (h4 & nmask) | (g4 & mask);
    h5 = (h5 & nmask) | (g5 & mask);
    h6 = (h6 & nmask) | (g6 & mask);
    h7 = (h7 & nmask) | (g7 & mask);
    h8 = (h8 & nmask) | (g8 & mask);
    h9 = (h9 & nmask) | (g9 & mask);

    const tag = new Uint8Array(16);
    tag[0] = h0 & 0xff;
    tag[1] = ((h0 >>> 8) | (h1 << 5)) & 0xff;
    tag[2] = (h1 >>> 3) & 0xff;
    tag[3] = ((h1 >>> 11) | (h2 << 2)) & 0xff;
    tag[4] = ((h2 >>> 6) | (h3 << 7)) & 0xff;
    tag[5] = (h3 >>> 1) & 0xff;
    tag[6] = ((h3 >>> 9) | (h4 << 4)) & 0xff;
    tag[7] = (h4 >>> 4) & 0xff;
    tag[8] = ((h4 >>> 12) | (h5 << 1)) & 0xff;
    tag[9] = ((h5 >>> 7) | (h6 << 6)) & 0xff;
    tag[10] = (h6 >>> 2) & 0xff;
    tag[11] = ((h6 >>> 10) | (h7 << 3)) & 0xff;
    tag[12] = (h7 >>> 5) & 0xff;
    tag[13] = h8 & 0xff;
    tag[14] = ((h8 >>> 8) | (h9 << 5)) & 0xff;
    tag[15] = (h9 >>> 3) & 0xff;

    // tag = (h + s) mod 2^128
    let carry = 0;
    for (let i = 0; i < 16; i += 1) {
      const sum = tag[i]! + this.pad[i]! + carry;
      tag[i] = sum & 0xff;
      carry = sum >>> 8;
    }

    this.pad.fill(0);
    this.blockBuf.fill(0);
    return tag;
  }
}

function computeAeadPoly1305Tag(
  key32: Uint8Array,
  nonce12: Uint8Array,
  aad: Uint8Array,
  ciphertext: Uint8Array,
): Uint8Array {
  const otkBlock = new Uint8Array(64);
  chacha20Block(key32, 0, nonce12, otkBlock);
  const poly = new Poly1305State(otkBlock.subarray(0, 32));
  otkBlock.fill(0);

  poly.updatePadded16(aad);
  poly.updatePadded16(ciphertext);

  const lengths = new Uint8Array(16);
  writeU32LE(lengths, 0, aad.byteLength >>> 0);
  writeU32LE(lengths, 4, Math.floor(aad.byteLength / 0x100000000) >>> 0);
  writeU32LE(lengths, 8, ciphertext.byteLength >>> 0);
  writeU32LE(lengths, 12, Math.floor(ciphertext.byteLength / 0x100000000) >>> 0);
  poly.updateBlock16(lengths);

  return poly.finish();
}

function assertKeyAndNonce(key32: Uint8Array, nonce12: Uint8Array): void {
  if (key32.byteLength !== 32) {
    throw new RangeError(`Expected 32-byte ChaCha20-Poly1305 key, got ${key32.byteLength}.`);
  }
  if (nonce12.byteLength !== 12) {
    throw new RangeError(`Expected 12-byte ChaCha20-Poly1305 nonce, got ${nonce12.byteLength}.`);
  }
}

export function chacha20Poly1305Seal(
  key32: Uint8Array,
  nonce12: Uint8Array,
  plaintext: Uint8Array,
  aad: Uint8Array = EMPTY_BYTES,
): Uint8Array {
  assertKeyAndNonce(key32, nonce12);
  const out = new Uint8Array(plaintext.byteLength + E2EE_AEAD_TAG_BYTES);
  const ciphertext = out.subarray(0, plaintext.byteLength);
  chacha20XorInto(key32, 1, nonce12, plaintext, ciphertext);
  const tag = computeAeadPoly1305Tag(key32, nonce12, aad, ciphertext);
  out.set(tag, plaintext.byteLength);
  return out;
}

export function chacha20Poly1305Open(
  key32: Uint8Array,
  nonce12: Uint8Array,
  ciphertextWithTag: Uint8Array,
  aad: Uint8Array = EMPTY_BYTES,
): Uint8Array | null {
  assertKeyAndNonce(key32, nonce12);
  if (ciphertextWithTag.byteLength < E2EE_AEAD_TAG_BYTES) {
    return null;
  }
  const ciphertextLen = ciphertextWithTag.byteLength - E2EE_AEAD_TAG_BYTES;
  const ciphertext = ciphertextWithTag.subarray(0, ciphertextLen);
  const receivedTag = ciphertextWithTag.subarray(ciphertextLen);
  const expectedTag = computeAeadPoly1305Tag(key32, nonce12, aad, ciphertext);
  if (!constantTimeEqual(expectedTag, receivedTag)) {
    return null;
  }
  const plaintext = new Uint8Array(ciphertextLen);
  chacha20XorInto(key32, 1, nonce12, ciphertext, plaintext);
  return plaintext;
}

export interface Ed25519Identity {
  readonly privateKey: Uint8Array;
  readonly publicKey: Uint8Array;
  readonly fingerprint: string;
}

export function deriveEd25519PublicKey(privateKey32: Uint8Array): Uint8Array {
  if (privateKey32.byteLength !== 32) {
    throw new RangeError(`Expected 32-byte Ed25519 private key, got ${privateKey32.byteLength}.`);
  }
  return ed25519.getPublicKey(privateKey32);
}

export function computeIdentityFingerprint(publicKey32: Uint8Array): string {
  if (publicKey32.byteLength !== 32) {
    throw new RangeError(`Expected 32-byte Ed25519 public key, got ${publicKey32.byteLength}.`);
  }
  return encodeBase64Url(sha256(publicKey32));
}

export function generateEd25519Identity(): Ed25519Identity {
  const privateKey = ed25519.utils.randomPrivateKey();
  const publicKey = ed25519.getPublicKey(privateKey);
  const fingerprint = computeIdentityFingerprint(publicKey);
  return { privateKey, publicKey, fingerprint };
}

export function appendE2eeFingerprintToUrl(url: string, fingerprint: string): string {
  const trimmedFp = fingerprint.trim();
  if (trimmedFp.length === 0 || !E2EE_FINGERPRINT_PATTERN.test(trimmedFp)) {
    throw new RangeError("Invalid E2EE fingerprint.");
  }

  const hashIndex = url.indexOf("#");
  const base = hashIndex >= 0 ? url.slice(0, hashIndex) : url;
  const existingFragment = hashIndex >= 0 ? url.slice(hashIndex + 1) : "";

  const segments = existingFragment
    .split("&")
    .filter((segment) => segment.length > 0 && !segment.startsWith("e2ee="));
  segments.push(`e2ee=${encodeURIComponent(trimmedFp)}`);

  return `${base}#${segments.join("&")}`;
}

export function extractE2eeFingerprintFromUrl(url: string): string | null {
  const hashIndex = url.indexOf("#");
  if (hashIndex < 0) {
    return null;
  }
  const fragment = url.slice(hashIndex + 1);
  if (fragment.length === 0) {
    return null;
  }
  for (const segment of fragment.split("&")) {
    if (!segment.startsWith("e2ee=")) {
      continue;
    }
    const rawValue = segment.slice("e2ee=".length);
    try {
      const decoded = decodeURIComponent(rawValue).trim();
      if (decoded.length > 0 && E2EE_FINGERPRINT_PATTERN.test(decoded)) {
        return decoded;
      }
      return null;
    } catch {
      return null;
    }
  }
  return null;
}

export interface E2eeClientHello {
  readonly v: 1;
  readonly t: "e2ee_hello";
  readonly clientX25519Pub: string;
  readonly clientNonce: string;
}

export interface E2eeServerHello {
  readonly v: 1;
  readonly t: "e2ee_server_hello";
  readonly serverX25519Pub: string;
  readonly serverNonce: string;
  readonly identityPub: string;
  readonly signature: string;
}

export interface E2eeClientHandshake {
  readonly clientX25519Priv: Uint8Array;
  readonly clientX25519Pub: Uint8Array;
  readonly clientNonce: Uint8Array;
  readonly clientHello: E2eeClientHello;
}

export interface E2eeDecryptedEnvelope {
  readonly plaintext: Uint8Array;
  readonly flags: number;
  readonly counter: number;
}

export interface E2eeSessionKeyPair {
  readonly sendKey: Uint8Array;
  readonly sendIvBase: Uint8Array;
  readonly recvKey: Uint8Array;
  readonly recvIvBase: Uint8Array;
}

export type E2eeSessionRole = "client" | "server";

function computeHandshakeTranscript(input: {
  readonly clientX25519Pub: Uint8Array;
  readonly clientNonce: Uint8Array;
  readonly serverX25519Pub: Uint8Array;
  readonly serverNonce: Uint8Array;
  readonly environmentId: string;
}): Uint8Array {
  return sha256(
    concatBytes(
      TRANSCRIPT_DOMAIN_BYTES,
      input.clientX25519Pub,
      input.clientNonce,
      input.serverX25519Pub,
      input.serverNonce,
      utf8ToBytes(input.environmentId),
    ),
  );
}

function decodeFixedBytes(value: unknown, expectedLength: number, fieldName: string): Uint8Array {
  if (typeof value !== "string") {
    throw new E2eeVerificationError("invalid_handshake", `Missing or non-string ${fieldName}.`);
  }
  let decoded: Uint8Array;
  try {
    decoded = decodeBase64Url(value);
  } catch {
    throw new E2eeVerificationError("invalid_handshake", `Invalid base64url in ${fieldName}.`);
  }
  if (decoded.byteLength !== expectedLength) {
    throw new E2eeVerificationError(
      "invalid_handshake",
      `Expected ${expectedLength} bytes for ${fieldName}, got ${decoded.byteLength}.`,
    );
  }
  return decoded;
}

function computeX25519SharedSecret(privateKey32: Uint8Array, publicKey32: Uint8Array): Uint8Array {
  let sharedSecret: Uint8Array;
  try {
    sharedSecret = x25519.getSharedSecret(privateKey32, publicKey32);
  } catch {
    throw new E2eeVerificationError(
      "invalid_handshake",
      "X25519 shared secret is all-zero or derived from an invalid public key.",
    );
  }
  if (isAllZero(sharedSecret)) {
    throw new E2eeVerificationError(
      "invalid_handshake",
      "X25519 shared secret is all-zero (contributory key agreement failed).",
    );
  }
  return sharedSecret;
}

function deriveDirectionalKeys(
  sharedSecret: Uint8Array,
  transcript: Uint8Array,
  role: E2eeSessionRole,
): E2eeSessionKeyPair {
  if (isAllZero(sharedSecret)) {
    throw new E2eeVerificationError(
      "invalid_handshake",
      "X25519 shared secret is all-zero (contributory key agreement failed).",
    );
  }
  const okm = hkdf(sha256, sharedSecret, transcript, HKDF_INFO_BYTES, 88);
  const c2sKey = okm.slice(0, 32);
  const c2sIvBase = okm.slice(32, 44);
  const s2cKey = okm.slice(44, 76);
  const s2cIvBase = okm.slice(76, 88);
  okm.fill(0);

  if (role === "client") {
    return {
      sendKey: c2sKey,
      sendIvBase: c2sIvBase,
      recvKey: s2cKey,
      recvIvBase: s2cIvBase,
    };
  }
  return {
    sendKey: s2cKey,
    sendIvBase: s2cIvBase,
    recvKey: c2sKey,
    recvIvBase: c2sIvBase,
  };
}

function deriveEnvelopeNonce(ivBase12: Uint8Array, counter: number): Uint8Array {
  const nonce = new Uint8Array(12);
  nonce.set(ivBase12);
  const hi = Math.floor(counter / 0x100000000) >>> 0;
  const lo = counter >>> 0;
  nonce[4] = nonce[4]! ^ ((hi >>> 24) & 0xff);
  nonce[5] = nonce[5]! ^ ((hi >>> 16) & 0xff);
  nonce[6] = nonce[6]! ^ ((hi >>> 8) & 0xff);
  nonce[7] = nonce[7]! ^ (hi & 0xff);
  nonce[8] = nonce[8]! ^ ((lo >>> 24) & 0xff);
  nonce[9] = nonce[9]! ^ ((lo >>> 16) & 0xff);
  nonce[10] = nonce[10]! ^ ((lo >>> 8) & 0xff);
  nonce[11] = nonce[11]! ^ (lo & 0xff);
  return nonce;
}

export class E2eeSession {
  readonly role: E2eeSessionRole;
  readonly peerFingerprint: string | undefined;
  private readonly sendKey: Uint8Array;
  private readonly sendIvBase: Uint8Array;
  private readonly recvKey: Uint8Array;
  private readonly recvIvBase: Uint8Array;

  private nextSendCounter = 1;
  private highestRecvCounter = 0;
  private recvWindowLo = 0;
  private recvWindowHi = 0;

  constructor(role: E2eeSessionRole, keys: E2eeSessionKeyPair, peerFingerprint?: string) {
    assertKeyAndNonce(keys.sendKey, keys.sendIvBase);
    assertKeyAndNonce(keys.recvKey, keys.recvIvBase);
    this.role = role;
    this.peerFingerprint = peerFingerprint;
    this.sendKey = keys.sendKey.slice();
    this.sendIvBase = keys.sendIvBase.slice();
    this.recvKey = keys.recvKey.slice();
    this.recvIvBase = keys.recvIvBase.slice();
  }

  private isReplayCounter(counter: number): boolean {
    if (this.highestRecvCounter === 0 || counter > this.highestRecvCounter) {
      return false;
    }
    const diff = this.highestRecvCounter - counter;
    if (diff >= E2EE_REPLAY_WINDOW_SIZE) {
      return true;
    }
    if (diff < 32) {
      return ((this.recvWindowLo >>> diff) & 1) === 1;
    }
    return ((this.recvWindowHi >>> (diff - 32)) & 1) === 1;
  }

  private commitRecvCounter(counter: number): void {
    if (this.highestRecvCounter === 0) {
      this.highestRecvCounter = counter;
      this.recvWindowLo = 1;
      this.recvWindowHi = 0;
      return;
    }
    if (counter > this.highestRecvCounter) {
      const shift = counter - this.highestRecvCounter;
      if (shift >= E2EE_REPLAY_WINDOW_SIZE) {
        this.recvWindowHi = 0;
        this.recvWindowLo = 1;
      } else if (shift >= 32) {
        this.recvWindowHi = (this.recvWindowLo << (shift - 32)) >>> 0;
        this.recvWindowLo = 1;
      } else {
        this.recvWindowHi =
          ((this.recvWindowHi << shift) | (this.recvWindowLo >>> (32 - shift))) >>> 0;
        this.recvWindowLo = ((this.recvWindowLo << shift) | 1) >>> 0;
      }
      this.highestRecvCounter = counter;
      return;
    }
    const diff = this.highestRecvCounter - counter;
    if (diff < 32) {
      this.recvWindowLo = (this.recvWindowLo | (1 << diff)) >>> 0;
    } else {
      this.recvWindowHi = (this.recvWindowHi | (1 << (diff - 32))) >>> 0;
    }
  }

  encrypt(plaintext: Uint8Array, flags = 0): Uint8Array {
    if (!Number.isInteger(flags) || flags < 0 || flags > 0xff) {
      throw new RangeError(`Envelope flags must be a uint8 integer, got ${flags}.`);
    }
    if (
      !Number.isSafeInteger(this.nextSendCounter) ||
      this.nextSendCounter > Number.MAX_SAFE_INTEGER
    ) {
      throw new E2eeVerificationError(
        "counter_overflow",
        "Send counter exceeded MAX_SAFE_INTEGER.",
      );
    }
    const counter = this.nextSendCounter;
    this.nextSendCounter += 1;

    const header = new Uint8Array(E2EE_ENVELOPE_HEADER_BYTES);
    header[0] = E2EE_PROTOCOL_VERSION;
    header[1] = flags;
    const headerView = new DataView(header.buffer, header.byteOffset, header.byteLength);
    headerView.setUint32(2, Math.floor(counter / 0x100000000) >>> 0, false);
    headerView.setUint32(6, counter >>> 0, false);

    const nonce = deriveEnvelopeNonce(this.sendIvBase, counter);
    const sealed = chacha20Poly1305Seal(this.sendKey, nonce, plaintext, header);

    const envelope = new Uint8Array(E2EE_ENVELOPE_HEADER_BYTES + sealed.byteLength);
    envelope.set(header, 0);
    envelope.set(sealed, E2EE_ENVELOPE_HEADER_BYTES);
    return envelope;
  }

  decrypt(envelope: Uint8Array): E2eeDecryptedEnvelope {
    if (envelope.byteLength < E2EE_MIN_ENVELOPE_BYTES) {
      throw new E2eeVerificationError(
        "invalid_envelope",
        `Envelope too short: expected at least ${E2EE_MIN_ENVELOPE_BYTES} bytes, got ${envelope.byteLength}.`,
      );
    }
    const version = envelope[0]!;
    if (version !== E2EE_PROTOCOL_VERSION) {
      throw new E2eeVerificationError(
        "invalid_envelope",
        `Unsupported E2EE envelope version: ${version}.`,
      );
    }

    const flags = envelope[1]!;
    const view = new DataView(envelope.buffer, envelope.byteOffset, E2EE_ENVELOPE_HEADER_BYTES);
    const hi = view.getUint32(2, false);
    const lo = view.getUint32(6, false);
    if (hi > 0x1fffff) {
      throw new E2eeVerificationError(
        "counter_overflow",
        "Envelope counter exceeds MAX_SAFE_INTEGER.",
      );
    }
    const counter = hi * 0x100000000 + lo;
    if (counter < 1) {
      throw new E2eeVerificationError("invalid_envelope", "Envelope counter must be >= 1.");
    }

    if (this.isReplayCounter(counter)) {
      throw new E2eeVerificationError(
        "replay_detected",
        `Rejected replayed or expired envelope counter ${counter}.`,
      );
    }

    const aad = envelope.subarray(0, E2EE_ENVELOPE_HEADER_BYTES);
    const ciphertextWithTag = envelope.subarray(E2EE_ENVELOPE_HEADER_BYTES);
    const nonce = deriveEnvelopeNonce(this.recvIvBase, counter);
    const plaintext = chacha20Poly1305Open(this.recvKey, nonce, ciphertextWithTag, aad);
    if (plaintext === null) {
      throw new E2eeVerificationError(
        "decryption_failed",
        "Envelope Poly1305 authentication tag verification failed.",
      );
    }

    this.commitRecvCounter(counter);
    return { plaintext, flags, counter };
  }

  encryptText(text: string): Uint8Array {
    return this.encrypt(utf8ToBytes(text));
  }

  decryptText(envelope: Uint8Array): string {
    return bytesToUtf8(this.decrypt(envelope).plaintext);
  }
}

function secureRandomBytes(length: number): Uint8Array {
  // Read globalThis.crypto dynamically so runtimes that install a CSPRNG polyfill
  // after @noble/hashes loads (e.g. Hermes / Metro) still succeed.
  const webCrypto = globalThis.crypto;
  if (webCrypto && typeof webCrypto.getRandomValues === "function") {
    return webCrypto.getRandomValues(new Uint8Array(length));
  }
  return randomBytes(length);
}

export function createE2eeClientHandshake(): E2eeClientHandshake {
  const clientX25519Priv = secureRandomBytes(32);
  const clientX25519Pub = x25519.getPublicKey(clientX25519Priv);
  const clientNonce = secureRandomBytes(16);
  const clientHello: E2eeClientHello = {
    v: E2EE_PROTOCOL_VERSION,
    t: "e2ee_hello",
    clientX25519Pub: encodeBase64Url(clientX25519Pub),
    clientNonce: encodeBase64Url(clientNonce),
  };
  return {
    clientX25519Priv,
    clientX25519Pub,
    clientNonce,
    clientHello,
  };
}

export function respondToE2eeHandshake(input: {
  readonly clientHello: E2eeClientHello;
  readonly identityPrivateKey32: Uint8Array;
  readonly identityPublicKey32: Uint8Array;
  readonly environmentId: string;
}): { readonly serverHello: E2eeServerHello; readonly session: E2eeSession } {
  if (
    !input.clientHello ||
    input.clientHello.v !== E2EE_PROTOCOL_VERSION ||
    input.clientHello.t !== "e2ee_hello"
  ) {
    throw new E2eeVerificationError("invalid_handshake", "Invalid clientHello header.");
  }
  if (input.identityPrivateKey32.byteLength !== 32) {
    throw new RangeError("identityPrivateKey32 must be 32 bytes.");
  }
  if (input.identityPublicKey32.byteLength !== 32) {
    throw new RangeError("identityPublicKey32 must be 32 bytes.");
  }

  const clientX25519Pub = decodeFixedBytes(
    input.clientHello.clientX25519Pub,
    32,
    "clientX25519Pub",
  );
  const clientNonce = decodeFixedBytes(input.clientHello.clientNonce, 16, "clientNonce");

  const serverX25519Priv = secureRandomBytes(32);
  const serverX25519Pub = x25519.getPublicKey(serverX25519Priv);
  const serverNonce = secureRandomBytes(16);

  const transcript = computeHandshakeTranscript({
    clientX25519Pub,
    clientNonce,
    serverX25519Pub,
    serverNonce,
    environmentId: input.environmentId,
  });

  const signature = ed25519.sign(transcript, input.identityPrivateKey32);
  let sharedSecret: Uint8Array;
  try {
    sharedSecret = computeX25519SharedSecret(serverX25519Priv, clientX25519Pub);
  } finally {
    serverX25519Priv.fill(0);
  }

  const keys = deriveDirectionalKeys(sharedSecret, transcript, "server");
  sharedSecret.fill(0);

  const serverHello: E2eeServerHello = {
    v: E2EE_PROTOCOL_VERSION,
    t: "e2ee_server_hello",
    serverX25519Pub: encodeBase64Url(serverX25519Pub),
    serverNonce: encodeBase64Url(serverNonce),
    identityPub: encodeBase64Url(input.identityPublicKey32),
    signature: encodeBase64Url(signature),
  };

  return {
    serverHello,
    session: new E2eeSession("server", keys),
  };
}

export function completeE2eeHandshake(input: {
  readonly handshake: E2eeClientHandshake;
  readonly serverHello: E2eeServerHello;
  readonly expectedFingerprint?: string | undefined;
  readonly environmentId: string;
}): E2eeSession {
  if (
    !input.serverHello ||
    input.serverHello.v !== E2EE_PROTOCOL_VERSION ||
    input.serverHello.t !== "e2ee_server_hello"
  ) {
    throw new E2eeVerificationError("invalid_handshake", "Invalid serverHello header.");
  }

  const serverX25519Pub = decodeFixedBytes(
    input.serverHello.serverX25519Pub,
    32,
    "serverX25519Pub",
  );
  const serverNonce = decodeFixedBytes(input.serverHello.serverNonce, 16, "serverNonce");
  const identityPub = decodeFixedBytes(input.serverHello.identityPub, 32, "identityPub");
  const signature = decodeFixedBytes(input.serverHello.signature, 64, "signature");

  // 1. Fail-closed identity fingerprint verification (when pinned)
  const actualFingerprint = computeIdentityFingerprint(identityPub);
  if (input.expectedFingerprint !== undefined) {
    const expectedFingerprint = input.expectedFingerprint.trim();
    if (!constantTimeEqual(utf8ToBytes(actualFingerprint), utf8ToBytes(expectedFingerprint))) {
      throw new E2eeVerificationError("fingerprint_mismatch");
    }
  }

  // 2. Fail-closed Ed25519 transcript signature verification
  const transcript = computeHandshakeTranscript({
    clientX25519Pub: input.handshake.clientX25519Pub,
    clientNonce: input.handshake.clientNonce,
    serverX25519Pub,
    serverNonce,
    environmentId: input.environmentId,
  });

  let verified = false;
  try {
    verified = ed25519.verify(signature, transcript, identityPub);
  } catch {
    verified = false;
  }
  if (!verified) {
    throw new E2eeVerificationError("invalid_signature");
  }

  const sharedSecret = computeX25519SharedSecret(input.handshake.clientX25519Priv, serverX25519Pub);
  const keys = deriveDirectionalKeys(sharedSecret, transcript, "client");
  sharedSecret.fill(0);

  return new E2eeSession("client", keys, actualFingerprint);
}

export interface E2eeIdentityBundle {
  readonly v: 1;
  readonly identityPub: string;
  readonly fingerprint: string;
  readonly httpX25519Pub: string;
  readonly signature: string;
}

export interface VerifiedE2eeIdentityBundle {
  readonly identityPub: Uint8Array;
  readonly fingerprint: string;
  readonly httpX25519Pub: Uint8Array;
}

export interface HttpX25519KeyPair {
  readonly privateKey: Uint8Array;
  readonly publicKey: Uint8Array;
}

export function deriveHttpX25519KeyPair(identityPrivateKey32: Uint8Array): HttpX25519KeyPair {
  if (identityPrivateKey32.byteLength !== 32) {
    throw new RangeError(
      `Expected 32-byte Ed25519 identity private key, got ${identityPrivateKey32.byteLength}.`,
    );
  }
  const privateKey = sha256(concatBytes(HTTP_X25519_DERIVE_DOMAIN_BYTES, identityPrivateKey32));
  const publicKey = x25519.getPublicKey(privateKey);
  return { privateKey, publicKey };
}

function computeIdentityBundleDigest(
  environmentId: string,
  httpX25519Pub32: Uint8Array,
): Uint8Array {
  return sha256(
    concatBytes(IDENTITY_BUNDLE_DOMAIN_BYTES, utf8ToBytes(environmentId), httpX25519Pub32),
  );
}

export function createE2eeIdentityBundle(input: {
  readonly identityPrivateKey32: Uint8Array;
  readonly identityPublicKey32: Uint8Array;
  readonly environmentId: string;
}): E2eeIdentityBundle {
  if (input.identityPrivateKey32.byteLength !== 32) {
    throw new RangeError("identityPrivateKey32 must be 32 bytes.");
  }
  if (input.identityPublicKey32.byteLength !== 32) {
    throw new RangeError("identityPublicKey32 must be 32 bytes.");
  }

  const httpKeyPair = deriveHttpX25519KeyPair(input.identityPrivateKey32);
  httpKeyPair.privateKey.fill(0);

  const digest = computeIdentityBundleDigest(input.environmentId, httpKeyPair.publicKey);
  const signature = ed25519.sign(digest, input.identityPrivateKey32);
  const fingerprint = computeIdentityFingerprint(input.identityPublicKey32);

  return {
    v: E2EE_PROTOCOL_VERSION,
    identityPub: encodeBase64Url(input.identityPublicKey32),
    fingerprint,
    httpX25519Pub: encodeBase64Url(httpKeyPair.publicKey),
    signature: encodeBase64Url(signature),
  };
}

export function verifyE2eeIdentityBundle(input: {
  readonly bundle: E2eeIdentityBundle;
  readonly environmentId: string;
  readonly expectedFingerprint?: string | undefined;
}): VerifiedE2eeIdentityBundle {
  if (!input.bundle || input.bundle.v !== E2EE_PROTOCOL_VERSION) {
    throw new E2eeVerificationError("invalid_handshake", "Invalid E2EE identity bundle version.");
  }
  if (typeof input.bundle.fingerprint !== "string") {
    throw new E2eeVerificationError(
      "invalid_handshake",
      "Missing or non-string identity bundle fingerprint.",
    );
  }

  const identityPub = decodeFixedBytes(input.bundle.identityPub, 32, "identityPub");
  const httpX25519Pub = decodeFixedBytes(input.bundle.httpX25519Pub, 32, "httpX25519Pub");
  if (isAllZero(httpX25519Pub)) {
    throw new E2eeVerificationError(
      "invalid_handshake",
      "Identity bundle httpX25519Pub must not be all-zero.",
    );
  }
  const signature = decodeFixedBytes(input.bundle.signature, 64, "signature");

  const actualFingerprint = computeIdentityFingerprint(identityPub);
  if (!constantTimeEqual(utf8ToBytes(actualFingerprint), utf8ToBytes(input.bundle.fingerprint))) {
    throw new E2eeVerificationError(
      "fingerprint_mismatch",
      "Identity bundle fingerprint does not match identityPub.",
    );
  }

  if (input.expectedFingerprint !== undefined) {
    const expectedFingerprint = input.expectedFingerprint.trim();
    if (!constantTimeEqual(utf8ToBytes(actualFingerprint), utf8ToBytes(expectedFingerprint))) {
      throw new E2eeVerificationError("fingerprint_mismatch");
    }
  }

  const digest = computeIdentityBundleDigest(input.environmentId, httpX25519Pub);
  let verified = false;
  try {
    verified = ed25519.verify(signature, digest, identityPub);
  } catch {
    verified = false;
  }
  if (!verified) {
    throw new E2eeVerificationError(
      "invalid_signature",
      "Identity bundle Ed25519 signature verification failed.",
    );
  }

  return {
    identityPub,
    fingerprint: actualFingerprint,
    httpX25519Pub,
  };
}

export type E2eeHttpEnvelopeVersion = 1 | 2;

export interface E2eeHttpRequestPayload {
  readonly method: string;
  readonly path: string;
  readonly headers: ReadonlyArray<readonly [string, string]>;
  readonly bodyBase64?: string | undefined;
  readonly bodyBytes?: Uint8Array | undefined;
}

export interface E2eeHttpResponsePayload {
  readonly status: number;
  readonly headers: ReadonlyArray<readonly [string, string]>;
  readonly bodyBase64?: string | undefined;
  readonly bodyBytes?: Uint8Array | undefined;
}

export interface E2eeHttpResponseKeyContext {
  readonly resKey: Uint8Array;
  readonly resNonce: Uint8Array;
  readonly requestNonce: Uint8Array;
}

export interface SealedE2eeHttpRequest extends E2eeHttpResponseKeyContext {
  readonly envelope: Uint8Array;
  readonly envelopeVersion: E2eeHttpEnvelopeVersion;
}

export interface UnsealedE2eeHttpRequest extends E2eeHttpResponseKeyContext {
  readonly request: E2eeHttpRequestPayload;
  readonly requestNonceId: string;
  readonly envelopeVersion: E2eeHttpEnvelopeVersion;
}

function deriveHttpSealKeys(input: {
  readonly sharedSecret: Uint8Array;
  readonly environmentId: string;
  readonly clientEphPub32: Uint8Array;
  readonly serverHttpX25519Pub32: Uint8Array;
  readonly requestNonce16: Uint8Array;
}): {
  readonly reqKey: Uint8Array;
  readonly reqNonce: Uint8Array;
  readonly resKey: Uint8Array;
  readonly resNonce: Uint8Array;
} {
  if (isAllZero(input.sharedSecret)) {
    throw new E2eeVerificationError(
      "invalid_handshake",
      "X25519 shared secret is all-zero (contributory key agreement failed).",
    );
  }
  const salt = sha256(
    concatBytes(
      HTTP_SALT_DOMAIN_BYTES,
      utf8ToBytes(input.environmentId),
      input.clientEphPub32,
      input.serverHttpX25519Pub32,
      input.requestNonce16,
    ),
  );
  const okm = hkdf(sha256, input.sharedSecret, salt, HTTP_HKDF_INFO_BYTES, 88);
  const reqKey = okm.slice(0, 32);
  const reqNonce = okm.slice(32, 44);
  const resKey = okm.slice(44, 76);
  const resNonce = okm.slice(76, 88);
  okm.fill(0);
  return { reqKey, reqNonce, resKey, resNonce };
}

function parseHeaderTuples(value: unknown): ReadonlyArray<readonly [string, string]> | null {
  if (!Array.isArray(value)) {
    return null;
  }
  const headers: Array<readonly [string, string]> = [];
  for (const entry of value) {
    if (
      !Array.isArray(entry) ||
      entry.length !== 2 ||
      typeof entry[0] !== "string" ||
      typeof entry[1] !== "string"
    ) {
      return null;
    }
    headers.push([entry[0], entry[1]]);
  }
  return headers;
}

function decodeFlexibleBase64(input: string): Uint8Array {
  const normalized = input
    .replace(/\s+/g, "")
    .replace(/\+/g, "-")
    .replace(/\//g, "_")
    .replace(/=+$/, "");
  return decodeBase64Url(normalized);
}

function encodeBinaryHttpFrame(meta: object, bodyBytes: Uint8Array): Uint8Array {
  const metaBytes = utf8ToBytes(JSON.stringify(meta));
  const out = new Uint8Array(4 + metaBytes.byteLength + bodyBytes.byteLength);
  writeU32LE(out, 0, metaBytes.byteLength);
  out.set(metaBytes, 4);
  if (bodyBytes.byteLength > 0) {
    out.set(bodyBytes, 4 + metaBytes.byteLength);
  }
  return out;
}

function decodeBinaryHttpFrame(plaintext: Uint8Array): {
  readonly metaBytes: Uint8Array;
  readonly bodyBytes: Uint8Array;
} {
  if (plaintext.byteLength < 4) {
    throw new E2eeVerificationError(
      "invalid_envelope",
      "Binary E2EE HTTP frame missing metadata length.",
    );
  }
  const metaLen = readU32LE(plaintext, 0);
  if (4 + metaLen > plaintext.byteLength) {
    throw new E2eeVerificationError(
      "invalid_envelope",
      "Binary E2EE HTTP frame metadata length out of bounds.",
    );
  }
  const metaBytes = plaintext.subarray(4, 4 + metaLen);
  const bodyBytes = plaintext.subarray(4 + metaLen);
  return { metaBytes, bodyBytes };
}

function parseHttpRequestMeta(
  metaBytes: Uint8Array,
  binaryBody?: Uint8Array,
): E2eeHttpRequestPayload {
  let parsed: unknown;
  try {
    parsed = JSON.parse(bytesToUtf8(metaBytes));
  } catch {
    throw new E2eeVerificationError(
      "invalid_envelope",
      "Malformed JSON in sealed E2EE HTTP request.",
    );
  }
  if (typeof parsed !== "object" || parsed === null) {
    throw new E2eeVerificationError("invalid_envelope", "E2EE HTTP request must be a JSON object.");
  }
  const record = parsed as Record<string, unknown>;
  const headers = parseHeaderTuples(record["headers"]);
  if (
    typeof record["method"] !== "string" ||
    record["method"].length === 0 ||
    typeof record["path"] !== "string" ||
    record["path"].length === 0 ||
    headers === null ||
    (binaryBody === undefined &&
      record["bodyBase64"] !== undefined &&
      typeof record["bodyBase64"] !== "string")
  ) {
    throw new E2eeVerificationError("invalid_envelope", "Malformed E2EE HTTP request payload.");
  }
  return {
    method: record["method"],
    path: record["path"],
    headers,
    ...(binaryBody !== undefined
      ? binaryBody.byteLength > 0
        ? { bodyBytes: binaryBody.slice() }
        : {}
      : record["bodyBase64"] !== undefined
        ? { bodyBase64: record["bodyBase64"] as string }
        : {}),
  };
}

function parseHttpResponseMeta(
  metaBytes: Uint8Array,
  binaryBody?: Uint8Array,
): E2eeHttpResponsePayload {
  let parsed: unknown;
  try {
    parsed = JSON.parse(bytesToUtf8(metaBytes));
  } catch {
    throw new E2eeVerificationError(
      "invalid_envelope",
      "Malformed JSON in sealed E2EE HTTP response.",
    );
  }
  if (typeof parsed !== "object" || parsed === null) {
    throw new E2eeVerificationError(
      "invalid_envelope",
      "E2EE HTTP response must be a JSON object.",
    );
  }
  const record = parsed as Record<string, unknown>;
  const headers = parseHeaderTuples(record["headers"]);
  if (
    typeof record["status"] !== "number" ||
    !Number.isInteger(record["status"]) ||
    record["status"] < 100 ||
    record["status"] > 599 ||
    headers === null ||
    (binaryBody === undefined &&
      record["bodyBase64"] !== undefined &&
      typeof record["bodyBase64"] !== "string")
  ) {
    throw new E2eeVerificationError("invalid_envelope", "Malformed E2EE HTTP response payload.");
  }
  return {
    status: record["status"],
    headers,
    ...(binaryBody !== undefined
      ? binaryBody.byteLength > 0
        ? { bodyBytes: binaryBody.slice() }
        : {}
      : record["bodyBase64"] !== undefined
        ? { bodyBase64: record["bodyBase64"] as string }
        : {}),
  };
}

export function sealE2eeHttpRequest(input: {
  readonly serverHttpX25519Pub32: Uint8Array;
  readonly environmentId: string;
  readonly request: E2eeHttpRequestPayload;
  readonly version?: E2eeHttpEnvelopeVersion | undefined;
}): SealedE2eeHttpRequest {
  if (input.serverHttpX25519Pub32.byteLength !== 32) {
    throw new RangeError(
      `Expected 32-byte server X25519 public key, got ${input.serverHttpX25519Pub32.byteLength}.`,
    );
  }

  const envelopeVersion: E2eeHttpEnvelopeVersion =
    input.version ??
    (input.request.bodyBytes !== undefined ? E2EE_HTTP_BINARY_VERSION : E2EE_PROTOCOL_VERSION);

  const clientEphPriv = secureRandomBytes(32);
  const clientEphPub = x25519.getPublicKey(clientEphPriv);
  const requestNonce = secureRandomBytes(16);

  let sharedSecret: Uint8Array;
  try {
    sharedSecret = computeX25519SharedSecret(clientEphPriv, input.serverHttpX25519Pub32);
  } finally {
    clientEphPriv.fill(0);
  }

  let keys: ReturnType<typeof deriveHttpSealKeys>;
  try {
    keys = deriveHttpSealKeys({
      sharedSecret,
      environmentId: input.environmentId,
      clientEphPub32: clientEphPub,
      serverHttpX25519Pub32: input.serverHttpX25519Pub32,
      requestNonce16: requestNonce,
    });
  } finally {
    sharedSecret.fill(0);
  }

  const header = new Uint8Array(E2EE_HTTP_REQUEST_HEADER_BYTES);
  header[0] = envelopeVersion;
  header[1] = E2EE_HTTP_KIND_REQUEST;
  header.set(clientEphPub, 2);
  header.set(requestNonce, 34);

  let plaintext: Uint8Array;
  if (envelopeVersion === E2EE_HTTP_BINARY_VERSION) {
    const rawBody =
      input.request.bodyBytes ??
      (input.request.bodyBase64 !== undefined && input.request.bodyBase64.length > 0
        ? decodeFlexibleBase64(input.request.bodyBase64)
        : EMPTY_BYTES);
    plaintext = encodeBinaryHttpFrame(
      {
        method: input.request.method,
        path: input.request.path,
        headers: input.request.headers,
      },
      rawBody,
    );
  } else {
    const bodyBase64 =
      input.request.bodyBase64 ??
      (input.request.bodyBytes !== undefined && input.request.bodyBytes.byteLength > 0
        ? encodeBase64Url(input.request.bodyBytes)
        : undefined);
    const wireRequest = {
      method: input.request.method,
      path: input.request.path,
      headers: input.request.headers,
      ...(bodyBase64 !== undefined ? { bodyBase64 } : {}),
    };
    plaintext = utf8ToBytes(JSON.stringify(wireRequest));
  }

  const sealed = chacha20Poly1305Seal(keys.reqKey, keys.reqNonce, plaintext, header);
  keys.reqKey.fill(0);
  keys.reqNonce.fill(0);

  const envelope = new Uint8Array(E2EE_HTTP_REQUEST_HEADER_BYTES + sealed.byteLength);
  envelope.set(header, 0);
  envelope.set(sealed, E2EE_HTTP_REQUEST_HEADER_BYTES);

  return {
    envelope,
    envelopeVersion,
    resKey: keys.resKey,
    resNonce: keys.resNonce,
    requestNonce,
  };
}

export function unsealE2eeHttpRequest(input: {
  readonly envelope: Uint8Array;
  readonly serverHttpX25519Priv32: Uint8Array;
  readonly serverHttpX25519Pub32?: Uint8Array | undefined;
  readonly environmentId: string;
}): UnsealedE2eeHttpRequest {
  if (input.serverHttpX25519Priv32.byteLength !== 32) {
    throw new RangeError(
      `Expected 32-byte server X25519 private key, got ${input.serverHttpX25519Priv32.byteLength}.`,
    );
  }
  const serverHttpX25519Pub32 =
    input.serverHttpX25519Pub32 ?? x25519.getPublicKey(input.serverHttpX25519Priv32);
  if (serverHttpX25519Pub32.byteLength !== 32) {
    throw new RangeError(
      `Expected 32-byte server X25519 public key, got ${serverHttpX25519Pub32.byteLength}.`,
    );
  }

  if (input.envelope.byteLength < E2EE_MIN_HTTP_REQUEST_ENVELOPE_BYTES) {
    throw new E2eeVerificationError(
      "invalid_envelope",
      `HTTP request envelope too short: expected at least ${E2EE_MIN_HTTP_REQUEST_ENVELOPE_BYTES} bytes, got ${input.envelope.byteLength}.`,
    );
  }
  const versionByte = input.envelope[0];
  if (versionByte !== E2EE_PROTOCOL_VERSION && versionByte !== E2EE_HTTP_BINARY_VERSION) {
    throw new E2eeVerificationError(
      "invalid_envelope",
      `Unsupported E2EE HTTP envelope version: ${versionByte}.`,
    );
  }
  const envelopeVersion: E2eeHttpEnvelopeVersion = versionByte;
  if (input.envelope[1] !== E2EE_HTTP_KIND_REQUEST) {
    throw new E2eeVerificationError(
      "invalid_envelope",
      `Unexpected E2EE HTTP request kind: ${input.envelope[1]}.`,
    );
  }

  const header = input.envelope.subarray(0, E2EE_HTTP_REQUEST_HEADER_BYTES);
  const clientEphPub = input.envelope.subarray(2, 34);
  const requestNonce = input.envelope.slice(34, 50);
  const ciphertextWithTag = input.envelope.subarray(E2EE_HTTP_REQUEST_HEADER_BYTES);

  const sharedSecret = computeX25519SharedSecret(input.serverHttpX25519Priv32, clientEphPub);
  let keys: ReturnType<typeof deriveHttpSealKeys>;
  try {
    keys = deriveHttpSealKeys({
      sharedSecret,
      environmentId: input.environmentId,
      clientEphPub32: clientEphPub,
      serverHttpX25519Pub32,
      requestNonce16: requestNonce,
    });
  } finally {
    sharedSecret.fill(0);
  }

  const plaintext = chacha20Poly1305Open(keys.reqKey, keys.reqNonce, ciphertextWithTag, header);
  keys.reqKey.fill(0);
  keys.reqNonce.fill(0);

  if (plaintext === null) {
    keys.resKey.fill(0);
    keys.resNonce.fill(0);
    throw new E2eeVerificationError(
      "decryption_failed",
      "HTTP request envelope Poly1305 authentication tag verification failed.",
    );
  }

  let request: E2eeHttpRequestPayload;
  try {
    if (envelopeVersion === E2EE_HTTP_BINARY_VERSION) {
      const { metaBytes, bodyBytes } = decodeBinaryHttpFrame(plaintext);
      request = parseHttpRequestMeta(metaBytes, bodyBytes);
    } else {
      request = parseHttpRequestMeta(plaintext);
    }
  } catch (error) {
    keys.resKey.fill(0);
    keys.resNonce.fill(0);
    throw error;
  }

  return {
    request,
    envelopeVersion,
    resKey: keys.resKey,
    resNonce: keys.resNonce,
    requestNonce,
    requestNonceId: encodeBase64Url(requestNonce),
  };
}

export function sealE2eeHttpResponse(input: {
  readonly resKey: Uint8Array;
  readonly resNonce: Uint8Array;
  readonly requestNonce: Uint8Array;
  readonly response: E2eeHttpResponsePayload;
  readonly version?: E2eeHttpEnvelopeVersion | undefined;
}): Uint8Array {
  assertKeyAndNonce(input.resKey, input.resNonce);
  if (input.requestNonce.byteLength !== 16) {
    throw new RangeError(`Expected 16-byte requestNonce, got ${input.requestNonce.byteLength}.`);
  }

  const envelopeVersion: E2eeHttpEnvelopeVersion =
    input.version ??
    (input.response.bodyBytes !== undefined ? E2EE_HTTP_BINARY_VERSION : E2EE_PROTOCOL_VERSION);

  const header = new Uint8Array(E2EE_HTTP_RESPONSE_HEADER_BYTES);
  header[0] = envelopeVersion;
  header[1] = E2EE_HTTP_KIND_RESPONSE;
  header.set(input.requestNonce, 2);

  let plaintext: Uint8Array;
  if (envelopeVersion === E2EE_HTTP_BINARY_VERSION) {
    const rawBody =
      input.response.bodyBytes ??
      (input.response.bodyBase64 !== undefined && input.response.bodyBase64.length > 0
        ? decodeFlexibleBase64(input.response.bodyBase64)
        : EMPTY_BYTES);
    plaintext = encodeBinaryHttpFrame(
      {
        status: input.response.status,
        headers: input.response.headers,
      },
      rawBody,
    );
  } else {
    const bodyBase64 =
      input.response.bodyBase64 ??
      (input.response.bodyBytes !== undefined && input.response.bodyBytes.byteLength > 0
        ? encodeBase64Url(input.response.bodyBytes)
        : undefined);
    const wireResponse = {
      status: input.response.status,
      headers: input.response.headers,
      ...(bodyBase64 !== undefined ? { bodyBase64 } : {}),
    };
    plaintext = utf8ToBytes(JSON.stringify(wireResponse));
  }

  const sealed = chacha20Poly1305Seal(input.resKey, input.resNonce, plaintext, header);

  const envelope = new Uint8Array(E2EE_HTTP_RESPONSE_HEADER_BYTES + sealed.byteLength);
  envelope.set(header, 0);
  envelope.set(sealed, E2EE_HTTP_RESPONSE_HEADER_BYTES);
  return envelope;
}

export function unsealE2eeHttpResponse(input: {
  readonly envelope: Uint8Array;
  readonly resKey: Uint8Array;
  readonly resNonce: Uint8Array;
  readonly expectedRequestNonce: Uint8Array;
}): E2eeHttpResponsePayload {
  assertKeyAndNonce(input.resKey, input.resNonce);
  if (input.expectedRequestNonce.byteLength !== 16) {
    throw new RangeError(
      `Expected 16-byte expectedRequestNonce, got ${input.expectedRequestNonce.byteLength}.`,
    );
  }
  if (input.envelope.byteLength < E2EE_MIN_HTTP_RESPONSE_ENVELOPE_BYTES) {
    throw new E2eeVerificationError(
      "invalid_envelope",
      `HTTP response envelope too short: expected at least ${E2EE_MIN_HTTP_RESPONSE_ENVELOPE_BYTES} bytes, got ${input.envelope.byteLength}.`,
    );
  }
  const versionByte = input.envelope[0];
  if (versionByte !== E2EE_PROTOCOL_VERSION && versionByte !== E2EE_HTTP_BINARY_VERSION) {
    throw new E2eeVerificationError(
      "invalid_envelope",
      `Unsupported E2EE HTTP response envelope version: ${versionByte}.`,
    );
  }
  if (input.envelope[1] !== E2EE_HTTP_KIND_RESPONSE) {
    throw new E2eeVerificationError(
      "invalid_envelope",
      `Unexpected E2EE HTTP response kind: ${input.envelope[1]}.`,
    );
  }

  const header = input.envelope.subarray(0, E2EE_HTTP_RESPONSE_HEADER_BYTES);
  const receivedNonce = input.envelope.subarray(2, E2EE_HTTP_RESPONSE_HEADER_BYTES);
  if (!constantTimeEqual(receivedNonce, input.expectedRequestNonce)) {
    throw new E2eeVerificationError(
      "invalid_envelope",
      "HTTP response envelope requestNonce does not match expected requestNonce.",
    );
  }

  const ciphertextWithTag = input.envelope.subarray(E2EE_HTTP_RESPONSE_HEADER_BYTES);
  const plaintext = chacha20Poly1305Open(input.resKey, input.resNonce, ciphertextWithTag, header);
  if (plaintext === null) {
    throw new E2eeVerificationError(
      "decryption_failed",
      "HTTP response envelope Poly1305 authentication tag verification failed.",
    );
  }

  if (versionByte === E2EE_HTTP_BINARY_VERSION) {
    const { metaBytes, bodyBytes } = decodeBinaryHttpFrame(plaintext);
    return parseHttpResponseMeta(metaBytes, bodyBytes);
  }
  return parseHttpResponseMeta(plaintext);
}
