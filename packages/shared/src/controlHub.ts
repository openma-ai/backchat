/**
 * Swappable Backchat Control Hub Wire Protocol v1 + Host-Side Egress Hygiene.
 *
 * Zero Node-only or Cloudflare-only dependencies: runs identically in Backchat
 * server (Node), Cloudflare Workers + Durable Objects, self-hosted Node hubs,
 * browsers, and mobile clients.
 */

export const CONTROL_HUB_PROTOCOL_VERSION = 1 as const;
export const CONTROL_HUB_MAX_FRAME_BYTES = 64 * 1024;
const CONTROL_HUB_DEFAULT_TEXT_CAP_CHARS = 8_000;

export type ControlHubEgressLevel = "text-only" | "text-and-summary" | "full-session";
export type ControlHubAccessMode = "read-only" | "chat-only";

export type ControlHubMethod =
  | "projects.list"
  | "threads.list"
  | "threads.read"
  | "threads.launch"
  | "threads.send"
  | "threads.interrupt"
  | "pendingRequests.respond";

const MUTATING_METHODS: ReadonlySet<ControlHubMethod> = new Set<ControlHubMethod>([
  "threads.launch",
  "threads.send",
  "threads.interrupt",
  "pendingRequests.respond",
]);

function isControlHubMutatingMethod(method: ControlHubMethod): boolean {
  return MUTATING_METHODS.has(method);
}

export function isControlHubMethodAllowed(
  method: ControlHubMethod,
  accessMode: ControlHubAccessMode,
): boolean {
  if (accessMode === "read-only" && isControlHubMutatingMethod(method)) {
    return false;
  }
  return true;
}

export interface ControlHubNodeMeta {
  readonly nodeId: string;
  readonly label: string;
  readonly platform: string;
  readonly egressLevel: ControlHubEgressLevel;
  readonly accessMode: ControlHubAccessMode;
  readonly dlpEnabled: boolean;
  readonly maboxAvailable: boolean;
  readonly connectedAtMs: number;
  readonly lastSeenAtMs: number;
}

export interface ControlHubProjectSummary {
  readonly id: string;
  readonly title: string;
  readonly defaultEnvMode: string | null;
}

export interface ControlHubThreadSummary {
  readonly id: string;
  readonly projectId: string;
  readonly title: string;
  readonly status: string;
  readonly updatedAt: string;
  readonly pendingRequestCount: number;
  readonly isMabox: boolean;
}

export interface ControlHubMessageSummary {
  readonly id: string;
  readonly role: "user" | "assistant" | "system" | "tool";
  readonly text: string;
  readonly createdAt: string;
}

export interface ControlHubPendingRequestSummary {
  readonly requestId: string;
  readonly threadId: string;
  readonly threadTitle: string;
  readonly kind: string;
  readonly prompt: string;
  readonly options: ReadonlyArray<string>;
}

export interface ControlHubThreadDetail {
  readonly thread: ControlHubThreadSummary;
  readonly messages: ReadonlyArray<ControlHubMessageSummary>;
  readonly pendingRequests: ReadonlyArray<ControlHubPendingRequestSummary>;
  readonly egressLevel: ControlHubEgressLevel;
  readonly redactionCount: number;
}

export interface ControlHubNodeEvent {
  readonly eventType:
    | "thread.completed"
    | "thread.failed"
    | "pending_request.created"
    | "pending_request.resolved";
  readonly nodeId: string;
  readonly nodeLabel: string;
  readonly threadId: string;
  readonly threadTitle: string;
  readonly summary: string;
  readonly requestId?: string | undefined;
  readonly options?: ReadonlyArray<string> | undefined;
  readonly timestampMs: number;
}

export type NodeToHubFrame =
  | {
      readonly v: 1;
      readonly t: "node.hello";
      readonly node: Omit<ControlHubNodeMeta, "connectedAtMs" | "lastSeenAtMs">;
    }
  | {
      readonly v: 1;
      readonly t: "node.rpc.res";
      readonly id: string;
      readonly ok: true;
      readonly result: unknown;
      readonly redactionCount: number;
    }
  | {
      readonly v: 1;
      readonly t: "node.rpc.res";
      readonly id: string;
      readonly ok: false;
      readonly error: string;
      readonly code: "forbidden" | "not_found" | "bad_request" | "internal";
    }
  | {
      readonly v: 1;
      readonly t: "node.event";
      readonly event: ControlHubNodeEvent;
    }
  | {
      readonly v: 1;
      readonly t: "ping";
      readonly ts: number;
    }
  | {
      readonly v: 1;
      readonly t: "pong";
      readonly ts: number;
    };

export type HubToNodeFrame =
  | {
      readonly v: 1;
      readonly t: "hub.welcome";
      readonly hubName: string;
      readonly acceptedAtMs: number;
    }
  | {
      readonly v: 1;
      readonly t: "hub.rpc.req";
      readonly id: string;
      readonly method: ControlHubMethod;
      readonly params: Readonly<Record<string, unknown>>;
    }
  | {
      readonly v: 1;
      readonly t: "hub.kick";
      readonly reason: string;
    }
  | {
      readonly v: 1;
      readonly t: "ping";
      readonly ts: number;
    }
  | {
      readonly v: 1;
      readonly t: "pong";
      readonly ts: number;
    };

export type ControlHubWireFrame = NodeToHubFrame | HubToNodeFrame;

const textEncoder = new TextEncoder();

export function encodeControlHubFrame(frame: ControlHubWireFrame): string {
  const serialized = JSON.stringify(frame);
  const byteLength = textEncoder.encode(serialized).byteLength;
  if (byteLength > CONTROL_HUB_MAX_FRAME_BYTES) {
    throw new Error(
      `Control Hub frame exceeds ${CONTROL_HUB_MAX_FRAME_BYTES} byte limit (got ${byteLength} bytes).`,
    );
  }
  return serialized;
}

export function decodeControlHubFrame(raw: unknown): ControlHubWireFrame | null {
  if (typeof raw !== "string") return null;
  if (textEncoder.encode(raw).byteLength > CONTROL_HUB_MAX_FRAME_BYTES) return null;
  try {
    const parsed: unknown = JSON.parse(raw);
    if (parsed === null || typeof parsed !== "object" || Array.isArray(parsed)) return null;
    const record = parsed as Record<string, unknown>;
    if (record.v !== CONTROL_HUB_PROTOCOL_VERSION || typeof record.t !== "string") return null;
    return parsed as ControlHubWireFrame;
  } catch {
    return null;
  }
}

export function normalizeControlHubWsUrl(rawUrl: string, role: "node" | "console"): string | null {
  const trimmed = rawUrl.trim();
  if (!trimmed) return null;
  try {
    const parsed = new URL(trimmed);
    if (parsed.protocol === "http:") {
      parsed.protocol = "ws:";
    } else if (parsed.protocol === "https:") {
      parsed.protocol = "wss:";
    } else if (parsed.protocol !== "ws:" && parsed.protocol !== "wss:") {
      return null;
    }
    const basePath = parsed.pathname.replace(/\/+$/u, "");
    const suffix = role === "node" ? "/v1/node" : "/v1/console";
    parsed.pathname = basePath.endsWith(suffix) ? basePath : `${basePath}${suffix}`;
    return parsed.toString();
  } catch {
    return null;
  }
}

const SENSITIVE_FILE_PATTERNS: ReadonlyArray<RegExp> = [
  /(?:^|\/)\.env(?:\.[^/]+)?$/iu,
  /\.pem$/iu,
  /\.key$/iu,
  /\.p12$/iu,
  /\.pfx$/iu,
  /(?:^|\/)id_(?:rsa|ed25519|ecdsa)$/iu,
  /(?:^|\/)credentials(?:\.json)?$/iu,
  /(?:^|\/)secrets?\.(?:json|ya?ml|toml)$/iu,
];

export function isSensitiveFilePath(filePath: string): boolean {
  const normalized = filePath.replaceAll("\\", "/").trim();
  return SENSITIVE_FILE_PATTERNS.some((pattern) => pattern.test(normalized));
}

const DATA_URL_PATTERN = /data:[a-zA-Z0-9.+/-]+;base64,[A-Za-z0-9+/=]{16,}/gu;
const LONG_BASE64_TOKEN_PATTERN =
  /(?<![A-Za-z0-9+/=_-])[A-Za-z0-9+/]{240,}={0,2}(?![A-Za-z0-9+/=_-])/gu;
const PEM_PRIVATE_KEY_PATTERN =
  /-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----/gu;

const SECRET_PATTERNS: ReadonlyArray<RegExp> = [
  // OpenAI / Anthropic / Stripe-like keys
  /\bsk-(?:proj-|ant-[a-z0-9-]+-)?[A-Za-z0-9_-]{20,}\b/gu,
  // GitHub tokens
  /\b(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{20,}\b/gu,
  /\bgithub_pat_[A-Za-z0-9_]{20,}\b/gu,
  // Slack tokens
  /\bxox[baprs]-[A-Za-z0-9-]{16,}\b/gu,
  // AWS access key IDs
  /\bAKIA[0-9A-Z]{16}\b/gu,
  // Google API keys
  /\bAIza[0-9A-Za-z_-]{35}\b/gu,
  // JWTs
  /\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b/gu,
  // Authorization: Bearer <token>
  /\bBearer\s+[A-Za-z0-9._~+/=-]{16,}\b/giu,
  // Embedded URL credentials (postgres://user:pass@host)
  /(\b(?:https?|postgres(?:ql)?|mysql|redis|mongodb(?:\+srv)?):\/\/[^:\s/@]+:)([^@\s/]+)(@)/giu,
  // KEY=value style secrets
  /(\b[A-Z0-9_]*(?:API_KEY|SECRET|PASSWORD|PASSWD|PRIVATE_KEY|ACCESS_TOKEN|AUTH_TOKEN)\s*[:=]\s*["']?)([^\s"',;]{8,})(["']?)/giu,
];

const HOME_PATH_PATTERNS: ReadonlyArray<RegExp> = [
  /\/Users\/[A-Za-z0-9._-]+(?=\/|\b)/gu,
  /\/home\/[A-Za-z0-9._-]+(?=\/|\b)/gu,
  /[A-Za-z]:\\Users\\[A-Za-z0-9._-]+(?=\\|\b)/gu,
];

export interface ScrubOutboundOptions {
  readonly dlpEnabled: boolean;
  readonly stripBinary: boolean;
  readonly scrubPaths?: boolean | undefined;
  readonly workspaceRoots?: ReadonlyArray<string> | undefined;
  readonly maxChars?: number | undefined;
}

export interface ScrubOutboundResult {
  readonly text: string;
  readonly redactionCount: number;
  readonly strippedBinary: boolean;
}

function escapeRegExp(value: string): string {
  return value.replaceAll(/[.*+?^${}()|[\]\\]/gu, "\\$&");
}

export function scrubOutboundText(
  rawText: string,
  options: ScrubOutboundOptions,
): ScrubOutboundResult {
  let text = rawText;
  let redactionCount = 0;
  let strippedBinary = false;

  if (options.stripBinary) {
    text = text.replaceAll(DATA_URL_PATTERN, () => {
      strippedBinary = true;
      redactionCount += 1;
      return "[BINARY_STRIPPED]";
    });
    text = text.replaceAll(LONG_BASE64_TOKEN_PATTERN, () => {
      strippedBinary = true;
      redactionCount += 1;
      return "[BINARY_STRIPPED]";
    });
  }

  if (options.dlpEnabled) {
    text = text.replaceAll(PEM_PRIVATE_KEY_PATTERN, () => {
      redactionCount += 1;
      return "[REDACTED_PRIVATE_KEY]";
    });

    for (const pattern of SECRET_PATTERNS) {
      text = text.replaceAll(pattern, (...args) => {
        redactionCount += 1;
        // Group-preserving replacements for URL credentials and KEY=value patterns
        if (args.length >= 6 && typeof args[1] === "string" && typeof args[3] === "string") {
          return `${args[1]}[REDACTED]${args[3]}`;
        }
        return "[REDACTED]";
      });
    }
  }

  if (options.scrubPaths !== false) {
    const roots = [...(options.workspaceRoots ?? [])]
      .map((root) => root.trim().replace(/\/+$/u, ""))
      .filter((root) => root.length > 1)
      .sort((a, b) => b.length - a.length);

    for (const root of roots) {
      if (text.includes(root)) {
        text = text.replaceAll(new RegExp(escapeRegExp(root), "gu"), "<workspace>");
      }
    }
    for (const pattern of HOME_PATH_PATTERNS) {
      text = text.replaceAll(pattern, "~");
    }
  }

  const cap = options.maxChars ?? CONTROL_HUB_DEFAULT_TEXT_CAP_CHARS;
  if (cap > 0 && text.length > cap) {
    text = `${text.slice(0, Math.max(0, cap - 16))}… [truncated]`;
  }

  return { text, redactionCount, strippedBinary };
}

export function sanitizeToolItemForEgress(input: {
  readonly toolName: string;
  readonly summary?: string | undefined;
  readonly detailText?: string | undefined;
  readonly filePaths?: ReadonlyArray<string> | undefined;
  readonly egressLevel: ControlHubEgressLevel;
  readonly dlpEnabled: boolean;
  readonly workspaceRoots?: ReadonlyArray<string> | undefined;
}): ScrubOutboundResult {
  const safeFiles = (input.filePaths ?? []).map((path) =>
    isSensitiveFilePath(path) ? "[sensitive-file]" : (path.split(/[\\/]/u).at(-1) ?? path),
  );
  const fileSuffix = safeFiles.length > 0 ? ` (${safeFiles.slice(0, 4).join(", ")})` : "";
  const header = `[Tool: ${input.toolName}${fileSuffix}]`;

  if (input.egressLevel === "text-only") {
    const shortLine = input.summary ? `${header} ${input.summary}` : header;
    return scrubOutboundText(shortLine, {
      dlpEnabled: input.dlpEnabled,
      stripBinary: true,
      scrubPaths: true,
      workspaceRoots: input.workspaceRoots,
      maxChars: 240,
    });
  }

  const containsSensitive = (input.filePaths ?? []).some(isSensitiveFilePath);
  if (containsSensitive) {
    return {
      text: `${header} [hidden: sensitive file path]`,
      redactionCount: 1,
      strippedBinary: false,
    };
  }

  const maxChars = input.egressLevel === "text-and-summary" ? 2_000 : 8_000;
  const combined = input.detailText
    ? `${header}\n${input.detailText}`
    : input.summary
      ? `${header} ${input.summary}`
      : header;
  return scrubOutboundText(combined, {
    dlpEnabled: input.dlpEnabled,
    stripBinary: true,
    scrubPaths: true,
    workspaceRoots: input.workspaceRoots,
    maxChars,
  });
}

export interface ControlHubE2eeEnvelope {
  readonly v: 1;
  readonly alg: "ECDH-P256-AES256GCM";
  readonly iv: string;
  readonly ct: string;
}

function bytesToBase64(bytes: Uint8Array): string {
  let binary = "";
  for (const byte of bytes) {
    binary += String.fromCharCode(byte);
  }
  return btoa(binary);
}

function base64ToBytes(encoded: string): Uint8Array<ArrayBuffer> {
  const binary = atob(encoded);
  const buffer = new ArrayBuffer(binary.length);
  const bytes = new Uint8Array(buffer);
  for (let idx = 0; idx < binary.length; idx += 1) {
    bytes[idx] = binary.charCodeAt(idx);
  }
  return bytes;
}

export type ControlHubCryptoKey = Awaited<ReturnType<typeof crypto.subtle.deriveKey>>;

export interface ControlHubJsonWebKey {
  readonly alg?: string;
  readonly crv?: string;
  readonly d?: string;
  readonly ext?: boolean;
  readonly key_ops?: string[];
  readonly kty?: string;
  readonly x?: string;
  readonly y?: string;
}

export async function generateControlHubE2eeKeyPair(): Promise<{
  readonly privateKey: ControlHubCryptoKey;
  readonly publicKeyJwk: ControlHubJsonWebKey;
}> {
  const pair = await crypto.subtle.generateKey({ name: "ECDH", namedCurve: "P-256" }, true, [
    "deriveBits",
  ]);
  const publicKeyJwk = await crypto.subtle.exportKey("jwk", pair.publicKey);
  return { privateKey: pair.privateKey, publicKeyJwk };
}

export async function deriveControlHubSharedAesKey(
  localPrivateKey: ControlHubCryptoKey,
  remotePublicKeyJwk: ControlHubJsonWebKey,
  saltContext: string,
): Promise<ControlHubCryptoKey> {
  const remotePublicKey = await crypto.subtle.importKey(
    "jwk",
    remotePublicKeyJwk,
    { name: "ECDH", namedCurve: "P-256" },
    false,
    [],
  );
  const sharedBits = await crypto.subtle.deriveBits(
    { name: "ECDH", public: remotePublicKey },
    localPrivateKey,
    256,
  );
  const hkdfKey = await crypto.subtle.importKey("raw", sharedBits, "HKDF", false, ["deriveKey"]);
  return crypto.subtle.deriveKey(
    {
      name: "HKDF",
      hash: "SHA-256",
      salt: textEncoder.encode("backchat-control-hub-v1"),
      info: textEncoder.encode(saltContext),
    },
    hkdfKey,
    { name: "AES-GCM", length: 256 },
    false,
    ["encrypt", "decrypt"],
  );
}

export async function encryptControlHubE2eeText(
  aesKey: ControlHubCryptoKey,
  plaintext: string,
): Promise<ControlHubE2eeEnvelope> {
  const iv = crypto.getRandomValues(new Uint8Array(12));
  const ciphertext = await crypto.subtle.encrypt(
    { name: "AES-GCM", iv },
    aesKey,
    textEncoder.encode(plaintext),
  );
  return {
    v: 1,
    alg: "ECDH-P256-AES256GCM",
    iv: bytesToBase64(iv),
    ct: bytesToBase64(new Uint8Array(ciphertext)),
  };
}

export async function decryptControlHubE2eeText(
  aesKey: ControlHubCryptoKey,
  envelope: ControlHubE2eeEnvelope,
): Promise<string> {
  const iv = base64ToBytes(envelope.iv);
  const ct = base64ToBytes(envelope.ct);
  const plaintext = await crypto.subtle.decrypt({ name: "AES-GCM", iv }, aesKey, ct);
  return new TextDecoder().decode(plaintext);
}
