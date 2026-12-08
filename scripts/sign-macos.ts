import {
  sign as signApplication,
  type PerFileSignOptions,
  type SignOptions,
} from "@electron/osx-sign";

const VZ_HELPER_SUFFIX = "/Contents/Resources/mabox/mabox-vz-helper";
const SERVER_COMPILE_CACHE_SEGMENT = "/Contents/Resources/server-compile-cache/";

function shouldIgnoreCompileCache(filePath: string): boolean {
  return filePath.includes(SERVER_COMPILE_CACHE_SEGMENT);
}

function mergeIgnore(existing: SignOptions["ignore"]): SignOptions["ignore"] {
  if (!existing) return shouldIgnoreCompileCache;
  if (typeof existing === "function") {
    return (filePath: string) => shouldIgnoreCompileCache(filePath) || existing(filePath);
  }
  if (existing instanceof RegExp) {
    return (filePath: string) => shouldIgnoreCompileCache(filePath) || existing.test(filePath);
  }
  if (typeof existing === "string") {
    return (filePath: string) => shouldIgnoreCompileCache(filePath) || filePath.includes(existing);
  }
  return [...existing, shouldIgnoreCompileCache] as SignOptions["ignore"];
}

export default async function sign(options: SignOptions): Promise<void> {
  const vzHelperEntitlements = process.env.T3CODE_MAC_VZ_HELPER_ENTITLEMENTS_PATH?.trim();
  const baseOptionsForFile = options.optionsForFile;
  const optionsForFile: ((filePath: string) => PerFileSignOptions) | undefined =
    vzHelperEntitlements
      ? (filePath: string) => {
          const base = baseOptionsForFile ? baseOptionsForFile(filePath) : {};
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
      await new Promise((resolve) => setTimeout(resolve, attempt * 5_000));
    }
  }
  throw lastError;
}
