// @effect-diagnostics globalDate:off nodeBuiltinImport:off -- standalone zero-dependency Mabox Linux MicroVM xtool runner driver.
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import { commandExists, runCmd, runCmdOrThrow, sha256File } from "../exec.ts";
import type { MaboxIosBuildSpec } from "../spec.ts";
import type {
  IosBuildArtifactManifest,
  IosBuildContext,
  IosBuildRunner,
  RunnerCheckItem,
} from "./types.ts";

export interface MaboxLinuxBuildPlan {
  readonly inGuest: boolean;
  readonly worktreeName: string;
  readonly guestProjectRelPath: string;
  readonly byoSdkPath: string;
  readonly guestCommands: ReadonlyArray<string>;
}

function shellQuote(arg: string): string {
  return `'${arg.replaceAll("'", "'\\''")}'`;
}

/**
 * Builds a deterministic execution plan for compiling and signing a SwiftPM/SwiftUI
 * iOS app inside an isolated Mabox Linux MicroVM (local Mabox or Mabox Cloud).
 */
export function planMaboxLinuxBuild(
  spec: MaboxIosBuildSpec,
  env: Readonly<Record<string, string | undefined>> = process.env,
): MaboxLinuxBuildPlan {
  // oxlint-disable-next-line t3code/no-global-process-runtime -- standalone non-Effect CI runner probes host OS directly
  const inGuest = env.MABOX_IN_GUEST === "1" || NodeOS.platform() === "linux";
  const repoRoot = NodePath.resolve(spec.repoRoot ?? process.cwd());
  const rel = NodePath.relative(repoRoot, spec.projectDir).replaceAll("\\", "/");
  const guestProjectRelPath = rel && !rel.startsWith("..") ? rel : ".";
  const byoSdkPath = spec.byoSdkPath ?? "/opt/mabox-ios-sdk";
  const worktreeName = `ios-ci-${spec.appName.toLowerCase().replace(/[^a-z0-9]+/gu, "-")}-${spec.buildNumber}`;
  const outIpaName = `${spec.appName}-${spec.version}-${spec.buildNumber}-${spec.distribution}.ipa`;

  const guestCommands: string[] = [
    `set -euo pipefail`,
    `cd ${shellQuote(guestProjectRelPath)}`,
    `test -f Package.swift && test -f xtool.yml`,
    `if [ -d ${shellQuote(byoSdkPath)} ]; then export XTOOL_SDK_PATH=${shellQuote(byoSdkPath)}; fi`,
    `xtool build --release`,
    `mkdir -p .mabox-ios-out`,
    `APP_BUNDLE=$(find . -maxdepth 4 -name "*.app" -type d | head -n 1)`,
    `test -n "$APP_BUNDLE"`,
  ];

  if (spec.distribution !== "unsigned") {
    guestCommands.push(
      `if [ -n "\${IOS_DISTRIBUTION_P12_PATH:-}" ] && [ -n "\${IOS_PROVISIONING_PROFILE_PATH:-}" ]; then`,
      `  cp "$IOS_PROVISIONING_PROFILE_PATH" "$APP_BUNDLE/embedded.mobileprovision"`,
      `  rcodesign sign --p12-file "$IOS_DISTRIBUTION_P12_PATH" --p12-password "\${IOS_DISTRIBUTION_P12_PASSWORD:-}" "$APP_BUNDLE"`,
      `else`,
      `  echo "No Linux p12/profile mounted; keeping xtool-signed bundle." >&2`,
      `fi`,
    );
  }

  guestCommands.push(
    `rm -rf .mabox-ios-out/Payload && mkdir -p .mabox-ios-out/Payload`,
    `cp -R "$APP_BUNDLE" .mabox-ios-out/Payload/`,
    `(cd .mabox-ios-out && zip -qry ${shellQuote(outIpaName)} Payload)`,
    `echo "MABOX_IOS_IPA=.mabox-ios-out/${outIpaName}"`,
  );

  return {
    inGuest,
    worktreeName,
    guestProjectRelPath,
    byoSdkPath,
    guestCommands,
  };
}

export const maboxLinuxRunner: IosBuildRunner = {
  kind: "mabox-linux",
  supportsProjectType: (projectType) => projectType === "swiftpm",

  async doctor(spec) {
    const checks: RunnerCheckItem[] = [];
    // oxlint-disable-next-line t3code/no-global-process-runtime -- standalone non-Effect CI runner probes host OS directly
    const inGuest = process.env.MABOX_IN_GUEST === "1" || NodeOS.platform() === "linux";
    const byoSdkPath = spec?.byoSdkPath ?? process.env.MABOX_IOS_DARWIN_SDK ?? "/opt/mabox-ios-sdk";

    if (!inGuest) {
      const maboxBin = spec?.maboxBin ?? process.env.MABOX_BIN ?? "mabox";
      const foundMabox = NodeFS.existsSync(maboxBin) ? maboxBin : await commandExists(maboxBin);
      checks.push({
        name: "mabox CLI",
        ok: Boolean(foundMabox),
        detail: foundMabox
          ? `Found at ${foundMabox}`
          : "Install or set MABOX_BIN to enable local Mabox MicroVM orchestration.",
      });
      if (foundMabox) {
        const probe = await runCmd(foundMabox, ["doctor", "--json"]);
        checks.push({
          name: "mabox microVM runtime",
          ok: probe.code === 0,
          detail:
            probe.code === 0
              ? "Mabox VM artifacts ready."
              : "Run `mabox init` (or initialize in Backchat Settings -> Worktrees) to stage Linux kernel + rootfs.",
        });
      }
    } else {
      const swift = await commandExists("swift");
      const xtool = await commandExists("xtool");
      const rcodesign = await commandExists("rcodesign");
      checks.push(
        {
          name: "swift (Linux toolchain)",
          ok: Boolean(swift),
          detail: swift ?? "Install Swift 6 Linux arm64/x64 toolchain inside Mabox guest image.",
        },
        {
          name: "xtool (Xcode-free iOS builder)",
          ok: Boolean(xtool),
          detail: xtool ?? "Install xtool-org/xtool inside Mabox guest image.",
        },
        {
          name: "rcodesign (Rust Apple code signer)",
          ok: Boolean(rcodesign),
          detail: rcodesign ?? "Optional for unsigned builds; required for Linux-side IPA signing.",
        },
        {
          name: "BYO Darwin iOS SDK",
          ok: NodeFS.existsSync(byoSdkPath),
          detail: NodeFS.existsSync(byoSdkPath)
            ? `Mounted at ${byoSdkPath}`
            : `Stage your extracted Darwin iOS SDK at ${byoSdkPath} (or set MABOX_IOS_DARWIN_SDK).`,
        },
      );
    }

    return {
      runner: "mabox-linux",
      ready: checks.length > 0 && checks.every((c) => c.ok),
      checks,
    };
  },

  async build(spec, context: IosBuildContext): Promise<IosBuildArtifactManifest> {
    if (spec.projectType !== "swiftpm") {
      throw new Error(
        `Runner 'mabox-linux' supports SwiftPM/SwiftUI projects via xtool. For Expo/CocoaPods ('${spec.projectType}'), use runner 'github-macos' or 'local-macos'.`,
      );
    }

    const plan = planMaboxLinuxBuild(spec);
    const script = plan.guestCommands.join("\n");

    if (context.dryRun) {
      return {
        appName: spec.appName,
        bundleId: spec.bundleId,
        version: spec.version,
        buildNumber: spec.buildNumber,
        runner: "mabox-linux",
        distribution: spec.distribution,
        ipaPath: null,
        sha256: null,
        uploadedToTestFlight: false,
        notes: [
          `Dry-run plan (${plan.inGuest ? "in-guest Mabox Cloud Linux" : `host -> mabox wt fork ${plan.worktreeName}`})`,
          `BYO Darwin SDK path: ${plan.byoSdkPath}`,
          script,
        ],
      };
    }

    const outIpaName = `${spec.appName}-${spec.version}-${spec.buildNumber}-${spec.distribution}.ipa`;
    const finalIpaPath = NodePath.join(spec.outputDir, outIpaName);
    NodeFS.mkdirSync(spec.outputDir, { recursive: true });

    if (plan.inGuest) {
      await runCmdOrThrow("bash", ["-lc", script], {
        cwd: spec.repoRoot ?? process.cwd(),
        streamOutput: context.verbose,
      });
      const builtPath = NodePath.join(spec.projectDir, ".mabox-ios-out", outIpaName);
      NodeFS.copyFileSync(builtPath, finalIpaPath);
      return {
        appName: spec.appName,
        bundleId: spec.bundleId,
        version: spec.version,
        buildNumber: spec.buildNumber,
        runner: "mabox-linux",
        distribution: spec.distribution,
        ipaPath: finalIpaPath,
        sha256: sha256File(finalIpaPath),
        uploadedToTestFlight: false,
        notes: ["Built inside Mabox Linux MicroVM via xtool."],
      };
    }

    const maboxBin = spec.maboxBin ?? "mabox";
    const repoRoot = NodePath.resolve(spec.repoRoot ?? process.cwd());
    await runCmdOrThrow(maboxBin, ["wt", "fork", plan.worktreeName], {
      cwd: repoRoot,
      streamOutput: context.verbose,
    });
    try {
      await runCmdOrThrow(
        maboxBin,
        ["wt", "exec", plan.worktreeName, "--", "bash", "-lc", script],
        {
          cwd: repoRoot,
          streamOutput: context.verbose,
        },
      );
      const listRes = await runCmdOrThrow(maboxBin, ["wt", "list", "--json"], { cwd: repoRoot });
      const worktrees = JSON.parse(listRes.stdout) as ReadonlyArray<{
        readonly name: string;
        readonly path: string;
      }>;
      const wt = worktrees.find((item) => item.name === plan.worktreeName);
      if (!wt) {
        throw new Error(`Could not locate Mabox worktree path for '${plan.worktreeName}'`);
      }
      const builtIpa = NodePath.join(
        wt.path,
        plan.guestProjectRelPath,
        ".mabox-ios-out",
        outIpaName,
      );
      NodeFS.copyFileSync(builtIpa, finalIpaPath);
      return {
        appName: spec.appName,
        bundleId: spec.bundleId,
        version: spec.version,
        buildNumber: spec.buildNumber,
        runner: "mabox-linux",
        distribution: spec.distribution,
        ipaPath: finalIpaPath,
        sha256: sha256File(finalIpaPath),
        uploadedToTestFlight: false,
        notes: [`Built inside ephemeral Mabox Linux MicroVM '${plan.worktreeName}' via xtool.`],
      };
    } finally {
      await runCmd(maboxBin, ["wt", "rm", plan.worktreeName, "--force"], { cwd: repoRoot });
    }
  },
};
