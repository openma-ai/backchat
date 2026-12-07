// @effect-diagnostics globalDate:off globalFetch:off nodeBuiltinImport:off -- standalone zero-dependency Mabox Cloud hybrid (--auto-apple) runner driver.
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

import { commandExists, runCmd, runCmdOrThrow, sha256File } from "../exec.ts";
import type { MaboxIosBuildSpec } from "../spec.ts";
import type {
  IosBuildArtifactManifest,
  IosBuildContext,
  IosBuildRunner,
  RunnerCheckItem,
} from "./types.ts";

export interface MaboxCloudBuildPlan {
  readonly endpoint: string;
  readonly linuxPool: string;
  readonly macosPool: string;
  readonly linuxImage: string;
  readonly macosImage: string;
  readonly guestProjectRelPath: string;
  readonly outIpaName: string;
  readonly remoteOutDir: string;
  readonly createArgs: ReadonlyArray<string>;
  readonly execArgsPrefix: ReadonlyArray<string>;
  readonly guestCommands: ReadonlyArray<string>;
}

function shellQuote(arg: string): string {
  return `'${arg.replaceAll("'", "'\\''")}'`;
}

function resolveMaboxEndpoint(
  spec?: Partial<MaboxIosBuildSpec>,
  env: Readonly<Record<string, string | undefined>> = process.env,
): string {
  return (
    spec?.maboxEndpoint?.trim() ||
    env.MABOX_ENDPOINT?.trim() ||
    env.MABOX_CONTROL_URL?.trim() ||
    "http://127.0.0.1:8080"
  ).replace(/\/+$/u, "");
}

function resolveMaboxToken(
  env: Readonly<Record<string, string | undefined>> = process.env,
): string | undefined {
  return env.MABOX_API_TOKEN?.trim() || env.MABOX_TOKEN?.trim() || undefined;
}

/**
 * Builds a deterministic hybrid execution plan for Mabox Cloud / local `mabox dev`:
 * non-Apple steps run inside a cheap Linux microVM (`linuxPool`), while `xcodebuild`,
 * `xcrun`, `pod`, and `codesign` transparently offload to `macosPool` via `mabox exec --auto-apple`.
 */
export function planMaboxCloudBuild(
  spec: MaboxIosBuildSpec,
  env: Readonly<Record<string, string | undefined>> = process.env,
): MaboxCloudBuildPlan {
  const endpoint = resolveMaboxEndpoint(spec, env);
  const linuxPool = spec.maboxLinuxPool?.trim() || env.MABOX_LINUX_POOL?.trim() || "default";
  const macosPool = spec.maboxMacosPool?.trim() || env.MABOX_MACOS_POOL?.trim() || "macos-arm64";
  const linuxImage = env.MABOX_LINUX_IMAGE?.trim() || "default";
  const macosImage = env.MABOX_MACOS_IMAGE?.trim() || "macos";

  const repoRoot = NodePath.resolve(spec.repoRoot ?? process.cwd());
  const rel = NodePath.relative(repoRoot, spec.projectDir).replaceAll("\\", "/");
  const guestProjectRelPath = rel && !rel.startsWith("..") ? rel : ".";
  const outIpaName = `${spec.appName}-${spec.version}-${spec.buildNumber}-${spec.distribution}.ipa`;
  const remoteOutDir = "/workspace/.mabox-ios-out";

  const guestCommands: string[] = [
    `set -euo pipefail`,
    `cd /workspace/${shellQuote(guestProjectRelPath)}`,
    `mkdir -p ${shellQuote(remoteOutDir)}`,
    `node /workspace/packages/mabox-ios-ci/src/cli.ts build \\`,
    `  --spec ${shellQuote(NodePath.posix.join("/workspace", guestProjectRelPath, "ios-ci.json"))} \\`,
    `  --runner local-macos \\`,
    `  --distribution ${shellQuote(spec.distribution)} \\`,
    `  --bundle-id ${shellQuote(spec.bundleId)} \\`,
    `  --build-number ${shellQuote(spec.buildNumber)} \\`,
    `  --output-dir ${shellQuote(remoteOutDir)}`,
  ];

  const createArgs: string[] = [
    "create",
    "--endpoint",
    endpoint,
    "--pool",
    linuxPool,
    "--image",
    linuxImage,
    "--ephemeral",
    "--json",
  ];

  const execArgsPrefix: string[] = [
    "exec",
    "--endpoint",
    endpoint,
    "--auto-apple",
    "--macos-pool",
    macosPool,
    "--macos-image",
    macosImage,
    "--workspace",
    "/workspace",
  ];

  return {
    endpoint,
    linuxPool,
    macosPool,
    linuxImage,
    macosImage,
    guestProjectRelPath,
    outIpaName,
    remoteOutDir,
    createArgs,
    execArgsPrefix,
    guestCommands,
  };
}

export const maboxCloudRunner: IosBuildRunner = {
  kind: "mabox-cloud",
  supportsProjectType: () => true,

  async doctor(spec) {
    const checks: RunnerCheckItem[] = [];
    const maboxBin = spec?.maboxBin ?? process.env.MABOX_BIN ?? "mabox";
    const foundMabox = NodeFS.existsSync(maboxBin) ? maboxBin : await commandExists(maboxBin);
    checks.push({
      name: "mabox CLI",
      ok: Boolean(foundMabox),
      detail: foundMabox
        ? `Found at ${foundMabox}`
        : "Build or install `mabox` CLI (or set MABOX_BIN) to use Mabox Cloud hybrid CI.",
    });

    if (foundMabox) {
      const helpProbe = await runCmd(foundMabox, ["exec", "--help"]);
      const supportsAutoApple =
        helpProbe.code === 0 &&
        (helpProbe.stdout.includes("--auto-apple") || helpProbe.stderr.includes("--auto-apple"));
      checks.push({
        name: "mabox --auto-apple support",
        ok: supportsAutoApple,
        detail: supportsAutoApple
          ? "CLI supports transparent Linux-primary / macOS-offload Apple routing."
          : "Upgrade `mabox` CLI to a version with PR #45 `--auto-apple` support.",
      });
    }

    const endpoint = resolveMaboxEndpoint(spec);
    const macosPool = spec?.maboxMacosPool ?? process.env.MABOX_MACOS_POOL ?? "macos-arm64";
    try {
      const readyRes = await fetch(`${endpoint}/readyz`, {
        signal: AbortSignal.timeout(5_000),
      });
      checks.push({
        name: "Mabox control plane (/readyz)",
        ok: readyRes.ok,
        detail: readyRes.ok
          ? `${endpoint} ready (HTTP ${readyRes.status})`
          : `${endpoint} returned HTTP ${readyRes.status}`,
      });

      const token = resolveMaboxToken();
      if (readyRes.ok && token) {
        const nodesRes = await fetch(`${endpoint}/v1/nodes`, {
          headers: { Authorization: `Bearer ${token}` },
          signal: AbortSignal.timeout(5_000),
        });
        if (nodesRes.ok) {
          const payload = (await nodesRes.json()) as {
            readonly nodes?: ReadonlyArray<{
              readonly id?: string;
              readonly status?: string;
              readonly pool?: string;
            }>;
          };
          const nodes = payload.nodes ?? [];
          const hasMacPool = nodes.some(
            (n) => (n.pool ?? "default") === macosPool && n.status !== "offline",
          );
          checks.push({
            name: `Mabox macOS offload pool (${macosPool})`,
            ok: hasMacPool,
            detail: hasMacPool
              ? `Online node detected in pool '${macosPool}'.`
              : `No active node registered in pool '${macosPool}' (found ${nodes.length} total nodes).`,
          });
        } else {
          checks.push({
            name: `Mabox node inventory (/v1/nodes)`,
            ok: false,
            detail: `HTTP ${nodesRes.status}: verify MABOX_API_TOKEN.`,
          });
        }
      }
    } catch (error) {
      checks.push({
        name: "Mabox control plane (/readyz)",
        ok: false,
        detail: `Unreachable at ${endpoint}: ${error instanceof Error ? error.message : String(error)}`,
      });
    }

    return {
      runner: "mabox-cloud",
      ready: checks.length > 0 && checks.every((c) => c.ok),
      checks,
    };
  },

  async build(spec, context: IosBuildContext): Promise<IosBuildArtifactManifest> {
    const plan = planMaboxCloudBuild(spec);
    const script = plan.guestCommands.join("\n");

    if (context.dryRun) {
      return {
        appName: spec.appName,
        bundleId: spec.bundleId,
        version: spec.version,
        buildNumber: spec.buildNumber,
        runner: "mabox-cloud",
        distribution: spec.distribution,
        ipaPath: null,
        sha256: null,
        uploadedToTestFlight: false,
        notes: [
          `Dry-run Mabox Cloud hybrid plan (${plan.endpoint}: linuxPool=${plan.linuxPool} -> macosPool=${plan.macosPool})`,
          `Create: mabox ${plan.createArgs.join(" ")}`,
          `Exec: mabox ${plan.execArgsPrefix.join(" ")} <sandbox> -- bash -lc ...`,
          script,
        ],
      };
    }

    const maboxBin = spec.maboxBin ?? process.env.MABOX_BIN ?? "mabox";
    const repoRoot = NodePath.resolve(spec.repoRoot ?? process.cwd());
    const token = resolveMaboxToken();
    const authFlags = token ? ["--token", token] : [];

    const createRes = await runCmdOrThrow(maboxBin, [...plan.createArgs, ...authFlags], {
      cwd: repoRoot,
      streamOutput: context.verbose,
    });
    const created = JSON.parse(createRes.stdout) as { readonly sandbox?: string };
    const sandboxId = created.sandbox?.trim();
    if (!sandboxId) {
      throw new Error(`mabox create did not return a sandbox id: ${createRes.stdout}`);
    }

    NodeFS.mkdirSync(spec.outputDir, { recursive: true });
    try {
      await runCmdOrThrow(
        maboxBin,
        [
          "archive",
          "upload",
          "--endpoint",
          plan.endpoint,
          ...authFlags,
          sandboxId,
          repoRoot,
          "/workspace",
          "--create-parents",
        ],
        { cwd: repoRoot, streamOutput: context.verbose },
      );

      const execEnvArgs: string[] = [];
      if (spec.distribution !== "unsigned") {
        for (const key of [
          "APPLE_API_KEY_ID",
          "APPLE_API_ISSUER",
          "APPLE_API_KEY_BASE64",
          "APPLE_TEAM_ID",
        ] as const) {
          const val = process.env[key];
          if (val) {
            execEnvArgs.push("-e", `${key}=${val}`);
          }
        }
      }

      await runCmdOrThrow(
        maboxBin,
        [
          "exec",
          sandboxId,
          "--endpoint",
          plan.endpoint,
          ...authFlags,
          "--auto-apple",
          "--macos-pool",
          plan.macosPool,
          "--macos-image",
          plan.macosImage,
          "--workspace",
          "/workspace",
          ...execEnvArgs,
          "--",
          "bash",
          "-lc",
          script,
        ],
        { cwd: repoRoot, streamOutput: context.verbose },
      );

      await runCmdOrThrow(
        maboxBin,
        [
          "archive",
          "download",
          "--endpoint",
          plan.endpoint,
          ...authFlags,
          sandboxId,
          plan.remoteOutDir,
          spec.outputDir,
        ],
        { cwd: repoRoot, streamOutput: context.verbose },
      );

      const finalIpaPath = NodePath.join(spec.outputDir, plan.outIpaName);
      if (!NodeFS.existsSync(finalIpaPath)) {
        throw new Error(`Expected built IPA at ${finalIpaPath} after Mabox Cloud download.`);
      }

      return {
        appName: spec.appName,
        bundleId: spec.bundleId,
        version: spec.version,
        buildNumber: spec.buildNumber,
        runner: "mabox-cloud",
        distribution: spec.distribution,
        ipaPath: finalIpaPath,
        sha256: sha256File(finalIpaPath),
        uploadedToTestFlight: spec.distribution === "testflight",
        notes: [
          `Built via Mabox Cloud hybrid CI (${plan.endpoint}, linuxPool=${plan.linuxPool}, macosPool=${plan.macosPool}, sandbox=${sandboxId}).`,
        ],
      };
    } finally {
      await runCmd(maboxBin, ["rm", "--endpoint", plan.endpoint, ...authFlags, sandboxId], {
        cwd: repoRoot,
      });
    }
  },
};
