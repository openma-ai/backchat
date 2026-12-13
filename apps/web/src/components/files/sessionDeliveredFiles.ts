import type { OrchestrationV2ProjectedTurnItem, ProjectEntry } from "@t3tools/contracts";
import type { ThreadCheckpointSummary } from "@t3tools/client-runtime/state/thread-checkpoints";
import { parseFileUrlHref, splitFilePathPosition } from "@t3tools/shared/fileLinks";
import { isAbsolutePath, workspaceRelativeFilePath } from "@t3tools/shared/path";
import * as Schema from "effect/Schema";

import { getLocalStorageItem, setLocalStorageItem } from "~/hooks/useLocalStorage";

export interface SessionDeliveredFile {
  readonly path: string;
  readonly kind?: string;
  readonly additions?: number;
  readonly deletions?: number;
  readonly source: "checkpoint" | "file_change" | "assistant_link";
}

const LEGACY_FILE_EXPLORER_STORAGE_KEY = "t3code.fileExplorerOpen";
const PROJECT_EXPLORER_STORAGE_PREFIX = "t3code.fileExplorerOpen:";
const PROJECT_DIRECTORY_TREE_STORAGE_PREFIX = "t3code.projectDirectoryTree:";

const MARKDOWN_LINK_RE = /\[[^\]]*\]\(([^)\s]+)\)/g;

function normalizeWorkspacePath(rawPath: string, cwd: string): string | null {
  const trimmed = rawPath.trim();
  if (!trimmed) return null;
  const { path } = splitFilePathPosition(trimmed);
  if (!path || path === "." || path === "./") return null;

  if (isAbsolutePath(path)) {
    const relative = workspaceRelativeFilePath(path, cwd);
    if (!relative || relative === "." || relative.startsWith("..") || isAbsolutePath(relative)) {
      return null;
    }
    return relative.replaceAll("\\", "/");
  }

  const normalized = path.replaceAll("\\", "/").replace(/^(?:\.\/)+/, "");
  if (!normalized || normalized === "." || normalized.startsWith("../") || normalized === "..") {
    return null;
  }
  return normalized;
}

function extractWorkspaceLinksFromMarkdown(text: string, cwd: string): Array<string> {
  const results: Array<string> = [];
  for (const match of text.matchAll(MARKDOWN_LINK_RE)) {
    const rawHref = match[1]?.trim();
    if (!rawHref) continue;
    const fileUrl = parseFileUrlHref(rawHref);
    if (fileUrl) {
      let decoded = fileUrl.path;
      try {
        decoded = decodeURIComponent(fileUrl.path);
      } catch {
        // Keep original path if percent decoding fails.
      }
      const normalized = normalizeWorkspacePath(decoded, cwd);
      if (normalized) results.push(normalized);
      continue;
    }
    if (
      rawHref.startsWith("http://") ||
      rawHref.startsWith("https://") ||
      rawHref.startsWith("mailto:") ||
      rawHref.startsWith("#") ||
      rawHref.includes("://")
    ) {
      continue;
    }
    const withoutFragment = rawHref.split("#")[0]?.split("?")[0] ?? "";
    // Only treat links that look like actual file paths (with an extension or slash).
    if (!withoutFragment || (!withoutFragment.includes(".") && !withoutFragment.includes("/"))) {
      continue;
    }
    const normalized = normalizeWorkspacePath(withoutFragment, cwd);
    if (normalized) results.push(normalized);
  }
  return results;
}

/**
 * Collects files delivered, edited, or linked during the active conversation,
 * ordered most-recent-first and deduplicated by workspace-relative path.
 */
export function collectSessionDeliveredFiles(input: {
  readonly cwd: string;
  readonly checkpoints: ReadonlyArray<ThreadCheckpointSummary>;
  readonly turnItems: ReadonlyArray<OrchestrationV2ProjectedTurnItem>;
}): ReadonlyArray<SessionDeliveredFile> {
  const byPath = new Map<string, SessionDeliveredFile>();
  const deletedPaths = new Set<string>();

  const record = (entry: SessionDeliveredFile) => {
    if (entry.kind === "deleted" || entry.kind === "delete") {
      if (!byPath.has(entry.path)) {
        deletedPaths.add(entry.path);
      }
      return;
    }
    if (deletedPaths.has(entry.path)) return;
    const existing = byPath.get(entry.path);
    if (!existing) {
      byPath.set(entry.path, entry);
      return;
    }
    // Enrich an existing entry with diff stats if a checkpoint has them.
    if (
      existing.additions === undefined &&
      entry.additions !== undefined &&
      entry.deletions !== undefined
    ) {
      byPath.set(entry.path, {
        ...existing,
        ...(entry.kind ? { kind: entry.kind } : {}),
        additions: entry.additions,
        deletions: entry.deletions,
      });
    }
  };

  // 1. Scan turn items newest-first (captures live edits, checkpoints, and assistant file links).
  for (let index = input.turnItems.length - 1; index >= 0; index -= 1) {
    const item = input.turnItems[index]?.item;
    if (!item) continue;

    if (item.type === "file_change") {
      if (item.changes && item.changes.length > 0) {
        for (let c = item.changes.length - 1; c >= 0; c -= 1) {
          const change = item.changes[c];
          if (!change) continue;
          const normalized = normalizeWorkspacePath(change.path, input.cwd);
          if (!normalized) continue;
          record({
            path: normalized,
            ...(change.operation ? { kind: change.operation } : {}),
            source: "file_change",
          });
        }
      } else if (item.fileName) {
        const normalized = normalizeWorkspacePath(item.fileName, input.cwd);
        if (normalized) {
          record({ path: normalized, source: "file_change" });
        }
      }
    } else if (item.type === "checkpoint") {
      for (let f = item.files.length - 1; f >= 0; f -= 1) {
        const file = item.files[f];
        if (!file) continue;
        const normalized = normalizeWorkspacePath(file.path, input.cwd);
        if (!normalized) continue;
        record({
          path: normalized,
          kind: file.kind,
          additions: file.additions,
          deletions: file.deletions,
          source: "checkpoint",
        });
      }
    } else if (item.type === "assistant_message" && typeof item.text === "string" && item.text) {
      const links = extractWorkspaceLinksFromMarkdown(item.text, input.cwd);
      for (let l = links.length - 1; l >= 0; l -= 1) {
        const linkPath = links[l];
        if (!linkPath) continue;
        record({ path: linkPath, source: "assistant_link" });
      }
    }
  }

  // 2. Merge checkpoint summaries newest-first so diff stats and older turns are included.
  for (let index = input.checkpoints.length - 1; index >= 0; index -= 1) {
    const checkpoint = input.checkpoints[index];
    if (!checkpoint) continue;
    for (let f = checkpoint.files.length - 1; f >= 0; f -= 1) {
      const file = checkpoint.files[f];
      if (!file) continue;
      const normalized = normalizeWorkspacePath(file.path, input.cwd);
      if (!normalized) continue;
      record({
        path: normalized,
        kind: file.kind,
        additions: file.additions,
        deletions: file.deletions,
        source: "checkpoint",
      });
    }
  }

  return [...byPath.values()];
}

const README_DOC_RE = /^readme(?:\.(?:md|mdx|markdown|txt))?$/i;
const AGENT_DOC_RE = /^(?:agents|claude|gemini|copilot)\.md$/i;
const CORE_PROJECT_DOC_RE =
  /^(?:architecture|design|contributing|changelog|roadmap|security|todo)(?:\.(?:md|mdx|markdown|txt))?$|^license(?:\.(?:md|txt))?$/i;
const ROOT_MARKDOWN_RE = /\.(?:md|mdx|markdown)$/i;

function projectDocPriority(fileName: string): number | null {
  if (README_DOC_RE.test(fileName)) return 0;
  if (AGENT_DOC_RE.test(fileName)) return 1;
  if (CORE_PROJECT_DOC_RE.test(fileName)) return 2;
  if (ROOT_MARKDOWN_RE.test(fileName)) return 3;
  return null;
}

/**
 * Selects root-level README and project documentation files when the full
 * directory tree is hidden.
 */
export function selectProjectDocEntries(
  entries: ReadonlyArray<ProjectEntry>,
): ReadonlyArray<ProjectEntry> {
  return entries
    .filter((entry) => entry.kind === "file" && !entry.path.includes("/"))
    .map((entry) => ({ entry, priority: projectDocPriority(entry.path) }))
    .filter((item): item is { entry: ProjectEntry; priority: number } => item.priority !== null)
    .toSorted(
      (left, right) =>
        left.priority - right.priority || left.entry.path.localeCompare(right.entry.path),
    )
    .map((item) => item.entry);
}

export function readProjectDirectoryTreeEnabled(scopeKey: string): boolean {
  try {
    return (
      getLocalStorageItem(`${PROJECT_DIRECTORY_TREE_STORAGE_PREFIX}${scopeKey}`, Schema.Boolean) ??
      false
    );
  } catch {
    return false;
  }
}

export function writeProjectDirectoryTreeEnabled(scopeKey: string, enabled: boolean): void {
  try {
    setLocalStorageItem(
      `${PROJECT_DIRECTORY_TREE_STORAGE_PREFIX}${scopeKey}`,
      enabled,
      Schema.Boolean,
    );
  } catch (error) {
    console.error(error);
  }
}

export function readProjectExplorerOpen(scopeKey: string): boolean {
  try {
    const perProject = getLocalStorageItem(
      `${PROJECT_EXPLORER_STORAGE_PREFIX}${scopeKey}`,
      Schema.Boolean,
    );
    if (perProject !== null) return perProject;
    // Preserve explicit legacy preference if already set (e.g. existing users or tests),
    // otherwise default closed so files open cleanly without a directory tree sidebar.
    return getLocalStorageItem(LEGACY_FILE_EXPLORER_STORAGE_KEY, Schema.Boolean) ?? false;
  } catch {
    return false;
  }
}

export function writeProjectExplorerOpen(scopeKey: string, open: boolean): void {
  try {
    setLocalStorageItem(`${PROJECT_EXPLORER_STORAGE_PREFIX}${scopeKey}`, open, Schema.Boolean);
  } catch (error) {
    console.error(error);
  }
}
