# Conversation history parity

Main, pair, and side conversations use the original 1600-event history window. SQLite reads run outside the GPUI thread. Near-top scrolling requests earlier rows, and three fresh native layout frames preserve the currently visible paragraph while those rows are prepended. The initial bottom/restored-position settle follows the original 300–1500 ms policy; actual user scrolling releases it immediately.

Pair members and the selected side tab own separate scroll handles, follow state, prepend anchors, and deliberate-scroll memory. Switching tabs or routes preserves each pane's distance from the bottom. Side views do not display the main-chat timeline. Their scroll-to-bottom control uses the source 32 px circle, 16 px bottom inset, and arrow icon. Forked side conversations can page their inherited parent history as well as their own events. Metadata needed for message-level forks is loaded separately in the background, preserving live events received during the query.

Canonical event replay retains original ACP raw message IDs and completion boundaries for fork selection. Runtime recovery queries capture the displayed turn IDs before asking the shared runtime for current status. A newer prompt is never cancelled by an older query response. Recovery runs after initial and older history materialization; query failure leaves state unknown.

## Verification

```sh
cargo test -p backchat-desktop --bin backchat-desktop
```

The 2026-11-06 focused follow-up passed all 48 desktop tests, including correlated recovery, live/durable fork merge counts, and every one of the 16 original TypeScript fork-point oracle cases replayed through canonical storage events.

Actual GPUI pointer/wheel tests used an isolated fixture app and database. They verified:

- Pair panes initially load 1600 rows each; scrolling one to the top loads its full 2424 rows while the sibling remains at 1600 and at the bottom.
- A deliberately delayed SQLite read preserves the exact visible Unicode paragraph at the same screen coordinate after prepend.
- Pair route revisits and side-tab revisits preserve deliberate scroll positions.
- Side history loads independently of the main conversation.
- Inherited side history loads older parent rows while preserving both its paragraph and the main chat's bottom position.

Workspace evidence: `validation/auxiliary-history/receipt.json`; reproducible fixture drivers `validation/setup-auxiliary-history.py`, `validation/check-auxiliary-history.py`, `validation/check-side-history.py`, and `validation/check-inherited-history.py`. These are fixture results, not production-provider authentication evidence. This follow-up does not replace or modify the delivered application checkpoint.
