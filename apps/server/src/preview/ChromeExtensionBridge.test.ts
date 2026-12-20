// oxlint-disable effecttsgo/node-builtin-import -- Creates isolated temporary state directories for bridge tests.
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import { PreviewTabId, ThreadId } from "@t3tools/contracts";
import { afterEach, describe, expect, it } from "vite-plus/test";

import {
  CHROME_EXTENSION_PROTOCOL_VERSION,
  ChromeExtensionBridgeHub,
  ensureChromeExtensionPairingToken,
  formatPickedElementMarkdown,
  translatePreviewRequestToExtensionCommand,
  verifyChromeExtensionPairingToken,
  type PickedDomElement,
} from "./ChromeExtensionBridge.ts";

const tempDirs: string[] = [];

afterEach(() => {
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop();
    if (dir) NodeFS.rmSync(dir, { recursive: true, force: true });
  }
});

describe("ChromeExtensionBridge", () => {
  it("persists and verifies pairing token in constant time", () => {
    const stateDir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "backchat-ext-"));
    tempDirs.push(stateDir);

    const tokenA = ensureChromeExtensionPairingToken(stateDir);
    const tokenB = ensureChromeExtensionPairingToken(stateDir);
    expect(tokenA).toBe(tokenB);
    expect(verifyChromeExtensionPairingToken(tokenA, tokenB)).toBe(true);
    expect(verifyChromeExtensionPairingToken(tokenA, "0".repeat(tokenA.length))).toBe(false);
    expect(verifyChromeExtensionPairingToken(tokenA, null)).toBe(false);
  });

  it("registers extension, long-polls commands, and resolves results", async () => {
    const hub = new ChromeExtensionBridgeHub();
    hub.register({
      protocolVersion: CHROME_EXTENSION_PROTOCOL_VERSION,
      extensionId: "ext-abc",
      extensionVersion: "0.2.0",
      instanceId: "inst-1",
      profileName: "Work",
      preferred: true,
      tabs: [{ id: "101", url: "https://example.com", title: "Example", active: true }],
    });

    expect(hub.isConnected()).toBe(true);
    expect(hub.isPreferred()).toBe(true);

    const pollPromise = hub.pollNextCommand("inst-1", 5_000);
    const resultPromise = hub.enqueueCommand({
      id: "cmd-1",
      type: "preview.status",
      payload: {},
    });

    const received = await pollPromise;
    expect(received?.id).toBe("cmd-1");
    expect(received?.type).toBe("preview.status");

    expect(
      hub.completeCommand({
        id: "cmd-1",
        ok: true,
        result: { available: true, url: "https://example.com" },
      }),
    ).toBe(true);

    await expect(resultPromise).resolves.toEqual({
      available: true,
      url: "https://example.com",
    });
    hub.close();
  });

  it("translates standard preview_* broker requests into Chrome extension commands", () => {
    const cmd = translatePreviewRequestToExtensionCommand({
      requestId: "req-42" as never,
      threadId: ThreadId.make("thread-1"),
      tabId: PreviewTabId.make("tab-9"),
      operation: "click",
      input: { selector: "#submit-btn" },
      timeoutMs: 15_000,
    });

    expect(cmd).toEqual({
      id: "req-42",
      type: "preview.click",
      tabId: "tab-9",
      payload: { selector: "#submit-btn" },
    });
  });

  it("stores, consumes, and formats picked DOM elements for agent prompts", () => {
    const hub = new ChromeExtensionBridgeHub();
    const picked: PickedDomElement = {
      id: "pick-1",
      url: "https://app.local/dashboard",
      title: "Dashboard",
      selector: '[data-testid="deploy-btn"]',
      domPath: "html > body > main > button",
      tagName: "BUTTON",
      text: "Deploy to Production",
      outerHtmlSnippet: '<button data-testid="deploy-btn">Deploy to Production</button>',
      attributes: { "data-testid": "deploy-btn", type: "button" },
      rect: { x: 120.4, y: 80.2, width: 140, height: 36 },
      capturedAt: "2026-12-08T00:00:00.000Z",
      note: "Make this button disabled while loading",
    };

    hub.recordPickedElement(picked);
    expect(hub.getStatus().pickedElements).toHaveLength(1);

    const md = formatPickedElementMarkdown(picked);
    expect(md).toContain('[data-testid="deploy-btn"]');
    expect(md).toContain("Make this button disabled while loading");

    const consumed = hub.consumePickedElement("pick-1");
    expect(consumed?.id).toBe("pick-1");
    expect(hub.getStatus().pickedElements).toHaveLength(0);
    hub.close();
  });

  it("clears registration and picked state on close, notifies listeners, and rejects post-close work", async () => {
    const hub = new ChromeExtensionBridgeHub();
    let notifications = 0;
    hub.subscribe(() => {
      notifications += 1;
    });

    hub.register({
      protocolVersion: CHROME_EXTENSION_PROTOCOL_VERSION,
      extensionId: "ext-close",
      extensionVersion: "0.2.0",
      instanceId: "inst-close",
      preferred: true,
    });
    hub.recordPickedElement({
      id: "pick-close",
      url: "https://app.local",
      title: "App",
      selector: "#go",
      domPath: "html > body > button",
      tagName: "BUTTON",
      text: "Go",
      outerHtmlSnippet: '<button id="go">Go</button>',
      attributes: { id: "go" },
      rect: { x: 0, y: 0, width: 10, height: 10 },
      capturedAt: "2026-12-08T00:00:00.000Z",
    });

    const notificationsBeforeClose = notifications;
    hub.close();

    expect(hub.isConnected()).toBe(false);
    expect(hub.isPreferred()).toBe(false);
    expect(hub.getStatus()).toMatchObject({
      connected: false,
      preferred: false,
      registration: null,
      queuedCommandCount: 0,
      pendingCommandCount: 0,
      pickedElements: [],
    });
    expect(notifications).toBe(notificationsBeforeClose + 1);

    await expect(
      hub.enqueueCommand({ id: "after-close", type: "preview.status", payload: {} }, 5_000),
    ).rejects.toThrow("Chrome extension bridge closed");
    await expect(hub.pollNextCommand("inst-close", 5_000)).resolves.toBeNull();
  });
});
