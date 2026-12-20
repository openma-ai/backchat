// oxlint-disable effecttsgo/global-date, effecttsgo/node-builtin-import -- standalone CLI/library loads ios-ci.json and generates build numbers without Effect runtime.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

export type IosProjectType = "swiftpm" | "expo";
export type IosRunnerKind = "mabox-linux" | "mabox-cloud" | "local-macos" | "github-macos";
export type IosDistributionMode = "testflight" | "adhoc" | "unsigned";

export interface MaboxIosBuildSpec {
  readonly projectType: IosProjectType;
  readonly projectDir: string;
  readonly appName: string;
  readonly bundleId: string;
  readonly scheme: string;
  readonly version: string;
  readonly buildNumber: string;
  readonly deploymentTarget: string;
  readonly runner: IosRunnerKind;
  readonly distribution: IosDistributionMode;
  readonly outputDir: string;
  readonly teamId?: string | undefined;
  readonly testflightGroup?: string | undefined;
  readonly changelog?: string | undefined;
  readonly byoSdkPath?: string | undefined;
  readonly maboxBin?: string | undefined;
  readonly maboxEndpoint?: string | undefined;
  readonly maboxLinuxPool?: string | undefined;
  readonly maboxMacosPool?: string | undefined;
  readonly repoRoot?: string | undefined;
  readonly githubRepo?: string | undefined;
  readonly githubRef?: string | undefined;
}

export interface RawIosSpecFile {
  readonly projectType?: unknown;
  readonly projectDir?: unknown;
  readonly appName?: unknown;
  readonly bundleId?: unknown;
  readonly scheme?: unknown;
  readonly version?: unknown;
  readonly deploymentTarget?: unknown;
  readonly defaultRunner?: unknown;
  readonly defaultDistribution?: unknown;
  readonly testflightGroup?: unknown;
}

const BUNDLE_ID_RE = /^[A-Za-z0-9-]+(?:\.[A-Za-z0-9-]+)+$/u;

export function generateMonotonicBuildNumber(
  env: Readonly<Record<string, string | undefined>> = process.env,
  now: Date = new Date(),
): string {
  const explicit = env.MABOX_IOS_BUILD_NUMBER?.trim();
  if (explicit && /^\d+(?:\.\d+){0,2}$/u.test(explicit)) {
    return explicit;
  }
  const ghRun = env.GITHUB_RUN_NUMBER?.trim();
  if (ghRun && /^\d+$/u.test(ghRun)) {
    const attempt = env.GITHUB_RUN_ATTEMPT?.trim();
    const attemptNum = attempt && /^\d+$/u.test(attempt) ? Number(attempt) : 1;
    // Monotonic integer: 10000 + runNumber * 10 + (attempt - 1) avoids collisions across retries.
    return String(10_000 + Number(ghRun) * 10 + Math.max(0, attemptNum - 1));
  }
  const yyyy = String(now.getUTCFullYear());
  const mm = String(now.getUTCMonth() + 1).padStart(2, "0");
  const dd = String(now.getUTCDate()).padStart(2, "0");
  const hh = String(now.getUTCHours()).padStart(2, "0");
  const min = String(now.getUTCMinutes()).padStart(2, "0");
  return `${yyyy}${mm}${dd}${hh}${min}`;
}

export function loadIosBuildSpec(
  specPath: string,
  overrides: Partial<MaboxIosBuildSpec> = {},
  env: Readonly<Record<string, string | undefined>> = process.env,
): MaboxIosBuildSpec {
  const resolvedSpecPath = NodePath.resolve(specPath);
  const raw = JSON.parse(NodeFS.readFileSync(resolvedSpecPath, "utf8")) as RawIosSpecFile;
  const specDir = NodePath.dirname(resolvedSpecPath);

  const projectType = (overrides.projectType ?? raw.projectType) as IosProjectType;
  if (projectType !== "swiftpm" && projectType !== "expo") {
    throw new Error(`Invalid projectType '${String(projectType)}' in ${resolvedSpecPath}`);
  }

  const appName = String(overrides.appName ?? raw.appName ?? "").trim();
  const bundleId = String(overrides.bundleId ?? raw.bundleId ?? "").trim();
  const scheme = String(overrides.scheme ?? raw.scheme ?? appName).trim();
  const version = String(overrides.version ?? raw.version ?? "0.1.0").trim();
  const deploymentTarget = String(
    overrides.deploymentTarget ?? raw.deploymentTarget ?? "17.0",
  ).trim();

  if (!appName) throw new Error(`Missing appName in ${resolvedSpecPath}`);
  if (!BUNDLE_ID_RE.test(bundleId)) {
    throw new Error(`Invalid bundleId '${bundleId}' (must be reverse-DNS)`);
  }

  const projectDir = overrides.projectDir
    ? NodePath.resolve(overrides.projectDir)
    : typeof raw.projectDir === "string" && raw.projectDir.trim()
      ? NodePath.resolve(specDir, raw.projectDir.trim())
      : specDir;

  const runner = (overrides.runner ?? raw.defaultRunner ?? "local-macos") as IosRunnerKind;
  if (
    runner !== "mabox-linux" &&
    runner !== "mabox-cloud" &&
    runner !== "local-macos" &&
    runner !== "github-macos"
  ) {
    throw new Error(`Unsupported runner '${String(runner)}'`);
  }

  const distribution = (overrides.distribution ??
    raw.defaultDistribution ??
    "unsigned") as IosDistributionMode;
  if (distribution !== "testflight" && distribution !== "adhoc" && distribution !== "unsigned") {
    throw new Error(`Unsupported distribution mode '${String(distribution)}'`);
  }

  return {
    projectType,
    projectDir,
    appName,
    bundleId,
    scheme,
    version,
    buildNumber: overrides.buildNumber ?? generateMonotonicBuildNumber(env),
    deploymentTarget,
    runner,
    distribution,
    outputDir: NodePath.resolve(overrides.outputDir ?? NodePath.join(process.cwd(), "release/ios")),
    teamId: overrides.teamId ?? env.APPLE_TEAM_ID?.trim(),
    testflightGroup:
      overrides.testflightGroup ??
      (typeof raw.testflightGroup === "string" ? raw.testflightGroup.trim() : undefined),
    changelog: overrides.changelog,
    byoSdkPath: overrides.byoSdkPath ?? env.MABOX_IOS_DARWIN_SDK?.trim() ?? "/opt/mabox-ios-sdk",
    maboxBin: overrides.maboxBin ?? env.MABOX_BIN?.trim() ?? "mabox",
    maboxEndpoint:
      overrides.maboxEndpoint ?? env.MABOX_ENDPOINT?.trim() ?? env.MABOX_CONTROL_URL?.trim(),
    maboxLinuxPool: overrides.maboxLinuxPool ?? env.MABOX_LINUX_POOL?.trim(),
    maboxMacosPool: overrides.maboxMacosPool ?? env.MABOX_MACOS_POOL?.trim(),
    repoRoot: overrides.repoRoot ?? process.cwd(),
    githubRepo: overrides.githubRepo ?? env.MABOX_IOS_GITHUB_REPO?.trim(),
    githubRef: overrides.githubRef ?? env.MABOX_IOS_GITHUB_REF?.trim(),
  };
}

function escapeXml(text: string): string {
  return text
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    .replaceAll("'", "&apos;");
}

/**
 * Generates an ExportOptions.plist configured for zero-click App Store Connect
 * cloud signing (`signingStyle=automatic`, no Keychain/p12 clicks).
 */
export function renderExportOptionsPlist(options: {
  readonly distribution: Exclude<IosDistributionMode, "unsigned">;
  readonly teamId: string;
  readonly uploadToTestFlight?: boolean | undefined;
}): string {
  const method = options.distribution === "testflight" ? "app-store-connect" : "release-testing";
  const destination =
    options.distribution === "testflight" && options.uploadToTestFlight ? "upload" : "export";
  return [
    '<?xml version="1.0" encoding="UTF-8"?>',
    '<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">',
    '<plist version="1.0">',
    "<dict>",
    "  <key>destination</key>",
    `  <string>${destination}</string>`,
    "  <key>method</key>",
    `  <string>${method}</string>`,
    "  <key>signingStyle</key>",
    "  <string>automatic</string>",
    "  <key>teamID</key>",
    `  <string>${escapeXml(options.teamId)}</string>`,
    "  <key>manageAppVersionAndBuildNumber</key>",
    "  <false/>",
    "  <key>stripSwiftSymbols</key>",
    "  <true/>",
    "  <key>compileBitcode</key>",
    "  <false/>",
    "</dict>",
    "</plist>",
    "",
  ].join("\n");
}
