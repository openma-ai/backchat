// Hidden WebView HTML shell on a dedicated HTTPS origin so OPFS and crypto.subtle
// work on both iOS WKWebView (Wasm JIT + Safari 27 JSPI) and Android WebView.

export const MOBILE_WASM_RUNTIME_BASE_URL = "https://mabox-local.t3.codes/";

export function buildMobileWasmRuntimeHtml(): string {
  // oxlint-disable-next-line t3code/no-untranslated-copy -- hidden technical WebView HTML bootstrap with no user-facing UI
  return `<!doctype html>
<html>
<head>
  <meta charset="utf-8" />
  <meta name="viewport" content="width=device-width,initial-scale=1" />
</head>
<body>
<script>
(() => {
  const enc = new TextEncoder();
  const dec = new TextDecoder();
  const OPFS_DIR = "mabox-mobile-v1";
  const sandboxes = new Map();
  let wasmExports = null;
  let erofsBase64 = "";
  let erofsVolumeName = "mabox-mobile-base";
  let maxUpperBytes = 32 * 1024 * 1024;
  let watermarkPolicy = {
    maxCpuMs: 300000,
    maxWallMs: 1800000,
    maxUpperBytes: 16 * 1024 * 1024,
    maxMemoryBytes: 256 * 1024 * 1024,
    softPercent: 70
  };
  let opfsSupported = false;

  function postToHost(payload) {
    if (window.ReactNativeWebView && typeof window.ReactNativeWebView.postMessage === "function") {
      window.ReactNativeWebView.postMessage(JSON.stringify(payload));
    }
  }

  function bytesToBase64(bytes) {
    let bin = "";
    const chunk = 0x8000;
    for (let i = 0; i < bytes.byteLength; i += chunk) {
      bin += String.fromCharCode(...bytes.subarray(i, Math.min(bytes.byteLength, i + chunk)));
    }
    return btoa(bin);
  }

  function base64ToBytes(b64) {
    const bin = atob(b64);
    const out = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i += 1) out[i] = bin.charCodeAt(i);
    return out;
  }

  function normalizePath(p) {
    const clean = (p || "/").replace(/\\/+/g, "/");
    return clean.startsWith("/") ? clean : "/" + clean;
  }

  async function sha256Hex(bytes) {
    if (!globalThis.crypto || !crypto.subtle) return "unavailable";
    const digest = await crypto.subtle.digest("SHA-256", bytes);
    return Array.from(new Uint8Array(digest)).map((b) => b.toString(16).padStart(2, "0")).join("");
  }

  async function getOpfsRoot() {
    if (!navigator.storage || typeof navigator.storage.getDirectory !== "function") return null;
    try {
      const root = await navigator.storage.getDirectory();
      opfsSupported = true;
      return await root.getDirectoryHandle(OPFS_DIR, { create: true });
    } catch {
      return null;
    }
  }

  async function readOpfsTar(sbId) {
    const root = await getOpfsRoot();
    if (!root) return null;
    try {
      const dir = await root.getDirectoryHandle(sbId);
      const fh = await dir.getFileHandle("dormant_upper.tar");
      const file = await fh.getFile();
      return file.size > 0 ? new Uint8Array(await file.arrayBuffer()) : null;
    } catch {
      return null;
    }
  }

  async function writeOpfsTar(sbId, bytes) {
    const root = await getOpfsRoot();
    if (!root) return;
    try {
      const dir = await root.getDirectoryHandle(sbId, { create: true });
      const fh = await dir.getFileHandle("dormant_upper.tar", { create: true });
      const w = await fh.createWritable();
      await w.write(bytes);
      await w.close();
    } catch {
      // Fall back silently to in-memory Wasm session if OPFS write is blocked.
    }
  }

  function wasmDispatch(sessionId, command) {
    if (!wasmExports) throw Object.assign(new Error("Wasm runtime not initialized"), { code: "NOT_READY" });
    const payload = enc.encode(JSON.stringify(command));
    const ptr = wasmExports.dormant_alloc(payload.byteLength);
    try {
      new Uint8Array(wasmExports.memory.buffer, ptr, payload.byteLength).set(payload);
      const resLen = wasmExports.dormant_dispatch(sessionId, ptr, payload.byteLength);
      const resPtr = wasmExports.dormant_result_ptr();
      const raw = new Uint8Array(wasmExports.memory.buffer, resPtr, resLen).slice();
      const parsed = JSON.parse(dec.decode(raw));
      if (!parsed.ok) {
        const err = new Error(parsed.error?.message || "wasm dormant error");
        err.code = parsed.error?.code || "INTERNAL";
        throw err;
      }
      return parsed.result;
    } finally {
      wasmExports.dormant_free(ptr, payload.byteLength);
    }
  }

  function evaluateWatermark(upperBytes, memoryBytes) {
    const pct = Math.min(95, Math.max(10, Math.round(watermarkPolicy.softPercent || 70)));
    if (watermarkPolicy.maxMemoryBytes > 0 && memoryBytes * 100 >= watermarkPolicy.maxMemoryBytes * pct) {
      return "upgrade_compute";
    }
    if (watermarkPolicy.maxUpperBytes > 0 && upperBytes * 100 >= watermarkPolicy.maxUpperBytes * pct) {
      return "upgrade_durable_object";
    }
    return "continue";
  }

  async function persistSandbox(sb) {
    const res = wasmDispatch(sb.sessionId, { op: "export_upper_tar" });
    const tarBytes = base64ToBytes(res.tar_base64);
    sb.opfsBytes = tarBytes.byteLength;
    await writeOpfsTar(sb.id, tarBytes);
    const memBytes = wasmExports.memory.buffer.byteLength;
    const decision = evaluateWatermark(tarBytes.byteLength, memBytes);
    if (decision !== "continue") {
      postToHost({
        type: "watermark_breach",
        sandboxId: sb.id,
        decision,
        upperBytes: tarBytes.byteLength,
        memoryBytes: memBytes,
        cpuMs: 0,
        wallMs: 0
      });
    }
    return tarBytes;
  }

  function summarize(sb) {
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
      deletedCount: 0,
      modifiedPaths: Array.from(sb.upperPaths).sort()
    };
  }

  async function mountSandbox(opts) {
    const sessionId = wasmExports.dormant_session_new(maxUpperBytes >>> 0);
    const useErofs = opts.useErofs !== false && Boolean(erofsBase64);
    if (useErofs) {
      const meta = wasmDispatch(sessionId, { op: "load_erofs", erofs_base64: erofsBase64 });
      if (meta && meta.volume_name) erofsVolumeName = meta.volume_name;
    }
    const sb = {
      id: opts.id,
      name: opts.name,
      sessionId,
      createdAt: Date.now(),
      parentId: opts.parentId || null,
      useErofs,
      fenceToken: opts.fenceToken || 1,
      opfsBytes: 0,
      upperPaths: new Set()
    };
    const tarBytes = opts.initialTar || (await readOpfsTar(sb.id));
    if (tarBytes && tarBytes.byteLength > 0) {
      wasmDispatch(sessionId, { op: "import_upper_tar", tar_base64: bytesToBase64(tarBytes) });
      sb.opfsBytes = tarBytes.byteLength;
      if (opts.initialTar) await writeOpfsTar(sb.id, tarBytes);
    }
    sandboxes.set(sb.id, sb);
    return sb;
  }

  function capabilities() {
    return {
      wasmSupported: typeof WebAssembly === "object",
      jspiSupported: typeof WebAssembly?.Suspending === "function",
      opfsSupported,
      dormantWasmLoaded: wasmExports !== null,
      unkernelLoaded: Boolean(globalThis.__MABOX_UNKERNEL_ADAPTER__),
      userAgent: navigator.userAgent || ""
    };
  }

  async function exportHandoff(sb, code, reason, command) {
    const tarBytes = await persistSandbox(sb);
    return {
      escalated: true,
      code,
      reason,
      command,
      sandboxId: sb.id,
      fenceToken: sb.fenceToken,
      deltaTarBytes: tarBytes.byteLength,
      deltaSha256: await sha256Hex(tarBytes),
      deltaTarBase64: bytesToBase64(tarBytes),
      ...(sb.useErofs && erofsBase64 ? { erofsBase64 } : {})
    };
  }

  async function handleRpc(sandboxId, method, params = {}) {
    const started = performance.now();
    const wrap = (result, tier = "mobile-dormant-wasm") => ({
      tier,
      durationMs: Number((performance.now() - started).toFixed(2)),
      result
    });

    if (method === "runtime/probe") return wrap(capabilities());
    if (method === "sandbox/list") {
      return wrap({ sandboxes: Array.from(sandboxes.values()).map(summarize), capabilities: capabilities() });
    }
    if (method === "sandbox/create") {
      const id = params.id || ("sb-" + Math.random().toString(36).slice(2, 8));
      const sb = await mountSandbox({ id, name: params.name || ("workspace-" + (sandboxes.size + 1)), useErofs: !params.blank });
      return wrap({ sandbox: summarize(sb) });
    }
    if (method === "sandbox/fork") {
      const src = sandboxes.get(params.sourceId || sandboxId) || sandboxes.values().next().value;
      const tarBytes = await persistSandbox(src);
      const id = params.newSandboxId || ("sb-" + Math.random().toString(36).slice(2, 8));
      const forked = await mountSandbox({ id, name: params.name || (src.name + "-fork"), parentId: src.id, useErofs: src.useErofs, initialTar: tarBytes });
      return wrap({ sandbox: summarize(forked) }, "mobile-opfs-cow-fork");
    }

    const sb = sandboxes.get(sandboxId) || sandboxes.values().next().value;
    if (!sb) throw new Error("No active mobile sandbox");

    switch (method) {
      case "fs/list": {
        const p = normalizePath(params.path || "/");
        return wrap({ path: p, entries: wasmDispatch(sb.sessionId, { op: "list_dir", path: p }) });
      }
      case "fs/stat": {
        const p = normalizePath(params.path || "/");
        return wrap({ path: p, stat: wasmDispatch(sb.sessionId, { op: "stat", path: p }) });
      }
      case "fs/read": {
        const p = normalizePath(params.path || "/");
        const res = wasmDispatch(sb.sessionId, { op: "read_text", path: p });
        return wrap({ path: p, text: res.text, layer: sb.upperPaths.has(p) ? "opfs-upper" : "erofs-lower" });
      }
      case "fs/write": {
        const p = normalizePath(params.path || "/");
        wasmDispatch(sb.sessionId, { op: "write_text", path: p, text: String(params.text ?? ""), create_parents: params.createParents !== false });
        sb.upperPaths.add(p);
        const tarBytes = await persistSandbox(sb);
        return wrap({ path: p, opfsBytes: tarBytes.byteLength, sandbox: summarize(sb) });
      }
      case "fs/mkdir": {
        const p = normalizePath(params.path || "/");
        wasmDispatch(sb.sessionId, { op: "mkdir", path: p, recursive: params.recursive !== false });
        await persistSandbox(sb);
        return wrap({ path: p, sandbox: summarize(sb) });
      }
      case "fs/delete": {
        const p = normalizePath(params.path || "/");
        wasmDispatch(sb.sessionId, { op: "delete", path: p, recursive: Boolean(params.recursive) });
        sb.upperPaths.delete(p);
        await persistSandbox(sb);
        return wrap({ path: p, sandbox: summarize(sb) });
      }
      case "fs/grep": {
        const p = normalizePath(params.path || "/");
        const matches = wasmDispatch(sb.sessionId, { op: "grep", path: p, pattern: String(params.pattern ?? ""), case_insensitive: Boolean(params.caseInsensitive) });
        return wrap({ path: p, matches });
      }
      case "fs/export_upper_tar": {
        const tarBytes = await persistSandbox(sb);
        return wrap({ sandboxId: sb.id, fenceToken: sb.fenceToken, bytes: tarBytes.byteLength, sha256: await sha256Hex(tarBytes), tarBase64: bytesToBase64(tarBytes) });
      }
      case "exec/run": {
        const cmd = String(params.cmd ?? "").trim();
        const adapter = globalThis.__MABOX_UNKERNEL_ADAPTER__;
        if (!params.requiresNativeCloudCompute && adapter && typeof adapter.exec === "function") {
          const tarBytes = await persistSandbox(sb);
          const out = await adapter.exec({
            sandboxId: sb.id,
            cmd,
            cwd: params.cwd || "/workspace",
            upperTarBase64: bytesToBase64(tarBytes),
            ...(sb.useErofs && erofsBase64 ? { erofsBase64 } : {}),
            timeoutMs: params.timeoutMs || 30000
          });
          if (out && out.updatedUpperTarBase64) {
            wasmDispatch(sb.sessionId, { op: "clear_upper" });
            wasmDispatch(sb.sessionId, { op: "import_upper_tar", tar_base64: out.updatedUpperTarBase64 });
            await persistSandbox(sb);
          }
          return wrap({ escalated: false, adapter: adapter.name || "unkernel", ...out, sandbox: summarize(sb) }, "mobile-unkernel-wasm");
        }
        return wrap(
          await exportHandoff(
            sb,
            "REQUIRES_LIVE_KERNEL",
            params.requiresNativeCloudCompute
              ? "command explicitly requires native cloud compute"
              : "local unkernel adapter not attached; requires live kernel or cloud escalation",
            cmd
          ),
          "requires-cloud-escalation"
        );
      }
      default:
        throw new Error("Unsupported method: " + method);
    }
  }

  window.__maboxReceiveHostMessage = async (msg) => {
    try {
      if (msg.type === "init") {
        erofsBase64 = msg.erofsBase64 || "";
        if (msg.maxUpperBytes) maxUpperBytes = msg.maxUpperBytes;
        if (msg.watermarkPolicy) watermarkPolicy = msg.watermarkPolicy;
        await getOpfsRoot();
        const wasmBytes = base64ToBytes(msg.wasmBase64);
        const instantiated = await WebAssembly.instantiate(wasmBytes.buffer, {});
        wasmExports = instantiated.instance.exports;
        sandboxes.clear();
        await mountSandbox({ id: "sb-main", name: "main" });
        postToHost({ type: "ready", capabilities: capabilities() });
        return;
      }
      if (msg.type === "control_export_handoff") {
        const sb = sandboxes.get(msg.sandboxId) || sandboxes.values().next().value;
        const env = await exportHandoff(sb, msg.code, msg.reason, msg.command);
        postToHost({ type: "rpc_result", id: msg.id, ok: true, tier: "handoff", result: env });
        return;
      }
      if (msg.type === "control_reconcile_discard") {
        const sb = sandboxes.get(msg.sandboxId) || sandboxes.values().next().value;
        wasmDispatch(sb.sessionId, { op: "clear_upper" });
        sb.upperPaths.clear();
        sb.fenceToken = Math.max(sb.fenceToken, msg.authoritativeFence || 1);
        if (msg.remoteTarBase64) {
          wasmDispatch(sb.sessionId, { op: "import_upper_tar", tar_base64: msg.remoteTarBase64 });
          await writeOpfsTar(sb.id, base64ToBytes(msg.remoteTarBase64));
        } else {
          await persistSandbox(sb);
        }
        postToHost({ type: "rpc_result", id: msg.id, ok: true, tier: "reconcile", result: summarize(sb) });
        return;
      }
      if (msg.type === "rpc") {
        const out = await handleRpc(msg.sandboxId || "sb-main", msg.method, msg.params || {});
        postToHost({ type: "rpc_result", id: msg.id, ok: true, tier: out.tier, durationMs: out.durationMs, result: out.result });
      }
    } catch (err) {
      if (msg && msg.id) {
        postToHost({
          type: "rpc_result",
          id: msg.id,
          ok: false,
          error: { code: err?.code || "INTERNAL", message: String(err?.message || err) }
        });
      } else {
        postToHost({ type: "log", level: "error", message: String(err?.message || err) });
      }
    }
  };

  postToHost({ type: "log", level: "info", message: "Mabox mobile WebView shell loaded" });
})();
</script>
</body>
</html>`;
}
