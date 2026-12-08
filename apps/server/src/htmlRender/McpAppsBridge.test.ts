import { describe, expect, it } from "vite-plus/test";

import {
  McpAppDocumentRegistry,
  authorizeMcpAppRpcMethod,
  buildMcpAppCspHeader,
  buildMcpAppInitializeResult,
  extractMcpAppResourceUri,
} from "./McpAppsBridge.ts";

describe("McpAppsBridge", () => {
  it("extracts only valid ui:// resource URIs from tool metadata", () => {
    expect(extractMcpAppResourceUri({ ui: { resourceUri: "ui://chart/dashboard" } })).toBe(
      "ui://chart/dashboard",
    );
    expect(extractMcpAppResourceUri({ "ui/resourceUri": "ui://tables/pivot" })).toBe(
      "ui://tables/pivot",
    );
    expect(
      extractMcpAppResourceUri({ ui: { resourceUri: "https://evil.example/app" } }),
    ).toBeNull();
    expect(extractMcpAppResourceUri({ ui: { resourceUri: "javascript:alert(1)" } })).toBeNull();
  });

  it("builds a fail-closed CSP header and filters invalid origins", () => {
    const defaultCsp = buildMcpAppCspHeader(undefined);
    expect(defaultCsp).toContain("default-src 'none'");
    expect(defaultCsp).toContain("connect-src 'none'");
    expect(defaultCsp).toContain("object-src 'none'");

    const customCsp = buildMcpAppCspHeader({
      connectDomains: ["https://api.example.com", "http://insecure.example", "javascript:evil"],
      resourceDomains: ["https://cdn.example.com"],
    });
    expect(customCsp).toContain("connect-src https://api.example.com");
    expect(customCsp).not.toContain("insecure.example");
    expect(customCsp).toContain("img-src 'self' data: blob: https://cdn.example.com");
  });

  it("registers ui:// documents and enforces scoped tools/call authorization", () => {
    const registry = new McpAppDocumentRegistry();
    const doc = registry.register({
      resourceUri: "ui://metrics/live",
      title: "Live Metrics",
      html: "<!doctype html><html><body><h1>Metrics</h1></body></html>",
      allowedTools: ["query_metrics"],
    });

    expect(registry.get(doc.docId)?.title).toBe("Live Metrics");
    expect(authorizeMcpAppRpcMethod({ method: "ui/initialize", doc })).toEqual({ ok: true });
    expect(
      authorizeMcpAppRpcMethod({ method: "tools/call", toolName: "query_metrics", doc }),
    ).toEqual({ ok: true });
    expect(
      authorizeMcpAppRpcMethod({ method: "tools/call", toolName: "delete_database", doc }).ok,
    ).toBe(false);
    expect(authorizeMcpAppRpcMethod({ method: "shell/exec", doc }).ok).toBe(false);
  });

  it("advertises inline, fullscreen, and pip display modes in ui/initialize", () => {
    const init = buildMcpAppInitializeResult({ theme: "dark", title: "Live Metrics" });
    expect(init.hostContext.availableDisplayModes).toEqual(["inline", "fullscreen", "pip"]);
    expect(init.hostContext.theme).toBe("dark");
  });
});
