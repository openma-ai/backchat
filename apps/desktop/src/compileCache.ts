// oxlint-disable effecttsgo/node-builtin-import -- enables Node's module compile cache at process start, before any Effect runtime exists
import * as NodeModule from "node:module";
import * as NodeOS from "node:os";
import * as NodePath from "node:path";
import * as NodeURL from "node:url";
import { enableRuntimeCompileCache } from "../../../scripts/lib/compile-cache.ts";
import { enablePreparedServerCache } from "../../../scripts/lib/server-compile-cache.ts";

// Linux /tmp is shared; macOS and Windows temp dirs are per user.
// AppImage mounts change paths each launch, so Node's path-keyed cache would miss and accumulate copies.
try {
  if (!process.env.APPIMAGE || process.env.ELECTRON_RUN_AS_NODE === "1") {
    const cacheRoot =
      // oxlint-disable-next-line t3code/no-global-process-runtime -- Loads before any Effect runtime.
      process.platform === "linux"
        ? process.env.XDG_CACHE_HOME || NodePath.join(NodeOS.homedir(), ".cache")
        : NodeOS.tmpdir();
    const directory = NodePath.join(cacheRoot, "t3code", "compile-cache");
    const prepared =
      process.env.ELECTRON_RUN_AS_NODE === "1" &&
      enablePreparedServerCache(process.argv[1] ?? "", directory);
    if (!prepared && !process.env.APPIMAGE) {
      enableRuntimeCompileCache(directory);
    }
  }
} catch {}

// When the desktop backend runs from an Ed25519-verified OTA directory outside app.asar,
// resolve bare package specifiers (including native .node addons like node-pty / better-sqlite3)
// against the Apple-notarized built-in app.asar without copying node_modules.
try {
  const builtInAppRoot = process.env.BACKCHAT_BUILTIN_APP_ROOT?.trim();
  if (
    builtInAppRoot &&
    process.env.ELECTRON_RUN_AS_NODE === "1" &&
    typeof NodeModule.registerHooks === "function"
  ) {
    const anchorUrl = NodeURL.pathToFileURL(NodePath.join(builtInAppRoot, "package.json")).href;
    NodeModule.registerHooks({
      resolve(specifier, context, nextResolve) {
        try {
          return nextResolve(specifier, context);
        } catch (error) {
          if (
            !specifier.startsWith(".") &&
            !specifier.startsWith("/") &&
            !specifier.startsWith("file:") &&
            !specifier.startsWith("node:")
          ) {
            return nextResolve(specifier, { ...context, parentURL: anchorUrl });
          }
          throw error;
        }
      },
    });
  }
} catch {}
