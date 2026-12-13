// oxlint-disable effecttsgo/node-builtin-import -- Reads hostname and generates initial environment ID for CLI join.
import * as NodeCrypto from "node:crypto";
import * as NodeOS from "node:os";
import { resolveWorktreeT3Home } from "@t3tools/shared/devHome";
import * as HostProcess from "@t3tools/shared/HostProcess";
import * as Config from "effect/Config";
import * as Console from "effect/Console";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import { Argument, Command, Flag } from "effect/cli";

import * as ServerConfig from "../config.ts";
import { resolveBaseDir } from "../os-jank.ts";
import {
  backchatTunnelConfigPath,
  DEFAULT_BACKCHAT_TUNNEL_RELAY_URL,
  readPersistedTunnelConfig,
  registerWithBackchatTunnel,
  removePersistedTunnelConfig,
  rotateBackchatTunnelToken,
  writePersistedTunnelConfig,
} from "../tunnel/BackchatTunnelState.ts";
import { baseDirFlag } from "./config.ts";

class TunnelCliError extends Schema.TaggedError<TunnelCliError>()("TunnelCliError", {
  detail: Schema.String,
}) {
  override get message(): string {
    return this.detail;
  }
}

const resolveTunnelStateDir = Effect.fn("tunnel.resolveTunnelStateDir")(function* (
  explicitBaseDir: string | undefined,
) {
  const hasExplicit = explicitBaseDir !== undefined && explicitBaseDir.trim().length > 0;
  let baseDir: string;
  if (hasExplicit) {
    baseDir = yield* resolveBaseDir(explicitBaseDir);
  } else {
    const worktreeHome = yield* resolveWorktreeT3Home(yield* HostProcess.WorkingDirectory);
    if (worktreeHome !== undefined) {
      baseDir = worktreeHome;
    } else {
      const envHome = yield* Config.String("T3CODE_HOME").pipe(Config.option);
      baseDir = yield* resolveBaseDir(Option.getOrUndefined(envHome));
    }
  }
  const derivedPaths = yield* ServerConfig.deriveServerPaths(baseDir, undefined, {
    baseDirIsExplicit: hasExplicit,
  });
  return derivedPaths;
});

const readOrCreateEnvironmentId = Effect.fn("tunnel.readOrCreateEnvironmentId")(function* (
  environmentIdPath: string,
) {
  const fs = yield* FileSystem.FileSystem;
  const existing = yield* fs.readFileString(environmentIdPath).pipe(
    Effect.map((value) => value.trim()),
    Effect.orElseSucceed(() => ""),
  );
  if (existing.length > 0) {
    return existing;
  }
  const generated = NodeCrypto.randomUUID();
  const dir = environmentIdPath.slice(0, Math.max(0, environmentIdPath.lastIndexOf("/")));
  if (dir.length > 0) {
    yield* fs.makeDirectory(dir, { recursive: true });
  }
  yield* fs.writeFileString(environmentIdPath, `${generated}\n`);
  return generated;
});

const relayUrlFlag = Flag.String("relay-url").pipe(
  Flag.withDescription(
    `Backchat tunnel control plane URL. Defaults to ${DEFAULT_BACKCHAT_TUNNEL_RELAY_URL}.`,
  ),
  Flag.withDefault(DEFAULT_BACKCHAT_TUNNEL_RELAY_URL),
);

const labelFlag = Flag.String("label").pipe(
  Flag.withDescription("Human-readable label for this machine on the relay."),
  Flag.optional,
);

const joinCommand = Command.make("join", {
  joinCode: Argument.String("join-code").pipe(Argument.optional),
  baseDir: baseDirFlag,
  relayUrl: relayUrlFlag,
  label: labelFlag,
}).pipe(
  Command.withDescription(
    "Register this machine with the Backchat L7 tunnel relay (invite code optional during open beta).",
  ),
  Command.withHandler((flags) =>
    Effect.gen(function* () {
      const paths = yield* resolveTunnelStateDir(Option.getOrUndefined(flags.baseDir));
      const environmentId = yield* readOrCreateEnvironmentId(paths.environmentIdPath);
      const label = Option.getOrElse(flags.label, () => NodeOS.hostname());
      const joinCode = Option.getOrUndefined(flags.joinCode);
      const registered = yield* Effect.tryPromise({
        try: () =>
          registerWithBackchatTunnel({
            relayUrl: flags.relayUrl,
            ...(joinCode ? { joinCode } : {}),
            environmentId,
            label,
            stateDir: paths.stateDir,
          }),
        catch: (error) =>
          new TunnelCliError({
            detail: error instanceof Error ? error.message : String(error),
          }),
      });
      const configPath = writePersistedTunnelConfig(paths.stateDir, registered);
      yield* Console.log(
        [
          "Backchat tunnel registered.",
          `Public URL: ${registered.publicUrl}`,
          `Slug: ${registered.slug}`,
          `Environment ID: ${registered.environmentId}`,
          `Saved credentials: ${configPath}`,
          "",
          "Any running Backchat server picks up this tunnel automatically within 5 seconds.",
          "Run `t3 pair` to print a pairing QR code for this HTTPS URL.",
        ].join("\n"),
      );
    }),
  ),
);

const statusCommand = Command.make("status", {
  baseDir: baseDirFlag,
}).pipe(
  Command.withDescription("Show the configured Backchat tunnel for this machine."),
  Command.withHandler((flags) =>
    Effect.gen(function* () {
      const paths = yield* resolveTunnelStateDir(Option.getOrUndefined(flags.baseDir));
      const persisted = readPersistedTunnelConfig(paths.stateDir);
      if (!persisted) {
        yield* Console.log(
          `Backchat tunnel is not configured (${backchatTunnelConfigPath(paths.stateDir)}).`,
        );
        return;
      }
      yield* Console.log(
        [
          "Backchat tunnel configured.",
          `Public URL: ${persisted.publicUrl}`,
          `Relay URL: ${persisted.relayUrl}`,
          `Slug: ${persisted.slug}`,
          `Environment ID: ${persisted.environmentId}`,
          ...(persisted.label ? [`Label: ${persisted.label}`] : []),
          `Registered at: ${persisted.registeredAt}`,
        ].join("\n"),
      );
    }),
  ),
);

const disconnectCommand = Command.make("disconnect", {
  baseDir: baseDirFlag,
}).pipe(
  Command.withDescription("Remove saved Backchat tunnel credentials from this machine."),
  Command.withHandler((flags) =>
    Effect.gen(function* () {
      const paths = yield* resolveTunnelStateDir(Option.getOrUndefined(flags.baseDir));
      const removed = removePersistedTunnelConfig(paths.stateDir);
      yield* Console.log(
        removed
          ? "Removed saved Backchat tunnel credentials. Any running server will disconnect within 5 seconds."
          : "No Backchat tunnel credentials were saved on this machine.",
      );
    }),
  ),
);

const rotateTokenCommand = Command.make("rotate-token", {
  baseDir: baseDirFlag,
}).pipe(
  Command.withDescription(
    "Rotate the Backchat tunnel node token (reusing the old token revokes the tunnel).",
  ),
  Command.withHandler((flags) =>
    Effect.gen(function* () {
      const paths = yield* resolveTunnelStateDir(Option.getOrUndefined(flags.baseDir));
      const persisted = readPersistedTunnelConfig(paths.stateDir);
      if (!persisted) {
        return yield* new TunnelCliError({
          detail: `Backchat tunnel is not configured (${backchatTunnelConfigPath(paths.stateDir)}).`,
        });
      }
      const updated = yield* Effect.tryPromise({
        try: () => rotateBackchatTunnelToken(paths.stateDir, persisted),
        catch: (error) =>
          new TunnelCliError({
            detail: error instanceof Error ? error.message : String(error),
          }),
      });
      yield* Console.log(
        [
          "Rotated Backchat tunnel node token.",
          `Public URL: ${updated.publicUrl}`,
          `Slug: ${updated.slug}`,
          "Any running Backchat server will reconnect with the new token within 5 seconds.",
        ].join("\n"),
      );
    }),
  ),
);

export const tunnelCommand = Command.make("tunnel").pipe(
  Command.withDescription("Connect this machine through the self-hosted Backchat L7 tunnel relay."),
  Command.withSubcommands([joinCommand, statusCommand, rotateTokenCommand, disconnectCommand]),
);
