import { assert, it } from "@effect/vitest";
import * as NodeServices from "@effect/platform-node/NodeServices";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Path from "effect/Path";

import { resolveExplicitBareGitDir } from "./bareRepository.ts";

it.layer(NodeServices.layer)("resolveExplicitBareGitDir", (it) => {
  it.effect("resolves .git/ directory when core.bare = true and ignores normal repos", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const root = yield* fs.makeTempDirectoryScoped({ prefix: "t3-bare-dotgit-" });
      const dotGit = path.join(root, ".git");
      yield* fs.makeDirectory(dotGit, { recursive: true });
      yield* fs.writeFileString(path.join(dotGit, "HEAD"), "ref: refs/heads/main\n");
      yield* fs.writeFileString(
        path.join(dotGit, "config"),
        "[core]\n\trepositoryformatversion = 0\n\tbare = false\n",
      );

      assert.strictEqual(yield* resolveExplicitBareGitDir(root), null);

      yield* fs.writeFileString(
        path.join(dotGit, "config"),
        "[core]\n\trepositoryformatversion = 0\n\tbare = true\n",
      );
      assert.strictEqual(yield* resolveExplicitBareGitDir(root), dotGit);

      // Never walks ancestors when given a subdirectory inside a bare repository.
      const subDir = path.join(root, "packages", "app");
      yield* fs.makeDirectory(subDir, { recursive: true });
      assert.strictEqual(yield* resolveExplicitBareGitDir(subDir), null);
    }).pipe(Effect.scoped),
  );

  it.effect("resolves true bare repo.git/ and ignores planted bare = false folders", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const root = yield* fs.makeTempDirectoryScoped({ prefix: "t3-bare-true-" });
      yield* fs.makeDirectory(path.join(root, "objects"), { recursive: true });
      yield* fs.writeFileString(path.join(root, "HEAD"), "ref: refs/heads/main\n");
      yield* fs.writeFileString(
        path.join(root, "config"),
        "[core]\n\trepositoryformatversion = 0\n\tbare = false\n\tworktree = .\n",
      );

      assert.strictEqual(yield* resolveExplicitBareGitDir(root), null);

      yield* fs.writeFileString(
        path.join(root, "config"),
        "[core]\n\trepositoryformatversion = 0\n\tbare = true\n",
      );
      assert.strictEqual(yield* resolveExplicitBareGitDir(root), path.resolve(root));
    }).pipe(Effect.scoped),
  );

  it.effect("resolves bare worktree container (.git -> ./.bare) but ignores linked worktrees", () =>
    Effect.gen(function* () {
      const fs = yield* FileSystem.FileSystem;
      const path = yield* Path.Path;
      const root = yield* fs.makeTempDirectoryScoped({ prefix: "t3-bare-container-" });
      const bareDir = path.join(root, ".bare");
      yield* fs.makeDirectory(path.join(bareDir, "worktrees", "wt1"), { recursive: true });
      yield* fs.writeFileString(path.join(bareDir, "HEAD"), "ref: refs/heads/main\n");
      yield* fs.writeFileString(
        path.join(bareDir, "config"),
        "[core]\n\trepositoryformatversion = 0\n\tbare = true\n",
      );
      yield* fs.writeFileString(path.join(root, ".git"), "gitdir: ./.bare\n");

      assert.strictEqual(yield* resolveExplicitBareGitDir(root), bareDir);

      // A linked worktree pointing to .bare/worktrees/wt1 (which has commondir) is NOT bare.
      const wtDir = path.join(root, "wt1");
      const adminDir = path.join(bareDir, "worktrees", "wt1");
      yield* fs.makeDirectory(wtDir, { recursive: true });
      yield* fs.writeFileString(path.join(adminDir, "HEAD"), "ref: refs/heads/feat\n");
      yield* fs.writeFileString(path.join(adminDir, "commondir"), "../..\n");
      yield* fs.writeFileString(path.join(wtDir, ".git"), `gitdir: ${adminDir}\n`);

      assert.strictEqual(yield* resolveExplicitBareGitDir(wtDir), null);
    }).pipe(Effect.scoped),
  );
});
