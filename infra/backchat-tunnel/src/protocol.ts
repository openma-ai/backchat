export const FRAME_HTTP_REQ_BODY = 0x01;
export const FRAME_HTTP_RES_BODY = 0x02;
export const FRAME_WS_BIN = 0x03;

export const MAX_TUNNEL_BODY_BYTES = 50 * 1024 * 1024;
export const TUNNEL_CHUNK_BYTES = 64 * 1024;

export type TunnelHeaderEntry = readonly [name: string, value: string];

export type TunnelControlMessage =
  | { readonly t: "ping"; readonly ts: number }
  | { readonly t: "pong"; readonly ts: number }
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
    };

export interface DecodedBinaryFrame {
  readonly frameType: number;
  readonly streamId: number;
  readonly payload: Uint8Array;
}

export function encodeBinaryFrame(
  frameType: number,
  streamId: number,
  payload: Uint8Array,
): Uint8Array {
  const out = new Uint8Array(5 + payload.byteLength);
  out[0] = frameType & 0xff;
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
  const view = new DataView(bytes.buffer, bytes.byteOffset, 5);
  return {
    frameType: bytes[0] ?? 0,
    streamId: view.getUint32(1, false),
    payload: bytes.subarray(5),
  };
}

export function parseControlMessage(raw: string): TunnelControlMessage | null {
  try {
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null || !("t" in parsed)) {
      return null;
    }
    const candidate = parsed as { t?: unknown };
    if (typeof candidate.t !== "string") {
      return null;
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
      name === "x-forwarded-for"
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
