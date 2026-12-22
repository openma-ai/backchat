import { Asset } from "expo-asset";
import * as FileSystem from "expo-file-system";
import * as Network from "expo-network";
import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import { AppState, View } from "react-native";
import { WebView, type WebViewMessageEvent } from "react-native-webview";

import { createNativeBackgroundKeepAliveAdapter } from "../../native/maboxBackgroundKeepAlive";
import {
  MobileLocalRuntimeController,
  type MobileLocalRuntimeSnapshot,
  type MobileWebViewBridgePort,
} from "./mobileLocalRuntimeController";
import { buildMobileWasmRuntimeHtml, MOBILE_WASM_RUNTIME_BASE_URL } from "./mobileWasmDocument";
import {
  parseWebViewToHostMessage,
  type HostToWebViewMessage,
  type MobileHandoffEnvelope,
  type MobileSandboxSummary,
  type MobileWasmCapabilities,
} from "./mobileWasmProtocol";

// Bundled 303 KiB Rust `mabox_dormant_wasm.wasm` binary (`mabox-dormant-core`).
const DORMANT_WASM_ASSET = require("../../../assets/mabox/mabox_dormant_wasm.wasm") as number;

const RUNTIME_HTML = buildMobileWasmRuntimeHtml();
const DEFAULT_RPC_TIMEOUT_MS = 30_000;

interface PendingRpcCall {
  readonly resolve: (value: {
    readonly tier: string;
    readonly durationMs: number;
    readonly result: unknown;
  }) => void;
  readonly reject: (reason: Error) => void;
  readonly timer: ReturnType<typeof setTimeout>;
}

const sharedController = new MobileLocalRuntimeController({
  keepAlive: createNativeBackgroundKeepAliveAdapter(),
  initialNetworkOnline: true,
});

export function getMobileLocalRuntimeController(): MobileLocalRuntimeController {
  return sharedController;
}

function subscribeController(onStoreChange: () => void): () => void {
  return sharedController.subscribe(onStoreChange);
}

function getControllerSnapshot(): MobileLocalRuntimeSnapshot {
  return sharedController.getSnapshot();
}

export function useMobileLocalRuntimeSnapshot(): MobileLocalRuntimeSnapshot {
  return useSyncExternalStore(subscribeController, getControllerSnapshot, getControllerSnapshot);
}

async function loadBundledDormantWasmBase64(): Promise<string> {
  const asset = Asset.fromModule(DORMANT_WASM_ASSET);
  if (!asset.localUri) {
    await asset.downloadAsync();
  }
  const uri = asset.localUri ?? asset.uri;
  return FileSystem.readAsStringAsync(uri, {
    encoding: FileSystem.EncodingType.Base64,
  });
}

/**
 * Hidden 1x1 `react-native-webview` host that powers on-device `Dormant` Wasm +
 * pluggable `Unkernel` Wasm JIT execution on iOS (`WKWebView`) and Android (`WebView`).
 *
 * Mounts zero native WebView instances until `sharedController.setEnabled(true)` is
 * activated, keeping default mobile app startup cost strictly zero.
 */
export function MobileLocalRuntimeHost() {
  const snapshot = useMobileLocalRuntimeSnapshot();
  if (!snapshot.enabled) return null;
  return <ActiveMobileLocalRuntimeWebView />;
}

function ActiveMobileLocalRuntimeWebView() {
  const webViewRef = useRef<WebView<object>>(null);
  const pendingRef = useRef<Map<string, PendingRpcCall>>(new Map());
  const seqRef = useRef(0);
  const [reloadNonce, setReloadNonce] = useState(0);

  function postMessageToWebView(message: HostToWebViewMessage): void {
    const serialized = JSON.stringify(message);
    webViewRef.current?.injectJavaScript(
      `window.__maboxReceiveHostMessage && window.__maboxReceiveHostMessage(${serialized}); true;`,
    );
  }

  function callWebView<T>(
    messageFactory: (id: string) => HostToWebViewMessage,
  ): Promise<{ readonly tier: string; readonly durationMs: number; readonly result: T }> {
    return new Promise((resolve, reject) => {
      seqRef.current += 1;
      const id = `mabox-rpc-${seqRef.current}`;
      const timer = setTimeout(() => {
        pendingRef.current.delete(id);
        reject(new Error(`Mobile WebView RPC timed out (${id})`));
      }, DEFAULT_RPC_TIMEOUT_MS);
      pendingRef.current.set(id, {
        resolve: resolve as PendingRpcCall["resolve"],
        reject,
        timer,
      });
      postMessageToWebView(messageFactory(id));
    });
  }

  function createBridgePort(capabilities: MobileWasmCapabilities): MobileWebViewBridgePort {
    return {
      capabilities,
      rpc<T = unknown>(sandboxId: string, method: string, params?: Record<string, unknown>) {
        return callWebView<T>((id) => ({
          type: "rpc",
          id,
          sandboxId,
          method,
          ...(params ? { params } : {}),
        }));
      },
      async exportHandoffEnvelope(input) {
        const res = await callWebView<MobileHandoffEnvelope>((id) => ({
          type: "control_export_handoff",
          id,
          sandboxId: input.sandboxId,
          code: input.code,
          reason: input.reason,
          command: input.command,
        }));
        return res.result;
      },
      async reconcileDiscardStale(input) {
        const res = await callWebView<MobileSandboxSummary>((id) => ({
          type: "control_reconcile_discard",
          id,
          sandboxId: input.sandboxId,
          authoritativeFence: input.authoritativeFence,
          ...(input.remoteTarBase64 ? { remoteTarBase64: input.remoteTarBase64 } : {}),
        }));
        return res.result;
      },
    };
  }

  // oxlint-disable-next-line t3code/no-unreasoned-state-sync -- wires native AppState and Network observers into the mobile local runtime controller
  useEffect(() => {
    let active = true;
    void Network.getNetworkStateAsync()
      .then((state) => {
        if (!active) return;
        void sharedController.handleNetworkChange(state.isConnected !== false);
      })
      .catch(() => undefined);

    const netSub = Network.addNetworkStateListener((state) => {
      void sharedController.handleNetworkChange(state.isConnected !== false);
    });

    const appSub = AppState.addEventListener("change", (nextState) => {
      if (nextState === "active" || nextState === "background" || nextState === "inactive") {
        void sharedController.handleAppStateChange(nextState);
      }
    });

    return () => {
      active = false;
      netSub.remove();
      appSub.remove();
      for (const entry of pendingRef.current.values()) {
        clearTimeout(entry.timer);
        entry.reject(new Error("Mobile WebView host unmounted"));
      }
      pendingRef.current.clear();
      sharedController.detachBridge();
    };
  }, []);

  function handleLoadEnd(): void {
    void loadBundledDormantWasmBase64()
      .then((wasmBase64) => {
        postMessageToWebView({
          type: "init",
          wasmBase64,
        });
      })
      .catch(() => {
        sharedController.detachBridge();
      });
  }

  function handleMessage(event: WebViewMessageEvent): void {
    const parsed = parseWebViewToHostMessage(event.nativeEvent.data);
    if (!parsed) return;

    if (parsed.type === "ready") {
      sharedController.attachBridge(createBridgePort(parsed.capabilities), parsed.capabilities);
      return;
    }

    if (parsed.type === "watermark_breach") {
      if (parsed.decision !== "continue") {
        void sharedController.handleWatermarkBreach({
          sandboxId: parsed.sandboxId,
          decision: parsed.decision,
          upperBytes: parsed.upperBytes,
          memoryBytes: parsed.memoryBytes,
        });
      }
      return;
    }

    if (parsed.type === "rpc_result") {
      const pending = pendingRef.current.get(parsed.id);
      if (!pending) return;
      pendingRef.current.delete(parsed.id);
      clearTimeout(pending.timer);
      if (parsed.ok) {
        pending.resolve({
          tier: parsed.tier ?? "mobile-dormant-wasm",
          durationMs: parsed.durationMs ?? 0,
          result: parsed.result,
        });
      } else {
        const err = new Error(parsed.error?.message ?? "Mobile WebView RPC failed") as Error & {
          code?: string;
        };
        err.code = parsed.error?.code ?? "INTERNAL";
        pending.reject(err);
      }
    }
  }

  function handleProcessTerminated(): void {
    sharedController.detachBridge();
    setReloadNonce((n) => n + 1);
  }

  return (
    <View
      pointerEvents="none"
      accessible={false}
      style={{ position: "absolute", width: 1, height: 1, opacity: 0, overflow: "hidden" }}
    >
      <WebView
        key={reloadNonce}
        ref={webViewRef}
        source={{ html: RUNTIME_HTML, baseUrl: MOBILE_WASM_RUNTIME_BASE_URL }}
        originWhitelist={["https://mabox-local.t3.codes", "about:blank"]}
        javaScriptEnabled
        domStorageEnabled
        onLoadEnd={handleLoadEnd}
        onMessage={handleMessage}
        onContentProcessDidTerminate={handleProcessTerminated}
        onRenderProcessGone={handleProcessTerminated}
      />
    </View>
  );
}
