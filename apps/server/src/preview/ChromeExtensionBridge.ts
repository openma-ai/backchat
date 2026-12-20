// oxlint-disable effecttsgo/node-builtin-import, effecttsgo/global-timers -- Uses node:crypto/fs/path for pairing tokens and timers for HTTP long-poll deadlines.
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

import { type PreviewAutomationOperation, type PreviewAutomationRequest } from "@t3tools/contracts";
import * as DateTime from "effect/DateTime";
import * as Schema from "effect/Schema";

export const CHROME_EXTENSION_PROTOCOL_VERSION = 1;
export const CHROME_EXTENSION_CLIENT_ID = "chrome-extension";

export const CHROME_EXTENSION_PREVIEW_OPERATIONS: ReadonlyArray<PreviewAutomationOperation> = [
  "status",
  "open",
  "navigate",
  "snapshot",
  "click",
  "type",
  "press",
  "scroll",
  "evaluate",
  "waitFor",
  "hover",
  "select",
  "dialog",
  "close",
];

export const ChromeExtensionTabInfo = Schema.Struct({
  id: Schema.String,
  url: Schema.String,
  title: Schema.String,
  active: Schema.Boolean,
  windowId: Schema.optionalKey(Schema.Number),
});
export type ChromeExtensionTabInfo = typeof ChromeExtensionTabInfo.Type;

export const ChromeExtensionRegisterPayload = Schema.Struct({
  protocolVersion: Schema.Literal(CHROME_EXTENSION_PROTOCOL_VERSION),
  extensionId: Schema.String,
  extensionVersion: Schema.String,
  instanceId: Schema.String,
  profileName: Schema.optionalKey(Schema.String),
  preferred: Schema.optionalKey(Schema.Boolean),
  tabs: Schema.optionalKey(Schema.Array(ChromeExtensionTabInfo)),
});
export type ChromeExtensionRegisterPayload = typeof ChromeExtensionRegisterPayload.Type;

export const PickedElementRect = Schema.Struct({
  x: Schema.Number,
  y: Schema.Number,
  width: Schema.Number,
  height: Schema.Number,
});

export const PickedDomElement = Schema.Struct({
  id: Schema.String,
  url: Schema.String,
  title: Schema.String,
  selector: Schema.String,
  domPath: Schema.String,
  tagName: Schema.String,
  text: Schema.String,
  outerHtmlSnippet: Schema.String,
  attributes: Schema.Record(Schema.String, Schema.String),
  rect: PickedElementRect,
  capturedAt: Schema.String,
  note: Schema.optionalKey(Schema.NullOr(Schema.String)),
});
export type PickedDomElement = typeof PickedDomElement.Type;

export interface ChromeExtensionCommand {
  readonly id: string;
  readonly type:
    | "preview.status"
    | "preview.open"
    | "preview.navigate"
    | "preview.snapshot"
    | "preview.click"
    | "preview.type"
    | "preview.press"
    | "preview.scroll"
    | "preview.evaluate"
    | "preview.waitFor"
    | "preview.hover"
    | "preview.select"
    | "preview.dialog"
    | "preview.close"
    | "picker.start";
  readonly tabId?: string;
  readonly payload: Readonly<Record<string, unknown>>;
}

export interface ChromeExtensionCommandResult {
  readonly id: string;
  readonly ok: boolean;
  readonly result?: unknown;
  readonly error?: string;
}

export interface ChromeExtensionRegistrationState {
  readonly extensionId: string;
  readonly extensionVersion: string;
  readonly instanceId: string;
  readonly profileName: string | null;
  readonly preferred: boolean;
  readonly connectedAt: string;
  readonly lastSeenAt: string;
  readonly tabs: ReadonlyArray<ChromeExtensionTabInfo>;
}

export interface ChromeExtensionBridgeStatus {
  readonly connected: boolean;
  readonly preferred: boolean;
  readonly registration: ChromeExtensionRegistrationState | null;
  readonly queuedCommandCount: number;
  readonly pendingCommandCount: number;
  readonly pickedElements: ReadonlyArray<PickedDomElement>;
}

interface PendingCommandEntry {
  readonly command: ChromeExtensionCommand;
  readonly resolve: (value: unknown) => void;
  readonly reject: (error: Error) => void;
  readonly timeout: ReturnType<typeof setTimeout>;
}

interface PollWaiter {
  readonly instanceId: string;
  readonly resolve: (command: ChromeExtensionCommand | null) => void;
  readonly timeout: ReturnType<typeof setTimeout>;
}

const MAX_PICKED_ELEMENTS = 25;
const DEFAULT_COMMAND_TIMEOUT_MS = 30_000;
const STALE_EXTENSION_MS = 90_000;

/** Persists or loads an owner-only hex pairing token used by the Chrome extension on loopback. */
export function ensureChromeExtensionPairingToken(stateDir: string): string {
  NodeFS.mkdirSync(stateDir, { recursive: true, mode: 0o700 });
  const tokenPath = NodePath.join(stateDir, "chrome-extension-token");
  if (NodeFS.existsSync(tokenPath)) {
    const existing = NodeFS.readFileSync(tokenPath, "utf8").trim();
    if (/^[a-f0-9]{32,128}$/i.test(existing)) {
      return existing;
    }
  }
  const token = NodeCrypto.randomBytes(24).toString("hex");
  NodeFS.writeFileSync(tokenPath, `${token}\n`, { mode: 0o600 });
  return token;
}

/** Constant-time verification of a Chrome extension pairing token. */
export function verifyChromeExtensionPairingToken(
  expected: string,
  candidate: string | null,
): boolean {
  if (!candidate) return false;
  const a = Buffer.from(expected, "utf8");
  const b = Buffer.from(candidate.trim(), "utf8");
  if (a.length !== b.length) return false;
  return NodeCrypto.timingSafeEqual(a, b);
}

/** Translates a standard Backchat `preview_*` broker request into a Chrome extension command. */
export function translatePreviewRequestToExtensionCommand(
  request: PreviewAutomationRequest,
): ChromeExtensionCommand {
  const inputRecord =
    typeof request.input === "object" && request.input !== null
      ? (request.input as Readonly<Record<string, unknown>>)
      : {};
  const operationToType: Partial<
    Record<PreviewAutomationOperation, ChromeExtensionCommand["type"]>
  > = {
    status: "preview.status",
    open: "preview.open",
    navigate: "preview.navigate",
    snapshot: "preview.snapshot",
    click: "preview.click",
    type: "preview.type",
    press: "preview.press",
    scroll: "preview.scroll",
    evaluate: "preview.evaluate",
    waitFor: "preview.waitFor",
    hover: "preview.hover",
    select: "preview.select",
    dialog: "preview.dialog",
    close: "preview.close",
  };
  const commandType = operationToType[request.operation];
  if (!commandType) {
    throw new Error(`Unsupported Chrome extension preview operation: ${request.operation}`);
  }
  return {
    id: request.requestId,
    type: commandType,
    ...(request.tabId ? { tabId: request.tabId } : {}),
    payload: inputRecord,
  };
}

/** Formats a picked DOM element into concise, high-signal Markdown for agent prompts. */
export function formatPickedElementMarkdown(element: PickedDomElement): string {
  const attrs = Object.entries(element.attributes)
    .slice(0, 8)
    .map(([k, v]) => `${k}="${v}"`)
    .join(" ");
  const lines = [
    `### Picked DOM Element (\`<${element.tagName.toLowerCase()}>\`)`,
    `- **Page**: ${element.title || element.url} (${element.url})`,
    `- **Selector**: \`${element.selector}\``,
    `- **DOM Path**: \`${element.domPath}\``,
    `- **Bounds**: x=${Math.round(element.rect.x)}, y=${Math.round(element.rect.y)}, w=${Math.round(element.rect.width)}, h=${Math.round(element.rect.height)}`,
  ];
  if (attrs) {
    lines.push(`- **Attributes**: \`${attrs}\``);
  }
  if (element.text.trim()) {
    lines.push(`- **Text**: ${element.text.trim().slice(0, 240)}`);
  }
  if (element.note?.trim()) {
    lines.push(`- **User Note**: ${element.note.trim()}`);
  }
  if (element.outerHtmlSnippet.trim()) {
    lines.push("```html", element.outerHtmlSnippet.trim().slice(0, 800), "```");
  }
  return lines.join("\n");
}

export class ChromeExtensionBridgeHub {
  private registration: ChromeExtensionRegistrationState | null = null;
  private lastSeenEpochMs = 0;
  private preferredOverride: boolean | null = null;
  private closed = false;
  private readonly queue: ChromeExtensionCommand[] = [];
  private readonly pending = new Map<string, PendingCommandEntry>();
  private readonly waiters = new Set<PollWaiter>();
  private readonly pickedElements: PickedDomElement[] = [];
  private readonly listeners = new Set<() => void>();

  subscribe(listener: () => void): () => void {
    if (this.closed) {
      return () => {};
    }
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  }

  private emitChange(): void {
    for (const listener of this.listeners) {
      listener();
    }
  }

  isConnected(nowMs = DateTime.toEpochMillis(DateTime.nowUnsafe())): boolean {
    return (
      !this.closed &&
      this.registration !== null &&
      nowMs - this.lastSeenEpochMs <= STALE_EXTENSION_MS
    );
  }

  isPreferred(): boolean {
    if (this.preferredOverride !== null) return this.preferredOverride;
    return this.registration?.preferred ?? false;
  }

  setPreferred(preferred: boolean): void {
    this.preferredOverride = preferred;
    if (this.registration) {
      this.registration = { ...this.registration, preferred };
    }
    this.emitChange();
  }

  register(
    payload: ChromeExtensionRegisterPayload,
    nowIso = DateTime.formatIso(DateTime.nowUnsafe()),
    nowMs = DateTime.toEpochMillis(DateTime.nowUnsafe()),
  ): ChromeExtensionRegistrationState {
    const previousInstance = this.registration?.instanceId;
    if (previousInstance && previousInstance !== payload.instanceId) {
      this.flushWaitersForDifferentInstance(payload.instanceId);
    }
    const preferred =
      this.preferredOverride !== null
        ? this.preferredOverride
        : (payload.preferred ?? this.registration?.preferred ?? false);
    this.registration = {
      extensionId: payload.extensionId,
      extensionVersion: payload.extensionVersion,
      instanceId: payload.instanceId,
      profileName: payload.profileName ?? null,
      preferred,
      connectedAt:
        previousInstance === payload.instanceId && this.registration
          ? this.registration.connectedAt
          : nowIso,
      lastSeenAt: nowIso,
      tabs: payload.tabs ?? this.registration?.tabs ?? [],
    };
    this.lastSeenEpochMs = nowMs;
    this.emitChange();
    return this.registration;
  }

  touchHeartbeat(
    instanceId: string,
    nowIso = DateTime.formatIso(DateTime.nowUnsafe()),
    nowMs = DateTime.toEpochMillis(DateTime.nowUnsafe()),
  ): boolean {
    if (this.closed || !this.registration || this.registration.instanceId !== instanceId) {
      return false;
    }
    this.registration = { ...this.registration, lastSeenAt: nowIso };
    this.lastSeenEpochMs = nowMs;
    return true;
  }

  getStatus(nowMs = DateTime.toEpochMillis(DateTime.nowUnsafe())): ChromeExtensionBridgeStatus {
    const connected = this.isConnected(nowMs);
    return {
      connected,
      preferred: this.isPreferred(),
      registration: connected ? this.registration : null,
      queuedCommandCount: this.queue.length,
      pendingCommandCount: this.pending.size,
      pickedElements: [...this.pickedElements],
    };
  }

  enqueueCommand(
    command: ChromeExtensionCommand,
    timeoutMs = DEFAULT_COMMAND_TIMEOUT_MS,
  ): Promise<unknown> {
    if (this.closed) {
      return Promise.reject(new Error("Chrome extension bridge closed"));
    }
    if (!this.isConnected()) {
      return Promise.reject(new Error("Chrome extension bridge is not connected"));
    }
    this.queue.push(command);
    const promise = new Promise<unknown>((resolve, reject) => {
      const timeout = setTimeout(() => {
        this.pending.delete(command.id);
        const queuedIndex = this.queue.findIndex((item) => item.id === command.id);
        if (queuedIndex >= 0) this.queue.splice(queuedIndex, 1);
        reject(new Error(`Chrome extension command timed out: ${command.type}`));
      }, timeoutMs);
      this.pending.set(command.id, { command, resolve, reject, timeout });
    });
    this.dispatchToWaiters();
    return promise;
  }

  pollNextCommand(instanceId: string, waitMs = 20_000): Promise<ChromeExtensionCommand | null> {
    if (this.closed || !this.touchHeartbeat(instanceId)) {
      return Promise.resolve(null);
    }
    const immediate = this.queue.shift();
    if (immediate) {
      return Promise.resolve(immediate);
    }
    const clampedWaitMs = Math.max(0, Math.min(waitMs, 25_000));
    if (clampedWaitMs === 0) {
      return Promise.resolve(null);
    }
    return new Promise<ChromeExtensionCommand | null>((resolve) => {
      const waiter: PollWaiter = {
        instanceId,
        resolve,
        timeout: setTimeout(() => {
          this.waiters.delete(waiter);
          resolve(null);
        }, clampedWaitMs),
      };
      this.waiters.add(waiter);
    });
  }

  completeCommand(result: ChromeExtensionCommandResult): boolean {
    const entry = this.pending.get(result.id);
    if (!entry) return false;
    clearTimeout(entry.timeout);
    this.pending.delete(result.id);
    if (result.ok) {
      entry.resolve(result.result);
    } else {
      entry.reject(
        new Error(result.error || `Chrome extension command failed: ${entry.command.type}`),
      );
    }
    return true;
  }

  recordPickedElement(element: PickedDomElement): PickedDomElement {
    this.pickedElements.unshift(element);
    if (this.pickedElements.length > MAX_PICKED_ELEMENTS) {
      this.pickedElements.length = MAX_PICKED_ELEMENTS;
    }
    this.emitChange();
    return element;
  }

  consumePickedElement(id: string): PickedDomElement | null {
    const idx = this.pickedElements.findIndex((item) => item.id === id);
    if (idx < 0) return null;
    const [removed] = this.pickedElements.splice(idx, 1);
    this.emitChange();
    return removed ?? null;
  }

  close(): void {
    this.closed = true;
    for (const waiter of this.waiters) {
      clearTimeout(waiter.timeout);
      waiter.resolve(null);
    }
    this.waiters.clear();
    for (const entry of this.pending.values()) {
      clearTimeout(entry.timeout);
      entry.reject(new Error("Chrome extension bridge closed"));
    }
    this.pending.clear();
    this.queue.length = 0;
    const hadState =
      this.registration !== null ||
      this.lastSeenEpochMs !== 0 ||
      this.preferredOverride !== null ||
      this.pickedElements.length > 0;
    this.registration = null;
    this.lastSeenEpochMs = 0;
    this.preferredOverride = null;
    this.pickedElements.length = 0;
    if (hadState) {
      this.emitChange();
    }
    this.listeners.clear();
  }

  private dispatchToWaiters(): void {
    if (!this.registration) return;
    while (this.queue.length > 0 && this.waiters.size > 0) {
      const matchingWaiter = [...this.waiters].find(
        (waiter) => waiter.instanceId === this.registration?.instanceId,
      );
      if (!matchingWaiter) break;
      const nextCommand = this.queue.shift();
      if (!nextCommand) break;
      clearTimeout(matchingWaiter.timeout);
      this.waiters.delete(matchingWaiter);
      matchingWaiter.resolve(nextCommand);
    }
  }

  private flushWaitersForDifferentInstance(activeInstanceId: string): void {
    for (const waiter of this.waiters) {
      if (waiter.instanceId !== activeInstanceId) {
        clearTimeout(waiter.timeout);
        this.waiters.delete(waiter);
        waiter.resolve(null);
      }
    }
  }
}
