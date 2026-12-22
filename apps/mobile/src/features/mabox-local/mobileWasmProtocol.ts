import type {
  MobileWatermarkDecision,
  MobileWatermarkPolicy,
} from "../../lib/maboxMobileRuntimeFsm";

export interface MobileWasmCapabilities {
  readonly wasmSupported: boolean;
  readonly jspiSupported: boolean;
  readonly opfsSupported: boolean;
  readonly dormantWasmLoaded: boolean;
  readonly unkernelLoaded: boolean;
  readonly userAgent: string;
}

export interface MobileSandboxSummary {
  readonly id: string;
  readonly name: string;
  readonly state: "dormant" | "unkernel" | "cloud_active";
  readonly baseImage: string;
  readonly createdAt: number;
  readonly fenceToken: number;
  readonly parentId: string | null;
  readonly opfsBytes: number;
  readonly modifiedCount: number;
  readonly deletedCount: number;
  readonly modifiedPaths: ReadonlyArray<string>;
}

export interface MobileHandoffEnvelope {
  readonly escalated: true;
  readonly code: "REQUIRES_LIVE_KERNEL" | "WATERMARK_EXCEEDED" | "KEEPALIVE_EXPIRING";
  readonly reason: string;
  readonly command: string;
  readonly sandboxId: string;
  readonly fenceToken: number;
  readonly deltaTarBytes: number;
  readonly deltaSha256: string;
  readonly deltaTarBase64: string;
  readonly erofsBase64?: string;
}

export interface MobileUnkernelExecResult {
  readonly exitCode: number;
  readonly stdout: string;
  readonly stderr: string;
  readonly durationMs: number;
  readonly updatedUpperTarBase64?: string;
}

export interface MobileUnkernelAdapter {
  readonly name: string;
  exec(input: {
    readonly sandboxId: string;
    readonly cmd: string;
    readonly cwd?: string;
    readonly upperTarBase64: string;
    readonly erofsBase64?: string;
    readonly timeoutMs?: number;
  }): Promise<MobileUnkernelExecResult>;
}

export type HostToWebViewMessage =
  | {
      readonly type: "init";
      readonly wasmBase64: string;
      readonly erofsBase64?: string;
      readonly maxUpperBytes?: number;
      readonly watermarkPolicy?: MobileWatermarkPolicy;
    }
  | {
      readonly type: "rpc";
      readonly id: string;
      readonly sandboxId: string;
      readonly method: string;
      readonly params?: Record<string, unknown>;
    }
  | {
      readonly type: "control_reconcile_discard";
      readonly id: string;
      readonly sandboxId: string;
      readonly authoritativeFence: number;
      readonly remoteTarBase64?: string;
    }
  | {
      readonly type: "control_export_handoff";
      readonly id: string;
      readonly sandboxId: string;
      readonly code: MobileHandoffEnvelope["code"];
      readonly reason: string;
      readonly command: string;
    };

export type WebViewToHostMessage =
  | {
      readonly type: "ready";
      readonly capabilities: MobileWasmCapabilities;
    }
  | {
      readonly type: "rpc_result";
      readonly id: string;
      readonly ok: boolean;
      readonly tier?: string;
      readonly durationMs?: number;
      readonly result?: unknown;
      readonly error?: { readonly code: string; readonly message: string };
    }
  | {
      readonly type: "watermark_breach";
      readonly sandboxId: string;
      readonly decision: MobileWatermarkDecision;
      readonly upperBytes: number;
      readonly memoryBytes: number;
      readonly cpuMs: number;
      readonly wallMs: number;
    }
  | {
      readonly type: "log";
      readonly level: "info" | "warn" | "error";
      readonly message: string;
    };

export function parseWebViewToHostMessage(raw: string): WebViewToHostMessage | null {
  try {
    const parsed = JSON.parse(raw) as Partial<WebViewToHostMessage> | null;
    if (!parsed || typeof parsed !== "object" || typeof parsed.type !== "string") {
      return null;
    }
    if (
      parsed.type === "ready" ||
      parsed.type === "rpc_result" ||
      parsed.type === "watermark_breach" ||
      parsed.type === "log"
    ) {
      return parsed as WebViewToHostMessage;
    }
    return null;
  } catch {
    return null;
  }
}
