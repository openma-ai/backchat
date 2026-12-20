// oxlint-disable effecttsgo/node-builtin-import -- resolving packaged executable and bundled artifact candidates on disk.
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

export const DEFAULT_MABOX_ENDPOINT = "http://127.0.0.1:18080";
const BUNDLED_MABOX_GUEST_ARTIFACTS_FILENAME = "guest-artifacts.tar.gz";

export function maboxExecutableName(platform: NodeJS.Platform): string {
  return platform === "win32" ? "mabox.exe" : "mabox";
}

export function hasExplicitMaboxEndpoint(override?: string | undefined): boolean {
  const candidate = override?.trim() || process.env.MABOX_ENDPOINT?.trim();
  return Boolean(candidate && candidate.length > 0);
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

  // Only honor generic MABOX_BIN after packaged candidates so a user's system shell
  // override does not hijack the app's bundled mabox binary.
  const genericEnvBin = process.env.MABOX_BIN?.trim();
  if (genericEnvBin && genericEnvBin.length > 0 && NodeFS.existsSync(genericEnvBin)) {
    return genericEnvBin;
  }

  return exeName;
}

export function resolveMaboxVzHelperPath(maboxBinaryPath: string): string | undefined {
  // Always prefer the sibling helper paired with the resolved mabox binary so the
  // bundled daemon never pairs with a version-mismatched system helper.
  const binaryDir = NodePath.dirname(maboxBinaryPath);
  if (binaryDir && binaryDir !== ".") {
    const sibling = NodePath.join(binaryDir, "mabox-vz-helper");
    if (NodeFS.existsSync(sibling)) {
      return sibling;
    }
  }
  const explicit = process.env.MABOX_VZ_HELPER_BIN?.trim();
  if (explicit && explicit.length > 0 && NodeFS.existsSync(explicit)) {
    return explicit;
  }
  return undefined;
}

function isExistingRegularFile(filePath: string): boolean {
  try {
    return NodeFS.statSync(filePath).isFile();
  } catch {
    return false;
  }
}

export function resolveBundledMaboxArtifactsPath(
  maboxBinaryPath: string,
  options?: {
    readonly explicitPath?: string | undefined;
    readonly resourcesPath?: string | undefined;
    readonly arch?: string | undefined;
  },
): string | undefined {
  const hostArch =
    options?.arch ??
    // oxlint-disable-next-line t3code/no-global-process-runtime -- Leaf @t3tools/mabox-runtime package has no HostProcess service dependency; selects matching guest-artifacts filename.
    NodeOS.arch();
  const linuxArch = hostArch === "arm64" || hostArch === "aarch64" ? "aarch64" : "x86_64";
  const archFilename = `mabox-guest-artifacts-linux-${linuxArch}.tar.gz`;

  const candidates: string[] = [];
  const pushIfNonEmpty = (value: string | undefined) => {
    const trimmed = value?.trim();
    if (trimmed && trimmed.length > 0) {
      candidates.push(trimmed);
    }
  };

  pushIfNonEmpty(options?.explicitPath);
  pushIfNonEmpty(process.env.T3CODE_MABOX_GUEST_ARTIFACTS_PATH);
  pushIfNonEmpty(process.env.MABOX_GUEST_ARTIFACTS_TARBALL);

  const binaryDir = NodePath.dirname(maboxBinaryPath);
  if (binaryDir && binaryDir !== ".") {
    candidates.push(
      NodePath.join(binaryDir, BUNDLED_MABOX_GUEST_ARTIFACTS_FILENAME),
      NodePath.join(binaryDir, archFilename),
    );
  }

  const pushResourceDir = (resPath: string | undefined) => {
    if (!resPath || resPath.length === 0) return;
    candidates.push(
      NodePath.join(resPath, "mabox", BUNDLED_MABOX_GUEST_ARTIFACTS_FILENAME),
      NodePath.join(resPath, "mabox", archFilename),
    );
  };

  pushResourceDir(options?.resourcesPath);
  const processResourcesPath = (process as NodeJS.Process & { resourcesPath?: string })
    .resourcesPath;
  pushResourceDir(typeof processResourcesPath === "string" ? processResourcesPath : undefined);

  candidates.push(
    NodePath.resolve(
      import.meta.dirname,
      "../../../../apps/desktop/prod-resources/mabox",
      BUNDLED_MABOX_GUEST_ARTIFACTS_FILENAME,
    ),
    NodePath.resolve(import.meta.dirname, "../mabox", BUNDLED_MABOX_GUEST_ARTIFACTS_FILENAME),
    NodePath.resolve(import.meta.dirname, "../../mabox", BUNDLED_MABOX_GUEST_ARTIFACTS_FILENAME),
  );

  for (const candidate of candidates) {
    if (isExistingRegularFile(candidate)) {
      return candidate;
    }
  }
  return undefined;
}
