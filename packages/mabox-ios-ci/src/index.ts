export {
  createAscJwt,
  distributeTestFlightBuild,
  loadAscCredentialsFromEnv,
  normalizeAscPrivateKeyPem,
  preflightAscCredentials,
  type AppStoreConnectCredentials,
  type AscPreflightResult,
} from "./appStoreConnect.ts";
export { packageAppBundleToIpa } from "./exec.ts";
export { githubMacosRunner } from "./runners/githubMacos.ts";
export { localMacosRunner } from "./runners/localMacos.ts";
export {
  maboxCloudRunner,
  planMaboxCloudBuild,
  type MaboxCloudBuildPlan,
} from "./runners/maboxCloud.ts";
export {
  maboxLinuxRunner,
  planMaboxLinuxBuild,
  type MaboxLinuxBuildPlan,
} from "./runners/maboxLinux.ts";
export type {
  IosBuildArtifactManifest,
  IosBuildContext,
  IosBuildRunner,
  RunnerCheckItem,
  RunnerDoctorReport,
} from "./runners/types.ts";
export {
  generateMonotonicBuildNumber,
  loadIosBuildSpec,
  renderExportOptionsPlist,
  type IosDistributionMode,
  type IosProjectType,
  type IosRunnerKind,
  type MaboxIosBuildSpec,
} from "./spec.ts";

import { githubMacosRunner } from "./runners/githubMacos.ts";
import { localMacosRunner } from "./runners/localMacos.ts";
import { maboxCloudRunner } from "./runners/maboxCloud.ts";
import { maboxLinuxRunner } from "./runners/maboxLinux.ts";
import type { IosBuildRunner } from "./runners/types.ts";
import type { IosRunnerKind } from "./spec.ts";

export function getIosRunner(kind: IosRunnerKind): IosBuildRunner {
  switch (kind) {
    case "mabox-linux":
      return maboxLinuxRunner;
    case "mabox-cloud":
      return maboxCloudRunner;
    case "local-macos":
      return localMacosRunner;
    case "github-macos":
      return githubMacosRunner;
  }
}
