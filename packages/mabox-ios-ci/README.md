# @t3tools/mabox-ios-ci

Self-hosted, zero-click iOS packaging & TestFlight CI engine built for **Mabox** (local & Mabox Cloud) with pluggable execution runners:

1. **`mabox-cloud`** — Hybrid Linux-primary + macOS-offload runner powered by `mabox exec --auto-apple` (PR #42/#45). Runs workspace setup / JS / Expo prebuild inside a cheap ephemeral Linux microVM (`pool=default`) and transparently offloads `pod` / `xcodebuild` / `xcrun` / `codesign` to `pool=macos-arm64`.
2. **`mabox-linux`** — Runs inside an ephemeral APFS/CoW **Mabox Linux MicroVM** (`mabox wt fork` → `xtool` Swift 6 Linux + BYO Darwin iOS SDK → `rcodesign` signing → App Store Connect REST API). Zero Xcode install, zero macOS Keychain popups.
3. **`local-macos`** — Runs directly on macOS (self-hosted Apple Silicon Mac mini, Mabox macOS VM, or GitHub Actions `macos-15`) using Apple native `xcodebuild -authenticationKeyPath -allowProvisioningUpdates`. Zero `.p12` export, zero Fastlane, zero Keychain popups.
4. **`github-macos`** — Dispatches `.github/workflows/mabox-ios-ci.yml` on GitHub Actions `macos-15` using the exact same job manifest and downloads the verified `.ipa` locally.

## Quick Commands

```bash
# Check environment readiness for a runner
node packages/mabox-ios-ci/src/cli.ts doctor --runner mabox-cloud
node packages/mabox-ios-ci/src/cli.ts doctor --runner mabox-linux
node packages/mabox-ios-ci/src/cli.ts doctor --runner local-macos

# Preflight App Store Connect API credentials (.p8 JWT) in ~1s
node packages/mabox-ios-ci/src/cli.ts preflight

# Build unsigned IPA or signed TestFlight IPA from ios-ci.json
node packages/mabox-ios-ci/src/cli.ts build --spec apps/ios-hub/ios-ci.json --runner mabox-cloud --distribution unsigned
node packages/mabox-ios-ci/src/cli.ts build --spec apps/ios-hub/ios-ci.json --runner local-macos --distribution unsigned
node packages/mabox-ios-ci/src/cli.ts build --spec apps/ios-hub/ios-ci.json --runner mabox-linux --distribution unsigned

# One-command remote build over GitHub Actions macos-15
node packages/mabox-ios-ci/src/cli.ts ship --spec apps/ios-hub/ios-ci.json --runner github-macos --distribution unsigned
```
