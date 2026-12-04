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

export interface HubCoreOptions {
  readonly hubName?: string | undefined;
  readonly rpcTimeoutMs?: number | undefined;
  readonly onEvent?: ((event: ControlHubNodeEvent) => void) | undefined;
}

const DEFAULT_RPC_TIMEOUT_MS = 20_000;
const MAX_EVENTS = 100;
const MAX_HISTORY = 60;

export class ControlHubCore {
  readonly hubName: string;
  readonly #rpcTimeoutMs: number;
  readonly #onEvent: ((event: ControlHubNodeEvent) => void) | undefined;
  readonly #nodes = new Map<string, RegisteredNode>();
  readonly #socketToNodeId = new Map<HubSocketAdapter, string>();
  readonly #pendingRpcs = new Map<string, PendingRpc>();
  readonly #consoles = new Set<HubSocketAdapter>();
  readonly #approvals = new Map<string, ApprovalInboxItem>();
  readonly #recentEvents: ControlHubNodeEvent[] = [];
  readonly #superAgentHistory: SuperAgentHistoryEntry[] = [];
  #rpcSeq = 0;

  constructor(options?: HubCoreOptions) {
    this.hubName = options?.hubName?.trim() || "Backchat Control Hub";
    this.#rpcTimeoutMs = options?.rpcTimeoutMs ?? DEFAULT_RPC_TIMEOUT_MS;
    this.#onEvent = options?.onEvent;
  }

  attachConsole(socket: HubSocketAdapter): void {
    this.#consoles.add(socket);
    this.#sendToConsole(socket, {
      type: "snapshot",
      hubName: this.hubName,
      nodes: this.listNodes(),
      approvals: this.listApprovals(),
      events: this.listRecentEvents(),
      history: this.listSuperAgentHistory(),
    });
  }

  detachConsole(socket: HubSocketAdapter): void {
    this.#consoles.delete(socket);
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
      this.#broadcastConsole({ type: "nodes.updated", nodes: this.listNodes() });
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

  #registerNode(
    socket: HubSocketAdapter,
    frame: Extract<NodeToHubFrame, { readonly t: "node.hello" }>,
  ): void {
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
    this.#sendNodeFrame(socket, {
      v: CONTROL_HUB_PROTOCOL_VERSION,
      t: "hub.welcome",
      hubName: this.hubName,
      acceptedAtMs: now,
    });
    this.#broadcastConsole({ type: "nodes.updated", nodes: this.listNodes() });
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
