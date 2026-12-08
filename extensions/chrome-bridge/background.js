const PROTOCOL_VERSION = 1;
const STORAGE_KEYS = {
  serverUrl: "backchatServerUrl",
  pairingToken: "backchatPairingToken",
  preferred: "backchatPreferChrome",
  paused: "backchatBridgePaused",
  instanceId: "backchatInstanceId",
};
const DEFAULT_SERVER_URL = "http://127.0.0.1:3773";
const POLL_ALARM_NAME = "backchatChromeBridgePoll";
const IDLE_POLL_MS = 1000;
const ERROR_POLL_MS = 3000;

let pollTimer = null;
let isPolling = false;
const state = {
  status: "disconnected",
  lastConnectedAt: null,
  lastCommandAt: null,
  lastCommandType: null,
  lastError: null,
};

chrome.runtime.onInstalled.addListener(async () => {
  await ensureInstanceId();
  schedulePoll(1);
});

chrome.runtime.onStartup?.addListener(() => {
  schedulePoll(1);
});

chrome.alarms.onAlarm.addListener((alarm) => {
  if (alarm.name === POLL_ALARM_NAME) {
    void pollLoop();
  }
});

schedulePoll(1);
void refreshBadge();
void pollLoop();

chrome.runtime.onMessage.addListener((message, _sender, sendResponse) => {
  void handlePopupMessage(message).then(
    (result) => sendResponse({ ok: true, result }),
    (error) => sendResponse({ ok: false, error: String(error?.message ?? error) }),
  );
  return true;
});

async function ensureInstanceId() {
  const stored = await chrome.storage.local.get([STORAGE_KEYS.instanceId]);
  if (stored[STORAGE_KEYS.instanceId]) return stored[STORAGE_KEYS.instanceId];
  const id = crypto.randomUUID();
  await chrome.storage.local.set({ [STORAGE_KEYS.instanceId]: id });
  return id;
}

async function readSettings() {
  const stored = await chrome.storage.local.get(Object.values(STORAGE_KEYS));
  const rawUrl = String(stored[STORAGE_KEYS.serverUrl] || DEFAULT_SERVER_URL).trim();
  const serverUrl = rawUrl.replace(/\/+$/, "") || DEFAULT_SERVER_URL;
  return {
    serverUrl,
    pairingToken: String(stored[STORAGE_KEYS.pairingToken] || "").trim(),
    preferred: stored[STORAGE_KEYS.preferred] === true,
    paused: stored[STORAGE_KEYS.paused] === true,
    instanceId: stored[STORAGE_KEYS.instanceId] || (await ensureInstanceId()),
  };
}

async function refreshBadge() {
  const settings = await readSettings();
  const effective = settings.paused ? "paused" : state.status;
  const text = effective === "connected" ? "ON" : effective === "paused" ? "PAUSE" : "OFF";
  const color =
    effective === "connected" ? "#16a34a" : effective === "paused" ? "#6b7280" : "#dc2626";
  try {
    await chrome.action?.setBadgeText?.({ text });
    await chrome.action?.setBadgeBackgroundColor?.({ color });
  } catch {
    // Ignore badge API errors when service worker initializes.
  }
}

function schedulePoll(delayMs) {
  if (pollTimer) clearTimeout(pollTimer);
  pollTimer = setTimeout(() => {
    pollTimer = null;
    void pollLoop();
  }, delayMs);
  try {
    chrome.alarms.create(POLL_ALARM_NAME, { periodInMinutes: 1 });
  } catch {
    // Ignore alarm registration failures in tests.
  }
}

async function bridgeFetch(path, init = {}) {
  const settings = await readSettings();
  const headers = {
    "content-type": "application/json",
    ...(settings.pairingToken ? { "x-backchat-extension-token": settings.pairingToken } : {}),
    ...init.headers,
  };
  return fetch(`${settings.serverUrl}${path}`, { ...init, headers });
}

async function listTabSnapshots() {
  const tabs = await chrome.tabs.query({});
  return tabs
    .filter((tab) => typeof tab.id === "number")
    .map((tab) => ({
      id: String(tab.id),
      url: tab.url || "",
      title: tab.title || "",
      active: Boolean(tab.active),
      windowId: tab.windowId,
    }));
}

async function pollLoop() {
  if (isPolling) return;
  const settings = await readSettings();
  if (settings.paused || !settings.pairingToken) {
    state.status = settings.paused ? "paused" : "disconnected";
    state.lastError = settings.paused ? null : "Set Backchat pairing token in popup";
    await refreshBadge();
    return;
  }

  isPolling = true;
  try {
    const tabs = await listTabSnapshots();
    const registerRes = await bridgeFetch("/api/chrome-extension/register", {
      method: "POST",
      body: JSON.stringify({
        protocolVersion: PROTOCOL_VERSION,
        extensionId: chrome.runtime.id,
        extensionVersion: chrome.runtime.getManifest().version,
        instanceId: settings.instanceId,
        preferred: settings.preferred,
        tabs,
      }),
    });
    if (!registerRes.ok) {
      throw new Error(`Register failed (${registerRes.status})`);
    }
    state.status = "connected";
    state.lastConnectedAt = new Date().toISOString();
    state.lastError = null;
    await refreshBadge();

    const nextRes = await bridgeFetch(
      `/api/chrome-extension/commands/next?instanceId=${encodeURIComponent(settings.instanceId)}&waitMs=20000`,
      { method: "GET" },
    );
    if (nextRes.status === 200) {
      const payload = await nextRes.json();
      if (payload?.command) {
        await handleRemoteCommand(payload.command);
      }
    }
    isPolling = false;
    schedulePoll(IDLE_POLL_MS);
  } catch (error) {
    state.status = "disconnected";
    state.lastError = error instanceof Error ? error.message : String(error);
    await refreshBadge();
    isPolling = false;
    schedulePoll(ERROR_POLL_MS);
  }
}

async function handleRemoteCommand(command) {
  state.lastCommandAt = new Date().toISOString();
  state.lastCommandType = command.type;
  try {
    const result = await executeBridgeCommand(command);
    await bridgeFetch("/api/chrome-extension/commands/result", {
      method: "POST",
      body: JSON.stringify({ id: command.id, ok: true, result }),
    });
  } catch (error) {
    await bridgeFetch("/api/chrome-extension/commands/result", {
      method: "POST",
      body: JSON.stringify({
        id: command.id,
        ok: false,
        error: error instanceof Error ? error.message : String(error),
      }),
    });
  }
}

async function resolveTargetTab(tabIdStr) {
  if (tabIdStr && /^\d+$/.test(tabIdStr)) {
    try {
      return await chrome.tabs.get(Number(tabIdStr));
    } catch {
      // Fall back to active tab if tab was closed.
    }
  }
  const [activeTab] = await chrome.tabs.query({ active: true, lastFocusedWindow: true });
  if (!activeTab || typeof activeTab.id !== "number") {
    throw new Error("No active Chrome tab available");
  }
  return activeTab;
}

async function runInTab(tabId, func, args = []) {
  const results = await chrome.scripting.executeScript({
    target: { tabId },
    func,
    args,
  });
  return results?.[0]?.result;
}

async function executeBridgeCommand(command) {
  const payload = command.payload || {};
  switch (command.type) {
    case "preview.status": {
      const tab = await resolveTargetTab(command.tabId);
      return {
        available: true,
        visible: Boolean(tab.active),
        tabId: String(tab.id),
        url: tab.url || null,
        title: tab.title || null,
        loading: tab.status === "loading",
      };
    }
    case "preview.open": {
      const url =
        typeof payload.url === "string" && payload.url.trim() ? payload.url.trim() : "about:blank";
      const created = await chrome.tabs.create({ url, active: true });
      return {
        available: true,
        visible: true,
        tabId: String(created.id),
        url: created.url || url,
        title: created.title || null,
        loading: created.status === "loading",
      };
    }
    case "preview.navigate": {
      const tab = await resolveTargetTab(command.tabId);
      const url = typeof payload.url === "string" ? payload.url.trim() : "";
      if (!url) throw new Error("navigate requires url");
      const updated = await chrome.tabs.update(tab.id, { url });
      return {
        available: true,
        visible: Boolean(updated?.active),
        tabId: String(tab.id),
        url: updated?.url || url,
        title: updated?.title || null,
        loading: true,
      };
    }
    case "preview.close": {
      const tab = await resolveTargetTab(command.tabId);
      await chrome.tabs.remove(tab.id);
      return { closed: true, tabId: String(tab.id) };
    }
    case "preview.snapshot": {
      const tab = await resolveTargetTab(command.tabId);
      const dom = await runInTab(tab.id, () => ({
        url: location.href,
        title: document.title,
        text: (document.body?.innerText || "").slice(0, 16_000),
        interactiveElements: Array.from(
          document.querySelectorAll("a, button, input, textarea, select, [role='button']"),
        )
          .slice(0, 80)
          .map((el) => ({
            tag: el.tagName.toLowerCase(),
            text: (el.textContent || "").replace(/\s+/g, " ").trim().slice(0, 80),
            id: el.id || undefined,
            name: el.getAttribute("name") || undefined,
            ariaLabel: el.getAttribute("aria-label") || undefined,
          })),
      }));
      return {
        tabId: String(tab.id),
        url: dom?.url || tab.url || "",
        title: dom?.title || tab.title || "",
        snapshot: dom?.text || "",
        interactiveElements: dom?.interactiveElements || [],
      };
    }
    case "preview.click": {
      const tab = await resolveTargetTab(command.tabId);
      const selector = String(payload.selector || payload.locator || "").trim();
      if (!selector) throw new Error("click requires selector");
      const clicked = await runInTab(
        tab.id,
        (sel) => {
          const el = document.querySelector(sel);
          if (!el) return { ok: false, error: `Element not found: ${sel}` };
          el.scrollIntoView({ block: "center", inline: "center" });
          el.click();
          return { ok: true };
        },
        [selector],
      );
      if (!clicked?.ok) throw new Error(clicked?.error || "Click failed");
      return { ok: true, tabId: String(tab.id) };
    }
    case "preview.type": {
      const tab = await resolveTargetTab(command.tabId);
      const selector = String(payload.selector || payload.locator || "").trim();
      const text = String(payload.text ?? "");
      const typed = await runInTab(
        tab.id,
        (sel, value) => {
          const el = sel ? document.querySelector(sel) : document.activeElement;
          if (!el) return { ok: false, error: `Target element not found: ${sel}` };
          el.focus?.();
          if ("value" in el) {
            el.value = value;
            el.dispatchEvent(new Event("input", { bubbles: true }));
            el.dispatchEvent(new Event("change", { bubbles: true }));
          }
          return { ok: true };
        },
        [selector, text],
      );
      if (!typed?.ok) throw new Error(typed?.error || "Type failed");
      return { ok: true, tabId: String(tab.id) };
    }
    case "preview.press": {
      const tab = await resolveTargetTab(command.tabId);
      const key = String(payload.key || "Enter");
      await runInTab(
        tab.id,
        (k) => {
          const target = document.activeElement || document.body;
          target.dispatchEvent(new KeyboardEvent("keydown", { key: k, bubbles: true }));
          target.dispatchEvent(new KeyboardEvent("keyup", { key: k, bubbles: true }));
        },
        [key],
      );
      return { ok: true, tabId: String(tab.id) };
    }
    case "preview.scroll": {
      const tab = await resolveTargetTab(command.tabId);
      const deltaX = Number(payload.deltaX ?? 0);
      const deltaY = Number(payload.deltaY ?? 400);
      await runInTab(tab.id, (dx, dy) => window.scrollBy(dx, dy), [deltaX, deltaY]);
      return { ok: true, tabId: String(tab.id) };
    }
    case "preview.hover": {
      const tab = await resolveTargetTab(command.tabId);
      const selector = String(payload.selector || payload.locator || "").trim();
      await runInTab(
        tab.id,
        (sel) => {
          const el = document.querySelector(sel);
          if (el) el.dispatchEvent(new MouseEvent("mouseover", { bubbles: true }));
        },
        [selector],
      );
      return { ok: true, tabId: String(tab.id) };
    }
    case "preview.select": {
      const tab = await resolveTargetTab(command.tabId);
      const selector = String(payload.selector || payload.locator || "").trim();
      const value = String(payload.value ?? "");
      await runInTab(
        tab.id,
        (sel, val) => {
          const el = document.querySelector(sel);
          if (el && "value" in el) {
            el.value = val;
            el.dispatchEvent(new Event("change", { bubbles: true }));
          }
        },
        [selector, value],
      );
      return { ok: true, tabId: String(tab.id) };
    }
    case "preview.evaluate": {
      const tab = await resolveTargetTab(command.tabId);
      const expression = String(payload.expression || payload.script || "");
      const value = await runInTab(tab.id, (expr) => new Function(`return (${expr})`)(), [
        expression,
      ]);
      return { value, tabId: String(tab.id) };
    }
    case "preview.waitFor": {
      const tab = await resolveTargetTab(command.tabId);
      const selector = String(payload.selector || "").trim();
      const timeoutMs = Math.min(Number(payload.timeoutMs ?? 5000), 20_000);
      const found = await runInTab(
        tab.id,
        (sel, limitMs) =>
          new Promise((resolve) => {
            if (!sel || document.querySelector(sel)) return resolve(true);
            const start = Date.now();
            const timer = setInterval(() => {
              if (document.querySelector(sel)) {
                clearInterval(timer);
                resolve(true);
              } else if (Date.now() - start >= limitMs) {
                clearInterval(timer);
                resolve(false);
              }
            }, 150);
          }),
        [selector, timeoutMs],
      );
      if (!found) throw new Error(`Timed out waiting for selector: ${selector}`);
      return { ok: true, tabId: String(tab.id) };
    }
    case "picker.start": {
      const tab = await resolveTargetTab(command.tabId);
      const picked = await pickElementInTab(tab);
      if (picked) {
        await bridgeFetch("/api/chrome-extension/picker/submit", {
          method: "POST",
          body: JSON.stringify(picked),
        });
      }
      return { picked };
    }
    default:
      throw new Error(`Unsupported command type: ${command.type}`);
  }
}

async function pickElementInTab(tab) {
  return runInTab(tab.id, () => {
    return new Promise((resolve) => {
      const overlay = document.createElement("div");
      overlay.style.cssText =
        "position:fixed;pointer-events:none;z-index:2147483647;border:2px solid #22c55e;background:rgba(34,197,94,0.14);border-radius:4px;transition:all 60ms ease;";
      const banner = document.createElement("div");
      banner.textContent =
        "Backchat Element Picker: Click any element to send to Backchat (Esc to cancel)";
      banner.style.cssText =
        "position:fixed;top:12px;left:50%;transform:translateX(-50%);z-index:2147483647;background:#111827;color:#f9fafb;padding:8px 14px;border-radius:999px;font:12px/1.4 system-ui,sans-serif;box-shadow:0 8px 24px rgba(0,0,0,0.35);";
      document.documentElement.appendChild(overlay);
      document.documentElement.appendChild(banner);

      const escapeCss = (value) => {
        try {
          return CSS.escape(value);
        } catch {
          return String(value).replace(/[^a-zA-Z0-9_-]/g, "\\$&");
        }
      };

      const buildSelector = (start) => {
        const parts = [];
        let node = start;
        while (node && node.nodeType === 1) {
          if (node.id) {
            parts.unshift(`#${escapeCss(node.id)}`);
            break;
          }
          const testId = node.getAttribute("data-testid");
          if (testId) {
            parts.unshift(`[data-testid="${escapeCss(testId)}"]`);
            break;
          }
          let seg = node.tagName.toLowerCase();
          const classes = Array.from(node.classList)
            .filter((c) => c.length > 0 && c.length <= 40)
            .slice(0, 2);
          if (classes.length) seg += classes.map((c) => `.${escapeCss(c)}`).join("");
          parts.unshift(seg);
          node = node.parentElement;
        }
        return parts.join(" > ") || start.tagName.toLowerCase();
      };

      const buildDomPath = (start) => {
        const parts = [];
        let node = start;
        while (node && node.nodeType === 1) {
          parts.unshift(node.tagName.toLowerCase());
          node = node.parentElement;
        }
        return parts.join(" > ");
      };

      const cleanup = () => {
        window.removeEventListener("mousemove", onMove, true);
        window.removeEventListener("click", onClick, true);
        window.removeEventListener("keydown", onKeyDown, true);
        overlay.remove();
        banner.remove();
      };

      const onMove = (event) => {
        const target = event.target;
        if (!(target instanceof Element) || target === overlay || target === banner) return;
        const rect = target.getBoundingClientRect();
        overlay.style.left = `${rect.left}px`;
        overlay.style.top = `${rect.top}px`;
        overlay.style.width = `${rect.width}px`;
        overlay.style.height = `${rect.height}px`;
      };

      const onKeyDown = (event) => {
        if (event.key === "Escape") {
          event.preventDefault();
          cleanup();
          resolve(null);
        }
      };

      const onClick = (event) => {
        event.preventDefault();
        event.stopPropagation();
        const target = event.target;
        cleanup();
        if (!(target instanceof Element)) return resolve(null);
        const rect = target.getBoundingClientRect();
        const blocked = new Set(["value", "srcdoc", "nonce", "integrity"]);
        const attributes = {};
        for (const attr of Array.from(target.attributes)) {
          if (!blocked.has(attr.name.toLowerCase())) {
            attributes[attr.name] = attr.value.slice(0, 200);
          }
        }
        resolve({
          url: location.href,
          title: document.title,
          selector: buildSelector(target),
          domPath: buildDomPath(target),
          tagName: target.tagName,
          text: (target.textContent || "").replace(/\s+/g, " ").trim().slice(0, 400),
          outerHtmlSnippet: target.outerHTML.slice(0, 1200),
          attributes,
          rect: { x: rect.x, y: rect.y, width: rect.width, height: rect.height },
        });
      };

      window.addEventListener("mousemove", onMove, true);
      window.addEventListener("click", onClick, true);
      window.addEventListener("keydown", onKeyDown, true);
    });
  });
}

async function handlePopupMessage(message) {
  switch (message?.type) {
    case "bridge.status": {
      const settings = await readSettings();
      return {
        ...settings,
        status: settings.paused ? "paused" : state.status,
        lastConnectedAt: state.lastConnectedAt,
        lastCommandAt: state.lastCommandAt,
        lastCommandType: state.lastCommandType,
        lastError: state.lastError,
      };
    }
    case "bridge.saveSettings": {
      await chrome.storage.local.set({
        [STORAGE_KEYS.serverUrl]: String(message.serverUrl || DEFAULT_SERVER_URL).trim(),
        [STORAGE_KEYS.pairingToken]: String(message.pairingToken || "").trim(),
        [STORAGE_KEYS.preferred]: Boolean(message.preferred),
        [STORAGE_KEYS.paused]: Boolean(message.paused),
      });
      state.lastError = null;
      void pollLoop();
      return { ok: true };
    }
    case "picker.startNow": {
      const tab = await resolveTargetTab(null);
      const picked = await pickElementInTab(tab);
      if (picked) {
        await bridgeFetch("/api/chrome-extension/picker/submit", {
          method: "POST",
          body: JSON.stringify(picked),
        });
      }
      return { picked };
    }
    default:
      throw new Error(`Unknown popup message: ${message?.type}`);
  }
}
