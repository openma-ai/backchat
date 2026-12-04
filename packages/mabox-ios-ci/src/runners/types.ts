import type { AppStoreConnectCredentials } from "../appStoreConnect.ts";
import type { IosProjectType, IosRunnerKind, MaboxIosBuildSpec } from "../spec.ts";

export interface RunnerCheckItem {
  readonly name: string;
  readonly ok: boolean;
  readonly detail: string;
}

export interface RunnerDoctorReport {
  readonly runner: IosRunnerKind;
  readonly ready: boolean;
  readonly checks: ReadonlyArray<RunnerCheckItem>;
}

export interface IosBuildArtifactManifest {
  readonly appName: string;
  readonly bundleId: string;
  readonly version: string;
  readonly buildNumber: string;
  readonly runner: IosRunnerKind;
  readonly distribution: MaboxIosBuildSpec["distribution"];
  readonly ipaPath: string | null;
  readonly sha256: string | null;
  readonly uploadedToTestFlight: boolean;
  readonly notes: ReadonlyArray<string>;
}

export interface IosBuildContext {
  readonly credentials: AppStoreConnectCredentials | null;
  readonly dryRun?: boolean | undefined;
  readonly verbose?: boolean | undefined;
}

export interface IosBuildRunner {
  readonly kind: IosRunnerKind;
  readonly supportsProjectType: (projectType: IosProjectType) => boolean;
  readonly doctor: (spec?: Partial<MaboxIosBuildSpec>) => Promise<RunnerDoctorReport>;
  readonly build: (
    spec: MaboxIosBuildSpec,
    context: IosBuildContext,
  ) => Promise<IosBuildArtifactManifest>;
}
