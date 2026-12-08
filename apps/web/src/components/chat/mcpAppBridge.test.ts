import { describe, expect, it, vi } from "vite-plus/test";

import {
  handleMcpAppBridgeMessage,
  parseMcpAppJsonRpcMessage,
  type McpAppDisplayMode,
} from "./mcpAppBridge";

describe("mcpAppBridge", () => {
  it("parses JSON-RPC 2.0 messages and ignores unrelated postMessages", () => {
    expect(parseMcpAppJsonRpcMessage({ type: "html-render-height", height: 300 })).toBeNull();
    expect(
      parseMcpAppJsonRpcMessage({ jsonrpc: "2.0", id: 1, method: "ui/initialize", params: {} }),
    ).toEqual({
      jsonrpc: "2.0",
      id: 1,
      method: "ui/initialize",
      params: {},
    });
  });

  it("answers ui/initialize with Backchat capabilities including pip display mode", () => {
    const postResponse = vi.fn();
    handleMcpAppBridgeMessage(
      { jsonrpc: "2.0", id: "init-1", method: "ui/initialize" },
      { theme: "dark", title: "SQL Explorer", postResponse },
    );
    expect(postResponse).toHaveBeenCalledWith(
      expect.objectContaining({
        jsonrpc: "2.0",
        id: "init-1",
        result: expect.objectContaining({
          hostInfo: expect.objectContaining({ name: "Backchat" }),
          hostContext: expect.objectContaining({
            theme: "dark",
            availableDisplayModes: ["inline", "fullscreen", "pip"],
          }),
        }),
      }),
    );
  });

  it("clamps size updates, validates open-link scheme, and forwards display mode requests", () => {
    const postResponse = vi.fn();
    const onResize = vi.fn();
    const onOpenLink = vi.fn();
    const modes: McpAppDisplayMode[] = [];

    handleMcpAppBridgeMessage(
      { jsonrpc: "2.0", method: "ui/notifications/size-changed", params: { height: 50 } },
      { theme: "light", title: "Widget", onResize, postResponse },
    );
    expect(onResize).toHaveBeenCalledWith(120);

    handleMcpAppBridgeMessage(
      { jsonrpc: "2.0", id: 2, method: "ui/open-link", params: { url: "javascript:alert(1)" } },
      { theme: "light", title: "Widget", onOpenLink, postResponse },
    );
    expect(onOpenLink).not.toHaveBeenCalled();
    expect(postResponse).toHaveBeenCalledWith(
      expect.objectContaining({ id: 2, error: expect.objectContaining({ code: -32602 }) }),
    );

    handleMcpAppBridgeMessage(
      { jsonrpc: "2.0", id: 3, method: "ui/request-display-mode", params: { mode: "pip" } },
      {
        theme: "light",
        title: "Widget",
        onDisplayModeChange: (mode) => modes.push(mode),
        postResponse,
      },
    );
    expect(modes).toEqual(["pip"]);
  });
});
