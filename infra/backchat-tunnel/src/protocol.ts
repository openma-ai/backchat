export const FRAME_HTTP_REQ_BODY = 0x01;
export const FRAME_HTTP_RES_BODY = 0x02;
export const FRAME_WS_BIN = 0x03;
export const FRAME_WS_TXT = 0x04;
export const FRAME_WS_TXT_BATCH = 0x05;

export const FRAME_FLAG_DEFLATE_RAW = 0x80;
export const FRAME_TYPE_MASK = 0x7f;

export const COMPRESS_MIN_BYTES = 1024;
export const COMPRESS_MAX_RATIO = 0.92;

export const CAP_BIN_WS_TXT = "bin-ws-txt";
export const CAP_WS_TXT_BATCH = "ws-txt-batch";
export const CAP_DEFLATE_RAW = "deflate-raw";

export const MAX_TUNNEL_BODY_BYTES = 50 * 1024 * 1024;
export const TUNNEL_CHUNK_BYTES = 64 * 1024;

export type TunnelLane = "interactive" | "bulk";
export const TUNNEL_LANES: readonly [TunnelLane, TunnelLane] = ["interactive", "bulk"];

const BULK_HTTP_PATH_PREFIXES = [
  "/assets/",
  "/api/assets/",
  "/attachments/",
  "/files/",
  "/download/",
] as const;

export function parseTunnelLane(value: string | null | undefined): TunnelLane {
  if (typeof value === "string" && value.trim().toLowerCase() === "bulk") {
    return "bulk";
  }
  return "interactive";
}

const E2EE_HTTP_PATHS = new Set(["/api/e2ee/http", "/api/tunnel/e2ee/http"]);

export function selectPreferredLaneForHttp(
  method: string,
  pathname: string,
  laneHint?: string | null,
): TunnelLane {
  const lowerPath = pathname.toLowerCase();
  if (laneHint?.trim().toLowerCase() === "bulk" && E2EE_HTTP_PATHS.has(lowerPath)) {
    return "bulk";
  }
  const upperMethod = method.trim().toUpperCase();
  if (upperMethod !== "GET" && upperMethod !== "HEAD") {
    return "interactive";
  }
  for (const prefix of BULK_HTTP_PATH_PREFIXES) {
    if (lowerPath.startsWith(prefix)) {
      return "bulk";
    }
  }
  return "interactive";
}

export type TunnelHeaderEntry = readonly [name: string, value: string];

export type TunnelControlMessage =
  | { readonly t: "ping"; readonly ts?: number; readonly rttMs?: number }
  | { readonly t: "pong"; readonly ts?: number }
  | {
      readonly t: "http_req";
      readonly id: number;
      readonly method: string;
      readonly path: string;
      readonly headers: ReadonlyArray<TunnelHeaderEntry>;
      readonly hasBody: boolean;
    }
  | { readonly t: "http_req_end"; readonly id: number }
  | {
      readonly t: "http_res";
      readonly id: number;
      readonly status: number;
      readonly headers: ReadonlyArray<TunnelHeaderEntry>;
      readonly hasBody: boolean;
    }
  | { readonly t: "http_res_end"; readonly id: number }
  | { readonly t: "http_res_cancel"; readonly id: number }
  | {
      readonly t: "http_err";
      readonly id: number;
      readonly status?: number;
      readonly message: string;
    }
  | {
      readonly t: "ws_open";
      readonly id: number;
      readonly path: string;
      readonly headers: ReadonlyArray<TunnelHeaderEntry>;
      readonly protocols?: ReadonlyArray<string>;
    }
  | {
      readonly t: "ws_opened";
      readonly id: number;
      readonly protocol?: string;
      readonly headers?: ReadonlyArray<TunnelHeaderEntry>;
    }
  | {
      readonly t: "ws_reject";
      readonly id: number;
      readonly status: number;
      readonly message?: string;
      readonly headers?: ReadonlyArray<TunnelHeaderEntry>;
    }
  | {
      readonly t: "ws_txt";
      readonly id: number;
      readonly data: string;
    }
  | {
      readonly t: "ws_close";
      readonly id: number;
      readonly code?: number;
      readonly reason?: string;
    }
  | {
      readonly t: "security_alert";
      readonly code: "takeover_blocked" | "session_replaced";
      readonly message: string;
      readonly at: number;
    }
  | {
      readonly t: "node_security";
      readonly popBound: boolean;
      readonly webhookSealed: boolean;
    };

export interface DecodedBinaryFrame {
  readonly frameType: number;
  readonly compressed: boolean;
  readonly streamId: number;
  readonly payload: Uint8Array;
}

export function encodeBinaryFrame(
  frameType: number,
  streamId: number,
  payload: Uint8Array,
  compressed = false,
): Uint8Array {
  const out = new Uint8Array(5 + payload.byteLength);
  out[0] = (frameType & FRAME_TYPE_MASK) | (compressed ? FRAME_FLAG_DEFLATE_RAW : 0);
  const view = new DataView(out.buffer, out.byteOffset, 5);
  view.setUint32(1, streamId >>> 0, false);
  out.set(payload, 5);
  return out;
}

export function decodeBinaryFrame(raw: ArrayBuffer | Uint8Array): DecodedBinaryFrame | null {
  const bytes = raw instanceof Uint8Array ? raw : new Uint8Array(raw);
  if (bytes.byteLength < 5) {
    return null;
  }
  const byte0 = bytes[0] ?? 0;
  const frameType = byte0 & FRAME_TYPE_MASK;
  if (frameType < FRAME_HTTP_REQ_BODY || frameType > FRAME_WS_TXT_BATCH) {
    return null;
  }
  const compressed = (byte0 & FRAME_FLAG_DEFLATE_RAW) !== 0;
  const view = new DataView(bytes.buffer, bytes.byteOffset, 5);
  return {
    frameType,
    compressed,
    streamId: view.getUint32(1, false),
    payload: bytes.subarray(5),
  };
}

export function encodeWsTextBatch(messages: ReadonlyArray<Uint8Array>): Uint8Array {
  let totalLength = 0;
  for (const msg of messages) {
    totalLength += 4 + msg.byteLength;
  }
  const out = new Uint8Array(totalLength);
  const view = new DataView(out.buffer, out.byteOffset, out.byteLength);
  let offset = 0;
  for (const msg of messages) {
    view.setUint32(offset, msg.byteLength >>> 0, false);
    out.set(msg, offset + 4);
    offset += 4 + msg.byteLength;
  }
  return out;
}

export function decodeWsTextBatch(payload: Uint8Array): Array<Uint8Array> | null {
  const out: Array<Uint8Array> = [];
  const view = new DataView(payload.buffer, payload.byteOffset, payload.byteLength);
  let offset = 0;
  while (offset < payload.byteLength) {
    if (payload.byteLength - offset < 4) {
      return null;
    }
    const len = view.getUint32(offset, false);
    offset += 4;
    if (len > payload.byteLength - offset) {
      return null;
    }
    out.push(payload.subarray(offset, offset + len));
    offset += len;
  }
  return out;
}

export function parseTunnelCapabilities(headerValue: string | null): Set<string> {
  const caps = new Set<string>();
  if (!headerValue) {
    return caps;
  }
  for (const rawToken of headerValue.split(",")) {
    const token = rawToken.trim().toLowerCase();
    if (token.length > 0) {
      caps.add(token);
    }
  }
  return caps;
}

const NON_COMPRESSIBLE_EXACT_TYPES = new Set([
  "font/woff",
  "font/woff2",
  "application/font-woff",
  "application/font-woff2",
  "application/gzip",
  "application/x-gzip",
  "application/zip",
  "application/zstd",
  "application/br",
  "application/pdf",
]);

export function isCompressibleContentType(
  contentType: string | null,
  contentEncoding?: string | null,
): boolean {
  const encoding = contentEncoding?.trim().toLowerCase() ?? "";
  if (encoding.length > 0 && encoding !== "identity") {
    return false;
  }
  const mime = (contentType ?? "").split(";")[0]?.trim().toLowerCase() ?? "";
  if (mime.length === 0) {
    return true;
  }
  if (mime === "image/svg+xml") {
    return true;
  }
  if (mime.startsWith("image/") || mime.startsWith("video/") || mime.startsWith("audio/")) {
    return false;
  }
  if (NON_COMPRESSIBLE_EXACT_TYPES.has(mime)) {
    return false;
  }
  return true;
}

async function runWebCompressionTransform(
  input: Uint8Array,
  transform: CompressionStream | DecompressionStream,
): Promise<Uint8Array> {
  const writer = transform.writable.getWriter();
  const writePromise = (async () => {
    await writer.write(input as Uint8Array<ArrayBuffer>);
    await writer.close();
  })();
  writePromise.catch(() => {});

  const reader = transform.readable.getReader();
  const chunks: Array<Uint8Array> = [];
  let totalLength = 0;
  while (true) {
    const { done, value } = await reader.read();
    if (done) {
      break;
    }
    if (value && value.byteLength > 0) {
      const bytes = value instanceof Uint8Array ? value : new Uint8Array(value);
      chunks.push(bytes);
      totalLength += bytes.byteLength;
    }
  }
  await writePromise;

  if (chunks.length === 0) {
    return new Uint8Array(0);
  }
  if (chunks.length === 1) {
    return chunks[0]!;
  }
  const out = new Uint8Array(totalLength);
  let offset = 0;
  for (const chunk of chunks) {
    out.set(chunk, offset);
    offset += chunk.byteLength;
  }
  return out;
}

export async function deflateRawWeb(input: Uint8Array): Promise<Uint8Array> {
  return runWebCompressionTransform(input, new CompressionStream("deflate-raw"));
}

export async function inflateRawWeb(input: Uint8Array): Promise<Uint8Array> {
  return runWebCompressionTransform(input, new DecompressionStream("deflate-raw"));
}

export function parseControlMessage(raw: string): TunnelControlMessage | null {
  try {
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null || !("t" in parsed)) {
      return null;
    }
    const candidate = parsed as { t?: unknown; id?: unknown; ts?: unknown; rttMs?: unknown };
    if (typeof candidate.t !== "string") {
      return null;
    }
    if (candidate.t === "http_res_cancel") {
      if (typeof candidate.id !== "number" || !Number.isFinite(candidate.id)) {
        return null;
      }
    } else if (candidate.t === "ping" || candidate.t === "pong") {
      if (
        candidate.ts !== undefined &&
        (typeof candidate.ts !== "number" || !Number.isFinite(candidate.ts))
      ) {
        return null;
      }
      if (
        candidate.t === "ping" &&
        candidate.rttMs !== undefined &&
        (typeof candidate.rttMs !== "number" ||
          !Number.isFinite(candidate.rttMs) ||
          candidate.rttMs < 0)
      ) {
        return null;
      }
    }
    return parsed as TunnelControlMessage;
  } catch {
    return null;
  }
}

export function sanitizeWebSocketCloseCode(code: number | undefined): number {
  if (code === undefined || !Number.isInteger(code)) {
    return 1000;
  }
  if (code === 1000 || (code >= 3000 && code <= 4999)) {
    return code;
  }
  if (code >= 1001 && code <= 1014 && code !== 1004 && code !== 1005 && code !== 1006) {
    return code;
  }
  return 1000;
}

export function parseTunnelSlugFromHost(
  hostHeader: string | null,
  tunnelDomain: string,
  subdomainPrefix: string,
): string | null {
  if (!hostHeader) {
    return null;
  }
  const normalizedHost = hostHeader.trim().toLowerCase().replace(/:\d+$/, "");
  const normalizedDomain = tunnelDomain
    .trim()
    .toLowerCase()
    .replace(/^\.+|\.+$/g, "");
  const normalizedPrefix = subdomainPrefix.trim().toLowerCase();
  const suffix = `.${normalizedDomain}`;
  if (!normalizedHost.endsWith(suffix)) {
    return null;
  }
  const label = normalizedHost.slice(0, -suffix.length);
  if (label.includes(".") || !label.startsWith(normalizedPrefix)) {
    return null;
  }
  const slug = label.slice(normalizedPrefix.length);
  if (!/^[a-z0-9]{16,32}$/.test(slug)) {
    return null;
  }
  return slug;
}

const HOP_BY_HOP_REQUEST_HEADERS = new Set([
  "accept-encoding",
  "connection",
  "keep-alive",
  "proxy-authenticate",
  "proxy-authorization",
  "proxy-connection",
  "te",
  "trailer",
  "transfer-encoding",
  "upgrade",
  "sec-websocket-key",
  "sec-websocket-version",
  "sec-websocket-extensions",
  "sec-websocket-accept",
  "cf-connecting-ip",
  "cf-ipcountry",
  "cf-ray",
  "cf-visitor",
  "cf-worker",
  "x-real-ip",
  "x-forwarded-proto",
  "x-forwarded-host",
]);

const HOP_BY_HOP_RESPONSE_HEADERS = new Set([
  "connection",
  "keep-alive",
  "proxy-authenticate",
  "proxy-authorization",
  "proxy-connection",
  "te",
  "trailer",
  "transfer-encoding",
  "upgrade",
]);

export function extractForwardedRequestHeaders(
  request: Request,
  publicHost: string,
): Array<TunnelHeaderEntry> {
  const out: Array<TunnelHeaderEntry> = [];
  const connectionTokens = new Set(
    (request.headers.get("connection") ?? "")
      .split(",")
      .map((token) => token.trim().toLowerCase())
      .filter((token) => token.length > 0),
  );
  request.headers.forEach((value, rawName) => {
    const name = rawName.toLowerCase();
    if (
      HOP_BY_HOP_REQUEST_HEADERS.has(name) ||
      connectionTokens.has(name) ||
      name === "host" ||
      name === "x-forwarded-for" ||
      name === SEALED_WEBHOOK_HEADER ||
      name === SEALED_WEBHOOK_METHOD_HEADER ||
      name.startsWith("x-backchat-internal-")
    ) {
      return;
    }
    out.push([name, value]);
  });

  out.push(["host", publicHost]);
  out.push(["x-forwarded-proto", "https"]);
  out.push(["x-forwarded-host", publicHost]);
  const clientIp =
    request.headers.get("cf-connecting-ip")?.trim() ||
    request.headers.get("x-forwarded-for")?.split(",")[0]?.trim();
  if (clientIp && clientIp.length > 0) {
    out.push(["x-forwarded-for", clientIp]);
  }
  return out;
}

export function buildWorkerResponseHeaders(entries: ReadonlyArray<TunnelHeaderEntry>): Headers {
  const headers = new Headers();
  for (const [rawName, value] of entries) {
    const name = rawName.toLowerCase();
    if (HOP_BY_HOP_RESPONSE_HEADERS.has(name)) {
      continue;
    }
    headers.append(name, value);
  }
  return headers;
}

export function isNullBodyStatus(status: number): boolean {
  return status === 101 || status === 204 || status === 205 || status === 304;
}

export function isValidSlug(value: string): boolean {
  return /^[a-z0-9]{16,32}$/.test(value);
}

export function extractBearerToken(authorization: string | null): string | null {
  if (!authorization) {
    return null;
  }
  const match = /^Bearer\s+(.+)$/i.exec(authorization.trim());
  const token = match?.[1]?.trim();
  return token && token.length > 0 ? token : null;
}

export async function sha256Hex(value: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", new TextEncoder().encode(value));
  return Array.from(new Uint8Array(digest), (byte) => byte.toString(16).padStart(2, "0")).join("");
}

export async function timingSafeEqualStrings(left: string, right: string): Promise<boolean> {
  const [leftHash, rightHash] = await Promise.all([sha256Hex(left), sha256Hex(right)]);
  let diff = leftHash.length ^ rightHash.length;
  const len = Math.min(leftHash.length, rightHash.length);
  for (let i = 0; i < len; i += 1) {
    diff |= leftHash.charCodeAt(i) ^ rightHash.charCodeAt(i);
  }
  return diff === 0;
}

export const NODE_POP_DOMAIN = "backchat-node-pop-v1";
export const NODE_POP_MAX_SKEW_MS = 60_000;
export const SEALED_WEBHOOK_HEADER = "x-backchat-sealed-webhook";
export const SEALED_WEBHOOK_METHOD_HEADER = "x-backchat-sealed-webhook-method";
export const SEALED_WEBHOOK_CONTENT_TYPE = "application/vnd.backchat.sealed-webhook+json";
export const SEALED_WEBHOOK_HKDF_INFO = "backchat-sealed-webhook-v1";

export interface SealedWebhookEnvelope {
  readonly v: 1;
  readonly epk: string;
  readonly iv: string;
  readonly ct: string;
}

export function encodeBase64Url(bytes: Uint8Array): string {
  if (bytes.byteLength === 0) {
    return "";
  }
  let binary = "";
  const chunkSize = 8192;
  for (let offset = 0; offset < bytes.byteLength; offset += chunkSize) {
    const slice = bytes.subarray(offset, Math.min(offset + chunkSize, bytes.byteLength));
    binary += String.fromCharCode(...slice);
  }
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
}

export function decodeBase64Url(input: string): Uint8Array | null {
  const trimmed = input.trim();
  if (trimmed.length === 0 || !/^[A-Za-z0-9_-]+$/.test(trimmed)) {
    return null;
  }
  const mod = trimmed.length % 4;
  if (mod === 1) {
    return null;
  }
  const padded =
    trimmed.replace(/-/g, "+").replace(/_/g, "/") + (mod === 0 ? "" : "=".repeat(4 - mod));
  try {
    const binary = atob(padded);
    const out = new Uint8Array(binary.length);
    for (let i = 0; i < binary.length; i += 1) {
      out[i] = binary.charCodeAt(i);
    }
    return out;
  } catch {
    return null;
  }
}

export function isValidBase64UrlKey32(value: string): boolean {
  const decoded = decodeBase64Url(value);
  return decoded !== null && decoded.byteLength === 32;
}

export function buildNodePopPayload(input: {
  readonly method: string;
  readonly path: string;
  readonly slug: string;
  readonly environmentId: string;
  readonly ts: number;
  readonly nonce: string;
  readonly instanceId: string;
}): Uint8Array {
  return new TextEncoder().encode(
    [
      NODE_POP_DOMAIN,
      input.method.toUpperCase(),
      input.path,
      input.slug,
      input.environmentId,
      String(input.ts),
      input.nonce,
      input.instanceId,
    ].join("\n"),
  );
}

export async function verifyEd25519PopSignature(input: {
  readonly publicKeyBase64Url: string;
  readonly payload: Uint8Array;
  readonly signatureBase64Url: string;
}): Promise<boolean> {
  const publicKeyBytes = decodeBase64Url(input.publicKeyBase64Url);
  const signatureBytes = decodeBase64Url(input.signatureBase64Url);
  if (!publicKeyBytes || publicKeyBytes.byteLength !== 32) {
    return false;
  }
  if (!signatureBytes || signatureBytes.byteLength !== 64) {
    return false;
  }
  try {
    const key = await crypto.subtle.importKey(
      "raw",
      publicKeyBytes as Uint8Array<ArrayBuffer>,
      { name: "Ed25519" },
      false,
      ["verify"],
    );
    return await crypto.subtle.verify(
      "Ed25519",
      key,
      signatureBytes as Uint8Array<ArrayBuffer>,
      input.payload as Uint8Array<ArrayBuffer>,
    );
  } catch {
    return false;
  }
}

export function buildSealedWebhookAad(slug: string, method: string, path: string): Uint8Array {
  return new TextEncoder().encode(`${slug}\n${method.toUpperCase()}\n${path}`);
}

export async function sealWebhookEnvelope(input: {
  readonly recipientX25519PubKeyBase64Url: string;
  readonly slug: string;
  readonly method: string;
  readonly path: string;
  readonly headers: ReadonlyArray<TunnelHeaderEntry>;
  readonly bodyBytes: Uint8Array;
}): Promise<SealedWebhookEnvelope | null> {
  const recipientPubBytes = decodeBase64Url(input.recipientX25519PubKeyBase64Url);
  if (!recipientPubBytes || recipientPubBytes.byteLength !== 32) {
    return null;
  }
  try {
    const recipientKey = await crypto.subtle.importKey(
      "raw",
      recipientPubBytes as Uint8Array<ArrayBuffer>,
      { name: "X25519" },
      false,
      [],
    );
    const ephemeral = (await crypto.subtle.generateKey({ name: "X25519" }, true, [
      "deriveBits",
    ])) as CryptoKeyPair;
    const epkRaw = new Uint8Array(await crypto.subtle.exportKey("raw", ephemeral.publicKey));
    const sharedBits = await crypto.subtle.deriveBits(
      { name: "X25519", public: recipientKey },
      ephemeral.privateKey,
      256,
    );
    const hkdfKey = await crypto.subtle.importKey("raw", sharedBits, "HKDF", false, ["deriveKey"]);
    const aesKey = await crypto.subtle.deriveKey(
      {
        name: "HKDF",
        hash: "SHA-256",
        salt: epkRaw as Uint8Array<ArrayBuffer>,
        info: new TextEncoder().encode(SEALED_WEBHOOK_HKDF_INFO),
      },
      hkdfKey,
      { name: "AES-GCM", length: 256 },
      false,
      ["encrypt"],
    );
    const iv = new Uint8Array(12);
    crypto.getRandomValues(iv);
    const bodyB64 = encodeBase64Url(input.bodyBytes);
    const plaintext = new TextEncoder().encode(
      JSON.stringify({
        headers: input.headers,
        bodyB64Url: bodyB64,
      }),
    );
    const aad = buildSealedWebhookAad(input.slug, input.method, input.path);
    const ciphertext = new Uint8Array(
      await crypto.subtle.encrypt(
        {
          name: "AES-GCM",
          iv: iv as Uint8Array<ArrayBuffer>,
          additionalData: aad as Uint8Array<ArrayBuffer>,
        },
        aesKey,
        plaintext as Uint8Array<ArrayBuffer>,
      ),
    );
    return {
      v: 1,
      epk: encodeBase64Url(epkRaw),
      iv: encodeBase64Url(iv),
      ct: encodeBase64Url(ciphertext),
    };
  } catch {
    return null;
  }
}

export function randomBase64Url(byteLength: number): string {
  const bytes = new Uint8Array(byteLength);
  crypto.getRandomValues(bytes);
  let binary = "";
  for (const byte of bytes) {
    binary += String.fromCharCode(byte);
  }
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
}

const SLUG_ALPHABET = "0123456789abcdefghijklmnopqrstuvwxyz";

export function randomSlug(length = 20): string {
  const out: Array<string> = [];
  const limit = 256 - (256 % SLUG_ALPHABET.length);
  const buf = new Uint8Array(length * 2);
  while (out.length < length) {
    crypto.getRandomValues(buf);
    for (const byte of buf) {
      if (byte < limit) {
        out.push(SLUG_ALPHABET[byte % SLUG_ALPHABET.length]!);
        if (out.length === length) {
          break;
        }
      }
    }
  }
  return out.join("");
}

export type TunnelLocationHint =
  | "apac"
  | "wnam"
  | "enam"
  | "weur"
  | "eeur"
  | "sam"
  | "oc"
  | "afr"
  | "me";

export const VALID_LOCATION_HINTS: ReadonlySet<TunnelLocationHint> = new Set<TunnelLocationHint>([
  "apac",
  "wnam",
  "enam",
  "weur",
  "eeur",
  "sam",
  "oc",
  "afr",
  "me",
]);

export function isValidLocationHint(value: unknown): value is TunnelLocationHint {
  return typeof value === "string" && VALID_LOCATION_HINTS.has(value as TunnelLocationHint);
}

const MIDDLE_EAST_COUNTRIES = new Set([
  "AE",
  "BH",
  "CY",
  "EG",
  "IL",
  "IQ",
  "IR",
  "JO",
  "KW",
  "LB",
  "OM",
  "PS",
  "QA",
  "SA",
  "SY",
  "TR",
  "YE",
]);

const OCEANIA_COUNTRIES = new Set([
  "AU",
  "FJ",
  "GU",
  "NC",
  "NZ",
  "PF",
  "PG",
  "SB",
  "TO",
  "VU",
  "WS",
]);

const EASTERN_EUROPE_COUNTRIES = new Set([
  "AL",
  "BA",
  "BG",
  "BY",
  "CZ",
  "EE",
  "GR",
  "HR",
  "HU",
  "LT",
  "LV",
  "MD",
  "ME",
  "MK",
  "PL",
  "RO",
  "RS",
  "RU",
  "SI",
  "SK",
  "UA",
  "XK",
]);

const WESTERN_EUROPE_COUNTRIES = new Set([
  "AD",
  "AT",
  "BE",
  "CH",
  "DE",
  "DK",
  "ES",
  "FI",
  "FR",
  "GB",
  "IE",
  "IS",
  "IT",
  "LI",
  "LU",
  "MC",
  "MT",
  "NL",
  "NO",
  "PT",
  "SE",
  "SM",
]);

const NORTH_AMERICA_COUNTRIES = new Set(["CA", "MX", "US"]);

const APAC_COUNTRIES = new Set([
  "BD",
  "BN",
  "CN",
  "HK",
  "ID",
  "IN",
  "JP",
  "KH",
  "KR",
  "KZ",
  "LA",
  "LK",
  "MM",
  "MN",
  "MO",
  "MY",
  "NP",
  "PH",
  "PK",
  "SG",
  "TH",
  "TW",
  "UZ",
  "VN",
]);

const SOUTH_AMERICA_COUNTRIES = new Set([
  "AR",
  "BO",
  "BR",
  "CL",
  "CO",
  "EC",
  "GY",
  "PE",
  "PY",
  "SR",
  "UY",
  "VE",
]);

const AFRICA_COUNTRIES = new Set([
  "AO",
  "BW",
  "CI",
  "CM",
  "DZ",
  "ET",
  "GH",
  "KE",
  "MA",
  "MZ",
  "NA",
  "NG",
  "RW",
  "SN",
  "TN",
  "TZ",
  "UG",
  "ZA",
  "ZW",
]);

export function deriveLocationHint(
  cf?: { continent?: string; country?: string; longitude?: string | number } | null,
): TunnelLocationHint | undefined {
  if (!cf) {
    return undefined;
  }
  const continent = typeof cf.continent === "string" ? cf.continent.trim().toUpperCase() : "";
  const country = typeof cf.country === "string" ? cf.country.trim().toUpperCase() : "";
  const lon =
    typeof cf.longitude === "number"
      ? cf.longitude
      : typeof cf.longitude === "string" && cf.longitude.trim().length > 0
        ? Number(cf.longitude)
        : Number.NaN;

  if (country && MIDDLE_EAST_COUNTRIES.has(country)) {
    return "me";
  }
  if (continent === "OC" || (country && OCEANIA_COUNTRIES.has(country))) {
    return "oc";
  }
  if (country && EASTERN_EUROPE_COUNTRIES.has(country)) {
    return "eeur";
  }

  switch (continent) {
    case "AS":
      return "apac";
    case "AF":
      return "afr";
    case "SA":
      return "sam";
    case "NA":
      if (Number.isFinite(lon)) {
        return lon < -100 ? "wnam" : "enam";
      }
      return "enam";
    case "EU":
      if (Number.isFinite(lon) && lon >= 15) {
        return "eeur";
      }
      return "weur";
    default:
      break;
  }

  if (country) {
    if (NORTH_AMERICA_COUNTRIES.has(country)) {
      if (Number.isFinite(lon)) {
        return lon < -100 ? "wnam" : "enam";
      }
      return "enam";
    }
    if (APAC_COUNTRIES.has(country)) {
      return "apac";
    }
    if (WESTERN_EUROPE_COUNTRIES.has(country)) {
      return "weur";
    }
    if (SOUTH_AMERICA_COUNTRIES.has(country)) {
      return "sam";
    }
    if (AFRICA_COUNTRIES.has(country)) {
      return "afr";
    }
  }

  return undefined;
}

const EDGE_CORS_PREFLIGHT_PATHS = new Set([
  "/.well-known/t3/environment",
  "/api/e2ee/http",
  "/api/tunnel/e2ee/http",
]);

const EDGE_CORS_ALLOWED_METHODS = "GET, HEAD, POST, OPTIONS";
const EDGE_CORS_ALLOWED_HEADERS =
  "authorization, b3, traceparent, content-type, content-encoding, dpop, if-none-match, if-modified-since, x-backchat-lane, x-t3-orchestration-protocol";
const EDGE_CORS_EXPOSED_HEADERS = "etag";

/**
 * Answers browser CORS preflights for public tunnel discovery and E2EE envelope routes at the edge
 * so momentary host reconnects do not turn preflight requests into 503 tunnel_offline errors.
 */
export function maybeHandleEdgeCorsPreflight(request: Request, pathname: string): Response | null {
  if (request.method.toUpperCase() !== "OPTIONS") {
    return null;
  }
  if (request.headers.get("upgrade")?.toLowerCase() === "websocket") {
    return null;
  }
  if (!EDGE_CORS_PREFLIGHT_PATHS.has(pathname)) {
    return null;
  }
  return new Response(null, {
    status: 204,
    headers: {
      "access-control-allow-origin": "*",
      "access-control-allow-methods": EDGE_CORS_ALLOWED_METHODS,
      "access-control-allow-headers": EDGE_CORS_ALLOWED_HEADERS,
      "access-control-expose-headers": EDGE_CORS_EXPOSED_HEADERS,
      "access-control-max-age": "600",
      "x-backchat-edge-preflight": "1",
    },
  });
}
