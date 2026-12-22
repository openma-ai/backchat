// Client bridge connecting Static T3 Web (`/sandboxes`) to the standalone
// Mabox Chrome Extension (Brain MV3 SW + Offscreen Rust Wasm OPFS Hand).

import type {
  MaboxWebCapabilities,
  MaboxWebFileNode,
  MaboxWebGrepHit,
  MaboxWebSandboxSummary,
  MaboxWebWasmEngine,
} from "./maboxWebWasmEngine";

export interface MaboxExtensionHandInfo {
  readonly boot_ms?: number;
  readonly wasm_bytes?: number;
  readonly erofs_meta?: { readonly volume_name?: string };
  readonly opfs_enabled?: boolean;
  readonly node_id?: string;
}

export interface MaboxExtensionProbeResult {
  readonly connected: boolean;
  readonly mode: "content-bridge" | "none";
  readonly version?: string;
  readonly extensionId?: string;
  readonly handInfo?: MaboxExtensionHandInfo;
}

export interface ExtensionBrainFetchResponse {
  readonly ok: boolean;
  readonly status: number;
  readonly bodyText: string;
}

export interface MaboxSandboxBackend {
  readonly transport: "mabox-extension" | "static-web-fallback";
  readonly capabilities: MaboxWebCapabilities;
  listSandboxes(): Promise<ReadonlyArray<MaboxWebSandboxSummary>>;
  listFiles(sandboxId: string): Promise<ReadonlyArray<MaboxWebFileNode>>;
  readText(
    sandboxId: string,
    path: string,
  ): Promise<{
    readonly text: string;
    readonly layer: "erofs-lower" | "opfs-upper";
    readonly durationMs: number;
  }>;
  writeText(
    sandboxId: string,
    path: string,
    text: string,
  ): Promise<{
    readonly opfsBytes: number;
    readonly sha256: string;
    readonly durationMs: number;
  }>;
  deletePath(sandboxId: string, path: string): Promise<void>;
  grep(
    sandboxId: string,
    pattern: string,
  ): Promise<{ readonly hits: ReadonlyArray<MaboxWebGrepHit>; readonly durationMs: number }>;
  forkSandbox(
    sourceId: string,
    name?: string,
  ): Promise<{ readonly sandbox: MaboxWebSandboxSummary; readonly durationMs: number }>;
  exportUpperTar(sandboxId: string): Promise<{
    readonly tarBase64: string;
    readonly bytes: number;
    readonly sha256: string;
    readonly erofsBase64: string;
  }>;
  reconcileDiscardStale(
    sandboxId: string,
    authoritativeFence: number,
    remoteTarBase64?: string,
  ): Promise<MaboxWebSandboxSummary>;
  dispose(): void;
}

interface RawExtensionSandbox {
  readonly id: string;
  readonly name: string;
  readonly parentId?: string | null;
  readonly fenceToken?: number;
  readonly opfsBytes?: number;
  readonly modifiedCount?: number;
  readonly lastSha256?: string;
}

interface RawHandRpcEnvelope<T> {
  readonly duration_ms?: number;
  readonly result: T;
}

function toSandboxSummary(raw: RawExtensionSandbox): MaboxWebSandboxSummary {
  return {
    id: raw.id,
    name: raw.name,
    parentId: raw.parentId ?? null,
    fenceToken: raw.fenceToken ?? 1,
    opfsBytes: raw.opfsBytes ?? 0,
    modifiedCount: raw.modifiedCount ?? 0,
    lastSha256: raw.lastSha256 ?? "-",
  };
}

function sendViaContentBridge<T>(payload: Record<string, unknown>, timeoutMs = 10_000): Promise<T> {
  return new Promise((resolve, reject) => {
    if (typeof window === "undefined") {
      reject(new Error("window unavailable"));
      return;
    }
    const requestId = `t3-ext-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
    const timer = setTimeout(() => {
      window.removeEventListener("message", onMessage);
      reject(new Error("Mabox extension bridge timeout"));
    }, timeoutMs);

    const onMessage = (event: MessageEvent) => {
      if (event.source !== window) return;
      const data = event.data as {
        source?: string;
        requestId?: string;
        ok?: boolean;
        result?: T;
        detail?: string;
      } | null;
      if (!data || data.source !== "t3-mabox-extension" || data.requestId !== requestId) return;
      clearTimeout(timer);
      window.removeEventListener("message", onMessage);
      if (data.ok) resolve(data.result as T);
      else reject(new Error(data.detail ?? "Mabox extension bridge request failed"));
    };

    window.addEventListener("message", onMessage);
    window.postMessage({ source: "t3-mabox-web", requestId, ...payload }, window.location.origin);
  });
}

export function subscribeMaboxExtensionReady(onReady: () => void): () => void {
  if (typeof window === "undefined") return () => {};
  const handler = (event: MessageEvent) => {
    if (event.source !== window) return;
    const data = event.data as { source?: string; event?: string } | null;
    if (data?.source === "t3-mabox-extension" && data.event === "ready") {
      onReady();
    }
  };
  window.addEventListener("message", handler);
  return () => window.removeEventListener("message", handler);
}

export async function probeMaboxExtension(timeoutMs = 700): Promise<MaboxExtensionProbeResult> {
  try {
    const res = await sendViaContentBridge<{
      version?: string;
      extensionId?: string;
      handInfo?: MaboxExtensionHandInfo;
    }>({ type: "t3_mabox_probe" }, timeoutMs);
    return {
      connected: true,
      mode: "content-bridge",
      ...(res.version ? { version: res.version } : {}),
      ...(res.extensionId ? { extensionId: res.extensionId } : {}),
      ...(res.handInfo ? { handInfo: res.handInfo } : {}),
    };
  } catch {
    return { connected: false, mode: "none" };
  }
}

export async function callMaboxExtensionHand<T>(
  sandboxId: string,
  method: string,
  params: Record<string, unknown> = {},
): Promise<RawHandRpcEnvelope<T>> {
  return sendViaContentBridge<RawHandRpcEnvelope<T>>({
    type: "t3_mabox_hand_rpc",
    sandboxId,
    method,
    params,
  });
}

export async function fetchViaExtensionBrain(input: {
  readonly url: string;
  readonly method: "GET" | "POST" | "PUT";
  readonly headers?: Record<string, string>;
  readonly body?: string;
}): Promise<ExtensionBrainFetchResponse> {
  return sendViaContentBridge<ExtensionBrainFetchResponse>(
    {
      type: "t3_mabox_brain_fetch",
      url: input.url,
      method: input.method,
      headers: input.headers ?? {},
      ...(input.body !== undefined ? { body: input.body } : {}),
    },
    20_000,
  );
}

export function createExtensionMaboxSandboxBackend(
  probe: MaboxExtensionProbeResult,
): MaboxSandboxBackend {
  const handInfo = probe.handInfo;
  const capabilities: MaboxWebCapabilities = {
    bootMs: handInfo?.boot_ms ?? 0,
    wasmSizeBytes: handInfo?.wasm_bytes ?? 309_851,
    jspiSupported:
      typeof (WebAssembly as unknown as { Suspending?: unknown }).Suspending === "function",
    opfsSupported: handInfo?.opfs_enabled !== false,
    erofsVolumeName: handInfo?.erofs_meta?.volume_name ?? "mabox-ext-repo",
  };

  return {
    transport: "mabox-extension",
    capabilities,
    async listSandboxes() {
      const env = await callMaboxExtensionHand<{ sandboxes: RawExtensionSandbox[] }>(
        "sb-main",
        "sandbox/list",
      );
      return env.result.sandboxes.map(toSandboxSummary);
    },
    async listFiles(sandboxId) {
      const env = await callMaboxExtensionHand<{
        entries: ReadonlyArray<{
          path: string;
          is_file: boolean;
          size_bytes: number;
          layer: "erofs-lower" | "opfs-upper";
        }>;
      }>(sandboxId, "fs/tree");
      return env.result.entries
        .filter((e) => e.is_file)
        .map((e) => ({
          path: e.path,
          sizeBytes: e.size_bytes,
          layer: e.layer,
        }));
    },
    async readText(sandboxId, path) {
      const env = await callMaboxExtensionHand<{
        text: string;
        layer: "erofs-lower" | "opfs-upper";
      }>(sandboxId, "fs/read", { path });
      return {
        text: env.result.text,
        layer: env.result.layer,
        durationMs: env.duration_ms ?? 0,
      };
    },
    async writeText(sandboxId, path, text) {
      const env = await callMaboxExtensionHand<{
        opfs_tar_bytes: number;
        sha256?: string;
      }>(sandboxId, "fs/write", { path, text });
      return {
        opfsBytes: env.result.opfs_tar_bytes,
        sha256: env.result.sha256 ?? "-",
        durationMs: env.duration_ms ?? 0,
      };
    },
    async deletePath(sandboxId, path) {
      await callMaboxExtensionHand(sandboxId, "fs/delete", { path, recursive: false });
    },
    async grep(sandboxId, pattern) {
      const env = await callMaboxExtensionHand<{
        matches: ReadonlyArray<{ path: string; line_number: number; line: string }>;
      }>(sandboxId, "fs/grep", { path: "/", pattern, case_insensitive: true });
      return {
        hits: env.result.matches.map((m) => ({
          path: m.path,
          lineNumber: m.line_number,
          line: m.line,
        })),
        durationMs: env.duration_ms ?? 0,
      };
    },
    async forkSandbox(sourceId, name) {
      const env = await callMaboxExtensionHand<{ sandbox: RawExtensionSandbox }>(
        sourceId,
        "sandbox/fork",
        { sourceId, ...(name ? { name } : {}) },
      );
      return {
        sandbox: toSandboxSummary(env.result.sandbox),
        durationMs: env.duration_ms ?? 0,
      };
    },
    async exportUpperTar(sandboxId) {
      const env = await callMaboxExtensionHand<{
        tar_base64: string;
        size_bytes: number;
        sha256: string;
        erofs_base64?: string;
      }>(sandboxId, "vfs/export_tar");
      return {
        tarBase64: env.result.tar_base64,
        bytes: env.result.size_bytes,
        sha256: env.result.sha256,
        erofsBase64: env.result.erofs_base64 ?? "",
      };
    },
    async reconcileDiscardStale(sandboxId, authoritativeFence, remoteTarBase64) {
      const env = await callMaboxExtensionHand<{ sandbox: RawExtensionSandbox }>(
        sandboxId,
        "vfs/reconcile",
        {
          authoritativeFence,
          ...(remoteTarBase64 ? { remoteTarBase64 } : {}),
        },
      );
      return toSandboxSummary(env.result.sandbox);
    },
    dispose() {
      // Offscreen extension Hand stays alive across static web tab reloads.
    },
  };
}

export function createLocalFallbackMaboxSandboxBackend(
  engine: MaboxWebWasmEngine,
): MaboxSandboxBackend {
  return {
    transport: "static-web-fallback",
    capabilities: engine.capabilities,
    async listSandboxes() {
      return engine.listSandboxes();
    },
    async listFiles(sandboxId) {
      return engine.listFiles(sandboxId);
    },
    async readText(sandboxId, path) {
      return engine.readText(sandboxId, path);
    },
    writeText(sandboxId, path, text) {
      return engine.writeText(sandboxId, path, text);
    },
    deletePath(sandboxId, path) {
      return engine.deletePath(sandboxId, path);
    },
    async grep(sandboxId, pattern) {
      return engine.grep(sandboxId, pattern);
    },
    forkSandbox(sourceId, name) {
      return engine.forkSandbox(sourceId, name);
    },
    exportUpperTar(sandboxId) {
      return engine.exportUpperTar(sandboxId);
    },
    reconcileDiscardStale(sandboxId, authoritativeFence, remoteTarBase64) {
      return engine.reconcileDiscardStale(sandboxId, authoritativeFence, remoteTarBase64);
    },
    dispose() {
      engine.dispose();
    },
  };
}
