// @effect-diagnostics globalDate:off nodeBuiltinImport:off -- standalone zero-dependency macOS xcodebuild runner driver.
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import { distributeTestFlightBuild, preflightAscCredentials } from "../appStoreConnect.ts";
import {
  commandExists,
  packageAppBundleToIpa,
  runCmd,
  runCmdOrThrow,
  sha256File,
} from "../exec.ts";
import { renderExportOptionsPlist, type MaboxIosBuildSpec } from "../spec.ts";
import type {
  IosBuildArtifactManifest,
  IosBuildContext,
  IosBuildRunner,
  RunnerCheckItem,
} from "./types.ts";

function findFirstPathMatching(dir: string, suffix: string): string | null {
  if (!NodeFS.existsSync(dir)) return null;
  for (const entry of NodeFS.readdirSync(dir)) {
    if (entry.endsWith(suffix)) {
      return NodePath.join(dir, entry);
    }
  }
  return null;
}

function hashPathRecursive(hash: NodeCrypto.Hash, rootDir: string, targetPath: string): void {
  if (!NodeFS.existsSync(targetPath)) return;
  const stat = NodeFS.lstatSync(targetPath);
  const rel = NodePath.relative(rootDir, targetPath).replaceAll("\\", "/");
  if (stat.isSymbolicLink()) {
    hash.update(`symlink:${rel}:${NodeFS.readlinkSync(targetPath)}\n`);
    return;
  }
  if (stat.isFile()) {
    hash.update(`file:${rel}:`);
    hash.update(NodeFS.readFileSync(targetPath));
    hash.update("\n");
    return;
  }
  if (!stat.isDirectory()) return;
  const entries = NodeFS.readdirSync(targetPath).sort();
  for (const entry of entries) {
    if (entry === "node_modules" || entry === "build" || entry === ".git" || entry === "Pods") {
      continue;
    }
    hashPathRecursive(hash, rootDir, NodePath.join(targetPath, entry));
  }
}

/**
 * Deterministic native-layer fingerprint for Expo iOS builds.
 * When only JS/TS files change, this fingerprint stays identical so bare-metal
 * runners can skip `expo prebuild --clean` and `pod install` completely (~90s builds).
 */
function computeExpoNativeFingerprint(projectDir: string, spec: MaboxIosBuildSpec): string {
  const hash = NodeCrypto.createHash("sha256");
  hash.update(`v1|${spec.bundleId}|${spec.deploymentTarget}|${spec.teamId ?? ""}|${spec.scheme}\n`);
  for (const relPath of [
    "app.config.ts",
    "app.config.js",
    "app.json",
    "package.json",
    "ios-ci.json",
    "modules",
    "plugins",
    "assets",
    "deps",
  ]) {
    hashPathRecursive(hash, projectDir, NodePath.join(projectDir, relPath));
  }
  return hash.digest("hex").slice(0, 24);
}

function isEphemeralGithubHostedRunner(): boolean {
  return process.env.GITHUB_ACTIONS === "true" && process.env.RUNNER_ENVIRONMENT !== "self-hosted";
}

function resolveDefaultIosCacheDir(): string | null {
  const explicit = process.env.MABOX_IOS_CACHE_DIR?.trim();
  if (explicit) return explicit;
  if (isEphemeralGithubHostedRunner()) return null;
  if (NodeFS.existsSync("/Volumes/Media")) {
    return "/Volumes/Media/mabox-ci/cache/ios";
  }
  return NodePath.join(NodeOS.homedir(), ".cache", "mabox-ios-ci");
}

function resolveDeveloperDirEnv(): Record<string, string> {
  if (process.env.DEVELOPER_DIR?.trim()) {
    return {};
  }
  const externalXcode = "/Volumes/Media/Applications/Xcode.app/Contents/Developer";
  if (
    !NodeFS.existsSync("/Applications/Xcode.app/Contents/Developer") &&
    NodeFS.existsSync(externalXcode)
  ) {
    return { DEVELOPER_DIR: externalXcode };
  }
  return {};
}

export const localMacosRunner: IosBuildRunner = {
  kind: "local-macos",
  supportsProjectType: () => true,

  async doctor(spec) {
    const checks: RunnerCheckItem[] = [];
    // oxlint-disable-next-line t3code/no-global-process-runtime -- standalone non-Effect CI runner probes host OS directly
    const platform = NodeOS.platform();
    // oxlint-disable-next-line t3code/no-global-process-runtime -- standalone non-Effect CI runner probes host architecture directly
    const arch = NodeOS.arch();
    const isDarwin = platform === "darwin";
    checks.push({
      name: "macOS host",
      ok: isDarwin,
      detail: isDarwin ? `darwin (${arch})` : `Current OS is ${platform}`,
    });

    if (isDarwin) {
      const xb = await runCmd("xcodebuild", ["-version"]);
      checks.push({
        name: "Xcode (xcodebuild)",
        ok: xb.code === 0,
        detail:
          xb.code === 0
            ? xb.stdout.trim().replaceAll("\n", " · ")
            : "Install full Xcode.app and run xcode-select -s /Applications/Xcode.app",
      });

      if (spec?.projectType === "swiftpm") {
        const xcodegen = await commandExists("xcodegen");
        checks.push({
          name: "xcodegen",
          ok: Boolean(xcodegen),
          detail: xcodegen ?? "Install via `brew install xcodegen`",
        });
      } else if (spec?.projectType === "expo") {
        const pod = await commandExists("pod");
        checks.push({
          name: "CocoaPods (pod)",
          ok: Boolean(pod),
          detail: pod ?? "Install via `brew install cocoapods`",
        });
      }
    }

    return {
      runner: "local-macos",
      ready: checks.every((c) => c.ok),
      checks,
    };
  },

  async build(
    spec: MaboxIosBuildSpec,
    context: IosBuildContext,
  ): Promise<IosBuildArtifactManifest> {
    const needsAppleSigning = spec.distribution !== "unsigned";
    const notes: string[] = [];

    if (needsAppleSigning) {
      if (!context.credentials) {
        throw new Error(
          `Distribution '${spec.distribution}' requires App Store Connect API credentials (APPLE_API_KEY_ID, APPLE_API_ISSUER, APPLE_API_KEY_BASE64).`,
        );
      }
      if (!spec.teamId) {
        throw new Error(
          `Distribution '${spec.distribution}' requires APPLE_TEAM_ID (or --team-id).`,
        );
      }
      if (!context.dryRun) {
        const preflight = await preflightAscCredentials(context.credentials);
        if (!preflight.ok) {
          throw new Error(preflight.detail);
        }
        notes.push(preflight.detail);
      }
    }

    if (context.dryRun) {
      return {
        appName: spec.appName,
        bundleId: spec.bundleId,
        version: spec.version,
        buildNumber: spec.buildNumber,
        runner: "local-macos",
        distribution: spec.distribution,
        ipaPath: null,
        sha256: null,
        uploadedToTestFlight: false,
        notes: [
          `Dry-run local-macos build for ${spec.projectType} (${spec.appName} ${spec.version} (${spec.buildNumber}))`,
          `Signing mode: ${needsAppleSigning ? `automatic cloud signing (team=${spec.teamId})` : "unsigned (CODE_SIGNING_ALLOWED=NO)"}`,
        ],
      };
    }

    const workDir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), "mabox-ios-ci-"));
    const archivePath = NodePath.join(workDir, `${spec.appName}.xcarchive`);
    const exportDir = NodePath.join(workDir, "export");
    const ephemeralKeyPath = NodePath.join(
      workDir,
      `AuthKey_${context.credentials?.keyId ?? "key"}.p8`,
    );

    try {
      let xcodeContainerFlag: "-project" | "-workspace";
      let xcodeContainerPath: string;

      if (spec.projectType === "swiftpm") {
        const projectYml = NodePath.join(spec.projectDir, "project.yml");
        if (!NodeFS.existsSync(projectYml)) {
          throw new Error(`Missing project.yml in ${spec.projectDir}`);
        }
        await runCmdOrThrow("xcodegen", ["generate", "--spec", projectYml], {
          cwd: spec.projectDir,
          streamOutput: context.verbose,
        });
        const xcodeproj = findFirstPathMatching(spec.projectDir, ".xcodeproj");
        if (!xcodeproj) {
          throw new Error(`xcodegen did not produce an .xcodeproj in ${spec.projectDir}`);
        }
        xcodeContainerFlag = "-project";
        xcodeContainerPath = xcodeproj;
      } else {
        const iosDir = NodePath.join(spec.projectDir, "ios");
        const fingerprintPath = NodePath.join(iosDir, ".mabox-native-fingerprint");
        const nativeFingerprint = computeExpoNativeFingerprint(spec.projectDir, spec);
        const existingWorkspace = findFirstPathMatching(iosDir, ".xcworkspace");
        const warmNativeHit =
          process.env.MABOX_IOS_FORCE_CLEAN !== "1" &&
          !isEphemeralGithubHostedRunner() &&
          existingWorkspace !== null &&
          NodeFS.existsSync(NodePath.join(iosDir, "Pods")) &&
          NodeFS.existsSync(fingerprintPath) &&
          NodeFS.readFileSync(fingerprintPath, "utf8").trim() === nativeFingerprint;

        if (warmNativeHit) {
          notes.push(
            `Native fingerprint HIT (${nativeFingerprint}): skipped expo prebuild & pod install`,
          );
        } else {
          await runCmdOrThrow(
            "npx",
            ["expo", "prebuild", "--clean", "--platform", "ios", "--no-install"],
            {
              cwd: spec.projectDir,
              env: {
                APP_VARIANT: "production",
                EXPO_NO_GIT_STATUS: "1",
                T3CODE_IOS_PERSONAL_TEAM: "1",
                T3CODE_IOS_PERSONAL_TEAM_BUNDLE_ID: spec.bundleId,
                T3CODE_MOBILE_VERSION: spec.version,
                T3CODE_MOBILE_BUILD_NUMBER: spec.buildNumber,
                ...(spec.teamId ? { APPLE_TEAM_ID: spec.teamId } : {}),
              },
              streamOutput: context.verbose,
            },
          );
          await runCmdOrThrow("pod", ["install", "--repo-update"], {
            cwd: iosDir,
            streamOutput: context.verbose,
          });
          NodeFS.writeFileSync(fingerprintPath, `${nativeFingerprint}\n`);
          notes.push(
            `Native fingerprint MISS (${nativeFingerprint}): ran full prebuild + pod install`,
          );
        }

        // Stamp monotonic CFBundleVersion / CFBundleShortVersionString onto all generated app/extension plists
        // so TestFlight uploads never collide with Expo's default buildNumber ("1").
        for (const entry of NodeFS.readdirSync(iosDir, { withFileTypes: true })) {
          if (
            !entry.isDirectory() ||
            entry.name === "Pods" ||
            entry.name.endsWith(".xcodeproj") ||
            entry.name.endsWith(".xcworkspace")
          ) {
            continue;
          }
          const plistPath = NodePath.join(iosDir, entry.name, "Info.plist");
          if (!NodeFS.existsSync(plistPath)) continue;
          await runCmdOrThrow(
            "/usr/libexec/PlistBuddy",
            ["-c", `Set :CFBundleVersion ${spec.buildNumber}`, plistPath],
            { cwd: iosDir, streamOutput: false },
          ).catch(() => undefined);
          await runCmdOrThrow(
            "/usr/libexec/PlistBuddy",
            ["-c", `Set :CFBundleShortVersionString ${spec.version}`, plistPath],
            { cwd: iosDir, streamOutput: false },
          ).catch(() => undefined);
        }
        const workspace = findFirstPathMatching(iosDir, ".xcworkspace");
        if (!workspace) {
          throw new Error(`pod install did not produce an .xcworkspace in ${iosDir}`);
        }
        xcodeContainerFlag = "-workspace";
        xcodeContainerPath = workspace;
      }

      const authArgs: string[] = [];
      if (needsAppleSigning && context.credentials) {
        NodeFS.writeFileSync(ephemeralKeyPath, context.credentials.privateKeyPem, { mode: 0o600 });
        authArgs.push(
          "-authenticationKeyPath",
          ephemeralKeyPath,
          "-authenticationKeyID",
          context.credentials.keyId,
          "-authenticationKeyIssuerID",
          context.credentials.issuerId,
          "-allowProvisioningUpdates",
        );
      }

      const developerDirEnv = resolveDeveloperDirEnv();
      const cacheBase = resolveDefaultIosCacheDir();
      const derivedDataPath = cacheBase
        ? NodePath.join(cacheBase, "derived", spec.appName.toLowerCase())
        : null;
      if (derivedDataPath) {
        NodeFS.mkdirSync(derivedDataPath, { recursive: true });
        notes.push(`Bare-metal warm DerivedData cache: ${derivedDataPath}`);
      }

      // Always archive unsigned so headless CI teams with zero registered
      // development devices never fail on iOS App Development profile lookups;
      // `-exportArchive` below handles App Store Connect cloud distribution signing.
      const archiveArgs: string[] = [
        xcodeContainerFlag,
        xcodeContainerPath,
        "-scheme",
        spec.scheme,
        "-configuration",
        "Release",
        "-destination",
        "generic/platform=iOS",
        ...(derivedDataPath ? ["-derivedDataPath", derivedDataPath] : []),
        "-archivePath",
        archivePath,
        `PRODUCT_BUNDLE_IDENTIFIER=${spec.bundleId}`,
        `MARKETING_VERSION=${spec.version}`,
        `CURRENT_PROJECT_VERSION=${spec.buildNumber}`,
        `IPHONEOS_DEPLOYMENT_TARGET=${spec.deploymentTarget}`,
        "CODE_SIGNING_ALLOWED=NO",
        "CODE_SIGNING_REQUIRED=NO",
        "CODE_SIGN_IDENTITY=",
        "DEVELOPMENT_TEAM=",
        "archive",
      ];

      await runCmdOrThrow("xcodebuild", archiveArgs, {
        cwd: spec.projectDir,
        env: developerDirEnv,
        streamOutput: context.verbose,
      });

      const outIpaName = `${spec.appName}-${spec.version}-${spec.buildNumber}-${spec.distribution}.ipa`;
      const finalIpaPath = NodePath.join(spec.outputDir, outIpaName);
      NodeFS.mkdirSync(spec.outputDir, { recursive: true });

      if (!needsAppleSigning) {
        const appsDir = NodePath.join(archivePath, "Products/Applications");
        const appBundle = findFirstPathMatching(appsDir, ".app");
        if (!appBundle) {
          throw new Error(`No .app bundle found inside archive at ${appsDir}`);
        }
        const packaged = await packageAppBundleToIpa({
          appBundlePath: appBundle,
          ipaOutputPath: finalIpaPath,
          stagingDir: NodePath.join(workDir, "ipa-stage"),
        });
        notes.push(
          `Packaged verified unsigned IPA (${packaged.entriesCount} entries, sha256=${packaged.sha256.slice(0, 12)}…).`,
        );
        return {
          appName: spec.appName,
          bundleId: spec.bundleId,
          version: spec.version,
          buildNumber: spec.buildNumber,
          runner: "local-macos",
          distribution: "unsigned",
          ipaPath: packaged.ipaPath,
          sha256: packaged.sha256,
          uploadedToTestFlight: false,
          notes,
        };
      }

      const exportPlistPath = NodePath.join(
        workDir,
        `ExportOptions-${NodeCrypto.randomUUID()}.plist`,
      );
      const uploadDirect = spec.distribution === "testflight";
      NodeFS.writeFileSync(
        exportPlistPath,
        renderExportOptionsPlist({
          distribution: spec.distribution,
          teamId: spec.teamId!,
          uploadToTestFlight: uploadDirect,
        }),
        "utf8",
      );

      await runCmdOrThrow(
        "xcodebuild",
        [
          "-exportArchive",
          "-archivePath",
          archivePath,
          "-exportPath",
          exportDir,
          "-exportOptionsPlist",
          exportPlistPath,
          ...authArgs,
        ],
        {
          cwd: spec.projectDir,
          env: developerDirEnv,
          streamOutput: context.verbose,
        },
      );

      let ipaPath: string | null = null;
      let sha256: string | null = null;
      const exportedIpa = findFirstPathMatching(exportDir, ".ipa");
      if (exportedIpa) {
        NodeFS.copyFileSync(exportedIpa, finalIpaPath);
        ipaPath = finalIpaPath;
        sha256 = sha256File(finalIpaPath);
        notes.push(`Exported signed IPA (${sha256.slice(0, 12)}…).`);
      }

      if (uploadDirect && context.credentials) {
        notes.push("Uploaded build to App Store Connect via cloud-managed signing.");
        const tfResult = await distributeTestFlightBuild(context.credentials, {
          bundleId: spec.bundleId,
          buildNumber: spec.buildNumber,
          groupName: spec.testflightGroup,
          changelog: spec.changelog,
        });
        notes.push(tfResult.detail);
      }

      return {
        appName: spec.appName,
        bundleId: spec.bundleId,
        version: spec.version,
        buildNumber: spec.buildNumber,
        runner: "local-macos",
        distribution: spec.distribution,
        ipaPath,
        sha256,
        uploadedToTestFlight: uploadDirect,
        notes,
      };
    } finally {
      NodeFS.rmSync(workDir, { recursive: true, force: true });
    }
  },
};
