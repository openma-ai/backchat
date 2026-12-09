import { assert, describe, it } from "@effect/vitest";
import * as Effect from "effect/Effect";

import * as ManagedEndpointRuntime from "./ManagedEndpointRuntime.ts";

describe("CloudManagedEndpointRuntime (built-in tunnel only)", () => {
  it.effect("never spawns external tunnel binaries and preserves link-state locking", () =>
    Effect.gen(function* () {
      const runtime = yield* ManagedEndpointRuntime.CloudManagedEndpointRuntime;

      const disabled = yield* runtime.applyConfig(null);
      assert.deepStrictEqual(disabled, { status: "disabled" });

      const unsupported = yield* runtime.applyConfig({
        providerKind: "cloudflare_tunnel",
        connectorToken: "unused-token",
        tunnelId: "tun_123",
        tunnelName: "legacy",
      });
      assert.deepStrictEqual(unsupported, {
        status: "unsupported",
        providerKind: "cloudflare_tunnel",
      });
      assert.isFalse(ManagedEndpointRuntime.isRetryableManagedEndpointRuntimeStatus(unsupported));
      assert.isNull(yield* runtime.inspectConnector);
      assert.isFalse(yield* runtime.restartConnector(1234, Effect.succeed(true)));

      const locked = yield* runtime.withLinkStateLock(Effect.succeed("ok"));
      assert.strictEqual(locked, "ok");
    }).pipe(Effect.provide(ManagedEndpointRuntime.layer)),
  );
});
