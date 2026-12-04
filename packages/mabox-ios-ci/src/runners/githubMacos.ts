// @effect-diagnostics nodeBuiltinImport:off -- standalone zero-dependency GitHub Actions runner driver.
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

export const githubMacosRunner: IosBuildRunner = {
  kind: "github-macos",
  supportsProjectType: () => true,

  async doctor() {
    const checks: RunnerCheckItem[] = [];
    const gh = await commandExists("gh");
    checks.push({
      name: "GitHub CLI (gh)",
      ok: Boolean(gh),
      detail: gh ?? "Install via `brew install gh`",
    });
    if (gh) {
      const auth = await runCmd("gh", ["auth", "status"]);
      checks.push({
        name: "gh authentication",
        ok: auth.code === 0,
        detail: auth.code === 0 ? "Authenticated with GitHub." : "Run `gh auth login`.",
      });
    }
    return {
      runner: "github-macos",
      ready: checks.every((c) => c.ok),
      checks,
    };
  },

  async build(
    spec: MaboxIosBuildSpec,
    context: IosBuildContext,
  ): Promise<IosBuildArtifactManifest> {
    const repo = spec.githubRepo || "openma-ai/backchat";
    const ref = spec.githubRef || "feat/backchat-v2";
    const projectKey = spec.projectType === "expo" ? "mobile" : "ios-hub";

    const args = [
      "workflow",
      "run",
      "mabox-ios-ci.yml",
      "-R",
      repo,
      "--ref",
      ref,
      "-f",
      `project=${projectKey}`,
      "-f",
      `distribution=${spec.distribution}`,
      "-f",
      `bundle_id=${spec.bundleId}`,
    ];

    if (context.dryRun) {
      return {
        appName: spec.appName,
        bundleId: spec.bundleId,
        version: spec.version,
        buildNumber: spec.buildNumber,
        runner: "github-macos",
        distribution: spec.distribution,
        ipaPath: null,
        sha256: null,
        uploadedToTestFlight: false,
        notes: [`Dry-run command: gh ${args.join(" ")}`],
      };
    }

    await runCmdOrThrow("gh", args, { streamOutput: context.verbose });

    const listRes = await runCmdOrThrow("gh", [
      "run",
      "list",
      "-R",
      repo,
      "--workflow",
      "mabox-ios-ci.yml",
      "--limit",
      "1",
      "--json",
      "databaseId,url",
    ]);
    const runs = JSON.parse(listRes.stdout) as ReadonlyArray<{
      readonly databaseId: number;
      readonly url: string;
    }>;
    const latest = runs[0];
    if (!latest) {
      throw new Error("Triggered mabox-ios-ci.yml but could not find the run ID.");
    }

    await runCmdOrThrow(
      "gh",
      ["run", "watch", String(latest.databaseId), "-R", repo, "--exit-status"],
      {
        streamOutput: context.verbose,
      },
    );

    NodeFS.mkdirSync(spec.outputDir, { recursive: true });
    await runCmdOrThrow(
      "gh",
      ["run", "download", String(latest.databaseId), "-R", repo, "--dir", spec.outputDir],
      { streamOutput: context.verbose },
    );

    const findIpa = (dir: string): string | null => {
      for (const entry of NodeFS.readdirSync(dir, { withFileTypes: true })) {
        const full = NodePath.join(dir, entry.name);
        if (entry.isDirectory()) {
          const nested = findIpa(full);
          if (nested) return nested;
        } else if (entry.name.endsWith(".ipa")) {
          return full;
        }
      }
      return null;
    };

    const downloadedIpa = findIpa(spec.outputDir);
    return {
      appName: spec.appName,
      bundleId: spec.bundleId,
      version: spec.version,
      buildNumber: spec.buildNumber,
      runner: "github-macos",
      distribution: spec.distribution,
      ipaPath: downloadedIpa,
      sha256: downloadedIpa ? sha256File(downloadedIpa) : null,
      uploadedToTestFlight: spec.distribution === "testflight",
      notes: [`GitHub Actions run: ${latest.url}`],
    };
  },
};
