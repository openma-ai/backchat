import * as MaboxRuntime from "@t3tools/mabox-runtime";
import type {
  FilesystemEntryMetadata,
  ProjectEntry,
  ProjectReadFileResult,
  ProjectSearchContentsResult,
} from "@t3tools/contracts";
import * as Effect from "effect/Effect";
import * as Layer from "effect/Layer";
import * as Path from "effect/Path";

import * as WorkspaceEntries from "../workspace/WorkspaceEntries.ts";
import * as WorkspaceFileSystem from "../workspace/WorkspaceFileSystem.ts";
import * as WorkspacePaths from "../workspace/WorkspacePaths.ts";

export const layerWorkspaceFileSystem = Layer.effect(
  WorkspaceFileSystem.WorkspaceFileSystem,
  Effect.gen(function* () {
    const inner = yield* WorkspaceFileSystem.WorkspaceFileSystem;
    const mabox = yield* MaboxRuntime.MaboxRuntime;
    const path = yield* Path.Path;

    return WorkspaceFileSystem.WorkspaceFileSystem.of({
      getMetadata: Effect.fn("MaboxWorkspaceFileSystem.getMetadata")(function* (input) {
        const hasMaboxPath = input.paths.some((candidate) => mabox.findAnchor(candidate) !== null);
        if (!hasMaboxPath) {
          return yield* inner.getMetadata(input);
        }
        const entries = yield* Effect.forEach(
          input.paths,
          (candidate) => {
            const anchor = mabox.findAnchor(candidate);
            if (anchor === null) {
              return inner
                .getMetadata({ paths: [candidate] })
                .pipe(Effect.map((result) => result.entries[0] ?? null));
            }
            return mabox.statPath(anchor, candidate).pipe(
              Effect.map((stat): FilesystemEntryMetadata | null => {
                if (stat === null) return null;
                if (stat.kind === "directory") return { kind: "directory" };
                if (stat.kind === "other") return { kind: "other" };
                return { kind: "file", byteLength: stat.byteLength ?? 0 };
              }),
              Effect.orElseSucceed(() => null),
            );
          },
          { concurrency: 6 },
        );
        return { entries };
      }),

      readFile: Effect.fn("MaboxWorkspaceFileSystem.readFile")(function* (input) {
        const anchor = mabox.findAnchor(input.cwd);
        if (anchor === null) {
          return yield* inner.readFile(input);
        }
        if (
          path.isAbsolute(input.relativePath) &&
          MaboxRuntime.resolveGuestPath(anchor, input.relativePath) === null
        ) {
          return yield* inner.readFile(input);
        }

        const result = yield* mabox
          .readFile(anchor, input.relativePath, { allowMissing: input.allowMissing })
          .pipe(
            Effect.catchTags({
              MaboxPathEscapeError: () =>
                Effect.fail(
                  new WorkspacePaths.WorkspacePathOutsideRootError({
                    workspaceRoot: input.cwd,
                    relativePath: input.relativePath,
                  }),
                ),
              MaboxCommandError: (cause) =>
                Effect.fail(
                  new WorkspaceFileSystem.WorkspaceFileSystemOperationError({
                    workspaceRoot: input.cwd,
                    relativePath: input.relativePath,
                    resolvedPath: input.relativePath,
                    operationPath: input.relativePath,
                    operation: "read",
                    cause,
                  }),
                ),
            }),
          );

        if (result.isBinary) {
          return yield* new WorkspaceFileSystem.WorkspaceBinaryFileError({
            workspaceRoot: input.cwd,
            relativePath: result.relativePath,
            resolvedPath: `${anchor.mountPath}/${result.relativePath}`,
          });
        }

        return {
          relativePath: result.relativePath,
          contents: result.contents,
          byteLength: result.byteLength,
          truncated: result.truncated,
          ...(result.exists ? {} : { exists: false }),
        } satisfies ProjectReadFileResult;
      }),

      writeFile: Effect.fn("MaboxWorkspaceFileSystem.writeFile")(function* (input) {
        const anchor = mabox.findAnchor(input.cwd);
        if (anchor === null) {
          return yield* inner.writeFile(input);
        }
        return yield* mabox.writeFile(anchor, input.relativePath, input.contents).pipe(
          Effect.catchTags({
            MaboxPathEscapeError: () =>
              Effect.fail(
                new WorkspaceFileSystem.WorkspaceFilePathEscapeError({
                  workspaceRoot: input.cwd,
                  relativePath: input.relativePath,
                  resolvedWorkspaceRoot: anchor.mountPath,
                  resolvedPath: input.relativePath,
                }),
              ),
            MaboxCommandError: (cause) =>
              Effect.fail(
                new WorkspaceFileSystem.WorkspaceFileSystemOperationError({
                  workspaceRoot: input.cwd,
                  relativePath: input.relativePath,
                  resolvedPath: input.relativePath,
                  operationPath: input.relativePath,
                  operation: "write-file",
                  cause,
                }),
              ),
          }),
        );
      }),
    });
  }),
);

export const layerWorkspaceEntries = Layer.effect(
  WorkspaceEntries.WorkspaceEntries,
  Effect.gen(function* () {
    const inner = yield* WorkspaceEntries.WorkspaceEntries;
    const mabox = yield* MaboxRuntime.MaboxRuntime;

    return WorkspaceEntries.WorkspaceEntries.of({
      browse: inner.browse,
      listIgnoredFiles: Effect.fn("MaboxWorkspaceEntries.listIgnoredFiles")(function* (input) {
        if (mabox.findAnchor(input.cwd) !== null) {
          return { files: [], truncated: false };
        }
        return yield* inner.listIgnoredFiles(input);
      }),
      refresh: Effect.fn("MaboxWorkspaceEntries.refresh")(function* (cwd, mode) {
        if (mabox.findAnchor(cwd) !== null) {
          return;
        }
        return yield* inner.refresh(cwd, mode);
      }),
      list: Effect.fn("MaboxWorkspaceEntries.list")(function* (input) {
        const anchor = mabox.findAnchor(input.cwd);
        if (anchor === null) {
          return yield* inner.list(input);
        }
        const entries = yield* mabox
          .listFiles(anchor, {
            subdir: input.directoryPath,
            limit: 4000,
          })
          .pipe(
            Effect.mapError(
              (cause) =>
                new WorkspaceEntries.WorkspaceEntriesReadDirectoryError({
                  cwd: input.cwd,
                  partialPath: input.directoryPath ?? ".",
                  parentPath: input.cwd,
                  cause,
                }),
            ),
          );
        const mapped: ProjectEntry[] = entries.map((entry) => ({
          path: entry.path,
          kind: entry.kind,
        }));
        return {
          entries: mapped,
          truncated: entries.length >= 4000,
        };
      }),
      search: Effect.fn("MaboxWorkspaceEntries.search")(function* (input) {
        const anchor = mabox.findAnchor(input.cwd);
        if (anchor === null) {
          return yield* inner.search(input);
        }
        const all = yield* mabox.listFiles(anchor, { limit: 4000 }).pipe(
          Effect.mapError(
            (cause) =>
              new WorkspaceEntries.WorkspaceEntriesReadDirectoryError({
                cwd: input.cwd,
                partialPath: input.query,
                parentPath: input.cwd,
                cause,
              }),
          ),
        );
        const query = input.query.trim().toLowerCase();
        const filtered = all.filter((entry) => {
          if (input.kind !== undefined && entry.kind !== input.kind) return false;
          if (!query) return true;
          return entry.path.toLowerCase().includes(query);
        });
        const sliced = filtered.slice(0, input.limit).map((entry): ProjectEntry => ({
          path: entry.path,
          kind: entry.kind,
        }));
        return {
          entries: sliced,
          truncated: filtered.length > input.limit,
        };
      }),
      searchContents: Effect.fn("MaboxWorkspaceEntries.searchContents")(function* (input) {
        const anchor = mabox.findAnchor(input.cwd);
        if (anchor === null) {
          return yield* inner.searchContents(input);
        }
        const rawMatches = yield* mabox
          .searchContents(anchor, {
            query: input.query,
            limit: input.limit,
            caseSensitive: input.caseSensitive,
          })
          .pipe(
            Effect.mapError(
              (cause) =>
                new WorkspaceEntries.WorkspaceEntriesReadDirectoryError({
                  cwd: input.cwd,
                  partialPath: input.query,
                  parentPath: input.cwd,
                  cause,
                }),
            ),
          );
        const matches: ProjectSearchContentsResult["matches"] = rawMatches.map((match) => {
          const start = Math.max(0, match.column - 1);
          return {
            path: match.path,
            lineNumber: Math.max(1, match.line),
            lineContent: match.preview,
            matchRanges: [{ start, end: start + input.query.length }],
          };
        });
        return {
          matches,
          truncated: matches.length >= input.limit,
        };
      }),
    });
  }),
);
