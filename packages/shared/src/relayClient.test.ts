import { assert, describe, it } from "@effect/vitest";
import * as Effect from "effect/Effect";

import {
  BUILTIN_RELAY_CLIENT_PATH,
  BUILTIN_RELAY_CLIENT_VERSION,
  RelayClient,
  layerBuiltin,
} from "./relayClient.ts";

describe("RelayClient (built-in Backchat Tunnel)", () => {
  it.effect("resolves immediately as built-in with zero external binary dependencies", () =>
    Effect.gen(function* () {
      const client = yield* RelayClient;
      const status = yield* client.resolve;
      assert.deepStrictEqual(status, {
        status: "available",
        executablePath: BUILTIN_RELAY_CLIENT_PATH,
        source: "managed",
        version: BUILTIN_RELAY_CLIENT_VERSION,
      });

      const stages: Array<string> = [];
      const installed = yield* client.installWithProgress((event) =>
        Effect.sync(() => {
          if (event.type === "progress") stages.push(event.stage);
        }),
      );
      assert.deepStrictEqual(installed, status);
      assert.deepStrictEqual(stages, ["activating"]);

      yield* client.pruneManagedVersions;
    }).pipe(Effect.provide(layerBuiltin)),
  );
});
