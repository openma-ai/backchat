import * as MaboxRuntime from "@t3tools/mabox-runtime";
import * as PtyAdapter from "@t3tools/shared/PtyAdapter";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";

/**
 * Decorates any host PtyAdapter so terminals opened in a Mabox anchor workspace
 * transparently attach to `mabox wt shell <name>` inside the thread's microVM.
 */
export const layer = Layer.effect(
  PtyAdapter.PtyAdapter,
  Effect.gen(function* () {
    const inner = yield* PtyAdapter.PtyAdapter;
    const mabox = yield* MaboxRuntime.MaboxRuntime;

    return PtyAdapter.PtyAdapter.of({
      spawn: Effect.fn("MaboxPtyAdapter.spawn")(function* (input) {
        const anchor = mabox.findAnchor(input.cwd);
        if (anchor === null) {
          return yield* inner.spawn(input);
        }
        const spec = mabox.buildShellSpawnSpec(anchor, { cwd: input.cwd });
        yield* mabox.ensureSandboxRunning(anchor).pipe(
          Effect.mapError(
            (cause) =>
              new PtyAdapter.PtySpawnError({
                adapter: "mabox",
                shell: spec.executable,
                cause,
              }),
          ),
        );
        return yield* inner.spawn({
          ...input,
          shell: spec.executable,
          args: [...spec.args],
          cwd: spec.cwd,
          env: {
            ...input.env,
            ...spec.env,
          },
        });
      }),
    });
  }),
);
