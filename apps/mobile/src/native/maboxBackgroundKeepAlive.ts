import { requireOptionalNativeModule } from "expo";

export type NativeKeepAliveMode =
  | "none"
  | "ios_bg_continued_processing"
  | "ios_begin_background_task"
  | "android_foreground_service";

export interface NativeKeepAliveAcquireResult {
  readonly acquired: boolean;
  readonly taskId: string;
  readonly mode: NativeKeepAliveMode;
  readonly platform: "ios" | "android" | "unavailable";
  readonly reason?: string;
}

export interface NativeKeepAliveStatus {
  readonly active: boolean;
  readonly taskId: string | null;
  readonly mode: NativeKeepAliveMode;
  readonly supportedMode: NativeKeepAliveMode;
  readonly platform: "ios" | "android" | "unavailable";
}

export interface NativeKeepAliveExpiringEvent {
  readonly taskId: string;
  readonly reason: string;
  readonly platform: "ios" | "android";
}

interface NativeKeepAliveSubscription {
  remove(): void;
}

interface MaboxBackgroundKeepAliveNativeModule {
  acquire(taskId: string, title: string, subtitle: string): Promise<NativeKeepAliveAcquireResult>;
  updateProgress(taskId: string, completed: number, total: number, subtitle?: string): boolean;
  release(taskId: string): Promise<boolean>;
  releaseAll(): Promise<void>;
  getStatus(): NativeKeepAliveStatus;
  addListener?(
    eventName: "onExpiring",
    listener: (event: NativeKeepAliveExpiringEvent) => void,
  ): NativeKeepAliveSubscription;
}

export interface MobileBackgroundKeepAliveAdapter {
  acquire(options: {
    readonly taskId: string;
    readonly title: string;
    readonly subtitle: string;
  }): Promise<NativeKeepAliveAcquireResult>;
  updateProgress(options: {
    readonly taskId: string;
    readonly completed: number;
    readonly total: number;
    readonly subtitle?: string;
  }): boolean;
  release(taskId: string): Promise<boolean>;
  releaseAll(): Promise<void>;
  getStatus(): NativeKeepAliveStatus;
  subscribeExpiring(listener: (event: NativeKeepAliveExpiringEvent) => void): () => void;
}

function resolveNativeModule(): MaboxBackgroundKeepAliveNativeModule | null {
  try {
    return requireOptionalNativeModule<MaboxBackgroundKeepAliveNativeModule>(
      "MaboxBackgroundKeepAlive",
    );
  } catch {
    return null;
  }
}

export function createNativeBackgroundKeepAliveAdapter(): MobileBackgroundKeepAliveAdapter {
  return {
    async acquire({ taskId, title, subtitle }) {
      const mod = resolveNativeModule();
      if (!mod) {
        return {
          acquired: false,
          taskId,
          mode: "none",
          platform: "unavailable",
          reason: "native_module_unavailable",
        };
      }
      return mod.acquire(taskId, title, subtitle);
    },
    updateProgress({ taskId, completed, total, subtitle }) {
      const mod = resolveNativeModule();
      if (!mod) return false;
      return mod.updateProgress(taskId, completed, total, subtitle);
    },
    async release(taskId) {
      const mod = resolveNativeModule();
      if (!mod) return false;
      return mod.release(taskId);
    },
    async releaseAll() {
      const mod = resolveNativeModule();
      if (!mod) return;
      await mod.releaseAll();
    },
    getStatus() {
      const mod = resolveNativeModule();
      if (!mod) {
        return {
          active: false,
          taskId: null,
          mode: "none",
          supportedMode: "none",
          platform: "unavailable",
        };
      }
      return mod.getStatus();
    },
    subscribeExpiring(listener) {
      const mod = resolveNativeModule();
      if (!mod?.addListener) return () => {};
      const sub = mod.addListener("onExpiring", listener);
      return () => sub.remove();
    },
  };
}
