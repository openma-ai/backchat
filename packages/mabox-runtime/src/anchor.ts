// oxlint-disable effecttsgo/node-builtin-import -- sync anchor checks run in hot filesystem/VCS routing paths.
import * as NodeCrypto from "node:crypto";
import * as NodeFS from "node:fs";
import * as NodePath from "node:path";

import * as Schema from "effect/Schema";

export const MABOX_ANCHOR_FILENAME = ".mabox-workspace.json";
export const MABOX_WORKSPACES_DIRNAME = "mabox-workspaces";
export const DEFAULT_MABOX_GUEST_MOUNT_PATH = "/repo";

export const MaboxMountMapping = Schema.Struct({
  hostPath: Schema.String,
  guestPath: Schema.String,
  readOnly: Schema.Boolean,
});
export type MaboxMountMapping = typeof MaboxMountMapping.Type;

export const MaboxWorkspaceAnchor = Schema.Struct({
  version: Schema.Literal(1),
  anchorDir: Schema.String,
  repoRoot: Schema.String,
  worktreeName: Schema.String,
  branch: Schema.String,
  baseRef: Schema.String,
  mountPath: Schema.String,
  endpoint: Schema.optionalKey(Schema.String),
  template: Schema.optionalKey(Schema.String),
  mounts: Schema.optionalKey(Schema.Array(MaboxMountMapping)),
  createdAt: Schema.String,
});
export type MaboxWorkspaceAnchor = typeof MaboxWorkspaceAnchor.Type;

const decodeAnchorJson = Schema.decodeUnknownSync(Schema.fromJsonString(MaboxWorkspaceAnchor));

const ANCHOR_CACHE_MAX = 512;
const anchorCache = new Map<string, MaboxWorkspaceAnchor | null>();

function cacheSet(key: string, value: MaboxWorkspaceAnchor | null): void {
  if (anchorCache.size >= ANCHOR_CACHE_MAX) {
    const oldest = anchorCache.keys().next().value;
    if (oldest !== undefined) anchorCache.delete(oldest);
  }
  anchorCache.set(key, value);
}

export function invalidateMaboxAnchorCache(dir?: string): void {
  if (dir === undefined) {
    anchorCache.clear();
    return;
  }
  const resolved = NodePath.resolve(dir);
  for (const key of anchorCache.keys()) {
    if (key === resolved || key.startsWith(`${resolved}${NodePath.sep}`)) {
      anchorCache.delete(key);
    }
  }
}

export function readMaboxAnchorFileSync(anchorDir: string): MaboxWorkspaceAnchor | null {
  const resolvedDir = NodePath.resolve(anchorDir);
  const anchorFile = NodePath.join(resolvedDir, MABOX_ANCHOR_FILENAME);
  try {
    if (!NodeFS.existsSync(anchorFile)) return null;
    const raw = NodeFS.readFileSync(anchorFile, "utf8");
    const decoded = decodeAnchorJson(raw);
    return {
      ...decoded,
      anchorDir: resolvedDir,
      mountPath: decoded.mountPath || DEFAULT_MABOX_GUEST_MOUNT_PATH,
    };
  } catch {
    return null;
  }
}

/**
 * Resolves the Mabox anchor for `cwd` or any parent directory.
 * Non-Mabox paths hit the in-memory cache after a single stat pass.
 */
export function findMaboxAnchorSync(cwd: string): MaboxWorkspaceAnchor | null {
  if (!cwd || !NodePath.isAbsolute(cwd)) return null;
  const resolved = NodePath.resolve(cwd);
  if (anchorCache.has(resolved)) {
    const cached = anchorCache.get(resolved) ?? null;
    if (cached === null) return null;
    if (NodeFS.existsSync(NodePath.join(cached.anchorDir, MABOX_ANCHOR_FILENAME))) {
      return cached;
    }
    anchorCache.delete(resolved);
  }

  let current = resolved;
  for (let depth = 0; depth < 32; depth += 1) {
    const found = readMaboxAnchorFileSync(current);
    if (found !== null) {
      cacheSet(resolved, found);
      return found;
    }
    const parent = NodePath.dirname(current);
    if (parent === current) break;
    current = parent;
  }

  cacheSet(resolved, null);
  return null;
}

export function isMaboxWorkspaceSync(cwd: string | null | undefined): boolean {
  return cwd != null && findMaboxAnchorSync(cwd) !== null;
}

export function writeMaboxAnchorSync(anchor: MaboxWorkspaceAnchor): MaboxWorkspaceAnchor {
  const resolvedDir = NodePath.resolve(anchor.anchorDir);
  NodeFS.mkdirSync(resolvedDir, { recursive: true });
  const normalized: MaboxWorkspaceAnchor = {
    ...anchor,
    anchorDir: resolvedDir,
    mountPath: anchor.mountPath || DEFAULT_MABOX_GUEST_MOUNT_PATH,
  };
  const anchorFile = NodePath.join(resolvedDir, MABOX_ANCHOR_FILENAME);
  const tmpFile = `${anchorFile}.tmp-${process.pid}-${NodeCrypto.randomBytes(4).toString("hex")}`;
  NodeFS.writeFileSync(tmpFile, `${JSON.stringify(normalized, null, 2)}\n`, "utf8");
  NodeFS.renameSync(tmpFile, anchorFile);
  invalidateMaboxAnchorCache(resolvedDir);
  cacheSet(resolvedDir, normalized);
  return normalized;
}

/**
 * Produces a Mabox-compatible worktree name matching `[a-z0-9][a-z0-9_-]*` (<= 63 chars).
 */
export function sanitizeMaboxWorktreeName(raw: string, fallbackSuffix?: string): string {
  const cleaned = raw
    .trim()
    .toLowerCase()
    .replaceAll(/[^a-z0-9_-]+/g, "-")
    .replaceAll(/-+/g, "-")
    .replace(/^[-_]+|[-_]+$/g, "");
  const suffix =
    fallbackSuffix
      ?.trim()
      .toLowerCase()
      .replaceAll(/[^a-z0-9]+/g, "") ?? "";
  let base = cleaned.length > 0 ? cleaned : "wt";
  if (!/^[a-z0-9]/.test(base)) {
    base = `wt-${base}`;
  }
  const combined =
    suffix.length > 0 ? `${base.slice(0, Math.max(1, 52 - suffix.length))}-${suffix}` : base;
  return combined.slice(0, 63).replace(/[-_]+$/, "") || "wt";
}

export function resolveMaboxAnchorDir(input: {
  readonly baseDir: string;
  readonly repoRoot: string;
  readonly worktreeName: string;
}): string {
  const repoSlug = sanitizeMaboxWorktreeName(NodePath.basename(input.repoRoot) || "repo").slice(
    0,
    32,
  );
  const repoHash = NodeCrypto.createHash("sha256")
    .update(NodePath.resolve(input.repoRoot))
    .digest("hex")
    .slice(0, 8);
  return NodePath.join(
    NodePath.resolve(input.baseDir),
    MABOX_WORKSPACES_DIRNAME,
    `${repoSlug}-${repoHash}`,
    sanitizeMaboxWorktreeName(input.worktreeName),
  );
}

export function isGitMetadataRelativePath(relativePath: string): boolean {
  const normalized = relativePath.replaceAll("\\", "/");
  return normalized.split("/").some((segment) => segment === ".git" || segment === ".GIT");
}

/**
 * Maps a workspace-relative path or host anchor path into the guest mount path (`/repo/...`).
 * Returns null if the path escapes the workspace root.
 */
export function resolveGuestPath(
  anchor: MaboxWorkspaceAnchor,
  requestedPath: string,
): { readonly relativePath: string; readonly guestPath: string } | null {
  const mountRoot = NodePath.posix.resolve(anchor.mountPath || DEFAULT_MABOX_GUEST_MOUNT_PATH);
  const trimmed = requestedPath.trim();
  if (trimmed === "" || trimmed === ".") {
    return { relativePath: ".", guestPath: mountRoot };
  }

  let candidateRelative: string;
  if (NodePath.isAbsolute(trimmed)) {
    const resolvedHost = NodePath.resolve(trimmed);
    const relFromAnchor = NodePath.relative(anchor.anchorDir, resolvedHost);
    if (
      relFromAnchor !== ".." &&
      !relFromAnchor.startsWith(`..${NodePath.sep}`) &&
      !NodePath.isAbsolute(relFromAnchor)
    ) {
      candidateRelative = relFromAnchor.replaceAll(NodePath.sep, "/");
    } else if (trimmed === mountRoot || trimmed.startsWith(`${mountRoot}/`)) {
      candidateRelative = NodePath.posix.relative(mountRoot, trimmed);
    } else {
      return null;
    }
  } else {
    candidateRelative = trimmed.replaceAll("\\", "/");
  }

  const normalizedGuest = NodePath.posix.resolve(mountRoot, candidateRelative);
  const rel = NodePath.posix.relative(mountRoot, normalizedGuest);
  if (rel === ".." || rel.startsWith("../") || NodePath.posix.isAbsolute(rel)) {
    return null;
  }
  return {
    relativePath: rel === "" ? "." : rel,
    guestPath: normalizedGuest,
  };
}

export function resolveGuestCwd(anchor: MaboxWorkspaceAnchor, hostCwd: string): string {
  const resolved = resolveGuestPath(anchor, hostCwd);
  return resolved?.guestPath ?? (anchor.mountPath || DEFAULT_MABOX_GUEST_MOUNT_PATH);
}

/**
 * Rewrites host anchor path references inside git CLI arguments to guest `/repo` paths.
 */
export function translateGitArgsForGuest(
  anchor: MaboxWorkspaceAnchor,
  args: ReadonlyArray<string>,
): ReadonlyArray<string> {
  const mountRoot = anchor.mountPath || DEFAULT_MABOX_GUEST_MOUNT_PATH;
  const anchorPrefix = `${anchor.anchorDir}${NodePath.sep}`;
  return args.map((arg) => {
    if (arg === anchor.anchorDir) return mountRoot;
    if (arg.startsWith(anchorPrefix)) {
      const suffix = arg.slice(anchorPrefix.length).replaceAll(NodePath.sep, "/");
      return NodePath.posix.join(mountRoot, suffix);
    }
    if (arg.includes(`=${anchor.anchorDir}`)) {
      return arg.replaceAll(anchor.anchorDir, mountRoot);
    }
    return arg;
  });
}

/**
 * Rewrites guest `/repo` absolute paths returned by git commands (e.g. `--show-toplevel`,
 * `--git-dir`, `--git-common-dir`, `--path-format=absolute`) back to the host anchor path
 * so T3 Code's VCS services and repository identity caches remain consistent.
 */
export function translateGitOutputForHost(anchor: MaboxWorkspaceAnchor, text: string): string {
  const mountRoot = anchor.mountPath || DEFAULT_MABOX_GUEST_MOUNT_PATH;
  if (!text.includes(mountRoot)) return text;
  const escapedMount = mountRoot.replaceAll(/[.*+?^${}()|[\]\\]/g, "\\$&");
  return text.replaceAll(new RegExp(`${escapedMount}(?=/|\\r|\\n|\\0|$)`, "g"), anchor.anchorDir);
}

export function formatMaboxAgentInstructions(anchor: MaboxWorkspaceAnchor): string {
  const mountPath = anchor.mountPath || DEFAULT_MABOX_GUEST_MOUNT_PATH;
  return [
    "## Mabox MicroVM Sandbox",
    "",
    `This thread runs in an isolated Mabox Linux microVM worktree (\`${anchor.worktreeName}\`, base \`${anchor.baseRef}\`, branch \`${anchor.branch}\`).`,
    `The repository lives inside the microVM at \`${mountPath}\`. The host cwd (\`${anchor.anchorDir}\`) is only an empty metadata anchor; do not edit host repository files directly.`,
    "",
    "Use the T3 Mabox MCP tools for all repository work in this thread:",
    "- `mabox_exec`: run builds, tests, git commands, and shell commands inside the microVM (`cwd` defaults to `/repo`).",
    "- `mabox_read_file` / `mabox_write_file` / `mabox_list_files`: inspect and edit files inside the microVM.",
    "- `mabox_diff`: view the unified diff of your changes against the base.",
    "- `mabox_step` / `mabox_rollback`: create instant savepoints or roll back inside the microVM.",
    "- `mabox_preview`: forward a dev-server port from the microVM to host `127.0.0.1` for live preview.",
    "- `mabox_publish`: validate and export your microVM changes to a host Git branch when ready.",
  ].join("\n");
}

export function formatMaboxNativeVmInstructions(anchor: MaboxWorkspaceAnchor): string {
  const mountPath = anchor.mountPath || DEFAULT_MABOX_GUEST_MOUNT_PATH;
  return [
    "## Mabox MicroVM Sandbox (Native In-VM Execution)",
    "",
    `You are running directly inside an isolated Mabox Linux microVM worktree (\`${anchor.worktreeName}\`, base \`${anchor.baseRef}\`, branch \`${anchor.branch}\`).`,
    `Use your native shell and file tools directly against the repository at \`${mountPath}\`.`,
    "Optional T3 Mabox tools are available when needed: `mabox_step` / `mabox_rollback` for instant VM savepoints, `mabox_preview` to forward a VM dev-server port to host localhost, and `mabox_publish` to export commits back to a host Git branch.",
  ].join("\n");
}
