export const FRAME_HTTP_REQ_BODY = 0x01;
export const FRAME_HTTP_RES_BODY = 0x02;
export const FRAME_WS_BIN = 0x03;

export const TUNNEL_CHUNK_BYTES = 64 * 1024;

export type TunnelHeaderEntry = readonly [name: string, value: string];

export type TunnelControlMessage =
  | { readonly t: "ping"; readonly ts?: number }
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
    const candidate = parsed as { t?: unknown; id?: unknown; ts?: unknown };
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
