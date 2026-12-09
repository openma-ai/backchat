import { isBareGitConfig } from "@t3tools/shared/git";
import * as Effect from "effect/Effect";
import * as FileSystem from "effect/FileSystem";
import * as Option from "effect/Option";
import * as Path from "effect/Path";

const GITDIR_PREFIX = "gitdir: ";

const parseGitfileTarget = (contents: string): string | null => {
  if (!contents.startsWith(GITDIR_PREFIX)) return null;
  const target = contents.slice(GITDIR_PREFIX.length).replace(/[\r\n]+$/u, "");
  return target.length > 0 ? target : null;
};

const isStrictChildPath = (path: Path.Path, parent: string, child: string): boolean => {
  const relative = path.relative(parent, child);
  return (
    relative !== "" &&
    relative !== ".." &&
    !relative.startsWith(`..${path.sep}`) &&
    !path.isAbsolute(relative)
  );
};

/**
 * Resolves the explicit `GIT_DIR` when `cwd` itself is a bare Git repository (`core.bare = true`),
 * inspecting only `cwd` (never ancestors) to preserve `safe.bareRepository=explicit`:
 * `<cwd>/.git/`, `<cwd>/.git` pointing inside `<cwd>` without `commondir`, or `<cwd>/` with `HEAD`+`objects/`.
 */
export const resolveExplicitBareGitDir = Effect.fn("GitVcs.resolveExplicitBareGitDir")(function* (
  cwd: string,
): Effect.fn.Return<string | null, never, FileSystem.FileSystem | Path.Path> {
  const fileSystem = yield* FileSystem.FileSystem;
  const path = yield* Path.Path;

  const hasHead = (gitDir: string) => {
    const headPath = path.join(gitDir, "HEAD");
    return fileSystem.exists(headPath).pipe(
      Effect.flatMap((exists) =>
        exists
          ? Effect.succeed(true)
          : fileSystem.readLink(headPath).pipe(
              Effect.as(true),
              Effect.orElseSucceed(() => false),
            ),
      ),
      Effect.orElseSucceed(() => false),
    );
  };

  const hasBareConfig = (gitDir: string) =>
    fileSystem.readFileString(path.join(gitDir, "config")).pipe(
      Effect.map(isBareGitConfig),
      Effect.orElseSucceed(() => false),
    );

  const resolvedCwd = path.resolve(cwd);
  const cwdStat = yield* fileSystem.stat(resolvedCwd).pipe(Effect.option);
  if (Option.isNone(cwdStat) || cwdStat.value.type !== "Directory") {
    return null;
  }

  const dotGitPath = path.join(resolvedCwd, ".git");
  const dotGitStat = yield* fileSystem.stat(dotGitPath).pipe(Effect.option);
  if (Option.isSome(dotGitStat)) {
    if (dotGitStat.value.type === "Directory") {
      if ((yield* hasHead(dotGitPath)) && (yield* hasBareConfig(dotGitPath))) {
        return dotGitPath;
      }
      return null;
    }
    if (dotGitStat.value.type === "File") {
      const target = yield* fileSystem.readFileString(dotGitPath).pipe(
        Effect.map(parseGitfileTarget),
        Effect.orElseSucceed(() => null),
      );
      if (target === null) return null;
      const gitDir = path.resolve(resolvedCwd, target);
      const [realRoot, realGitDir] = yield* Effect.all([
        fileSystem.realPath(resolvedCwd).pipe(Effect.orElseSucceed(() => resolvedCwd)),
        fileSystem.realPath(gitDir).pipe(Effect.orElseSucceed(() => gitDir)),
      ]);
      if (!isStrictChildPath(path, realRoot, realGitDir)) return null;
      // Linked worktree admin directories contain `commondir` and already have a working tree.
      const hasCommonDir = yield* fileSystem
        .exists(path.join(gitDir, "commondir"))
        .pipe(Effect.orElseSucceed(() => true));
      if (hasCommonDir) return null;
      if ((yield* hasHead(gitDir)) && (yield* hasBareConfig(gitDir))) {
        return gitDir;
      }
    }
    return null;
  }

  const objectsStat = yield* fileSystem.stat(path.join(resolvedCwd, "objects")).pipe(Effect.option);
  if (Option.isNone(objectsStat) || objectsStat.value.type !== "Directory") {
    return null;
  }
  if ((yield* hasHead(resolvedCwd)) && (yield* hasBareConfig(resolvedCwd))) {
    return resolvedCwd;
  }
  return null;
});
