// @effect-diagnostics globalDate:off globalTimers:off -- standalone runtime-agnostic hub core runs in Node and Cloudflare Workers without Effect runtime.
import {
  CONTROL_HUB_PROTOCOL_VERSION,
  decodeControlHubFrame,
  encodeControlHubFrame,
  type ControlHubMethod,
  type ControlHubNodeEvent,
  type ControlHubNodeMeta,
  type HubToNodeFrame,
  type NodeToHubFrame,
} from "@t3tools/shared/controlHub";

export interface HubSocketAdapter {
  readonly sendText: (payload: string) => void;
  readonly close: (code?: number, reason?: string) => void;
}

interface PendingRpc {
  readonly nodeId: string;
  readonly resolve: (value: { readonly result: unknown; readonly redactionCount: number }) => void;
  readonly reject: (error: Error) => void;
  readonly timer: ReturnType<typeof setTimeout>;
}

interface RegisteredNode {
  meta: ControlHubNodeMeta;
  readonly socket: HubSocketAdapter;
}

export interface ApprovalInboxItem {
  readonly id: string;
  readonly nodeId: string;
  readonly nodeLabel: string;
  readonly threadId: string;
  readonly threadTitle: string;
  readonly requestId: string;
  readonly summary: string;
  readonly options: ReadonlyArray<string>;
  readonly timestampMs: number;
}

export interface SuperAgentHistoryEntry {
  readonly id: string;
  readonly role: "user" | "assistant";
  readonly text: string;
  readonly toolCalls?:
    | ReadonlyArray<{ readonly name: string; readonly summary: string }>
    | undefined;
  readonly timestampMs: number;
}

export interface PairingCodeRecord {
  readonly id: string;
  readonly codeHash: string;
  readonly label: string | null;
  readonly createdAtMs: number;
  readonly expiresAtMs: number;
  attempts: number;
}

export interface PairingCodePublicView {
  readonly id: string;
  readonly label: string | null;
  readonly createdAtMs: number;
  readonly expiresAtMs: number;
  readonly attemptsRemaining: number;
}

export interface PairedNodeRecord {
  readonly nodeId: string;
  readonly tokenHash: string;
  label: string;
  platform: string;
  readonly createdAtMs: number;
  readonly expiresAtMs: number;
  lastSeenAtMs: number | null;
}

export interface PairedNodePublicView {
  readonly nodeId: string;
  readonly label: string;
  readonly platform: string;
  readonly createdAtMs: number;
  readonly expiresAtMs: number;
  readonly lastSeenAtMs: number | null;
  readonly online: boolean;
}

export interface HubCoreOptions {
  readonly hubName?: string | undefined;
  readonly rpcTimeoutMs?: number | undefined;
  readonly onEvent?: ((event: ControlHubNodeEvent) => void) | undefined;
  readonly onPairingChanged?: (() => void) | undefined;
}

const DEFAULT_RPC_TIMEOUT_MS = 20_000;
const MAX_EVENTS = 100;
const MAX_HISTORY = 60;
const MAX_PAIRED_NODES = 32;
const MAX_ACTIVE_PAIRING_CODES = 8;
const MAX_PAIRING_ATTEMPTS_PER_CODE = 5;
const DEFAULT_PAIRING_TTL_SECONDS = 120;
const MIN_PAIRING_TTL_SECONDS = 30;
const MAX_PAIRING_TTL_SECONDS = 600;
const PAIRED_NODE_SESSION_MS = 30 * 24 * 60 * 60 * 1000;
const GLOBAL_PAIR_FAIL_WINDOW_MS = 5 * 60 * 1000;
const GLOBAL_PAIR_FAIL_LIMIT = 15;

const textEncoder = new TextEncoder();

function constantTimeEquals(a: string, b: string): boolean {
  if (a.length !== b.length) return false;
  let diff = 0;
  for (let i = 0; i < a.length; i += 1) {
    diff |= a.charCodeAt(i) ^ b.charCodeAt(i);
  }
  return diff === 0;
}

function randomHex(byteLength: number): string {
  const bytes = new Uint8Array(byteLength);
  crypto.getRandomValues(bytes);
  let out = "";
  for (const byte of bytes) {
    out += byte.toString(16).padStart(2, "0");
  }
  return out;
}

async function sha256Hex(value: string): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", textEncoder.encode(value));
  const bytes = new Uint8Array(digest);
  let out = "";
  for (const byte of bytes) {
    out += byte.toString(16).padStart(2, "0");
  }
  return out;
}

function normalizePairingCode(raw: string): string | null {
  const compact = raw
    .trim()
    .toLowerCase()
    .replace(/[\s-]+/gu, "");
  const withoutPrefix = compact.startsWith("bcp_")
    ? compact.slice(4)
    : compact.startsWith("bcp")
      ? compact.slice(3)
      : compact;
  if (!/^[a-f0-9]{24}$/u.test(withoutPrefix)) {
    return null;
  }
  return `bcp_${withoutPrefix}`;
}

export class ControlHubCore {
  readonly hubName: string;
  readonly #rpcTimeoutMs: number;
  readonly #onEvent: ((event: ControlHubNodeEvent) => void) | undefined;
  readonly #onPairingChanged: (() => void) | undefined;
  readonly #nodes = new Map<string, RegisteredNode>();
  readonly #socketToNodeId = new Map<HubSocketAdapter, string>();
  readonly #socketBoundNodeId = new WeakMap<HubSocketAdapter, string>();
  readonly #pendingRpcs = new Map<string, PendingRpc>();
  readonly #consoles = new Set<HubSocketAdapter>();
  readonly #approvals = new Map<string, ApprovalInboxItem>();
  readonly #recentEvents: ControlHubNodeEvent[] = [];
  readonly #superAgentHistory: SuperAgentHistoryEntry[] = [];
  readonly #pairingCodes = new Map<string, PairingCodeRecord>();
  readonly #pairedNodes = new Map<string, PairedNodeRecord>();
  readonly #recentPairFailures: number[] = [];
  #rpcSeq = 0;

  constructor(options?: HubCoreOptions) {
    this.hubName = options?.hubName?.trim() || "Backchat Control Hub";
    this.#rpcTimeoutMs = options?.rpcTimeoutMs ?? DEFAULT_RPC_TIMEOUT_MS;
    this.#onEvent = options?.onEvent;
    this.#onPairingChanged = options?.onPairingChanged;
  }

  attachConsole(socket: HubSocketAdapter): void {
    this.#consoles.add(socket);
    this.#sendToConsole(socket, {
      type: "snapshot",
      hubName: this.hubName,
      nodes: this.listNodes(),
      pairedNodes: this.listPairedNodes(),
      pairingCodes: this.listPairingCodes(),
      approvals: this.listApprovals(),
      events: this.listRecentEvents(),
      history: this.listSuperAgentHistory(),
    });
  }

  detachConsole(socket: HubSocketAdapter): void {
    this.#consoles.delete(socket);
  }

  bindNodeSocketIdentity(socket: HubSocketAdapter, boundNodeId: string): void {
    this.#socketBoundNodeId.set(socket, boundNodeId);
  }

  listNodes(): ReadonlyArray<ControlHubNodeMeta> {
    return [...this.#nodes.values()]
      .map((entry) => entry.meta)
      .toSorted((a, b) => a.label.localeCompare(b.label));
  }

  getNode(nodeId: string): ControlHubNodeMeta | null {
    return this.#nodes.get(nodeId)?.meta ?? null;
  }

  listApprovals(): ReadonlyArray<ApprovalInboxItem> {
    return [...this.#approvals.values()].toSorted((a, b) => b.timestampMs - a.timestampMs);
  }

  listRecentEvents(): ReadonlyArray<ControlHubNodeEvent> {
    return [...this.#recentEvents];
  }

  listSuperAgentHistory(): ReadonlyArray<SuperAgentHistoryEntry> {
    return [...this.#superAgentHistory];
  }

  appendSuperAgentHistory(entry: SuperAgentHistoryEntry): void {
    this.#superAgentHistory.push(entry);
    if (this.#superAgentHistory.length > MAX_HISTORY) {
      this.#superAgentHistory.splice(0, this.#superAgentHistory.length - MAX_HISTORY);
    }
    this.#broadcastConsole({ type: "superagent.message", entry });
  }

  replaceSuperAgentHistory(entries: ReadonlyArray<SuperAgentHistoryEntry>): void {
    this.#superAgentHistory.splice(
      0,
      this.#superAgentHistory.length,
      ...entries.slice(-MAX_HISTORY),
    );
  }

  exportPairingState(): {
    readonly pairingCodes: ReadonlyArray<PairingCodeRecord>;
    readonly pairedNodes: ReadonlyArray<PairedNodeRecord>;
  } {
    this.#prunePairingState();
    return {
      pairingCodes: [...this.#pairingCodes.values()],
      pairedNodes: [...this.#pairedNodes.values()],
    };
  }

  restorePairingState(state: {
    readonly pairingCodes: ReadonlyArray<PairingCodeRecord>;
    readonly pairedNodes: ReadonlyArray<PairedNodeRecord>;
  }): void {
    this.#pairingCodes.clear();
    for (const code of state.pairingCodes) {
      this.#pairingCodes.set(code.id, { ...code });
    }
    this.#pairedNodes.clear();
    for (const node of state.pairedNodes) {
      this.#pairedNodes.set(node.nodeId, { ...node });
    }
    this.#prunePairingState();
  }

  listPairingCodes(): ReadonlyArray<PairingCodePublicView> {
    this.#prunePairingState();
    return [...this.#pairingCodes.values()]
      .map((entry) => ({
        id: entry.id,
        label: entry.label,
        createdAtMs: entry.createdAtMs,
        expiresAtMs: entry.expiresAtMs,
        attemptsRemaining: Math.max(0, MAX_PAIRING_ATTEMPTS_PER_CODE - entry.attempts),
      }))
      .toSorted((a, b) => b.createdAtMs - a.createdAtMs);
  }

  listPairedNodes(): ReadonlyArray<PairedNodePublicView> {
    this.#prunePairingState();
    return [...this.#pairedNodes.values()]
      .map((entry) => ({
        nodeId: entry.nodeId,
        label: entry.label,
        platform: entry.platform,
        createdAtMs: entry.createdAtMs,
        expiresAtMs: entry.expiresAtMs,
        lastSeenAtMs: this.#nodes.get(entry.nodeId)?.meta.lastSeenAtMs ?? entry.lastSeenAtMs,
        online: this.#nodes.has(entry.nodeId),
      }))
      .toSorted((a, b) => a.label.localeCompare(b.label));
  }

  async createPairingCode(options?: {
    readonly label?: string | undefined;
    readonly ttlSeconds?: number | undefined;
  }): Promise<{
    readonly id: string;
    readonly code: string;
    readonly label: string | null;
    readonly createdAtMs: number;
    readonly expiresAtMs: number;
  }> {
    this.#prunePairingState();
    if (this.#pairingCodes.size >= MAX_ACTIVE_PAIRING_CODES) {
      const oldest = [...this.#pairingCodes.values()].toSorted(
        (a, b) => a.createdAtMs - b.createdAtMs,
      )[0];
      if (oldest) {
        this.#pairingCodes.delete(oldest.id);
      }
    }

    const ttlSeconds = Math.max(
      MIN_PAIRING_TTL_SECONDS,
      Math.min(
        MAX_PAIRING_TTL_SECONDS,
        Math.floor(options?.ttlSeconds ?? DEFAULT_PAIRING_TTL_SECONDS),
      ),
    );
    const now = Date.now();
    const id = `pair-${randomHex(6)}`;
    // 96-bit cryptographic pairing code (same entropy floor as pi-bot tailnet-gateway).
    const code = `bcp_${randomHex(12)}`;
    const codeHash = await sha256Hex(code);
    const label = options?.label?.trim() ? options.label.trim().slice(0, 64) : null;
    const record: PairingCodeRecord = {
      id,
      codeHash,
      label,
      createdAtMs: now,
      expiresAtMs: now + ttlSeconds * 1000,
      attempts: 0,
    };
    this.#pairingCodes.set(id, record);
    this.#onPairingChanged?.();
    this.#broadcastConsole({
      type: "pairing.updated",
      pairingCodes: this.listPairingCodes(),
      pairedNodes: this.listPairedNodes(),
    });
    return {
      id,
      code,
      label,
      createdAtMs: record.createdAtMs,
      expiresAtMs: record.expiresAtMs,
    };
  }

  cancelPairingCode(id?: string): number {
    let removed = 0;
    if (id) {
      if (this.#pairingCodes.delete(id)) removed = 1;
    } else {
      removed = this.#pairingCodes.size;
      this.#pairingCodes.clear();
    }
    if (removed > 0) {
      this.#onPairingChanged?.();
      this.#broadcastConsole({
        type: "pairing.updated",
        pairingCodes: this.listPairingCodes(),
        pairedNodes: this.listPairedNodes(),
      });
    }
    return removed;
  }

  async redeemPairingCode(input: {
    readonly code: string;
    readonly nodeId: string;
    readonly label: string;
    readonly platform: string;
  }): Promise<
    | {
        readonly ok: true;
        readonly nodeId: string;
        readonly nodeToken: string;
        readonly hubName: string;
        readonly expiresAtMs: number;
      }
    | {
        readonly ok: false;
        readonly status: number;
        readonly error: string;
      }
  > {
    const now = Date.now();
    this.#prunePairingState();
    this.#prunePairFailureWindow(now);

    if (this.#recentPairFailures.length >= GLOBAL_PAIR_FAIL_LIMIT) {
      return {
        ok: false,
        status: 429,
        error: "Too many failed pairing attempts. Try again later.",
      };
    }

    const nodeId = input.nodeId.trim().slice(0, 128);
    const label = input.label.trim().slice(0, 64) || nodeId;
    const platform = input.platform.trim().slice(0, 32) || "unknown";
    if (!nodeId || !/^[a-zA-Z0-9._:@-]+$/u.test(nodeId)) {
      return { ok: false, status: 400, error: "Invalid nodeId." };
    }

    if (this.#pairingCodes.size === 0) {
      this.#recentPairFailures.push(now);
      return {
        ok: false,
        status: 403,
        error: "No active pairing code. Generate one in Hub first.",
      };
    }

    const normalized = normalizePairingCode(input.code);
    if (!normalized) {
      this.#recordFailedPairingAttempt(now);
      return { ok: false, status: 403, error: "Invalid pairing code." };
    }

    const candidateHash = await sha256Hex(normalized);
    let matched: PairingCodeRecord | null = null;
    for (const entry of this.#pairingCodes.values()) {
      if (constantTimeEquals(entry.codeHash, candidateHash)) {
        matched = entry;
        break;
      }
    }

    if (!matched) {
      this.#recordFailedPairingAttempt(now);
      return { ok: false, status: 403, error: "Invalid or expired pairing code." };
    }

    if (!this.#pairedNodes.has(nodeId) && this.#pairedNodes.size >= MAX_PAIRED_NODES) {
      return {
        ok: false,
        status: 409,
        error: `Paired node limit (${MAX_PAIRED_NODES}) reached. Revoke an old node first.`,
      };
    }

    // Consume single-use pairing code atomically.
    this.#pairingCodes.delete(matched.id);

    // Mint 256-bit per-node revocable bearer; only SHA-256 hash is stored.
    const nodeToken = `bcn_${randomHex(32)}`;
    const tokenHash = await sha256Hex(nodeToken);
    const expiresAtMs = now + PAIRED_NODE_SESSION_MS;
    const finalLabel = matched.label || label;
    this.#pairedNodes.set(nodeId, {
      nodeId,
      tokenHash,
      label: finalLabel,
      platform,
      createdAtMs: now,
      expiresAtMs,
      lastSeenAtMs: null,
    });
    this.#onPairingChanged?.();
    this.#broadcastConsole({
      type: "pairing.updated",
      pairingCodes: this.listPairingCodes(),
      pairedNodes: this.listPairedNodes(),
    });
    return {
      ok: true,
      nodeId,
      nodeToken,
      hubName: this.hubName,
      expiresAtMs,
    };
  }

  async verifyPairedNodeToken(
    token: string,
  ): Promise<{ readonly ok: true; readonly nodeId: string } | { readonly ok: false }> {
    const trimmed = token.trim();
    if (!/^bcn_[a-f0-9]{64}$/u.test(trimmed)) {
      return { ok: false };
    }
    this.#prunePairingState();
    const candidateHash = await sha256Hex(trimmed);
    for (const record of this.#pairedNodes.values()) {
      if (constantTimeEquals(record.tokenHash, candidateHash)) {
        return { ok: true, nodeId: record.nodeId };
      }
    }
    return { ok: false };
  }

  revokePairedNode(nodeId: string, reason = "Revoked by administrator"): boolean {
    const existed = this.#pairedNodes.delete(nodeId);
    const kicked = this.kickNode(nodeId, reason);
    if (existed) {
      this.#onPairingChanged?.();
      this.#broadcastConsole({
        type: "pairing.updated",
        pairingCodes: this.listPairingCodes(),
        pairedNodes: this.listPairedNodes(),
      });
    }
    return existed || kicked;
  }

  handleNodeMessage(socket: HubSocketAdapter, raw: unknown): void {
    const frame = decodeControlHubFrame(raw);
    if (!frame) {
      socket.close(1003, "Invalid or non-text Control Hub frame");
      return;
    }
    switch (frame.t) {
      case "node.hello": {
        this.#registerNode(socket, frame);
        return;
      }
      case "ping": {
        this.#sendNodeFrame(socket, { v: CONTROL_HUB_PROTOCOL_VERSION, t: "pong", ts: frame.ts });
        this.#touchSocket(socket);
        return;
      }
      case "pong": {
        this.#touchSocket(socket);
        return;
      }
      case "node.rpc.res": {
        this.#touchSocket(socket);
        const pending = this.#pendingRpcs.get(frame.id);
        if (!pending) return;
        this.#pendingRpcs.delete(frame.id);
        clearTimeout(pending.timer);
        if (frame.ok) {
          pending.resolve({ result: frame.result, redactionCount: frame.redactionCount });
        } else {
          pending.reject(new Error(`${frame.code}: ${frame.error}`));
        }
        return;
      }
      case "node.event": {
        this.#touchSocket(socket);
        this.#recordNodeEvent(frame.event);
        return;
      }
      default:
        return;
    }
  }

  handleNodeDisconnect(socket: HubSocketAdapter): void {
    const nodeId = this.#socketToNodeId.get(socket);
    if (!nodeId) return;
    this.#socketToNodeId.delete(socket);
    const current = this.#nodes.get(nodeId);
    if (current && current.socket === socket) {
      this.#nodes.delete(nodeId);
      for (const [id, pending] of this.#pendingRpcs.entries()) {
        if (pending.nodeId === nodeId) {
          clearTimeout(pending.timer);
          this.#pendingRpcs.delete(id);
          pending.reject(new Error(`Node '${nodeId}' disconnected before answering RPC.`));
        }
      }
      this.#broadcastConsole({
        type: "nodes.updated",
        nodes: this.listNodes(),
        pairedNodes: this.listPairedNodes(),
      });
    }
  }

  kickNode(nodeId: string, reason: string): boolean {
    const entry = this.#nodes.get(nodeId);
    if (!entry) return false;
    this.#sendNodeFrame(entry.socket, {
      v: CONTROL_HUB_PROTOCOL_VERSION,
      t: "hub.kick",
      reason,
    });
    entry.socket.close(4001, reason);
    this.handleNodeDisconnect(entry.socket);
    return true;
  }

  invokeNodeRpc(
    nodeId: string,
    method: ControlHubMethod,
    params: Readonly<Record<string, unknown>> = {},
  ): Promise<{ readonly result: unknown; readonly redactionCount: number }> {
    const entry = this.#nodes.get(nodeId);
    if (!entry) {
      return Promise.reject(new Error(`Node '${nodeId}' is not connected.`));
    }
    const id = `rpc-${Date.now()}-${++this.#rpcSeq}`;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.#pendingRpcs.delete(id);
        reject(
          new Error(`RPC '${method}' to node '${nodeId}' timed out after ${this.#rpcTimeoutMs}ms.`),
        );
      }, this.#rpcTimeoutMs);
      if (typeof timer === "object" && "unref" in timer && typeof timer.unref === "function") {
        timer.unref();
      }
      this.#pendingRpcs.set(id, { nodeId, resolve, reject, timer });
      try {
        this.#sendNodeFrame(entry.socket, {
          v: CONTROL_HUB_PROTOCOL_VERSION,
          t: "hub.rpc.req",
          id,
          method,
          params,
        });
      } catch (error) {
        clearTimeout(timer);
        this.#pendingRpcs.delete(id);
        reject(error instanceof Error ? error : new Error(String(error)));
      }
    });
  }

  resolveApprovalLocally(nodeId: string, requestId: string): void {
    const key = `${nodeId}:${requestId}`;
    if (this.#approvals.delete(key)) {
      this.#broadcastConsole({ type: "approvals.updated", approvals: this.listApprovals() });
    }
  }

  #prunePairFailureWindow(now: number): void {
    while (
      this.#recentPairFailures.length > 0 &&
      now - this.#recentPairFailures[0]! > GLOBAL_PAIR_FAIL_WINDOW_MS
    ) {
      this.#recentPairFailures.shift();
    }
  }

  #recordFailedPairingAttempt(now: number): void {
    this.#recentPairFailures.push(now);
    let mutated = false;
    for (const [id, entry] of this.#pairingCodes.entries()) {
      entry.attempts += 1;
      mutated = true;
      if (entry.attempts >= MAX_PAIRING_ATTEMPTS_PER_CODE) {
        this.#pairingCodes.delete(id);
      }
    }
    if (mutated) {
      this.#onPairingChanged?.();
      this.#broadcastConsole({
        type: "pairing.updated",
        pairingCodes: this.listPairingCodes(),
        pairedNodes: this.listPairedNodes(),
      });
    }
  }

  #prunePairingState(): void {
    const now = Date.now();
    let changed = false;
    for (const [id, entry] of this.#pairingCodes.entries()) {
      if (entry.expiresAtMs <= now || entry.attempts >= MAX_PAIRING_ATTEMPTS_PER_CODE) {
        this.#pairingCodes.delete(id);
        changed = true;
      }
    }
    for (const [nodeId, record] of this.#pairedNodes.entries()) {
      if (record.expiresAtMs <= now) {
        this.#pairedNodes.delete(nodeId);
        this.kickNode(nodeId, "Paired node credential expired");
        changed = true;
      }
    }
    if (changed) {
      this.#onPairingChanged?.();
    }
  }

  #registerNode(
    socket: HubSocketAdapter,
    frame: Extract<NodeToHubFrame, { readonly t: "node.hello" }>,
  ): void {
    const boundNodeId = this.#socketBoundNodeId.get(socket);
    if (boundNodeId && frame.node.nodeId !== boundNodeId) {
      socket.close(4003, "Node ID does not match paired credential");
      return;
    }

    const now = Date.now();
    const existing = this.#nodes.get(frame.node.nodeId);
    if (existing && existing.socket !== socket) {
      this.#socketToNodeId.delete(existing.socket);
      existing.socket.close(4000, "Replaced by newer connection");
    }
    const meta: ControlHubNodeMeta = {
      ...frame.node,
      connectedAtMs: now,
      lastSeenAtMs: now,
    };
    this.#nodes.set(meta.nodeId, { meta, socket });
    this.#socketToNodeId.set(socket, meta.nodeId);

    const paired = this.#pairedNodes.get(meta.nodeId);
    if (paired) {
      paired.label = meta.label;
      paired.platform = meta.platform;
      paired.lastSeenAtMs = now;
      this.#onPairingChanged?.();
    }

    this.#sendNodeFrame(socket, {
      v: CONTROL_HUB_PROTOCOL_VERSION,
      t: "hub.welcome",
      hubName: this.hubName,
      acceptedAtMs: now,
    });
    this.#broadcastConsole({
      type: "nodes.updated",
      nodes: this.listNodes(),
      pairedNodes: this.listPairedNodes(),
    });
  }

  #touchSocket(socket: HubSocketAdapter): void {
    const nodeId = this.#socketToNodeId.get(socket);
    if (!nodeId) return;
    const entry = this.#nodes.get(nodeId);
    if (entry) {
      entry.meta = { ...entry.meta, lastSeenAtMs: Date.now() };
    }
  }

  #recordNodeEvent(event: ControlHubNodeEvent): void {
    this.#recentEvents.unshift(event);
    if (this.#recentEvents.length > MAX_EVENTS) {
      this.#recentEvents.length = MAX_EVENTS;
    }
    if (event.eventType === "pending_request.created" && event.requestId) {
      const key = `${event.nodeId}:${event.requestId}`;
      this.#approvals.set(key, {
        id: key,
        nodeId: event.nodeId,
        nodeLabel: event.nodeLabel,
        threadId: event.threadId,
        threadTitle: event.threadTitle,
        requestId: event.requestId,
        summary: event.summary,
        options: event.options ?? [],
        timestampMs: event.timestampMs,
      });
      this.#broadcastConsole({ type: "approvals.updated", approvals: this.listApprovals() });
    } else if (event.eventType === "pending_request.resolved" && event.requestId) {
      this.resolveApprovalLocally(event.nodeId, event.requestId);
    }
    this.#broadcastConsole({ type: "node.event", event });
    this.#onEvent?.(event);
  }

  #sendNodeFrame(socket: HubSocketAdapter, frame: HubToNodeFrame): void {
    socket.sendText(encodeControlHubFrame(frame));
  }

  #sendToConsole(socket: HubSocketAdapter, payload: unknown): void {
    try {
      socket.sendText(JSON.stringify(payload));
    } catch {
      this.#consoles.delete(socket);
    }
  }

  #broadcastConsole(payload: unknown): void {
    const serialized = JSON.stringify(payload);
    for (const socket of this.#consoles) {
      try {
        socket.sendText(serialized);
      } catch {
        this.#consoles.delete(socket);
      }
    }
  }
}
