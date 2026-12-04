<p align="center">
  <img src="./assets/prod/logo.svg" width="80" height="80" alt="Backchat logo" />
</p>

<h1 align="center">Backchat</h1>

<p align="center">Local-first desktop workspace for coding agents with isolated Mabox microVM sandboxes.</p>

> **Notice:** Backchat is an independent, unofficial open-source project maintained by [OpenMA](https://github.com/openma-ai), derived from the MIT-licensed T3 Code source code. Backchat is not affiliated with, endorsed by, or maintained by T3 Tools, Inc.

## What makes Backchat v2 different

- **Single host control plane + per-thread Linux microVMs.** One lightweight host server orchestrates every project, while each isolated thread runs in its own copy-on-write [Mabox](https://github.com/openma-ai/mabox) microVM (Apple Virtualization on macOS, Firecracker on Linux).
- **Agents run natively inside the microVM.** Supported agents (Antigravity, Pi, Factory Droid) execute directly inside the thread's Linux microVM over a clean vsock 3-pipe stdio bridge (`mabox wt pipe`), with bidirectional JSON-RPC path translation and zero Node server duplication per sandbox.
- **Every new-thread entry point supports Mabox isolation.** Single-model composer, multi-model fanout, project default mode, `t3_thread_launch`, and subagent `delegate_task` (`isolation: "mabox"`).
- **Instant savepoints, diff, preview, and publish.** Snapshot (`mabox_step`), roll back (`mabox_rollback`), forward guest dev-server ports (`mabox_preview`), and publish verified commits back to a host Git branch (`mabox_publish`).
- **Fast local & P2P remote access.** Connect over LAN, Tailscale WireGuard, or a self-hosted relay (`infra/relay`).

## Build desktop app (macOS arm64)

```bash
T3CODE_MABOX_BIN_PATH=/path/to/mabox \
  node scripts/build-desktop-artifact.ts --platform mac --target dmg --arch arm64 --output-dir release
```

## License and Attribution

This project is licensed under the [MIT License](./LICENSE).

Backchat is an unofficial derivative project based on the MIT-licensed source code of T3 Code (`Copyright (c) 2026 T3 Tools Inc.`). All T3 names, wordmarks, logos, and brand assets have been removed and replaced with Backchat branding by OpenMA.
