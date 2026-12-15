import { sign as signApplication, type SignOptions } from "@electron/osx-sign";

const VZ_HELPER_SUFFIX = "/Contents/Resources/mabox/mabox-vz-helper";
const NON_EXECUTABLE_RESOURCE_SEGMENTS = [
  "/Contents/Resources/server-compile-cache/",
  "/Contents/Resources/app.asar.unpacked/apps/server/dist/client/assets/",
  "/Contents/Resources/mabox/guest-artifacts.tar.gz",
] as const;

function shouldIgnoreNonExecutableData(filePath: string): boolean {
  return NON_EXECUTABLE_RESOURCE_SEGMENTS.some((segment) => filePath.includes(segment));
}

function mergeIgnore(existing: SignOptions["ignore"]): NonNullable<SignOptions["ignore"]> {
  if (!existing) return shouldIgnoreNonExecutableData;
  if (typeof existing === "function") {
    return (filePath: string) => shouldIgnoreNonExecutableData(filePath) || existing(filePath);
  }
  if (existing instanceof RegExp) {
    return (filePath: string) => shouldIgnoreNonExecutableData(filePath) || existing.test(filePath);
  }
  if (typeof existing === "string") {
    return (filePath: string) =>
      shouldIgnoreNonExecutableData(filePath) || filePath.includes(existing);
  }
  return [...existing, shouldIgnoreNonExecutableData] as NonNullable<SignOptions["ignore"]>;
}

export default async function sign(options: SignOptions): Promise<void> {
  const vzHelperEntitlements = process.env.T3CODE_MAC_VZ_HELPER_ENTITLEMENTS_PATH?.trim();
  const baseOptionsForFile = options.optionsForFile;
  const optionsForFile: SignOptions["optionsForFile"] = vzHelperEntitlements
    ? (filePath, fileOptions) => {
        const base = baseOptionsForFile ? baseOptionsForFile(filePath, fileOptions) : {};
        if (filePath.endsWith(VZ_HELPER_SUFFIX)) {
          return {
            ...base,
            entitlements: vzHelperEntitlements,
            hardenedRuntime: true,
          };
        }
        return base;
      }
    : baseOptionsForFile;

  const mergedOptions: SignOptions = {
    ...options,
    ignore: mergeIgnore(options.ignore),
    ...(optionsForFile ? { optionsForFile } : {}),
    batchCodesignCalls: true,
  };

  let lastError: unknown;
  for (let attempt = 1; attempt <= 3; attempt += 1) {
    try {
      await signApplication(mergedOptions);
      return;
    } catch (error) {
      lastError = error;
      const message = error instanceof Error ? error.message : String(error);
      const isTransientTimestamp =
        message.includes("A timestamp was expected") ||
        message.includes("timestamp service") ||
        message.includes("connectTimeout");
      if (!isTransientTimestamp || attempt === 3) {
        throw error;
      }
      // oxlint-disable-next-line effecttsgo/global-timers -- Standalone electron-builder signing script without Effect.
      await new Promise((resolve) => setTimeout(resolve, attempt * 5_000));
    }
  }
  throw lastError;
}
