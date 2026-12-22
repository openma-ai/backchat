import {
  DEFAULT_MOBILE_WATERMARK_POLICY,
  evaluateMobileWatermark,
  type MobileWatermarkPolicy,
} from "../../lib/maboxMobileRuntimeFsm";
import type {
  MobileHandoffEnvelope,
  MobileSandboxSummary,
  MobileUnkernelAdapter,
  MobileWasmCapabilities,
} from "./mobileWasmProtocol";

interface MaboxDormantWasmExports {
  readonly memory: WebAssembly.Memory;
  dormant_alloc(len: number): number;
  dormant_free(ptr: number, len: number): void;
  dormant_session_new(maxUpperBytes: number): number;
  dormant_session_free(sessionId: number): number;
  dormant_dispatch(sessionId: number, ptr: number, len: number): number;
  dormant_result_ptr(): number;
  dormant_result_len(): number;
}

export interface MobileOpfsStore {
  readUpperTar(sandboxId: string): Promise<Uint8Array | null>;
  writeUpperTar(sandboxId: string, bytes: Uint8Array): Promise<void>;
  deleteSandbox(sandboxId: string): Promise<void>;
  readonly persistent: boolean;
}

interface ManagedSandbox {
  readonly id: string;
  readonly name: string;
  readonly sessionId: number;
  readonly createdAt: number;
  readonly parentId: string | null;
  readonly useErofs: boolean;
  fenceToken: number;
  opfsBytes: number;
  readonly upperPaths: Set<string>;
  readonly deletedPaths: Set<string>;
}

const enc = new TextEncoder();
const dec = new TextDecoder();

export function bytesToBase64(bytes: Uint8Array): string {
  let binary = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.byteLength; i += chunk) {
    binary += String.fromCharCode(...bytes.subarray(i, Math.min(bytes.byteLength, i + chunk)));
  }
  return globalThis.btoa(binary);
}

export function base64ToBytes(b64: string): Uint8Array {
  const binary = globalThis.atob(b64);
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    out[i] = binary.charCodeAt(i);
  }
  return out;
}

function normalizePath(path: string): string {
  const clean = (path || "/").replace(/\/+/g, "/");
  return clean.startsWith("/") ? clean : `/${clean}`;
}

async function sha256Hex(bytes: Uint8Array): Promise<string> {
  if (!globalThis.crypto?.subtle) return "unavailable";
  const copy = new Uint8Array(bytes.byteLength);
  copy.set(bytes);
  const digest = await globalThis.crypto.subtle.digest("SHA-256", copy);
  return Array.from(new Uint8Array(digest))
    .map((b) => b.toString(16).padStart(2, "0"))
    .join("");
}

export function createMemoryOpfsStore(): MobileOpfsStore {
  const map = new Map<string, Uint8Array>();
  return {
    persistent: false,
    async readUpperTar(sandboxId) {
      const existing = map.get(sandboxId);
      return existing ? existing.slice() : null;
    },
    async writeUpperTar(sandboxId, bytes) {
      map.set(sandboxId, bytes.slice());
    },
    async deleteSandbox(sandboxId) {
      map.delete(sandboxId);
    },
  };
}

export interface MobileWasmGuestEngine {
  readonly capabilities: MobileWasmCapabilities;
  setUnkernelAdapter(adapter: MobileUnkernelAdapter | null): void;
  handleRpc(
    sandboxId: string,
    method: string,
    params?: Record<string, unknown>,
  ): Promise<{ readonly tier: string; readonly durationMs: number; readonly result: unknown }>;
  exportHandoffEnvelope(input: {
    readonly sandboxId: string;
    readonly code: MobileHandoffEnvelope["code"];
    readonly reason: string;
    readonly command: string;
  }): Promise<MobileHandoffEnvelope>;
  reconcileDiscardStale(input: {
    readonly sandboxId: string;
    readonly authoritativeFence: number;
    readonly remoteTarBase64?: string;
  }): Promise<MobileSandboxSummary>;
  dispose(): void;
}

/**
 * Core on-device multi-sandbox Dormant + pluggable Unkernel engine backed by
 * the real compiled `303 KiB` Rust `mabox_dormant_wasm.wasm` binary.
 *
 * Runs identically in browser/WebView (with OPFS) and in Node unit/integration
 * tests (with `createMemoryOpfsStore`).
 */
export async function createMobileWasmGuestEngine(options: {
  readonly wasmBytes: Uint8Array;
  readonly erofsBase64?: string;
  readonly maxUpperBytes?: number;
  readonly opfs?: MobileOpfsStore;
  readonly unkernelAdapter?: MobileUnkernelAdapter | null;
  readonly watermarkPolicy?: MobileWatermarkPolicy;
  readonly onWatermarkBreach?: (event: {
    readonly sandboxId: string;
    readonly decision: ReturnType<typeof evaluateMobileWatermark>;
    readonly upperBytes: number;
    readonly memoryBytes: number;
    readonly cpuMs: number;
    readonly wallMs: number;
  }) => void;
}): Promise<MobileWasmGuestEngine> {
  const copy = new Uint8Array(options.wasmBytes.byteLength);
  copy.set(options.wasmBytes);
  const instantiated = await WebAssembly.instantiate(copy.buffer, {});
  const wasmExports = instantiated.instance.exports as unknown as MaboxDormantWasmExports;
  const opfs = options.opfs ?? createMemoryOpfsStore();
  const maxUpperBytes = options.maxUpperBytes ?? 32 * 1024 * 1024;
  const watermarkPolicy = options.watermarkPolicy ?? DEFAULT_MOBILE_WATERMARK_POLICY;
  const erofsBase64 = options.erofsBase64 ?? "";
  let erofsVolumeName = "mabox-mobile-base";
  let unkernelAdapter: MobileUnkernelAdapter | null = options.unkernelAdapter ?? null;

  const sandboxes = new Map<string, ManagedSandbox>();

  function wasmDispatch<T>(sessionId: number, command: Record<string, unknown>): T {
    const payload = enc.encode(JSON.stringify(command));
    const ptr = wasmExports.dormant_alloc(payload.byteLength);
    try {
      new Uint8Array(wasmExports.memory.buffer, ptr, payload.byteLength).set(payload);
      const resLen = wasmExports.dormant_dispatch(sessionId, ptr, payload.byteLength);
      const resPtr = wasmExports.dormant_result_ptr();
      const raw = new Uint8Array(wasmExports.memory.buffer, resPtr, resLen).slice();
      const parsed = JSON.parse(dec.decode(raw)) as {
        ok: boolean;
        result?: T;
        error?: { code?: string; message?: string };
      };
      if (!parsed.ok) {
        const err = new Error(parsed.error?.message || "wasm dormant error") as Error & {
          code?: string;
        };
        err.code = parsed.error?.code || "INTERNAL";
        throw err;
      }
      return parsed.result as T;
    } finally {
      wasmExports.dormant_free(ptr, payload.byteLength);
    }
  }

  function indexTarPaths(sb: ManagedSandbox, tarBytes: Uint8Array): void {
    sb.upperPaths.clear();
    sb.deletedPaths.clear();
    for (let off = 0; off + 512 <= tarBytes.byteLength;) {
      const hdr = tarBytes.subarray(off, off + 512);
      if (hdr.every((b) => b === 0)) break;
      const nul = hdr.indexOf(0);
      const rawName = dec.decode(hdr.subarray(0, nul > 0 && nul < 100 ? nul : 100)).trim();
      const sizeOctal = dec.decode(hdr.subarray(124, 136)).replace(/\0.*/, "").trim();
      const size = Number.parseInt(sizeOctal || "0", 8) || 0;
      if (rawName) {
        const norm = normalizePath(rawName.replace(/^\.\//, ""));
        if (norm.includes("/.wh.")) sb.deletedPaths.add(norm);
        else sb.upperPaths.add(norm);
      }
      off += 512 + Math.ceil(size / 512) * 512;
    }
  }

  async function persistSandbox(sb: ManagedSandbox): Promise<Uint8Array> {
    const { tar_base64 } = wasmDispatch<{ tar_base64: string }>(sb.sessionId, {
      op: "export_upper_tar",
    });
    const tarBytes = base64ToBytes(tar_base64);
    sb.opfsBytes = tarBytes.byteLength;
    await opfs.writeUpperTar(sb.id, tarBytes);
    const memoryBytes = wasmExports.memory.buffer.byteLength;
    const decision = evaluateMobileWatermark(
      { cpuMs: 0, wallMs: 0, upperBytes: tarBytes.byteLength, memoryBytes },
      watermarkPolicy,
    );
    if (decision !== "continue") {
      options.onWatermarkBreach?.({
        sandboxId: sb.id,
        decision,
        upperBytes: tarBytes.byteLength,
        memoryBytes,
        cpuMs: 0,
        wallMs: 0,
      });
    }
    return tarBytes;
  }

  function summarize(sb: ManagedSandbox): MobileSandboxSummary {
    return {
      id: sb.id,
      name: sb.name,
      state: "dormant",
      baseImage: sb.useErofs && erofsBase64 ? erofsVolumeName : "empty-upper",
      createdAt: sb.createdAt,
      fenceToken: sb.fenceToken,
      parentId: sb.parentId,
      opfsBytes: sb.opfsBytes,
      modifiedCount: sb.upperPaths.size,
      deletedCount: sb.deletedPaths.size,
      modifiedPaths: Array.from(sb.upperPaths).sort(),
    };
  }

  async function mountSandbox(input: {
    readonly id: string;
    readonly name: string;
    readonly parentId?: string | null;
    readonly fenceToken?: number;
    readonly useErofs?: boolean;
    readonly initialTar?: Uint8Array | null;
  }): Promise<ManagedSandbox> {
    const sessionId = wasmExports.dormant_session_new(maxUpperBytes >>> 0);
    const useErofs = input.useErofs !== false && Boolean(erofsBase64);
    if (useErofs) {
      const meta = wasmDispatch<{ volume_name: string }>(sessionId, {
        op: "load_erofs",
        erofs_base64: erofsBase64,
      });
      if (meta?.volume_name) erofsVolumeName = meta.volume_name;
    }

    const sb: ManagedSandbox = {
      id: input.id,
      name: input.name,
      sessionId,
      createdAt: Date.now(),
      parentId: input.parentId ?? null,
      useErofs,
      fenceToken: input.fenceToken ?? 1,
      opfsBytes: 0,
      upperPaths: new Set(),
      deletedPaths: new Set(),
    };

    const existingTar = input.initialTar ?? (await opfs.readUpperTar(sb.id));
    if (existingTar && existingTar.byteLength > 0) {
      wasmDispatch(sessionId, {
        op: "import_upper_tar",
        tar_base64: bytesToBase64(existingTar),
      });
      indexTarPaths(sb, existingTar);
      sb.opfsBytes = existingTar.byteLength;
      if (input.initialTar) {
        await opfs.writeUpperTar(sb.id, existingTar);
      }
    }
    sandboxes.set(sb.id, sb);
    return sb;
  }

  function resolveSandbox(sandboxId: string): ManagedSandbox {
    const found = sandboxes.get(sandboxId) ?? sandboxes.values().next().value;
    if (!found) throw new Error(`Unknown mobile sandbox: ${sandboxId}`);
    return found;
  }

  // Always boot primary `sb-main` sandbox on initialization.
  await mountSandbox({ id: "sb-main", name: "main" });

  const buildCapabilities = (): MobileWasmCapabilities => ({
    wasmSupported: typeof WebAssembly === "object",
    jspiSupported:
      typeof (WebAssembly as unknown as { Suspending?: unknown }).Suspending === "function",
    opfsSupported: opfs.persistent,
    dormantWasmLoaded: true,
    unkernelLoaded: unkernelAdapter !== null,
    userAgent: typeof navigator !== "undefined" ? navigator.userAgent : "node",
  });

  async function exportHandoffEnvelope(input: {
    readonly sandboxId: string;
    readonly code: MobileHandoffEnvelope["code"];
    readonly reason: string;
    readonly command: string;
  }): Promise<MobileHandoffEnvelope> {
    const sb = resolveSandbox(input.sandboxId);
    const tarBytes = await persistSandbox(sb);
    const deltaSha256 = await sha256Hex(tarBytes);
    return {
      escalated: true,
      code: input.code,
      reason: input.reason,
      command: input.command,
      sandboxId: sb.id,
      fenceToken: sb.fenceToken,
      deltaTarBytes: tarBytes.byteLength,
      deltaSha256,
      deltaTarBase64: bytesToBase64(tarBytes),
      ...(sb.useErofs && erofsBase64 ? { erofsBase64 } : {}),
    };
  }

  async function reconcileDiscardStale(input: {
    readonly sandboxId: string;
    readonly authoritativeFence: number;
    readonly remoteTarBase64?: string;
  }): Promise<MobileSandboxSummary> {
    const sb = resolveSandbox(input.sandboxId);
    wasmDispatch(sb.sessionId, { op: "clear_upper" });
    sb.upperPaths.clear();
    sb.deletedPaths.clear();
    sb.fenceToken = Math.max(sb.fenceToken, input.authoritativeFence);
    if (input.remoteTarBase64) {
      const tarBytes = base64ToBytes(input.remoteTarBase64);
      if (tarBytes.byteLength > 0) {
        wasmDispatch(sb.sessionId, {
          op: "import_upper_tar",
          tar_base64: input.remoteTarBase64,
        });
        indexTarPaths(sb, tarBytes);
      }
      sb.opfsBytes = tarBytes.byteLength;
      await opfs.writeUpperTar(sb.id, tarBytes);
    } else {
      const empty = await persistSandbox(sb);
      sb.opfsBytes = empty.byteLength;
    }
    return summarize(sb);
  }

  return {
    get capabilities() {
      return buildCapabilities();
    },
    setUnkernelAdapter(adapter) {
      unkernelAdapter = adapter;
    },
    async handleRpc(sandboxId, method, params = {}) {
      const started = performance.now();
      const finish = (result: unknown, tier = "mobile-dormant-wasm") => ({
        tier,
        durationMs: Number((performance.now() - started).toFixed(2)),
        result,
      });

      if (method === "runtime/probe") {
        return finish(buildCapabilities());
      }
      if (method === "sandbox/list") {
        return finish({
          sandboxes: Array.from(sandboxes.values()).map(summarize),
          capabilities: buildCapabilities(),
        });
      }
      if (method === "sandbox/create") {
        const id =
          typeof params.id === "string" && params.id.trim().length > 0
            ? params.id.trim()
            : `sb-${Math.random().toString(36).slice(2, 8)}`;
        const name =
          typeof params.name === "string" && params.name.trim().length > 0
            ? params.name.trim()
            : `workspace-${sandboxes.size + 1}`;
        const sb = await mountSandbox({
          id,
          name,
          useErofs: !params.blank,
        });
        return finish({ sandbox: summarize(sb) });
      }
      if (method === "sandbox/fork") {
        const src = resolveSandbox(
          typeof params.sourceId === "string" ? params.sourceId : sandboxId,
        );
        const tarBytes = await persistSandbox(src);
        const id =
          typeof params.newSandboxId === "string" && params.newSandboxId.trim().length > 0
            ? params.newSandboxId.trim()
            : `sb-${Math.random().toString(36).slice(2, 8)}`;
        const name =
          typeof params.name === "string" && params.name.trim().length > 0
            ? params.name.trim()
            : `${src.name}-fork`;
        const forked = await mountSandbox({
          id,
          name,
          parentId: src.id,
          useErofs: src.useErofs,
          initialTar: tarBytes,
        });
        return finish({ sandbox: summarize(forked) }, "mobile-opfs-cow-fork");
      }
      if (method === "sandbox/delete") {
        const targetId = typeof params.id === "string" ? params.id : sandboxId;
        if (sandboxes.size <= 1) {
          throw new Error("At least one local sandbox must remain active");
        }
        const sb = sandboxes.get(targetId);
        if (!sb) throw new Error(`Unknown mobile sandbox: ${targetId}`);
        wasmExports.dormant_session_free(sb.sessionId);
        sandboxes.delete(targetId);
        await opfs.deleteSandbox(targetId);
        return finish({ deleted: targetId });
      }

      const sb = resolveSandbox(sandboxId);
      switch (method) {
        case "fs/list": {
          const p = normalizePath(String(params.path ?? "/"));
          return finish({
            path: p,
            entries: wasmDispatch(sb.sessionId, { op: "list_dir", path: p }),
          });
        }
        case "fs/stat": {
          const p = normalizePath(String(params.path ?? "/"));
          return finish({
            path: p,
            stat: wasmDispatch(sb.sessionId, { op: "stat", path: p }),
          });
        }
        case "fs/read": {
          const p = normalizePath(String(params.path ?? "/"));
          const res = wasmDispatch<{ text: string }>(sb.sessionId, { op: "read_text", path: p });
          return finish({
            path: p,
            text: res.text,
            layer: sb.upperPaths.has(p) ? "opfs-upper" : "erofs-lower",
          });
        }
        case "fs/write": {
          const p = normalizePath(String(params.path ?? "/"));
          const text = String(params.text ?? "");
          wasmDispatch(sb.sessionId, {
            op: "write_text",
            path: p,
            text,
            create_parents: params.createParents !== false,
          });
          sb.upperPaths.add(p);
          sb.deletedPaths.delete(p);
          const tarBytes = await persistSandbox(sb);
          return finish({
            path: p,
            opfsBytes: tarBytes.byteLength,
            sandbox: summarize(sb),
          });
        }
        case "fs/mkdir": {
          const p = normalizePath(String(params.path ?? "/"));
          wasmDispatch(sb.sessionId, {
            op: "mkdir",
            path: p,
            recursive: params.recursive !== false,
          });
          await persistSandbox(sb);
          return finish({ path: p, sandbox: summarize(sb) });
        }
        case "fs/delete": {
          const p = normalizePath(String(params.path ?? "/"));
          wasmDispatch(sb.sessionId, {
            op: "delete",
            path: p,
            recursive: Boolean(params.recursive),
          });
          sb.upperPaths.delete(p);
          const tarBytes = await persistSandbox(sb);
          indexTarPaths(sb, tarBytes);
          return finish({ path: p, sandbox: summarize(sb) });
        }
        case "fs/grep": {
          const p = normalizePath(String(params.path ?? "/"));
          const matches = wasmDispatch(sb.sessionId, {
            op: "grep",
            path: p,
            pattern: String(params.pattern ?? ""),
            case_insensitive: Boolean(params.caseInsensitive),
          });
          return finish({ path: p, matches });
        }
        case "fs/export_upper_tar": {
          const tarBytes = await persistSandbox(sb);
          return finish({
            sandboxId: sb.id,
            fenceToken: sb.fenceToken,
            bytes: tarBytes.byteLength,
            sha256: await sha256Hex(tarBytes),
            tarBase64: bytesToBase64(tarBytes),
          });
        }
        case "exec/run": {
          const cmd = String(params.cmd ?? "").trim();
          if (!cmd) throw new Error("exec/run requires a non-empty cmd");
          const forceCloud = Boolean(params.requiresNativeCloudCompute);
          if (!forceCloud && unkernelAdapter) {
            const tarBytes = await persistSandbox(sb);
            const execResult = await unkernelAdapter.exec({
              sandboxId: sb.id,
              cmd,
              cwd: typeof params.cwd === "string" ? params.cwd : "/workspace",
              upperTarBase64: bytesToBase64(tarBytes),
              ...(sb.useErofs && erofsBase64 ? { erofsBase64 } : {}),
              timeoutMs: typeof params.timeoutMs === "number" ? params.timeoutMs : 30_000,
            });
            if (execResult.updatedUpperTarBase64) {
              const updatedBytes = base64ToBytes(execResult.updatedUpperTarBase64);
              wasmDispatch(sb.sessionId, { op: "clear_upper" });
              if (updatedBytes.byteLength > 0) {
                wasmDispatch(sb.sessionId, {
                  op: "import_upper_tar",
                  tar_base64: execResult.updatedUpperTarBase64,
                });
                indexTarPaths(sb, updatedBytes);
              }
              await persistSandbox(sb);
            }
            return finish(
              {
                escalated: false,
                adapter: unkernelAdapter.name,
                ...execResult,
                sandbox: summarize(sb),
              },
              "mobile-unkernel-wasm",
            );
          }

          const handoff = await exportHandoffEnvelope({
            sandboxId: sb.id,
            code: "REQUIRES_LIVE_KERNEL",
            reason: forceCloud
              ? "command explicitly requires native cloud compute"
              : "local unkernel adapter not attached; requires live kernel or cloud escalation",
            command: cmd,
          });
          return finish(handoff, "requires-cloud-escalation");
        }
        default:
          throw new Error(`Unsupported mobile dormant RPC method: ${method}`);
      }
    },
    exportHandoffEnvelope,
    reconcileDiscardStale,
    dispose() {
      for (const sb of sandboxes.values()) {
        wasmExports.dormant_session_free(sb.sessionId);
      }
      sandboxes.clear();
    },
  };
}
