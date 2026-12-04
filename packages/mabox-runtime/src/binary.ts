// @effect-diagnostics nodeBuiltinImport:off -- resolving packaged executable candidates on disk.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

export const DEFAULT_MABOX_ENDPOINT = "http://127.0.0.1:8080";

export function maboxExecutableName(platform: NodeJS.Platform): string {
  return platform === "win32" ? "mabox.exe" : "mabox";
}

export function resolveMaboxEndpoint(override?: string | undefined): string {
  const candidate = override?.trim() || process.env.MABOX_ENDPOINT?.trim();
  return candidate && candidate.length > 0 ? candidate : DEFAULT_MABOX_ENDPOINT;
}

export function isLocalMaboxEndpoint(endpoint: string): boolean {
  try {
    const parsed = new URL(endpoint);
    return (
      parsed.hostname === "127.0.0.1" ||
      parsed.hostname === "localhost" ||
      parsed.hostname === "::1" ||
      parsed.hostname === "[::1]"
    );
  } catch {
    return false;
  }
}

export function resolveMaboxBinaryPath(options?: {
  readonly explicitPath?: string | undefined;
  readonly resourcesPath?: string | undefined;
  readonly platform?: NodeJS.Platform | undefined;
}): string {
  const platform: NodeJS.Platform =
    options?.platform ?? (NodePath.sep === "\\" ? "win32" : "darwin");
  const exeName = maboxExecutableName(platform);

  const explicitCandidates = [
    options?.explicitPath?.trim(),
    process.env.T3CODE_MABOX_BIN?.trim(),
    process.env.MABOX_BIN?.trim(),
  ].filter((value): value is string => Boolean(value && value.length > 0));

  for (const candidate of explicitCandidates) {
    if (NodeFS.existsSync(candidate)) {
      return candidate;
    }
  }

  const packagedCandidates: string[] = [];
  if (options?.resourcesPath) {
    packagedCandidates.push(NodePath.join(options.resourcesPath, "mabox", exeName));
  }
  const processResourcesPath = (process as NodeJS.Process & { resourcesPath?: string })
    .resourcesPath;
  if (typeof processResourcesPath === "string" && processResourcesPath.length > 0) {
    packagedCandidates.push(NodePath.join(processResourcesPath, "mabox", exeName));
  }
  packagedCandidates.push(
    NodePath.resolve(import.meta.dirname, "../../../../apps/desktop/prod-resources/mabox", exeName),
    NodePath.resolve(import.meta.dirname, "../mabox", exeName),
    NodePath.resolve(import.meta.dirname, "../../mabox", exeName),
  );

  for (const candidate of packagedCandidates) {
    if (NodeFS.existsSync(candidate)) {
      return candidate;
    }
  }

  return exeName;
}

export function resolveMaboxVzHelperPath(maboxBinaryPath: string): string | undefined {
  const explicit = process.env.MABOX_VZ_HELPER_BIN?.trim();
  if (explicit && explicit.length > 0 && NodeFS.existsSync(explicit)) {
    return explicit;
  }
  const binaryDir = NodePath.dirname(maboxBinaryPath);
  if (binaryDir && binaryDir !== ".") {
    const sibling = NodePath.join(binaryDir, "mabox-vz-helper");
    if (NodeFS.existsSync(sibling)) {
      return sibling;
    }
  }
  return undefined;
}
