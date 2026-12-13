# Mabox Runner (macOS Menu Bar App)

Native SwiftUI menu bar app (`ai.openma.mabox-runner`) for self-hosted Apple Silicon CI runners (`gh-runner` + `mabox-ci`).

## Build & Install

```bash
bash packages/mabox-ci/macos/build.sh --install
open "/Applications/Mabox Runner.app"
```

Pass `--dmg` to also package a distributable `Mabox-Runner-*-arm64.dmg` (set `MAC_SIGN_IDENTITY="Developer ID Application: ..."` for Developer ID signing).

## First-Time macOS Setup

1. Open **Mabox Runner** from the menu bar → **Dev Tools** (opens **System Settings → Privacy & Security → Developer Tools**).
2. Add `/Applications/Mabox Runner.app` and enable it.
3. Click **Take Over Now** (or **Setup & Logs… → Register Runner**) so `Runner.Listener` and `mabox-ci` run as direct child processes of `Mabox Runner.app` and inherit Developer Tools authorization.
