export type McpAppDisplayMode = "inline" | "fullscreen" | "pip";

export interface McpAppJsonRpcMessage {
  readonly jsonrpc: "2.0";
  readonly id?: string | number;
  readonly method: string;
  readonly params?: Readonly<Record<string, unknown>>;
}

export interface McpAppBridgeCallbacks {
  readonly theme: "light" | "dark";
  readonly title: string;
  readonly onResize?: (height: number) => void;
  readonly onOpenLink?: (url: string) => void;
  readonly onDisplayModeChange?: (mode: McpAppDisplayMode) => void;
  readonly postResponse: (message: unknown) => void;
}

const MCP_APP_PROTOCOL_VERSION = "2026-01-26";
const MIN_APP_HEIGHT = 120;
const MAX_APP_HEIGHT = 2400;

export function parseMcpAppJsonRpcMessage(data: unknown): McpAppJsonRpcMessage | null {
  if (!data || typeof data !== "object") return null;
  const record = data as Record<string, unknown>;
  if (record.jsonrpc !== "2.0" || typeof record.method !== "string") return null;
  const id = typeof record.id === "string" || typeof record.id === "number" ? record.id : undefined;
  const params =
    record.params && typeof record.params === "object"
      ? (record.params as Readonly<Record<string, unknown>>)
      : undefined;
  return {
    jsonrpc: "2.0",
    ...(id !== undefined ? { id } : {}),
    method: record.method,
    ...(params !== undefined ? { params } : {}),
  };
}

/** Handles standard MCP Apps JSON-RPC 2.0 host bridge messages from a sandboxed iframe. */
export function handleMcpAppBridgeMessage(
  message: McpAppJsonRpcMessage,
  callbacks: McpAppBridgeCallbacks,
): boolean {
  const replyResult = (result: unknown) => {
    if (message.id !== undefined) {
      callbacks.postResponse({ jsonrpc: "2.0", id: message.id, result });
    }
  };
  const replyError = (code: number, text: string) => {
    if (message.id !== undefined) {
      callbacks.postResponse({
        jsonrpc: "2.0",
        id: message.id,
        error: { code, message: text },
      });
    }
  };

  switch (message.method) {
    case "ui/initialize": {
      replyResult({
        protocolVersion: MCP_APP_PROTOCOL_VERSION,
        hostInfo: { name: "Backchat", version: "2.0.0" },
        hostCapabilities: {
          openLinks: {},
          serverTools: { listChanged: false },
          serverResources: { listChanged: false },
        },
        hostContext: {
          theme: callbacks.theme,
          title: callbacks.title,
          displayMode: "inline",
          availableDisplayModes: ["inline", "fullscreen", "pip"],
        },
      });
      return true;
    }
    case "ui/notifications/initialized":
      return true;
    case "ping": {
      replyResult({});
      return true;
    }
    case "ui/notifications/size-changed": {
      const rawHeight = message.params?.height;
      if (typeof rawHeight === "number" && Number.isFinite(rawHeight)) {
        const clamped = Math.max(MIN_APP_HEIGHT, Math.min(MAX_APP_HEIGHT, Math.ceil(rawHeight)));
        callbacks.onResize?.(clamped);
      }
      return true;
    }
    case "ui/open-link": {
      const url = typeof message.params?.url === "string" ? message.params.url.trim() : "";
      if (!/^https?:\/\//i.test(url)) {
        replyError(-32602, "Only http(s) URLs are permitted in ui/open-link");
        return true;
      }
      callbacks.onOpenLink?.(url);
      replyResult({});
      return true;
    }
    case "ui/request-display-mode": {
      const mode = message.params?.mode;
      if (mode === "inline" || mode === "fullscreen" || mode === "pip") {
        callbacks.onDisplayModeChange?.(mode);
        replyResult({ mode });
      } else {
        replyError(-32602, "Unsupported display mode");
      }
      return true;
    }
    default: {
      replyError(-32601, `Unsupported MCP App host method: ${message.method}`);
      return true;
    }
  }
}
