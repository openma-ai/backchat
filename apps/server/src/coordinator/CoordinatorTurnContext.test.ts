// oxlint-disable effecttsgo/node-builtin-import -- Creates isolated temporary directories for coordinator SQLite tests.
import * as NodeFS from "node:fs";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";

import * as NodeServices from "@effect/platform-node/NodeServices";
import { it } from "@effect/vitest";
import { ProjectId, ThreadId } from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import { afterEach, describe, expect } from "vite-plus/test";

import * as ServerConfig from "../config.ts";
import { resolveCoordinatorStewardAppContext } from "./CoordinatorTurnContext.ts";
import { getSharedCoordinatorStore } from "./IssueGraphBackend.ts";

const tempDirs: Array<string> = [];

function makeTempDir(prefix: string): string {
  const dir = NodeFS.mkdtempSync(NodePath.join(NodeOS.tmpdir(), prefix));
  tempDirs.push(dir);
  return dir;
}

afterEach(() => {
  while (tempDirs.length > 0) {
    const dir = tempDirs.pop();
    if (dir && NodeFS.existsSync(dir)) {
      NodeFS.rmSync(dir, { recursive: true, force: true });
    }
  }
});

describe("CoordinatorTurnContext", () => {
  it.effect(
    "injects invisible Steward appContext only for the project's bound coordinatorThreadId",
    () => {
      const cwd = makeTempDir("coord-turn-cwd-");
      const layer = ServerConfig.layerTest(cwd, { prefix: "coord-turn-state-" }).pipe(
        Layer.provideMerge(NodeServices.layer),
      );

      return Effect.gen(function* () {
        const config = yield* ServerConfig.ServerConfig;
        const store = getSharedCoordinatorStore(config.stateDir);
        const projectId = ProjectId.make("proj-steward");
        const stewardThreadId = ThreadId.make("thread-steward-1");
        const normalThreadId = ThreadId.make("thread-normal-2");

        store.upsertProjectConfig(
          projectId,
          { coordinatorThreadId: stewardThreadId },
          "2026-12-08T00:00:00.000Z",
        );
        store.createLocalIssue(
          {
            projectId,
            title: "Wire zero-copy FUSE passthrough",
            labels: ["vfs"],
          },
          "2026-12-08T00:00:00.000Z",
        );

        const normalCtx = yield* resolveCoordinatorStewardAppContext({
          projectId,
          threadId: normalThreadId,
        });
        const stewardCtx = yield* resolveCoordinatorStewardAppContext({
          projectId,
          threadId: stewardThreadId,
        });

        expect(normalCtx).toBeNull();
        expect(stewardCtx).not.toBeNull();
        expect(stewardCtx?.key).toBe("coordinator_steward_proj-steward");
        expect(stewardCtx?.text).toContain("Project Coordinator (Steward)");
        expect(stewardCtx?.text).toContain("Wire zero-copy FUSE passthrough");
      }).pipe(Effect.provide(layer));
    },
  );
});
