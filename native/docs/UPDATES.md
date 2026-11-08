# Native update and remote queue follow-up

This follow-up is newer than the delivered `d4c50f0` checkpoint. The delivered `.app` and ZIP have not been changed.

## Updates

`backchat-core/src/app_update.rs` retains the source identity/channel/install eligibility rules. A valid signed packaged application directly in `/Applications` downloads newer channel ZIPs automatically, verifies their SHA-512 and declared size, and transitions through `checking`, `downloading`, `ready`, and `installing`. Unsigned/development/mislocated apps retain the original blocked-install behavior. About displays the source ready-state restart button. Automatic confirmation appears once per version; Later keeps the download ready and the About button allows confirmation again.

`app_update_installer.rs` checks ZIP paths and symlinks, extracts into a private cache, and rejects mismatched versions, bundle identifiers, non-native manifests, and mismatched Developer ID signing identities. The native identifier is `ai.openma.backchat.native`; an Electron release is not an acceptable replacement. A private helper waits until the confirmed application process has exited through normal runtime/control-service cleanup, stages the validated replacement, replaces the bundle, and relaunches. Rename or launch failure restores the prior bundle. No persistent restart service is registered.

`package-macos.py` now includes `Contents/MacOS/bin/backchat-update-helper`; `--update-helper` defaults to that binary beside the desktop build input. The standard packager continues producing ad-hoc development applications, for which production auto-install remains disabled. A real positive Developer ID update still requires matching signed native releases and an appropriate release feed. No signing credentials, production login credentials, or user applications were accessed for these tests.

Tests:

```sh
cargo test -p backchat-core --features test-fixtures --test app_update_contract --test app_update_install_contract
cargo test -p backchat-core --lib signature_tests
```

- Original 518 shared updater oracle cases and real unsigned feed checks pass.
- Five isolated install contracts cover architecture selection, real HTTP file transfer and ready/prompt state, actual helper waiting for parent exit then replacing/relaunching, rollback on failed relaunch, checksum rejection, wrong application identity, archive traversal, Unicode resources, and internal symlinks.
- A genuinely ad-hoc-signed temporary app passes `codesign --verify --deep --strict` but is rejected by the production Developer ID policy.
- Actual native UI: download → automatic confirmation → Escape/Later retains ready state → About restart button reopens confirmation. Native Return then triggers normal quit, helper replacement, and a new native Mach-O fixture launch. Receipt: workspace `validation/update-native-handoff-receipt.json`; screenshots `update-native-confirm.png`, `update-native-about-ready.png`. Fixture approval does not validate production signing.

The fixture location override is compiled only with `backchat-core/test-fixtures`. It requires an explicit isolated root and refuses targets or cache paths outside that root. It is absent from ordinary production builds.

## Remote queues and transcripts

Cursor queue rows now use the source edit/save, adjacent move, and remove interactions. Edits trim text, ignore empty saves, preserve operation metadata, and synchronize from the authoritative snapshot. Clear-all remains a service command: the original `ComposerProgress` has no Clear-all button, so no new button was introduced. Accepted/uncertain operations are protected from pending-queue changes.

Remote turns now use the shared native ChatTurn renderer, including original timestamps, turn state, errors, stop reason, process disclosure, tools, Markdown, and text selection. Pending Cursor prompts are excluded from the transcript and appear only in the queue. Remote retry/edit sends through the actual remote task service; local ACP fork is not advertised for remote sessions.

```sh
cargo test -p backchat-core --test remote_queue_contract
cargo test -p backchat-desktop remote_transcript_tests
```

The queue test executes 14 original TypeScript service/projection actions as an oracle. The transcript regression consumes all 106 captured original cloud/direct projection cases. Real GPUI pointer/keyboard tests edited Unicode text, reordered and removed pending operations, and opened the shared remote tool disclosure. Receipts: workspace `validation/remote-queue-ui-receipt.json` and `validation/remote-transcript-ui-receipt.json`.

Production account access remains unverified. The supported user workflows are Settings → OpenMA → browser sign-in for a hosted account, or Add tenant with the provider/server/API key. Browser sign-in uses a nonce-bound localhost callback and the source public authorization handoff. Existing local fixture accounts prove protocol behavior only; they do not establish a production login. A production-account scenario requires the owner to complete the corresponding sign-in or provide the connection through the application's own masked form.
