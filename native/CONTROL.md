# Native control API and CLI

The bundled Rust `backchat` executable is the existing Backchat CLI contract. Launch `Backchat.app` first, then run its `Contents/MacOS/bin/backchat` executable. During development:

```sh
cargo run --manifest-path native/Cargo.toml -p backchat-core --bin backchat -- --help
```

An isolated app/CLI test root requires both `BACKCHAT_TEST_HOOKS=1` and `BACKCHAT_HOME=/absolute/path`. `BACKCHAT_HOME` alone is ignored, matching the original client; normal execution uses `~/.oma`. `BACKCHAT_CONTROL_SOCK` overrides the socket in both processes. Otherwise the socket is `<root>/control.sock`; paths longer than 100 bytes use `/tmp/backchat-<first-16-SHA256-hex>.sock`, calculated from the full original socket path. Socket permissions are `0600`; native peer credentials and socket ownership are checked on every request. No TCP listener is exposed by this control service.

The Unix HTTP protocol remains `GET /health` and `POST /v1/call` with `{ "method": "session.list", "params": {}, "client": "optional-client-scope" }`. Ordinary responses preserve `{ok,result}` or `{ok:false,error}`. Streaming methods use newline-delimited JSON. The native implementation dispatches the original 24 methods using the same process-owned ACP runtime as the window, not a second agent manager.

The CLI supports project, workspace, session and external work operations, prompt wait/stream, ask/permission responses, context and transcript cursors. Run `backchat --help` for the complete original command names and flags. Exit codes remain 2 app unavailable, 3 not found, 4 timeout, 5 invalid arguments, and 1 other failure. Client ownership scopes and dirty-worktree deletion checks remain enforced.

Verified evidence:

- 475 inputs captured from the original parser/transcript implementation (`scripts/control-oracle.mts` and `crates/backchat-core/tests/fixtures/control-oracle.json`).
- `control_contract`: real owner-only Unix socket; real ACP child; permission streaming, timeout, client scope; real Git workspace lifecycle; native CLI and unchanged original Node CLI against the same server.
- The unchanged original Node CLI also sent a background-process prompt to a running GPUI window; native Resources displayed and stopped that exact child process.

This proves the tested protocol and native integration. It does not certify every paid agent, external account, or all original Electron test hooks. Tests use temporary storage, repositories, agents, and loopback servers and do not require or modify the user's `~/.oma`.
