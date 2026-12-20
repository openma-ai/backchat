// oxlint-disable effecttsgo/node-builtin-import -- standalone zero-dependency CLI entrypoint.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";

import {
  getIosRunner,
  loadAscCredentialsFromEnv,
  loadIosBuildSpec,
  preflightAscCredentials,
  type IosDistributionMode,
  type IosRunnerKind,
} from "./index.ts";

function parseFlags(argv: ReadonlyArray<string>): {
  readonly command: string;
  readonly flags: Readonly<Record<string, string | boolean>>;
} {
  const command = argv[0] ?? "help";
  const flags: Record<string, string | boolean> = {};
  for (let i = 1; i < argv.length; i += 1) {
    const token = argv[i]!;
    if (!token.startsWith("--")) continue;
    const eq = token.indexOf("=");
    if (eq > 2) {
      flags[token.slice(2, eq)] = token.slice(eq + 1);
    } else {
      const key = token.slice(2);
      const next = argv[i + 1];
      if (next && !next.startsWith("--")) {
        flags[key] = next;
        i += 1;
      } else {
        flags[key] = true;
      }
    }
  }
  return { command, flags };
}

function flagString(
  flags: Readonly<Record<string, string | boolean>>,
  name: string,
): string | undefined {
  const value = flags[name];
  return typeof value === "string" && value.trim().length > 0 ? value.trim() : undefined;
}

function printUsage(): void {
  process.stdout.write(
    [
      "mabox-ios-ci: Zero-click iOS packaging CI for Mabox, Mabox Cloud, and GitHub Actions",
      "",
      "Usage:",
      "  mabox-ios-ci doctor [--runner mabox-cloud|mabox-linux|local-macos|github-macos] [--spec path]",
      "  mabox-ios-ci preflight",
      "  mabox-ios-ci build --spec <ios-ci.json> [--runner ...] [--distribution unsigned|adhoc|testflight] [--output-dir dir] [--dry-run]",
      "  mabox-ios-ci ship  --spec <ios-ci.json> [--runner github-macos|mabox-cloud] [--distribution unsigned|testflight] [--dry-run]",
      "",
    ].join("\n"),
  );
}

async function main(argv: ReadonlyArray<string>): Promise<void> {
  const { command, flags } = parseFlags(argv);

  if (command === "help" || flags.help === true) {
    printUsage();
    return;
  }

  if (command === "preflight") {
    const creds = loadAscCredentialsFromEnv();
    if (!creds) {
      throw new Error(
        "Missing App Store Connect credentials (APPLE_API_KEY_ID, APPLE_API_ISSUER, APPLE_API_KEY_BASE64 or APPLE_API_KEY_PATH).",
      );
    }
    const result = await preflightAscCredentials(creds);
    process.stdout.write(`${JSON.stringify(result, null, 2)}\n`);
    if (!result.ok) {
      process.exitCode = 1;
    }
    return;
  }

  if (command === "doctor") {
    const specPath = flagString(flags, "spec");
    const spec = specPath ? loadIosBuildSpec(specPath) : undefined;
    const runnerKind = (flagString(flags, "runner") ??
      spec?.runner ??
      "mabox-linux") as IosRunnerKind;
    const runner = getIosRunner(runnerKind);
    const report = await runner.doctor(spec);
    process.stdout.write(`${JSON.stringify(report, null, 2)}\n`);
    if (!report.ready) {
      process.exitCode = 1;
    }
    return;
  }

  if (command === "build" || command === "ship") {
    const specPath = flagString(flags, "spec");
    if (!specPath) {
      throw new Error("Missing required --spec <path/to/ios-ci.json>");
    }
    const runnerFlag = (flagString(flags, "runner") ??
      (command === "ship" ? "github-macos" : undefined)) as IosRunnerKind | undefined;
    const distributionFlag = flagString(flags, "distribution") as IosDistributionMode | undefined;
    const bundleIdFlag = flagString(flags, "bundle-id");
    const buildNumberFlag = flagString(flags, "build-number");
    const outputDirFlag = flagString(flags, "output-dir");
    const teamIdFlag = flagString(flags, "team-id");
    const testflightGroupFlag = flagString(flags, "testflight-group");
    const changelogFlag = flagString(flags, "changelog");
    const githubRepoFlag = flagString(flags, "repo");
    const githubRefFlag = flagString(flags, "ref");
    const maboxEndpointFlag = flagString(flags, "endpoint");
    const maboxLinuxPoolFlag = flagString(flags, "linux-pool");
    const maboxMacosPoolFlag = flagString(flags, "macos-pool");

    const spec = loadIosBuildSpec(specPath, {
      ...(runnerFlag ? { runner: runnerFlag } : {}),
      ...(distributionFlag ? { distribution: distributionFlag } : {}),
      ...(bundleIdFlag ? { bundleId: bundleIdFlag } : {}),
      ...(buildNumberFlag ? { buildNumber: buildNumberFlag } : {}),
      ...(outputDirFlag ? { outputDir: outputDirFlag } : {}),
      ...(teamIdFlag ? { teamId: teamIdFlag } : {}),
      ...(testflightGroupFlag ? { testflightGroup: testflightGroupFlag } : {}),
      ...(changelogFlag ? { changelog: changelogFlag } : {}),
      ...(githubRepoFlag ? { githubRepo: githubRepoFlag } : {}),
      ...(githubRefFlag ? { githubRef: githubRefFlag } : {}),
      ...(maboxEndpointFlag ? { maboxEndpoint: maboxEndpointFlag } : {}),
      ...(maboxLinuxPoolFlag ? { maboxLinuxPool: maboxLinuxPoolFlag } : {}),
      ...(maboxMacosPoolFlag ? { maboxMacosPool: maboxMacosPoolFlag } : {}),
    });

    const runner = getIosRunner(spec.runner);
    if (!runner.supportsProjectType(spec.projectType)) {
      throw new Error(
        `Runner '${spec.runner}' does not support projectType '${spec.projectType}'.`,
      );
    }

    const credentials = loadAscCredentialsFromEnv();
    const manifest = await runner.build(spec, {
      credentials,
      dryRun: flags["dry-run"] === true,
      verbose: flags.quiet !== true,
    });

    NodeFS.mkdirSync(spec.outputDir, { recursive: true });
    const manifestPath = NodePath.join(
      spec.outputDir,
      `${spec.appName}-${spec.buildNumber}-manifest.json`,
    );
    NodeFS.writeFileSync(manifestPath, `${JSON.stringify(manifest, null, 2)}\n`, "utf8");
    process.stdout.write(`${JSON.stringify(manifest, null, 2)}\n`);
    return;
  }

  throw new Error(`Unknown command '${command}'. Run 'mabox-ios-ci help'.`);
}

const isMain =
  typeof process.argv[1] === "string" && NodeURL.fileURLToPath(import.meta.url) === process.argv[1];

if (isMain) {
  void main(process.argv.slice(2)).catch((error) => {
    process.stderr.write(
      `mabox-ios-ci error: ${error instanceof Error ? error.message : String(error)}\n`,
    );
    process.exit(1);
  });
}
