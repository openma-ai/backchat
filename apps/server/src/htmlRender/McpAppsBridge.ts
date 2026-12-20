// oxlint-disable effecttsgo/node-builtin-import -- Uses node:crypto for unguessable document identifiers.
import * as NodeCrypto from "node:crypto";

import * as DateTime from "effect/DateTime";
import * as Schema from "effect/Schema";

const MCP_APP_PROTOCOL_VERSION = "2026-01-26";

const MCP_APP_ALLOWED_METHODS = new Set<string>([
  "ui/initialize",
  "ui/notifications/initialized",
  "ui/notifications/size-changed",
  "ui/open-link",
  "ui/request-display-mode",
  "ui/message",
  "tools/call",
  "resources/read",
  "ping",
]);

export const McpAppCspConfig = Schema.Struct({
  connectDomains: Schema.optionalKey(Schema.Array(Schema.String)),
  resourceDomains: Schema.optionalKey(Schema.Array(Schema.String)),
  frameDomains: Schema.optionalKey(Schema.Array(Schema.String)),
});
export type McpAppCspConfig = typeof McpAppCspConfig.Type;

export const McpAppRegisterDocumentInput = Schema.Struct({
  resourceUri: Schema.String,
  title: Schema.optionalKey(Schema.String),
  html: Schema.String,
  serverId: Schema.optionalKey(Schema.String),
  allowedTools: Schema.optionalKey(Schema.Array(Schema.String)),
  csp: Schema.optionalKey(McpAppCspConfig),
});
export type McpAppRegisterDocumentInput = typeof McpAppRegisterDocumentInput.Type;

export interface StoredMcpAppDocument {
  readonly docId: string;
  readonly resourceUri: string;
  readonly title: string;
  readonly html: string;
  readonly cspHeader: string;
  readonly serverId: string | null;
  readonly allowedTools: ReadonlySet<string>;
  readonly createdAtMs: number;
}

const MAX_DOCUMENTS = 128;
const MAX_HTML_BYTES = 2 * 1024 * 1024;
const DOCUMENT_TTL_MS = 60 * 60 * 1000;

/** Extracts and validates a `ui://` resource URI from an MCP tool's `_meta` descriptor. */
export function extractMcpAppResourceUri(meta: unknown): string | null {
  if (!meta || typeof meta !== "object") return null;
  const record = meta as Record<string, unknown>;
  const uiRecord =
    record.ui && typeof record.ui === "object" ? (record.ui as Record<string, unknown>) : null;
  const candidate =
    typeof uiRecord?.resourceUri === "string"
      ? uiRecord.resourceUri
      : typeof record["ui/resourceUri"] === "string"
        ? record["ui/resourceUri"]
        : null;
  if (!candidate) return null;
  const trimmed = candidate.trim();
  return /^ui:\/\/[a-zA-Z0-9._~:/?#[\]@!$&'()*+,;=%-]+$/.test(trimmed) ? trimmed : null;
}

function sanitizeCspOrigins(domains: ReadonlyArray<string> | undefined): ReadonlyArray<string> {
  if (!domains) return [];
  const valid: string[] = [];
  for (const domain of domains) {
    const trimmed = domain.trim();
    if (/^https:\/\/[a-zA-Z0-9.-]+(?::\d+)?$/.test(trimmed)) {
      valid.push(trimmed);
    }
  }
  return valid;
}

/** Builds a strict fail-closed Content-Security-Policy header for a sandboxed MCP App document. */
export function buildMcpAppCspHeader(csp: McpAppCspConfig | undefined): string {
  const connectOrigins = sanitizeCspOrigins(csp?.connectDomains);
  const resourceOrigins = sanitizeCspOrigins(csp?.resourceDomains);
  const frameOrigins = sanitizeCspOrigins(csp?.frameDomains);

  const connectSrc = ["'none'", ...connectOrigins].filter(
    (entry, idx, arr) => !(entry === "'none'" && arr.length > 1),
  );
  const imgSrc = ["'self'", "data:", "blob:", ...resourceOrigins];
  const fontSrc = ["'self'", "data:", ...resourceOrigins];
  const mediaSrc = ["'self'", "data:", "blob:", ...resourceOrigins];
  const frameSrc = frameOrigins.length > 0 ? frameOrigins : ["'none'"];

  return [
    "default-src 'none'",
    "script-src 'unsafe-inline'",
    "style-src 'unsafe-inline'",
    `img-src ${imgSrc.join(" ")}`,
    `font-src ${fontSrc.join(" ")}`,
    `media-src ${mediaSrc.join(" ")}`,
    `connect-src ${connectSrc.join(" ")}`,
    `frame-src ${frameSrc.join(" ")}`,
    "object-src 'none'",
    "base-uri 'none'",
    "form-action 'none'",
  ].join("; ");
}

/** Validates whether an MCP App JSON-RPC method is allowed and authorized for a stored document. */
export function authorizeMcpAppRpcMethod(input: {
  readonly method: string;
  readonly toolName?: string;
  readonly doc: StoredMcpAppDocument | null;
}): { readonly ok: true } | { readonly ok: false; readonly reason: string } {
  if (!MCP_APP_ALLOWED_METHODS.has(input.method)) {
    return { ok: false, reason: `MCP App JSON-RPC method is not permitted: ${input.method}` };
  }
  if (input.method === "tools/call") {
    if (!input.doc) {
      return { ok: false, reason: "tools/call requires a registered MCP App document scope" };
    }
    if (!input.toolName || !input.doc.allowedTools.has(input.toolName)) {
      return {
        ok: false,
        reason: `Tool '${input.toolName ?? ""}' is outside this MCP App's allowed tool scope`,
      };
    }
  }
  return { ok: true };
}

/** Builds standard `ui/initialize` response payload advertising Backchat host capabilities. */
export function buildMcpAppInitializeResult(options: {
  readonly theme: "light" | "dark";
  readonly title?: string;
}) {
  return {
    protocolVersion: MCP_APP_PROTOCOL_VERSION,
    hostInfo: {
      name: "Backchat",
      version: "2.0.0",
    },
    hostCapabilities: {
      openLinks: {},
      serverTools: { listChanged: false },
      serverResources: { listChanged: false },
    },
    hostContext: {
      theme: options.theme,
      displayMode: "inline",
      availableDisplayModes: ["inline", "fullscreen", "pip"],
      ...(options.title ? { title: options.title } : {}),
    },
  };
}

export class McpAppDocumentRegistry {
  private readonly docs = new Map<string, StoredMcpAppDocument>();

  register(
    input: McpAppRegisterDocumentInput,
    nowMs = DateTime.toEpochMillis(DateTime.nowUnsafe()),
  ): StoredMcpAppDocument {
    const resourceUri = extractMcpAppResourceUri({ ui: { resourceUri: input.resourceUri } });
    if (!resourceUri) {
      throw new Error(`Invalid MCP App resource URI (must use ui:// scheme): ${input.resourceUri}`);
    }
    if (Buffer.byteLength(input.html, "utf8") > MAX_HTML_BYTES) {
      throw new Error(`MCP App HTML document exceeds ${MAX_HTML_BYTES} byte limit`);
    }
    this.evictExpired(nowMs);
    const docId = NodeCrypto.randomBytes(16).toString("hex");
    const doc: StoredMcpAppDocument = {
      docId,
      resourceUri,
      title: (input.title?.trim() || resourceUri).slice(0, 200),
      html: input.html,
      cspHeader: buildMcpAppCspHeader(input.csp),
      serverId: input.serverId ?? null,
      allowedTools: new Set(input.allowedTools ?? []),
      createdAtMs: nowMs,
    };
    this.docs.set(docId, doc);
    while (this.docs.size > MAX_DOCUMENTS) {
      const oldestKey = this.docs.keys().next().value;
      if (!oldestKey) break;
      this.docs.delete(oldestKey);
    }
    return doc;
  }

  get(
    docId: string,
    nowMs = DateTime.toEpochMillis(DateTime.nowUnsafe()),
  ): StoredMcpAppDocument | null {
    const doc = this.docs.get(docId);
    if (!doc) return null;
    if (nowMs - doc.createdAtMs > DOCUMENT_TTL_MS) {
      this.docs.delete(docId);
      return null;
    }
    return doc;
  }

  private evictExpired(nowMs: number): void {
    for (const [id, doc] of this.docs) {
      if (nowMs - doc.createdAtMs > DOCUMENT_TTL_MS) {
        this.docs.delete(id);
      }
    }
  }
}
