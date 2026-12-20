import {
  AuthAccessReadScope,
  AuthAccessWriteScope,
  EnvironmentHttpApi,
  EnvironmentHttpConflictError,
  EnvironmentHttpInternalServerError,
} from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as HttpApiBuilder from "effect/http-api/HttpApiBuilder";

import { requireEnvironmentScope } from "../auth/http.ts";
import * as ServerConfig from "../config.ts";
import { inspectT3MigrationSync, stageT3Migration } from "./T3CodeMigration.ts";

let importInFlight = false;

export const layer = HttpApiBuilder.group(EnvironmentHttpApi, "migration", (handlers) =>
  handlers
    .handle("t3Status", () =>
      Effect.gen(function* () {
        yield* requireEnvironmentScope(AuthAccessReadScope);
        const config = yield* ServerConfig.ServerConfig;
        return inspectT3MigrationSync({ targetStateDir: config.stateDir });
      }),
    )
    .handle("t3Import", ({ payload }) =>
      Effect.gen(function* () {
        yield* requireEnvironmentScope(AuthAccessWriteScope);
        if (importInFlight) {
          return yield* new EnvironmentHttpConflictError({
            message: "A T3 Code migration is already in progress.",
          });
        }
        importInFlight = true;
        try {
          const config = yield* ServerConfig.ServerConfig;
          const staged = yield* stageT3Migration({
            targetStateDir: config.stateDir,
            ...(payload.sourceDir ? { sourceDir: payload.sourceDir } : {}),
          }).pipe(
            Effect.mapError(
              (error) =>
                new EnvironmentHttpInternalServerError({
                  message: error.message,
                }),
            ),
          );

          const willRestart = config.mode === "desktop";
          if (willRestart) {
            // Delay exit slightly so the HTTP 200 response flushes cleanly to desktop and mobile clients.
            // DesktopBackendManager automatically restarts the backend, which applies the staged DB before opening SQLite.
            // oxlint-disable-next-line effecttsgo/global-timers-in-effect -- unref'd process exit delay lets HTTP 200 flush before desktop restarts the backend.
            setTimeout(() => {
              process.exit(0);
            }, 350).unref();
          }

          return {
            ok: true as const,
            staged: true,
            appliedImmediately: false,
            willRestart,
            sourceDir: staged.sourceDir,
            targetDir: staged.targetDir,
            counts: staged.counts,
            copiedItems: [...staged.copiedItems],
          };
        } finally {
          importInFlight = false;
        }
      }),
    ),
);
