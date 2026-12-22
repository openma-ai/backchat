// oxlint-disable effecttsgo/node-builtin-import -- unit test loading local Wasm/EROFS fixtures.
import * as NodeFS from "node:fs";
import { describe, expect, it } from "vite-plus/test";

import {
  createExtensionMaboxSandboxBackend,
  fetchViaExtensionBrain,
  probeMaboxExtension,
} from "./maboxExtensionBridge";
import {
  checkMaboxWebRuntimeInvariants,
  createInitialMaboxWebRuntimeState,
  evaluateMaboxWebExecutionRoute,
  stepMaboxWebRuntime,
} from "./maboxWebRuntimeFsm";
import { createMaboxWebWasmEngineFromBytes } from "./maboxWebWasmEngine";

const WASM_PATH = new URL("../../../public/mabox/mabox_dormant_wasm.wasm", import.meta.url);
const EROFS_PATH = new URL("../../../public/mabox/fixture.erofs", import.meta.url);

describe("T3 Web Mabox Local-First Wasm Engine & FSM", () => {
  it("boots real 303 KiB Rust Wasm + EROFS v1, reads/writes/greps, and performs O(1) CoW Fork", async () => {
    const wasmBytes = new Uint8Array(NodeFS.readFileSync(WASM_PATH));
    const erofsBytes = new Uint8Array(NodeFS.readFileSync(EROFS_PATH));
    const engine = await createMaboxWebWasmEngineFromBytes({
      wasmBytes,
      erofsBytes,
      enableOpfs: false,
    });

    try {
      const files = engine.listFiles("sb-main");
      expect(files.length).toBeGreaterThan(0);
      expect(files.every((f) => f.layer === "erofs-lower")).toBe(true);

      const firstPath = files[0]!.path;
      const original = engine.readText("sb-main", firstPath);
      expect(original.layer).toBe("erofs-lower");

      await engine.writeText("sb-main", "/t3-web-note.md", "hello-from-t3-mabox-web\n");
      const grepRes = engine.grep("sb-main", "t3-mabox-web");
      expect(grepRes.hits).toHaveLength(1);
      expect(grepRes.hits[0]?.path).toBe("/t3-web-note.md");

      const { sandbox: forked } = await engine.forkSandbox("sb-main", "exp-1");
      expect(forked.parentId).toBe("sb-main");

      await engine.writeText(forked.id, "/t3-web-note.md", "fork-isolated-copy\n");
      expect(engine.readText("sb-main", "/t3-web-note.md").text).toContain(
        "hello-from-t3-mabox-web",
      );
      expect(engine.readText(forked.id, "/t3-web-note.md").text).toContain("fork-isolated-copy");

      const exported = await engine.exportUpperTar("sb-main");
      expect(exported.bytes).toBeGreaterThan(0);
      expect(exported.sha256.length).toBe(64);

      const reconciled = await engine.reconcileDiscardStale("sb-main", 4);
      expect(reconciled.fenceToken).toBe(4);
      expect(reconciled.modifiedCount).toBe(0);
    } finally {
      engine.dispose();
    }
  });

  it("enforces offline-first preservation and online-only escalation invariants", () => {
    let s = createInitialMaboxWebRuntimeState(false);
    const w = stepMaboxWebRuntime(s, { type: "local_dormant_write" });
    expect(w.ok).toBe(true);
    if (!w.ok) return;
    s = w.state;

    const j = stepMaboxWebRuntime(s, { type: "start_local_unkernel_job" });
    expect(j.ok).toBe(true);
    if (!j.ok) return;
    s = j.state;

    const bg = stepMaboxWebRuntime(s, { type: "enter_background_with_job", reqFence: 1 });
    expect(bg.ok).toBe(true);
    if (!bg.ok) return;
    s = bg.state;

    const exp = stepMaboxWebRuntime(s, { type: "signal_keepalive_expiring" });
    expect(exp.ok).toBe(true);
    if (!exp.ok) return;
    s = exp.state;

    // Cloud escalation is strictly forbidden while offline.
    const denied = stepMaboxWebRuntime(s, { type: "begin_cloud_escalation", reqFence: 1 });
    expect(denied).toEqual({ ok: false, errorCode: "OFFLINE_CLOUD_ESCALATION_FORBIDDEN" });

    // Offline expiry suspends locally and preserves dirty OPFS state.
    const susp = stepMaboxWebRuntime(s, { type: "suspend_offline_on_keepalive_expiry" });
    expect(susp.ok).toBe(true);
    if (!susp.ok) return;
    expect(susp.state.phase).toBe("offline_suspended");
    expect(susp.state.bgKeepAlive).toBe("none");
    expect(susp.state.localDirty).toBe(true);
    expect(checkMaboxWebRuntimeInvariants(susp.state)).toBeNull();

    expect(
      evaluateMaboxWebExecutionRoute({
        networkOnline: false,
        needsPosixExec: true,
        localUnkernelReady: true,
        requiresNativeCloudCompute: true,
        appBackgrounded: false,
        bgKeepAliveExpiring: false,
        watermarkExceeded: true,
      }),
    ).toBe("local_unkernel_wasm");
  });

  it("connects local Mabox-distributed T3 Web to the Mabox Chrome Extension over the content bridge", async () => {
    const listeners = new Set<(event: MessageEvent) => void>();
    const fakeWindow = {
      location: { origin: "http://127.0.0.1:8080" },
      addEventListener(_type: string, fn: (event: MessageEvent) => void) {
        listeners.add(fn);
      },
      removeEventListener(_type: string, fn: (event: MessageEvent) => void) {
        listeners.delete(fn);
      },
      postMessage(msg: Record<string, unknown>, origin: string) {
        expect(origin).toBe("http://127.0.0.1:8080");
        if (msg.source !== "t3-mabox-web") return;
        const reply = (result: unknown) => {
          const ev = {
            source: fakeWindow,
            data: { source: "t3-mabox-extension", requestId: msg.requestId, ok: true, result },
          } as unknown as MessageEvent;
          for (const fn of listeners) fn(ev);
        };
        if (msg.type === "t3_mabox_probe") {
          reply({
            version: "0.2.1",
            extensionId: "mabox-dev-ext",
            handInfo: {
              boot_ms: 9.5,
              wasm_bytes: 309_851,
              erofs_meta: { volume_name: "mabox-ext-repo" },
              opfs_enabled: true,
            },
          });
        } else if (msg.type === "t3_mabox_brain_fetch") {
          reply({
            ok: true,
            status: 200,
            bodyText: JSON.stringify({ exit_code: 0, stdout: "ok-from-brain-sw" }),
          });
        } else if (msg.type === "t3_mabox_hand_rpc") {
          if (msg.method === "sandbox/list") {
            reply({
              duration_ms: 1.2,
              result: {
                sandboxes: [
                  {
                    id: "sb-main",
                    name: "starter-workspace",
                    parentId: null,
                    fenceToken: 1,
                    opfsBytes: 1024,
                    modifiedCount: 1,
                    lastSha256: "abc123",
                  },
                ],
              },
            });
          } else if (msg.method === "fs/read") {
            reply({
              duration_ms: 0.4,
              result: { path: "/README.md", text: "from-ext-opfs", layer: "opfs-upper" },
            });
          } else if (msg.method === "vfs/reconcile") {
            reply({
              duration_ms: 0.9,
              result: {
                sandbox: {
                  id: "sb-main",
                  name: "starter-workspace",
                  parentId: null,
                  fenceToken: 5,
                  opfsBytes: 0,
                  modifiedCount: 0,
                  lastSha256: "def456",
                },
              },
            });
          }
        }
      },
    };

    const prevWindow = (globalThis as { window?: unknown }).window;
    (globalThis as { window?: unknown }).window = fakeWindow;
    try {
      const probe = await probeMaboxExtension(500);
      expect(probe.connected).toBe(true);
      expect(probe.version).toBe("0.2.1");

      const fetched = await fetchViaExtensionBrain({
        url: "http://127.0.0.1:8080/v1/edge-sandboxes/sb-main/escalate",
        method: "POST",
      });
      expect(fetched.ok).toBe(true);
      expect(fetched.bodyText).toContain("ok-from-brain-sw");

      const backend = createExtensionMaboxSandboxBackend(probe);
      expect(backend.transport).toBe("mabox-extension");
      expect((await backend.listSandboxes())[0]?.id).toBe("sb-main");
      expect((await backend.readText("sb-main", "/README.md")).text).toBe("from-ext-opfs");
      const rec = await backend.reconcileDiscardStale("sb-main", 5);
      expect(rec.fenceToken).toBe(5);
    } finally {
      (globalThis as { window?: unknown }).window = prevWindow;
    }
  });
});
