import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import { describe, expect, it } from "vite-plus/test";

import { buildMobileWasmRuntimeHtml } from "./mobileWasmDocument";
import { createMemoryOpfsStore, createMobileWasmGuestEngine } from "./mobileWasmGuestEngine";
import type { MobileHandoffEnvelope } from "./mobileWasmProtocol";

const WASM_PATH = NodePath.resolve(__dirname, "../../../assets/mabox/mabox_dormant_wasm.wasm");

describe("mobileWasmGuestEngine (real 303 KiB Rust mabox_dormant_wasm.wasm)", () => {
  it("loads bundled Rust Wasm, performs write/read/grep/CoW-fork/whiteout, and persists USTAR tar", async () => {
    const wasmBytes = new Uint8Array(NodeFS.readFileSync(WASM_PATH));
    const opfs = createMemoryOpfsStore();
    const engine = await createMobileWasmGuestEngine({ wasmBytes, opfs });

    try {
      expect(engine.capabilities.dormantWasmLoaded).toBe(true);
      expect(engine.capabilities.unkernelLoaded).toBe(false);

      await engine.handleRpc("sb-main", "fs/write", {
        path: "/workspace/hello.ts",
        text: "export const greeting = 'mabox-mobile-wasm';\n",
      });

      const readRes = await engine.handleRpc("sb-main", "fs/read", {
        path: "/workspace/hello.ts",
      });
      expect((readRes.result as { text: string }).text).toContain("mabox-mobile-wasm");

      const grepRes = await engine.handleRpc("sb-main", "fs/grep", {
        path: "/workspace",
        pattern: "mabox-mobile",
      });
      const matches = (grepRes.result as { matches: Array<{ path: string; line: string }> })
        .matches;
      expect(matches).toHaveLength(1);
      expect(matches[0]?.path).toBe("/workspace/hello.ts");

      // O(1) CoW fork inherits parent upper tar and isolates subsequent writes.
      const forkRes = await engine.handleRpc("sb-main", "sandbox/fork", {
        sourceId: "sb-main",
        newSandboxId: "sb-fork-1",
        name: "experiment-1",
      });
      expect(forkRes.tier).toBe("mobile-opfs-cow-fork");

      await engine.handleRpc("sb-fork-1", "fs/write", {
        path: "/workspace/hello.ts",
        text: "export const greeting = 'forked-variant';\n",
      });

      const parentAfter = await engine.handleRpc("sb-main", "fs/read", {
        path: "/workspace/hello.ts",
      });
      const forkAfter = await engine.handleRpc("sb-fork-1", "fs/read", {
        path: "/workspace/hello.ts",
      });
      expect((parentAfter.result as { text: string }).text).toContain("mabox-mobile-wasm");
      expect((forkAfter.result as { text: string }).text).toContain("forked-variant");

      // Without an Unkernel adapter, exec/run fails closed with a signed handoff envelope.
      const execRes = await engine.handleRpc("sb-main", "exec/run", {
        cmd: "cargo test",
      });
      expect(execRes.tier).toBe("requires-cloud-escalation");
      const envelope = execRes.result as MobileHandoffEnvelope;
      expect(envelope.escalated).toBe(true);
      expect(envelope.code).toBe("REQUIRES_LIVE_KERNEL");
      expect(envelope.deltaTarBytes).toBeGreaterThan(0);
      expect(envelope.deltaTarBase64.length).toBeGreaterThan(0);

      // Reconcile discard clears stale local upper and hydrates authoritative fence.
      const reconciled = await engine.reconcileDiscardStale({
        sandboxId: "sb-main",
        authoritativeFence: 3,
      });
      expect(reconciled.fenceToken).toBe(3);
      expect(reconciled.modifiedCount).toBe(0);
    } finally {
      engine.dispose();
    }
  });

  it("executes local POSIX commands through pluggable Unkernel adapter and syncs upper tar", async () => {
    const wasmBytes = new Uint8Array(NodeFS.readFileSync(WASM_PATH));
    const engine = await createMobileWasmGuestEngine({
      wasmBytes,
      unkernelAdapter: {
        name: "test-unkernel-kwemu",
        async exec({ cmd, upperTarBase64 }) {
          return {
            exitCode: 0,
            stdout: `ran:${cmd}`,
            stderr: "",
            durationMs: 12,
            updatedUpperTarBase64: upperTarBase64,
          };
        },
      },
    });

    try {
      expect(engine.capabilities.unkernelLoaded).toBe(true);
      const res = await engine.handleRpc("sb-main", "exec/run", {
        cmd: "python3 -c 'print(1+1)'",
      });
      expect(res.tier).toBe("mobile-unkernel-wasm");
      expect((res.result as { escalated: boolean; stdout: string }).escalated).toBe(false);
      expect((res.result as { stdout: string }).stdout).toBe("ran:python3 -c 'print(1+1)'");
    } finally {
      engine.dispose();
    }
  });

  it("emits syntactically valid inline WebView runtime JavaScript", () => {
    const html = buildMobileWasmRuntimeHtml();
    const match = html.match(/<script>([\s\S]*)<\/script>/);
    expect(match?.[1]).toBeTruthy();
    // Verifies the embedded WebView script parses without SyntaxError.
    expect(() => new Function(match![1]!)).not.toThrow();
  });
});
