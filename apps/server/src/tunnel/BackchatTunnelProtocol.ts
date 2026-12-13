export const FRAME_HTTP_REQ_BODY = 0x01;
export const FRAME_HTTP_RES_BODY = 0x02;
export const FRAME_WS_BIN = 0x03;
export const FRAME_WS_TXT = 0x04;
export const FRAME_WS_TXT_BATCH = 0x05;

const FRAME_FLAG_DEFLATE_RAW = 0x80;
const FRAME_TYPE_MASK = 0x7f;

export const COMPRESS_MIN_BYTES = 1024;
export const COMPRESS_MAX_RATIO = 0.92;

export type TunnelLane = "interactive" | "bulk";

export const TUNNEL_LANES: readonly [TunnelLane, TunnelLane] = ["interactive", "bulk"];

export const CLIENT_TUNNEL_CAPABILITIES = "bin-ws-txt,ws-txt-batch,deflate-raw,dual-lane";

export const TUNNEL_CHUNK_BYTES = 64 * 1024;
export const NODE_POP_DOMAIN = "backchat-node-pop-v1";
export const SEALED_WEBHOOK_HEADER = "x-backchat-sealed-webhook";
export const SEALED_WEBHOOK_METHOD_HEADER = "x-backchat-sealed-webhook-method";
export const SEALED_WEBHOOK_HKDF_INFO = "backchat-sealed-webhook-v1";

const INCOMPRESSIBLE_EXACT_MIMES = new Set([
  "application/gzip",
  "application/x-gzip",
  "application/zip",
  "application/zstd",
  "application/br",
  "application/pdf",
]);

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
  const view = new DataView(bytes.buffer, bytes.byteOffset, 5);
  return {
    frameType,
    compressed: (byte0 & FRAME_FLAG_DEFLATE_RAW) !== 0,
    streamId: view.getUint32(1, false),
    payload: bytes.subarray(5),
  };
}

export function encodeWsTextBatch(messages: ReadonlyArray<Uint8Array>): Uint8Array {
  let totalBytes = 0;
  for (const msg of messages) {
    totalBytes += 4 + msg.byteLength;
  }
  const out = new Uint8Array(totalBytes);
  const view = new DataView(out.buffer, out.byteOffset, totalBytes);
  let offset = 0;
  for (const msg of messages) {
    view.setUint32(offset, msg.byteLength >>> 0, false);
    offset += 4;
    out.set(msg, offset);
    offset += msg.byteLength;
  }
  return out;
}

export function decodeWsTextBatch(payload: Uint8Array): Array<Uint8Array> | null {
  const messages: Array<Uint8Array> = [];
  const view = new DataView(payload.buffer, payload.byteOffset, payload.byteLength);
  let offset = 0;
  while (offset < payload.byteLength) {
    if (offset + 4 > payload.byteLength) {
      return null;
    }
    const byteLen = view.getUint32(offset, false);
    offset += 4;
    if (offset + byteLen > payload.byteLength) {
      return null;
    }
    messages.push(payload.subarray(offset, offset + byteLen));
    offset += byteLen;
  }
  return messages;
}

export function isCompressibleContentType(
  contentType: string | null | undefined,
  contentEncoding?: string | null,
): boolean {
  if (contentEncoding) {
    const normalizedEncoding = contentEncoding.trim().toLowerCase();
    if (normalizedEncoding.length > 0 && normalizedEncoding !== "identity") {
      return false;
    }
  }
  if (!contentType) {
    return true;
  }
  const mime = contentType.split(";", 1)[0]?.trim().toLowerCase() ?? "";
  if (mime.length === 0) {
    return true;
  }
  if (mime.startsWith("image/")) {
    return mime === "image/svg+xml";
  }
  if (mime.startsWith("video/") || mime.startsWith("audio/")) {
    return false;
  }
  if (mime.startsWith("font/woff")) {
    return false;
  }
  if (INCOMPRESSIBLE_EXACT_MIMES.has(mime)) {
    return false;
  }
  return true;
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
    } else if (candidate.t === "node_security") {
      const sec = parsed as { popBound?: unknown; webhookSealed?: unknown };
      if (typeof sec.popBound !== "boolean" || typeof sec.webhookSealed !== "boolean") {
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

export function sanitizeLocalRequestPath(rawPath: string): string | null {
  if (!rawPath.startsWith("/") || rawPath.startsWith("//")) {
    return null;
  }
  if (/[\r\n\0]/.test(rawPath)) {
    return null;
  }
  return rawPath;
}
