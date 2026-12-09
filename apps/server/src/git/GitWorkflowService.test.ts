import { assert, it } from "@effect/vitest";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";

import * as NodeCrypto from "@effect/platform-node/NodeCrypto";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as FileSystem from "effect/FileSystem";
import * as Path from "effect/Path";

import * as ServerConfig from "../config.ts";
import * as VcsProcess from "../vcs/VcsProcess.ts";
import * as VcsProjectConfig from "../vcs/VcsProjectConfig.ts";
import * as GitManager from "./GitManager.ts";
import * as GitWorkflowService from "./GitWorkflowService.ts";
import * as GitVcsDriver from "../vcs/GitVcsDriver.ts";
import * as VcsDriverRegistry from "../vcs/VcsDriverRegistry.ts";

it.layer(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer))("GitWorkflowService", (it) => {
  it.effect("finds a name among the refs of every namespace", () =>
    Effect.gen(function* () {
      const fileSystem = yield* FileSystem.FileSystem;
      const cwd = yield* fileSystem.makeTempDirectoryScoped({ prefix: "t3-ref-named-" });
      const workflow = yield* GitWorkflowService.GitWorkflowService;
      const driver = yield* GitVcsDriver.GitVcsDriver;
      for (const args of [
        ["init", "-b", "main"],
        ["-c", "user.email=t@t", "-c", "user.name=t", "commit", "--allow-empty", "-m", "init"],
        ["update-ref", "refs/remotes/upstream/feature/topic", "HEAD"],
        ["symbolic-ref", "refs/remotes/origin/alias", "refs/heads/main"],
        ["update-ref", "refs/mirror/origin/mirrored", "HEAD"],
      ]) {
        yield* driver.execute({ operation: "test.setupRepo", cwd, args });
      }
      const found = yield* Effect.forEach(
        ["main", "feature/topic", "alias", "mirrored", "t3/renamed", "feature/*"],
        (refName) => workflow.hasRefNamed({ cwd, refName }),
      );
      assert.deepEqual(found, [true, true, true, true, false, false]);
    }).pipe(
      Effect.scoped,
      Effect.provide(
        GitWorkflowService.layer.pipe(
          Layer.provide(
            Layer.mock(VcsDriverRegistry.VcsDriverRegistry)({
              resolve: () => Effect.succeed({ kind: "git" } as VcsDriverRegistry.VcsDriverHandle),
            }),
          ),
          Layer.provide(Layer.mock(GitManager.GitManager)({})),
          Layer.provideMerge(GitVcsDriver.layer),
          Layer.provideMerge(VcsProcess.layer),
          Layer.provideMerge(
            ServerConfig.layerTest(process.cwd(), { prefix: "t3-ref-named-" }).pipe(
              Layer.provide(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
            ),
          ),
          Layer.provideMerge(Layer.mergeAll(NodeServices.layer, NodeCrypto.layer)),
        ),
      ),
    ),
  );

  it.effect("removes a worktree of a project the registry cannot resolve, such as a bare one", () =>
    Effect.gen(function* () {
      const workflow = yield* GitWorkflowService.GitWorkflowService;
      yield* workflow.removeWorktree({ cwd: "/repo.git", path: "/wt/feature", force: true });
    }).pipe(
      Effect.provide(
        GitWorkflowService.layer.pipe(
          Layer.provide(
            Layer.mock(VcsDriverRegistry.VcsDriverRegistry)({
              resolve: () => Effect.die("a bare repository has no work tree to resolve"),
            }),
          ),
          Layer.provide(Layer.mock(GitManager.GitManager)({})),
          Layer.provide(
            Layer.mock(GitVcsDriver.GitVcsDriver)({
              removeWorktree: () => Effect.void,
            }),
          ),
        ),
      ),
    ),
  );

  it.effect("reads no HEAD path from a removed worktree without spawning Git", () =>
    Effect.gen(function* () {
      const fileSystem = yield* FileSystem.FileSystem;
      const parent = yield* fileSystem.makeTempDirectoryScoped({ prefix: "t3-removed-wt-" });
      const removed = `${parent}/removed`;
      const workflow = yield* GitWorkflowService.GitWorkflowService;
      assert.strictEqual(yield* workflow.headPath(removed), null);
    }).pipe(
      Effect.scoped,
      Effect.provide(
        GitWorkflowService.layer.pipe(
          Layer.provide(Layer.mock(VcsDriverRegistry.VcsDriverRegistry)({})),
          Layer.provide(Layer.mock(GitManager.GitManager)({})),
          Layer.provide(
            Layer.mock(GitVcsDriver.GitVcsDriver)({
              execute: (input) => Effect.die(`spawned Git in ${input.cwd}`),
            }),
          ),
        ),
      ),
    ),
  );

  it.effect.each(["dotgit-bare", "true-bare", "bare-container"] as const)(
    "provisions and removes worktrees on a %s repository under safe.bareRepository=explicit",
    (layout) =>
      Effect.gen(function* () {
        const fileSystem = yield* FileSystem.FileSystem;
        const path = yield* Path.Path;
        const tmpRoot = yield* fileSystem.makeTempDirectoryScoped({ prefix: `t3-${layout}-` });
        const workflow = yield* GitWorkflowService.GitWorkflowService;
        const driver = yield* GitVcsDriver.GitVcsDriver;

        const source = path.join(tmpRoot, "source");
        yield* fileSystem.makeDirectory(source, { recursive: true });
        for (const args of [
          ["init", "-b", "main"],
          ["-c", "user.email=t@t", "-c", "user.name=t", "commit", "--allow-empty", "-m", "init"],
        ]) {
          yield* driver.execute({ operation: "test.setupRepo", cwd: source, args });
        }

        let bareRoot: string;
        if (layout === "dotgit-bare") {
          bareRoot = source;
          yield* driver.execute({
            operation: "test.setBare",
            cwd: bareRoot,
            args: ["config", "core.bare", "true"],
          });
        } else if (layout === "true-bare") {
          bareRoot = path.join(tmpRoot, "repo.git");
          yield* driver.execute({
            operation: "test.cloneBare",
            cwd: tmpRoot,
            args: ["clone", "--bare", source, bareRoot],
          });
        } else {
          bareRoot = path.join(tmpRoot, "container");
          const bareDir = path.join(bareRoot, ".bare");
          yield* fileSystem.makeDirectory(bareRoot, { recursive: true });
          yield* driver.execute({
            operation: "test.cloneBare",
            cwd: tmpRoot,
            args: ["clone", "--bare", source, bareDir],
          });
          yield* fileSystem.writeFileString(path.join(bareRoot, ".git"), "gitdir: ./.bare\n");
        }

        assert.strictEqual(yield* workflow.repositoryRoot(bareRoot), bareRoot);
        assert.isTrue(yield* workflow.hasCommit({ cwd: bareRoot, refName: "HEAD" }));
        assert.isTrue(yield* workflow.hasCommit({ cwd: bareRoot, refName: "main" }));
        assert.isTrue(yield* workflow.hasRefNamed({ cwd: bareRoot, refName: "main" }));
        assert.strictEqual(yield* workflow.currentBranch(bareRoot), "main");
        assert.include(yield* workflow.listLocalBranchNames(bareRoot), "main");

        const refs = yield* workflow.listRefs({ cwd: bareRoot });
        assert.isTrue(refs.isRepo);
        assert.isTrue(refs.refs.some((ref) => ref.name === "main"));

        // Working-tree status must stay disabled on a bare repository root.
        assert.isFalse((yield* workflow.localStatus({ cwd: bareRoot })).isRepo);

        const created = yield* workflow.createWorktree({
          cwd: bareRoot,
          refName: "main",
          newRefName: "t3/bare-child",
        });
        assert.isTrue(yield* fileSystem.exists(created.worktree.path));
        assert.isTrue(yield* workflow.hasCommit({ cwd: created.worktree.path, refName: "HEAD" }));
        assert.strictEqual(yield* workflow.currentBranch(created.worktree.path), "t3/bare-child");

        yield* workflow.removeWorktree({
          cwd: bareRoot,
          path: created.worktree.path,
          force: true,
        });
        assert.isFalse(yield* fileSystem.exists(created.worktree.path));
        yield* workflow.deleteLocalBranch({
          cwd: bareRoot,
          refName: "t3/bare-child",
          force: true,
        });
        yield* workflow.pruneWorktrees({ cwd: bareRoot });
      }).pipe(
        Effect.scoped,
        Effect.provide(
          (() => {
            const base = Layer.mergeAll(NodeServices.layer, NodeCrypto.layer);
            const config = ServerConfig.layerTest(process.cwd(), { prefix: `t3-${layout}-` }).pipe(
              Layer.provide(base),
            );
            const vcsProcess = VcsProcess.layer.pipe(Layer.provide(base));
            const driverLayer = GitVcsDriver.layer.pipe(
              Layer.provide(config),
              Layer.provide(vcsProcess),
              Layer.provide(base),
            );
            const registryLayer = VcsDriverRegistry.layer.pipe(
              Layer.provide(VcsProjectConfig.layer),
              Layer.provide(vcsProcess),
              Layer.provide(base),
            );
            const managerMock = Layer.effect(
              GitManager.GitManager,
              Effect.gen(function* () {
                const driver = yield* GitVcsDriver.GitVcsDriver;
                const createWorktree: GitManager.GitManager["Service"]["createWorktree"] = (
                  input,
                  options,
                ) => driver.createWorktree(input, options);
                return GitManager.GitManager.of({
                  createWorktree,
                } as unknown as GitManager.GitManager["Service"]);
              }),
            ).pipe(Layer.provide(driverLayer));
            return GitWorkflowService.layer.pipe(
              Layer.provide(registryLayer),
              Layer.provide(managerMock),
              Layer.provideMerge(driverLayer),
              Layer.provideMerge(vcsProcess),
              Layer.provideMerge(config),
              Layer.provideMerge(base),
            );
          })(),
        ),
      ),
  );
});
