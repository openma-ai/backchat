import {
  sign as signApplication,
  type PerFileSignOptions,
  type SignOptions,
} from "@electron/osx-sign";

const VZ_HELPER_SUFFIX = "/Contents/Resources/mabox/mabox-vz-helper";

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

  await signApplication({
    ...options,
    ...(optionsForFile ? { optionsForFile } : {}),
    batchCodesignCalls: true,
  });
}
