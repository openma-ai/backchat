// Real 303 KiB Rust `mabox_dormant_wasm.wasm` + EROFS v1 + OPFS browser engine
// powering T3 Web's local-first sandbox workbench (`/sandboxes`).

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

export interface MaboxWebSandboxSummary {
  readonly id: string;
  readonly name: string;
  readonly parentId: string | null;
  readonly fenceToken: number;
  readonly opfsBytes: number;
  readonly modifiedCount: number;
  readonly lastSha256: string;
}

export interface MaboxWebFileNode {
  readonly path: string;
  readonly sizeBytes: number;
  readonly layer: "erofs-lower" | "opfs-upper";
}

export interface MaboxWebGrepHit {
  readonly path: string;
  readonly lineNumber: number;
  readonly line: string;
}

export interface MaboxWebCapabilities {
  readonly bootMs: number;
  readonly wasmSizeBytes: number;
  readonly jspiSupported: boolean;
  readonly opfsSupported: boolean;
  readonly erofsVolumeName: string;
}

export interface MaboxWebWasmEngine {
  readonly capabilities: MaboxWebCapabilities;
  listSandboxes(): ReadonlyArray<MaboxWebSandboxSummary>;
  listFiles(sandboxId: string): ReadonlyArray<MaboxWebFileNode>;
  readText(
    sandboxId: string,
    path: string,
  ): {
    readonly text: string;
    readonly layer: "erofs-lower" | "opfs-upper";
    readonly durationMs: number;
  };
  writeText(
    sandboxId: string,
    path: string,
    text: string,
  ): Promise<{ readonly opfsBytes: number; readonly sha256: string; readonly durationMs: number }>;
  deletePath(sandboxId: string, path: string): Promise<void>;
  grep(
    sandboxId: string,
    pattern: string,
  ): { readonly hits: ReadonlyArray<MaboxWebGrepHit>; readonly durationMs: number };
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

interface InternalSandbox {
  readonly id: string;
  readonly name: string;
  readonly parentId: string | null;
  readonly sessionId: number;
  fenceToken: number;
  opfsBytes: number;
  lastSha256: string;
  readonly upperPaths: Set<string>;
}

const enc = new TextEncoder();
const dec = new TextDecoder();
const OPFS_DIR = "t3-mabox-web-v1";

export function bytesToBase64(bytes: Uint8Array): string {
  let bin = "";
  const chunk = 0x8000;
  for (let i = 0; i < bytes.byteLength; i += chunk) {
    bin += String.fromCharCode(...bytes.subarray(i, Math.min(bytes.byteLength, i + chunk)));
  }
  return globalThis.btoa(bin);
}

export function base64ToBytes(b64: string): Uint8Array {
  const bin = globalThis.atob(b64);
  const out = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i += 1) {
    out[i] = bin.charCodeAt(i);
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

export async function createMaboxWebWasmEngineFromBytes(options: {
  readonly wasmBytes: Uint8Array;
  readonly erofsBytes?: Uint8Array | null;
  readonly enableOpfs?: boolean;
}): Promise<MaboxWebWasmEngine> {
  const bootStart = performance.now();
  const wasmCopy = new Uint8Array(options.wasmBytes.byteLength);
  wasmCopy.set(options.wasmBytes);
  const instantiated = await WebAssembly.instantiate(wasmCopy.buffer, {});
  const exports = instantiated.instance.exports as unknown as MaboxDormantWasmExports;
  const erofsBase64 = options.erofsBytes ? bytesToBase64(options.erofsBytes) : "";

  let opfsRoot: FileSystemDirectoryHandle | null = null;
  if (
    options.enableOpfs !== false &&
    typeof navigator !== "undefined" &&
    typeof navigator.storage?.getDirectory === "function"
  ) {
    try {
      const root = await navigator.storage.getDirectory();
      opfsRoot = await root.getDirectoryHandle(OPFS_DIR, { create: true });
    } catch {
      opfsRoot = null;
    }
  }

  let erofsVolumeName = "mabox-base";
  const sandboxes = new Map<string, InternalSandbox>();

  function dispatch<T>(sessionId: number, command: Record<string, unknown>): T {
    const payload = enc.encode(JSON.stringify(command));
    const ptr = exports.dormant_alloc(payload.byteLength);
    try {
      new Uint8Array(exports.memory.buffer, ptr, payload.byteLength).set(payload);
      const resLen = exports.dormant_dispatch(sessionId, ptr, payload.byteLength);
      const resPtr = exports.dormant_result_ptr();
      const raw = new Uint8Array(exports.memory.buffer, resPtr, resLen).slice();
      const parsed = JSON.parse(dec.decode(raw)) as {
        ok: boolean;
        result?: T;
        error?: { message?: string };
      };
      if (!parsed.ok) {
        throw new Error(parsed.error?.message ?? "mabox dormant wasm error");
      }
      return parsed.result as T;
    } finally {
      exports.dormant_free(ptr, payload.byteLength);
    }
  }

  async function readOpfsTar(sandboxId: string): Promise<Uint8Array | null> {
    if (!opfsRoot) return null;
    try {
      const dir = await opfsRoot.getDirectoryHandle(sandboxId);
      const fh = await dir.getFileHandle("dormant_upper.tar");
      const file = await fh.getFile();
      return file.size > 0 ? new Uint8Array(await file.arrayBuffer()) : null;
    } catch {
      return null;
    }
  }

  async function writeOpfsTar(sandboxId: string, bytes: Uint8Array): Promise<void> {
    if (!opfsRoot) return;
    try {
      const dir = await opfsRoot.getDirectoryHandle(sandboxId, { create: true });
      const fh = await dir.getFileHandle("dormant_upper.tar", { create: true });
      const writable = await fh.createWritable();
      await writable.write(bytes as unknown as BufferSource);
      await writable.close();
    } catch {
      // Fall back cleanly to in-memory Wasm session if OPFS quota/locks fail.
    }
  }

  function indexTarPaths(sb: InternalSandbox, tarBytes: Uint8Array): void {
    sb.upperPaths.clear();
    for (let off = 0; off + 512 <= tarBytes.byteLength;) {
      const hdr = tarBytes.subarray(off, off + 512);
      if (hdr.every((b) => b === 0)) break;
      const nul = hdr.indexOf(0);
      const rawName = dec.decode(hdr.subarray(0, nul > 0 && nul < 100 ? nul : 100)).trim();
      const sizeOctal = dec.decode(hdr.subarray(124, 136)).replace(/\0.*/, "").trim();
      const size = Number.parseInt(sizeOctal || "0", 8) || 0;
      if (rawName) {
        const norm = normalizePath(rawName.replace(/^\.\//, ""));
        if (!norm.includes("/.wh.")) sb.upperPaths.add(norm);
      }
      off += 512 + Math.ceil(size / 512) * 512;
    }
  }

  async function persistSandbox(sb: InternalSandbox): Promise<{
    readonly tarBase64: string;
    readonly bytes: Uint8Array;
    readonly sha256: string;
  }> {
    const { tar_base64 } = dispatch<{ tar_base64: string }>(sb.sessionId, {
      op: "export_upper_tar",
    });
    const bytes = base64ToBytes(tar_base64);
    const sha256 = await sha256Hex(bytes);
    sb.opfsBytes = bytes.byteLength;
    sb.lastSha256 = sha256;
    await writeOpfsTar(sb.id, bytes);
    return { tarBase64: tar_base64, bytes, sha256 };
  }

  function summarize(sb: InternalSandbox): MaboxWebSandboxSummary {
    return {
      id: sb.id,
      name: sb.name,
      parentId: sb.parentId,
      fenceToken: sb.fenceToken,
      opfsBytes: sb.opfsBytes,
      modifiedCount: sb.upperPaths.size,
      lastSha256: sb.lastSha256,
    };
  }

  async function mountSandbox(input: {
    readonly id: string;
    readonly name: string;
    readonly parentId?: string | null;
    readonly initialTar?: Uint8Array | null;
  }): Promise<InternalSandbox> {
    const sessionId = exports.dormant_session_new(32 * 1024 * 1024);
    if (erofsBase64) {
      const meta = dispatch<{ volume_name?: string }>(sessionId, {
        op: "load_erofs",
        erofs_base64: erofsBase64,
      });
      if (meta?.volume_name) erofsVolumeName = meta.volume_name;
    }
    const sb: InternalSandbox = {
      id: input.id,
      name: input.name,
      parentId: input.parentId ?? null,
      sessionId,
      fenceToken: 1,
      opfsBytes: 0,
      lastSha256: "-",
      upperPaths: new Set(),
    };
    const tar = input.initialTar ?? (await readOpfsTar(sb.id));
    if (tar && tar.byteLength > 0) {
      dispatch(sessionId, { op: "import_upper_tar", tar_base64: bytesToBase64(tar) });
      indexTarPaths(sb, tar);
    }
    await persistSandbox(sb);
    sandboxes.set(sb.id, sb);
    return sb;
  }

  function resolveSandbox(sandboxId: string): InternalSandbox {
    const sb = sandboxes.get(sandboxId) ?? sandboxes.values().next().value;
    if (!sb) throw new Error(`Unknown sandbox ${sandboxId}`);
    return sb;
  }

  function walkDir(sb: InternalSandbox, dir: string): MaboxWebFileNode[] {
    const entries = dispatch<
      ReadonlyArray<{ name: string; is_dir: boolean; is_file: boolean; size_bytes: number }>
    >(sb.sessionId, { op: "list_dir", path: dir });
    const out: MaboxWebFileNode[] = [];
    for (const entry of entries) {
      const full = dir === "/" ? `/${entry.name}` : `${dir}/${entry.name}`;
      if (entry.is_dir) {
        out.push(...walkDir(sb, full));
      } else if (entry.is_file) {
        out.push({
          path: full,
          sizeBytes: entry.size_bytes,
          layer: sb.upperPaths.has(full) ? "opfs-upper" : "erofs-lower",
        });
      }
    }
    return out;
  }

  await mountSandbox({ id: "sb-main", name: "main-base" });

  const capabilities: MaboxWebCapabilities = {
    bootMs: Number((performance.now() - bootStart).toFixed(1)),
    wasmSizeBytes: options.wasmBytes.byteLength,
    jspiSupported:
      typeof (WebAssembly as unknown as { Suspending?: unknown }).Suspending === "function",
    opfsSupported: opfsRoot !== null,
    erofsVolumeName,
  };

  return {
    capabilities,
    listSandboxes() {
      return Array.from(sandboxes.values()).map(summarize);
    },
    listFiles(sandboxId) {
      return walkDir(resolveSandbox(sandboxId), "/");
    },
    readText(sandboxId, path) {
      const sb = resolveSandbox(sandboxId);
      const norm = normalizePath(path);
      const t0 = performance.now();
      const res = dispatch<{ text: string }>(sb.sessionId, { op: "read_text", path: norm });
      return {
        text: res.text,
        layer: sb.upperPaths.has(norm) ? "opfs-upper" : "erofs-lower",
        durationMs: Number((performance.now() - t0).toFixed(2)),
      };
    },
    async writeText(sandboxId, path, text) {
      const sb = resolveSandbox(sandboxId);
      const norm = normalizePath(path);
      const t0 = performance.now();
      dispatch(sb.sessionId, { op: "write_text", path: norm, text, create_parents: true });
      sb.upperPaths.add(norm);
      const persisted = await persistSandbox(sb);
      return {
        opfsBytes: persisted.bytes.byteLength,
        sha256: persisted.sha256,
        durationMs: Number((performance.now() - t0).toFixed(2)),
      };
    },
    async deletePath(sandboxId, path) {
      const sb = resolveSandbox(sandboxId);
      const norm = normalizePath(path);
      dispatch(sb.sessionId, { op: "delete", path: norm, recursive: false });
      sb.upperPaths.delete(norm);
      const persisted = await persistSandbox(sb);
      indexTarPaths(sb, persisted.bytes);
    },
    grep(sandboxId, pattern) {
      const sb = resolveSandbox(sandboxId);
      const t0 = performance.now();
      const raw = dispatch<ReadonlyArray<{ path: string; line_number: number; line: string }>>(
        sb.sessionId,
        { op: "grep", path: "/", pattern, case_insensitive: true },
      );
      return {
        hits: raw.map((h) => ({ path: h.path, lineNumber: h.line_number, line: h.line })),
        durationMs: Number((performance.now() - t0).toFixed(2)),
      };
    },
    async forkSandbox(sourceId, name) {
      const src = resolveSandbox(sourceId);
      const t0 = performance.now();
      const persisted = await persistSandbox(src);
      const id = `sb-fork-${sandboxes.size}`;
      const forked = await mountSandbox({
        id,
        name: name?.trim() || `${src.name}-fork-${sandboxes.size}`,
        parentId: src.id,
        initialTar: persisted.bytes,
      });
      return {
        sandbox: summarize(forked),
        durationMs: Number((performance.now() - t0).toFixed(2)),
      };
    },
    async exportUpperTar(sandboxId) {
      const sb = resolveSandbox(sandboxId);
      const persisted = await persistSandbox(sb);
      return {
        tarBase64: persisted.tarBase64,
        bytes: persisted.bytes.byteLength,
        sha256: persisted.sha256,
        erofsBase64,
      };
    },
    async reconcileDiscardStale(sandboxId, authoritativeFence, remoteTarBase64) {
      const sb = resolveSandbox(sandboxId);
      dispatch(sb.sessionId, { op: "clear_upper" });
      sb.upperPaths.clear();
      sb.fenceToken = Math.max(sb.fenceToken, authoritativeFence);
      if (remoteTarBase64) {
        const tarBytes = base64ToBytes(remoteTarBase64);
        if (tarBytes.byteLength > 0) {
          dispatch(sb.sessionId, { op: "import_upper_tar", tar_base64: remoteTarBase64 });
          indexTarPaths(sb, tarBytes);
        }
      }
      await persistSandbox(sb);
      return summarize(sb);
    },
    dispose() {
      for (const sb of sandboxes.values()) {
        exports.dormant_session_free(sb.sessionId);
      }
      sandboxes.clear();
    },
  };
}

export async function createMaboxWebWasmEngineFromAssets(
  basePath = "/mabox",
): Promise<MaboxWebWasmEngine> {
  const cleanBase = basePath.replace(/\/$/, "");
  const [wasmResp, erofsResp] = await Promise.all([
    fetch(`${cleanBase}/mabox_dormant_wasm.wasm`),
    fetch(`${cleanBase}/fixture.erofs`).catch(() => null),
  ]);
  if (!wasmResp.ok) {
    throw new Error(`Failed to fetch mabox_dormant_wasm.wasm (HTTP ${wasmResp.status})`);
  }
  const wasmBytes = new Uint8Array(await wasmResp.arrayBuffer());
  const erofsBytes =
    erofsResp && erofsResp.ok ? new Uint8Array(await erofsResp.arrayBuffer()) : null;
  return createMaboxWebWasmEngineFromBytes({ wasmBytes, erofsBytes, enableOpfs: true });
}
