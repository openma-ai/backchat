import {
  appendE2eeFingerprintToUrl,
  extractE2eeFingerprintFromUrl,
} from "@t3tools/shared/e2eeChannel";
import { readHostedPairingRequest, readPairingAppLink } from "@t3tools/shared/remote";
import * as Schema from "effect/Schema";
import { msg } from "gt-react-native";

import { m } from "../../i18n/messages";

function isIpLiteral(host: string): boolean {
  try {
    const hostname = new URL(`http://${host}`).hostname.replace(/^\[|\]$/g, "");
    if (hostname.includes(":")) return true;

    const octets = hostname.split(".");
    return (
      octets.length === 4 &&
      octets.every((octet) => /^\d{1,3}$/.test(octet) && Number(octet) <= 255)
    );
  } catch {
    return false;
  }
}

export class PairingQrPayloadEmptyError extends Schema.TaggedError<PairingQrPayloadEmptyError>()(
  "PairingQrPayloadEmptyError",
  {},
) {
  override get message(): string {
    return m(msg("Scanned QR code did not contain a pairing URL."));
  }
}

export function buildPairingUrl(host: string, code: string, e2eeFingerprint?: string): string {
  const h = host.trim();
  const c = code.trim();
  if (!h) return "";
  if (!c) return h;

  const trimmedFp = e2eeFingerprint?.trim() ?? "";

  try {
    const url = new URL(h.includes("://") ? h : `${isIpLiteral(h) ? "http" : "https"}://${h}`);
    // The code goes to the address shown, so a query cannot name another destination.
    url.search = "";
    url.hash = new URLSearchParams([["token", c]]).toString();
    const base = url.toString();
    return trimmedFp.length > 0 ? appendE2eeFingerprintToUrl(base, trimmedFp) : base;
  } catch {
    const base = `${h}#token=${c}`;
    return trimmedFp.length > 0 ? appendE2eeFingerprintToUrl(base, trimmedFp) : base;
  }
}

export function parsePairingUrl(url: string): { host: string; code: string; e2ee?: string } {
  const raw = url.trim();
  if (!raw) return { host: "", code: "" };
  const trimmed = readPairingAppLink(raw) ?? raw;
  const e2ee = extractE2eeFingerprintFromUrl(trimmed) ?? undefined;

  try {
    const parsed = new URL(trimmed);
    const hostedPairingRequest = readHostedPairingRequest(parsed);
    if (hostedPairingRequest) {
      return {
        host: hostedPairingRequest.host.replace(/\/$/, ""),
        code: hostedPairingRequest.token,
        ...(e2ee !== undefined ? { e2ee } : {}),
      };
    }

    const hashParams = new URLSearchParams(parsed.hash.slice(1));
    const hashToken = hashParams.get("token");
    const queryToken = parsed.searchParams.get("token");
    const code = hashToken || queryToken || "";

    parsed.hash = "";
    parsed.search = "";
    parsed.pathname = "/";
    return {
      host: parsed.toString().replace(/\/$/, ""),
      code,
      ...(e2ee !== undefined ? { e2ee } : {}),
    };
  } catch {
    return { host: trimmed, code: "", ...(e2ee !== undefined ? { e2ee } : {}) };
  }
}

export function extractPairingUrlFromQrPayload(payload: string): string {
  const trimmed = payload.trim();
  if (!trimmed) {
    throw new PairingQrPayloadEmptyError({});
  }

  return readPairingAppLink(trimmed) ?? trimmed;
}
