// oxlint-disable effecttsgo/node-builtin-import -- standalone zero-dependency CI process/archive helpers.
import * as NodeChildProcess from "node:child_process";
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

export interface CommandResult {
  readonly code: number;
  readonly stdout: string;
  readonly stderr: string;
}

export function runCmd(
  command: string,
  args: ReadonlyArray<string>,
  options?: {
    readonly cwd?: string | undefined;
    readonly env?: Readonly<Record<string, string | undefined>> | undefined;
    readonly streamOutput?: boolean | undefined;
  },
): Promise<CommandResult> {
  return new Promise((resolve, reject) => {
    const child = NodeChildProcess.spawn(command, [...args], {
      cwd: options?.cwd,
      env: options?.env ? { ...process.env, ...options.env } : process.env,
      stdio: ["ignore", "pipe", "pipe"],
    });
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk: Buffer) => {
      const text = chunk.toString("utf8");
      stdout += text;
      if (options?.streamOutput) process.stdout.write(text);
    });
    child.stderr.on("data", (chunk: Buffer) => {
      const text = chunk.toString("utf8");
      stderr += text;
      if (options?.streamOutput) process.stderr.write(text);
    });
    child.once("error", reject);
    child.once("close", (code) => {
      resolve({ code: code ?? 1, stdout, stderr });
    });
  });
}

export async function runCmdOrThrow(
  command: string,
  args: ReadonlyArray<string>,
  options?: {
    readonly cwd?: string | undefined;
    readonly env?: Readonly<Record<string, string | undefined>> | undefined;
    readonly streamOutput?: boolean | undefined;
  },
): Promise<CommandResult> {
  const res = await runCmd(command, args, options);
  if (res.code !== 0) {
    const detail = (res.stderr || res.stdout).trim().slice(-800);
    throw new Error(`Command failed (${res.code}): ${command} ${args.join(" ")}\n${detail}`);
  }
  return res;
}

export async function commandExists(name: string): Promise<string | null> {
  try {
    const res = await runCmd("which", [name]);
    if (res.code === 0 && res.stdout.trim()) {
      return res.stdout.trim().split("\n")[0] ?? null;
    }
    return null;
  } catch {
    return null;
  }
}

export function sha256File(filePath: string): string {
  const hash = NodeCrypto.createHash("sha256");
  hash.update(NodeFS.readFileSync(filePath));
  return hash.digest("hex");
}

/**
 * Packages a compiled `.app` bundle into a standard `Payload/<App>.app` `.ipa`
 * archive and validates its structure with `unzip -l`.
 */
export async function packageAppBundleToIpa(options: {
  readonly appBundlePath: string;
  readonly ipaOutputPath: string;
  readonly stagingDir: string;
}): Promise<{ readonly ipaPath: string; readonly sha256: string; readonly entriesCount: number }> {
  const payloadDir = NodePath.join(options.stagingDir, "Payload");
  NodeFS.rmSync(payloadDir, { recursive: true, force: true });
  NodeFS.mkdirSync(payloadDir, { recursive: true });
  const appBasename = NodePath.basename(options.appBundlePath);
  const destAppPath = NodePath.join(payloadDir, appBasename);
  await runCmdOrThrow("cp", ["-R", options.appBundlePath, destAppPath]);

  NodeFS.mkdirSync(NodePath.dirname(options.ipaOutputPath), { recursive: true });
  NodeFS.rmSync(options.ipaOutputPath, { force: true });
  await runCmdOrThrow("zip", ["-qry", options.ipaOutputPath, "Payload"], {
    cwd: options.stagingDir,
  });

  const listRes = await runCmdOrThrow("unzip", ["-Z1", options.ipaOutputPath]);
  const entries = listRes.stdout
    .split("\n")
    .map((line) => line.trim())
    .filter(Boolean);
  const hasInfoPlist = entries.some((entry) => entry === `Payload/${appBasename}/Info.plist`);
  if (!hasInfoPlist) {
    throw new Error(`Generated IPA is missing Payload/${appBasename}/Info.plist`);
  }

  return {
    ipaPath: options.ipaOutputPath,
    sha256: sha256File(options.ipaOutputPath),
    entriesCount: entries.length,
  };
}
