# Backchat Fork Guidelines

Backchat tracks `pingdotgg/t3code` (`upstream/main`). Follow these rules so future upstream merges stay small and mechanical.

## Keep fork diffs isolated

1. **Do not edit upstream `AGENTS.md`.** Put Backchat-specific agent instructions here in `BACKCHAT.md` (included from `CLAUDE.md`).
2. **Isolate new features in Backchat-owned paths.** Put new modules, UI components, and tests in dedicated directories (`apps/web/src/components/coordinator/`, `apps/server/src/tunnel/`, `infra/backchat-tunnel/`, `packages/mabox-*`) rather than expanding upstream files.
3. **Use thin hooks inside upstream files.** When a Backchat feature must integrate into a high-churn upstream file (`Sidebar.tsx`, `ChatView.tsx`, `ws.ts`, `server.ts`, `RightPanelTabs.tsx`), keep the edit to a minimal import + call site and keep state, helpers, and rendering inside Backchat-owned modules.
4. **Keep upstream formatting and conventions.** Never reformat untouched regions of upstream files.
5. **Enable `git rerere`.** Run `git config rerere.enabled true` so recurring fork-specific hunks resolve automatically.

## Upstream sync workflow

Metadata for the last merged upstream commit lives in `.backchat/upstream.json`.

- **Audit fork divergence & hotspots**
  ```bash
  node scripts/upstream-divergence.ts
  ```
- **Preview incoming upstream commits & likely conflict files**
  ```bash
  node scripts/upstream-sync.ts
  ```
- **Start an upstream merge (auto-merges i18n catalog conflicts)**
  ```bash
  node scripts/upstream-sync.ts --merge
  ```
- **Auto-resolve conflicted i18n catalogs during any manual merge**
  ```bash
  node scripts/upstream-merge-i18n.ts --stage
  ```

After resolving any remaining code conflicts:

```bash
vp i
vp run i18n:check
pnpm exec effect-tsgo tsrs --noEmit
```

## Desktop release versioning

Desktop packaging (`scripts/build-desktop-artifact.ts`) reads `apps/server/package.json`, not just `apps/desktop/package.json`. Never edit a single `package.json` to bump a release.

- **Bump all 4 release manifests together**
  ```bash
  node scripts/update-release-package-versions.ts <x.y.z>
  ```
- **Verify manifest sync and live R2 version before pushing**
  ```bash
  node scripts/check-release-version.mjs --check-live
  ```
- `.github/workflows/build-dmg.yml` runs this check at preflight and again before uploading to R2, failing fast if manifests drift or if the version is `<=` the live `latest-mac.yml` feed.
