# Original UI acceptance cases

Static declaration inventory of the unchanged Electron implementation. Updated 2026-11-06 after native-window validation. **Partial** means the named behavior was exercised but not every assertion/parameter in the original case; **Verified behavior** is a specific native interaction receipt, not a claim that the original Playwright suite runs unchanged against GPUI. **Pending** has no native GUI receipt. Parameterized test titles remain templates. Original smoke 36/36 is baseline evidence only (`evidence/original-smoke-results.json`).

Native events were real GPUI window input, with isolated test roots and the original executable ACP fixtures. These receipts do not demonstrate a working authenticated production LLM account. See `UI_VALIDATION.md` for scope and remaining gaps.

| Source | Acceptance case | Native verification |
|---|---|---|
| `source/e2e/activity-icon-rail.spec.ts:4` | active tool tail preserves state and nested indentation | Pending |
| `source/e2e/activity.spec.ts:3` | settings activity summarizes persisted work by harness | Pending |
| `source/e2e/agents-setup.spec.ts:88` | pins DeepSeek Harness and filters the catalog from the page header | Pending |
| `source/e2e/agents-setup.spec.ts:139` | keeps ACP auth setup semantics aligned in the GUI | Pending |
| `source/e2e/agents-setup.spec.ts:177` | shows a managed ACP update and restarts the current task process | Pending |
| `source/e2e/attachment-image-viewer.spec.ts:3` | draft and sent image attachments have usable previews and keyboard-close viewer | Partial — real draft/sent 128×96 previews, two sent thumbnails in one row, Escape closes and restores original focus; injected steering acceptance variant pending. [Draft receipt](evidence/native-clipboard-focus.jsonl), [sent receipt](evidence/native-image-viewer-focus.jsonl), [capture](evidence/native-image-viewer.png). |
| `source/e2e/basic-popup.spec.ts:2` | project popup shares the command palette anchor and keeps actions reachable when content grows | Pending |
| `source/e2e/browser-annotation.spec.ts:6` | a selected browser element adds DOM context and a screenshot to the composer | Pending |
| `source/e2e/browser-annotation.spec.ts:81` | a dragged browser region adds visual context and a screenshot without DOM metadata | Pending |
| `source/e2e/browser-annotation.spec.ts:147` | elements inside Shadow DOM and an iframe resolve through their own CDP contexts | Pending |
| `source/e2e/browser-annotation.spec.ts:308` | subframe loads preserve the picker while Escape and main-frame navigation cancel it | Pending |
| `source/e2e/browser-multitab.spec.ts:22` | each task owns a persistent multi-tab in-app browser window | Pending |
| `source/e2e/browser-plugin.spec.ts:15` | drives a local fixture through the in-app Browser IPC surface | Pending |
| `source/e2e/browser-plugin.spec.ts:172` | blocks data and file URLs through the production Browser IPC surface | Pending |
| `source/e2e/browser-plugin.spec.ts:216` | drives a local fixture through the Chrome extension bridge | Pending |
| `source/e2e/browser-toolbar.spec.ts:5` | browser chrome is compact and exposes real page controls | Pending |
| `source/e2e/capture-composer-footer-trigger-open.spec.ts:42` | footer triggers paint open wash on first menu open | Pending |
| `source/e2e/capture-composer-harness-probe.spec.ts:31` | capture composer harness probe loading | Pending |
| `source/e2e/capture-composer-model-picker-menu.spec.ts:19` | composer model picker stays within viewport with search | Pending |
| `source/e2e/capture-coordinator-settings-selects.spec.ts:7` | coordinator settings selects: unified field chrome open and closed | Pending |
| `source/e2e/capture-crash-fallback.spec.ts:4` | capture crash fallback screenshot | Pending |
| `source/e2e/capture-model-picker-design.spec.ts:59` | capture model picker design states (light + dark) | Pending |
| `source/e2e/capture-model-picker-stable-height.spec.ts:33` | model picker panel height stays fixed while filtering (screenshots) | Pending |
| `source/e2e/capture-project-picker-filter.spec.ts:7` | capture project picker alignment and stable height while filtering | Pending |
| `source/e2e/capture-project-picker-upward-gap.spec.ts:7` | capture upward project picker gap above trigger | Pending |
| `source/e2e/capture-renderer-crash-page.spec.ts:7` | capture renderer crash page (en + zh) | Pending |
| `source/e2e/capture-sidebar-chats-section-gap.spec.ts:7` | capture sidebar chats section header hover with selected first row | Pending |
| `source/e2e/capture-sidebar-footer-settings.spec.ts:19` | capture sidebar footer settings row inset with update control | Pending |
| `source/e2e/capture-sidebar-grid-overlay.spec.ts:8` | capture sidebar grid overlay (zh) | Pending |
| `source/e2e/capture-unified-scrollbar.spec.ts:8` | capture unified scrollbar on sidebar and transcript | Pending |
| `source/e2e/capture-workspace-picker-selected.spec.ts:10` | host menu: selected 本机 row has no gray highlight | Pending |
| `source/e2e/capture-workspace-picker-selected.spec.ts:63` | workspace menu: selected 本地 row has no gray highlight | Pending |
| `source/e2e/chat-activity-collapse.spec.ts:4` | collapses completed activity continuously instead of flashing closed | Pending |
| `source/e2e/chat-activity-collapse.spec.ts:108` | keeps replayed completed activity visually closed and reopens nested tools | Pending |
| `source/e2e/chat-reasoning-trigger-appearance.spec.ts:222` | chat reasoning trigger uses plain full-width row styling | Pending |
| `source/e2e/codex-plugin.real.spec.ts:44` | calls a Codex plugin tool through Electron and real codex-acp | Pending |
| `source/e2e/codex-plugin.spec.ts:36` | runs a locally bound Codex MCP App plugin through a real ACP session | Pending |
| `source/e2e/compaction.spec.ts:5` | standard compaction patches one entity and never creates a thought event | Pending |
| `source/e2e/compaction.spec.ts:26` | negotiates standard compaction over ACP and replays the persisted boundary | Pending |
| `source/e2e/composer-config.spec.ts:6` | agent and config pickers are compact nested menus | Pending |
| `source/e2e/composer-config.spec.ts:86` | sizes the approval selector like the other composer menus | Pending |
| `source/e2e/composer-config.spec.ts:143` | uses visible, non-selectable focus feedback for composer selectors | Pending |
| `source/e2e/composer-config.spec.ts:217` | model picker switches the active session config option | Partial — original fake Cursor mode changed through real config option and permitted actual file edit; exhaustive model/provider menus pending. [Receipt](evidence/native-chat-validation.json). |
| `source/e2e/composer-footer-consistency.spec.ts:6` | footer selects share project picker styling, search, keyboard and focus behavior | Pending |
| `source/e2e/composer-model-picker-menu.spec.ts:28` | model picker search filters by provider and model name | Pending |
| `source/e2e/composer-model-picker-menu.spec.ts:63` | model picker row subtitles show provider, not generic Model | Pending |
| `source/e2e/composer-model-picker-menu.spec.ts:95` | model picker shows provider command groups with bounded scroll | Pending |
| `source/e2e/composer-model-picker-menu.spec.ts:141` | model picker height shrinks when filtered and caps when browsing | Pending |
| `source/e2e/composer-paste.spec.ts:48` | pastes a clipboard bitmap into the focused composer as an image attachment | Partial — real clipboard PNG Cmd-V attaches a saved capture file and no stray editor text; full send/format/name matrix pending. [Receipt](evidence/native-clipboard-image.jsonl), [capture](evidence/native-clipboard-image.png). |
| `source/e2e/composer-paste.spec.ts:85` | routes a paste to the composer even when focus is elsewhere on the page | Pending |
| `source/e2e/composer-paste.spec.ts:97` | accepts a dropped image on the composer card and shows the drop state | Pending |
| `source/e2e/composer-paste.spec.ts:127` | attaches path-backed files and non-PNG bitmaps through the main process | Pending |
| `source/e2e/composer-run-action.spec.ts:14` | one slot swaps between send and stop by context | Partial — native Send/Stop/typing/queue/cancel exercised; empty disabled-state assertion not separately captured. [Receipt](evidence/native-chat-validation.json), [queue regression](evidence/native-queue-removal-validation.json). |
| `source/e2e/composer-slash.spec.ts:22` | available commands populate the slash picker | Pending |
| `source/e2e/composer-slash.spec.ts:76` | enter on a no-argument slash command sends it as an ACP prompt | Pending |
| `source/e2e/composer-slash.spec.ts:93` | the goal chip cancels through Codex's own clear command | Verified behavior — advertised goal clear request through real ACP fixture; persisted control turn has no user bubble. [Goal capture](evidence/native-progress-resume-click.png). |
| `source/e2e/composer-slash.spec.ts:118` | a long hint never truncates the command token | Pending |
| `source/e2e/composer-slash.spec.ts:140` | plan from a cold new chat switches state without starting a session | Pending |
| `source/e2e/composer-slash.spec.ts:194` | plan switches session state locally and the chip can dismiss it | Pending |
| `source/e2e/composer-slash.spec.ts:275` | escape dismisses the slash picker without editing the prompt | Pending |
| `source/e2e/composer-slash.spec.ts:290` | a command's input hint reads as ghost text and Tab/right-click complete it | Pending |
| `source/e2e/composer-slash.spec.ts:322` | the slash picker keeps Tab while it is open | Pending |
| `source/e2e/composer-slash.spec.ts:346` | escape hides the hint ghost without editing the prompt | Pending |
| `source/e2e/composer-slash.spec.ts:365` | right-click applies the visible hint ghost | Pending |
| `source/e2e/composer-slash.spec.ts:386` | slash command filtering accepts compact abbreviations | Pending |
| `source/e2e/composer-slash.spec.ts:399` | skill slash command renders a chip and sends ACP text after instructions | Pending |
| `source/e2e/composer.spec.ts:8` | keeps the idle composer at its compact resting height | Verified behavior — source measured resting composer 104px and original/native captures compared at 1280×820. [Layout baseline](evidence/layout-token-baseline.json), [native](evidence/native-home-v7.png). |
| `source/e2e/composer.spec.ts:38` | omits the session mention shortcut from the composer toolbar | Pending |
| `source/e2e/composer.spec.ts:52` | does not mount the right panel on the Pick an agent state | Pending |
| `source/e2e/composer.spec.ts:81` | mentions another session as a removable, navigable inline chip | Pending |
| `source/e2e/composer.spec.ts:101` | includes a session reference in the sent prompt | Partial — original context composer oracle and real session-reference wire checked; complete inline chip navigation case pending. |
| `source/e2e/composer.spec.ts:123` | mentions a workspace file inline and sends it as an attachment | Pending |
| `source/e2e/composer.spec.ts:149` | opens the native picker for a file outside the current project | Pending |
| `source/e2e/composer.spec.ts:185` | keeps native image/file uploads in a separate attachment row | Pending |
| `source/e2e/conversation-header.spec.ts:12` | top chrome stays draggable without duplicating the sidebar new chat action | Pending |
| `source/e2e/coordinator-optimistic-echo.spec.ts:5` | coordinator chat shows the user message before the host accepts it | Pending |
| `source/e2e/direct-agents.spec.ts:6` | ${provider}: key and base URL create a tenant, chat and restore without resending | Pending |
| `source/e2e/dsh-user-questions-ask.spec.ts:41` | renders and answers dsh multi and plan-review asks in the composer slot | Pending |
| `source/e2e/file-first-export.spec.ts:8` | exports persisted SQLite sessions to JSONL and TOML files | Pending |
| `source/e2e/file-first-export.spec.ts:67` | skips existing transcript files unless overwrite is set | Pending |
| `source/e2e/focus-ring.spec.ts:30` | a focused composer control keeps its whole focus ring | Pending |
| `source/e2e/git-reviews.spec.ts:7` | discovers PR metadata through IPC, refreshes on reopen, and leaves thread state alone | Pending |
| `source/e2e/goal-plan-progress.spec.ts:5` | aligns Claude and Codex Plan Mode in the shared composer bottom slot | Pending |
| `source/e2e/goal-plan-progress.spec.ts:107` | renders the floating progress surface opaque over the transcript | Pending |
| `source/e2e/goal-plan-progress.spec.ts:174` | stacks visible queue rows above Goal with Goal attached to the composer | Pending |
| `source/e2e/goal-plan-progress.spec.ts:265` | removes a completed Goal from the composer while its result remains in the feed | Pending |
| `source/e2e/goal-plan-progress.spec.ts:327` | keeps Goal progress separate from an ACP task list | Partial — separate goal chip and plan list rendered from structured ACP updates. [Native capture](evidence/native-goal-progress-v2.png); full hide/show lifecycle pending. |
| `source/e2e/goal-snapshot.spec.ts:4` | GUI shows structured live goal snapshots independently of turn completion | Partial — structured goal persisted after completion/restart; Resume, edit in Chinese and Clear exercised. [Native capture](evidence/native-goal-progress-v2.png). |
| `source/e2e/grouped-command-menu-fit.spec.ts:117` | project picker single grid (search + all rows) | Pending |
| `source/e2e/grouped-command-menu-fit.spec.ts:158` | workspace picker popover matches main chrome | Pending |
| `source/e2e/grouped-command-menu-fit.spec.ts:227` | host picker menu shrinks to few rows | Pending |
| `source/e2e/grouped-command-menu-fit.spec.ts:275` | model submenu shrinks when search filters to one row | Pending |
| `source/e2e/grouped-command-menu-fit.spec.ts:314` | model submenu bottom aligns with primary run menu | Pending |
| `source/e2e/grouped-command-menu-fit.spec.ts:348` | model submenu keeps the parent Model row highlighted while open | Pending |
| `source/e2e/grouped-command-menu-grid.spec.ts:21` | workspace picker single grid | Pending |
| `source/e2e/grouped-command-menu-grid.spec.ts:46` | composer host picker single grid | Pending |
| `source/e2e/grouped-command-menu-grid.spec.ts:68` | sidebar host picker single grid | Pending |
| `source/e2e/grouped-command-menu-grid.spec.ts:103` | model picker submenu single grid | Pending |
| `source/e2e/grouped-command-menu-open-highlight.spec.ts:25` | project picker opens on checked project row | Pending |
| `source/e2e/grouped-command-menu-open-highlight.spec.ts:71` | workspace picker opens on checked workspace row | Pending |
| `source/e2e/grouped-command-menu-open-highlight.spec.ts:84` | composer host picker opens on checked local row | Pending |
| `source/e2e/grouped-command-menu-open-highlight.spec.ts:94` | sidebar host picker opens on checked local row | Pending |
| `source/e2e/grouped-command-menu-open-highlight.spec.ts:115` | model picker submenu opens on active model row | Pending |
| `source/e2e/grouped-command-menu-roving.spec.ts:10` | composer host picker keyboard roving and Enter | Pending |
| `source/e2e/grouped-command-menu-roving.spec.ts:25` | sidebar host picker keyboard roving and Escape | Pending |
| `source/e2e/grouped-command-menu-roving.spec.ts:40` | composer host picker Enter selects cloud target after ArrowDown | Pending |
| `source/e2e/grouped-command-menu-search-safety.spec.ts:14` | project picker tolerates search input | Pending |
| `source/e2e/grouped-command-menu-search-safety.spec.ts:24` | workspace picker tolerates feat search | Pending |
| `source/e2e/grouped-command-menu-search-safety.spec.ts:38` | model picker tolerates provider search | Pending |
| `source/e2e/grouped-command-menu-search-safety.spec.ts:73` | grouped command field tolerates agent search | Pending |
| `source/e2e/guardian-review-visibility.spec.ts:4` | routine native reviews stay hidden without hiding failures or normal tools | Pending |
| `source/e2e/gui-bugfix-batch.spec.ts:24` | session.error clears the active turn and re-enables the composer | Verified behavior — accepted fixture error resets running and survives restart without duplicate turn. [Live](evidence/native-error-live.jsonl), [reopened](evidence/native-error-reopened.jsonl), [capture](evidence/native-canonical-error.png). |
| `source/e2e/gui-bugfix-batch.spec.ts:63` | side chat launcher shows the fresh-thread hint when fork is unavailable | Pending |
| `source/e2e/gui-bugfix-batch.spec.ts:85` | external source tooltip stays inside the viewport | Pending |
| `source/e2e/gui-bugfix-batch.spec.ts:110` | CLI-persisted user prompt appears after opening the chat | Pending |
| `source/e2e/harness-feature-matrix.visual.spec.ts:104` | captures all 45 GUI features × all 7 harnesses with real visible targets | Pending |
| `source/e2e/harness-final-response.real.spec.ts:183` | renders a live final response from ${harness.label} | Pending |
| `source/e2e/harness-final-response.real.spec.ts:285` | renders a live final response from Cursor with the official signed-in account | Pending |
| `source/e2e/harness-matrix-callback-native-drivers.smoke.spec.ts:7` | callback/native matrix drivers resolve visible GUI targets | Pending |
| `source/e2e/icon-consistency.spec.ts:3` | project identity and approved icons agree across navigation and composer | Pending |
| `source/e2e/icon-consistency.spec.ts:29` | project menu uses the shared compact circular action highlight | Pending |
| `source/e2e/interaction-performance.spec.ts:6` | measure renderer navigation and input responsiveness | Pending |
| `source/e2e/interaction-state.spec.ts:4` | selection clears globally and annotation-only history remains visible | Partial — annotation-only send and persisted metadata verified; global selection-clear behavior still incomplete. [Wire receipt](evidence/native-response-annotation-wire.json). |
| `source/e2e/interaction-state.spec.ts:31` | project padding is clickable and disclosure state survives settings and reload | Pending |
| `source/e2e/interaction-state.spec.ts:49` | Chinese annotation actions and keyboard focus remain visible | Partial — Chinese annotation comment and Cmd+Enter verified; full Chinese-locale keyboard-focus matrix pending. [Capture](evidence/native-response-annotation.png). |
| `source/e2e/interactive-containers.spec.ts:54` | MCP Apps expose three containers while Visualize stays inline | Pending |
| `source/e2e/live-row.spec.ts:22` | the last row says what the turn is doing, and folds the tools into it | Pending |
| `source/e2e/live-row.spec.ts:79` | nothing says it is thinking while the answer is still arriving | Pending |
| `source/e2e/live-row.spec.ts:123` | the live row is the agent talking, not a control | Pending |
| `source/e2e/loading-boundaries.spec.ts:4` | every settings panel loads inside the persistent settings shell | Pending |
| `source/e2e/loading-boundaries.spec.ts:16` | settings opens its shell and skeleton while activity data is pending | Pending |
| `source/e2e/loading-boundaries.spec.ts:27` | history boundary shows loading and preserves the latest viewport when prepending | Pending |
| `source/e2e/local-file-preview.spec.ts:6` | generated documents preview in app and keep native Open in actions | Pending |
| `source/e2e/local-file-preview.spec.ts:44` | folder references open the native file manager without an artifact tab | Pending |
| `source/e2e/long-transcript-performance.spec.ts:4` | long history skips offscreen layout without dropping text selection or jump targets | Pending |
| `source/e2e/markdown-handoff.spec.ts:51` | the same markdown has the same geometry streaming and settled | Pending |
| `source/e2e/message-fork.spec.ts:70` | shows no fork button when the agent advertises neither | Pending |
| `source/e2e/message-fork.spec.ts:80` | session fork shows inherited parent turns before the first child prompt | Pending |
| `source/e2e/message-fork.spec.ts:88` | shows one whole-session fork button on the last reply | Pending |
| `source/e2e/message-fork.spec.ts:103` | forks from an earlier reply and sends jetbrains.air.fork | Pending |
| `source/e2e/message-fork.spec.ts:172` | shows the agent invalidParams error instead of forking the whole session | Pending |
| `source/e2e/message-fork.spec.ts:197` | fork keeps a managed cwd and the same project cwd | Pending |
| `source/e2e/message-fork.spec.ts:288` | clears the source composer after /fork | Pending |
| `source/e2e/model-auth-recovery.spec.ts:3` | confirmed Pi provider change releases stale Codex auth gate without claiming login succeeded | Pending |
| `source/e2e/openma-account.spec.ts:11` | desktop login selects a workspace without registering the machine | Pending |
| `source/e2e/openma-cloud.spec.ts:10` | cloud chat survives complete desktop exit and restores without resending input | Pending |
| `source/e2e/openma-common-live.spec.ts:17` | continues a real shared-kernel Work session in Backchat and preserves canonical history | Pending |
| `source/e2e/openma-daemon-ownership.spec.ts:14` | external daemon stays usable after Backchat quits, restores, disconnects and signs out | Pending |
| `source/e2e/openma-tenants.spec.ts:9` | tenant groups start collapsed above local and route new and continued sessions to their owner | Pending |
| `source/e2e/pi-computer-use.real.spec.ts:32` | drives pi-computer-use through Electron, ACP, Pi, and the native helper | Pending |
| `source/e2e/pi-steering.real.spec.ts:30` | steers a running pi turn from the composer with Enter | Pending |
| `source/e2e/power-management.spec.ts:6` | local native turns prevent idle sleep and release it after cancellation | Pending |
| `source/e2e/pr56-acceptance-regressions.spec.ts:119` | harness probe status text runs the shimmer sweep | Pending |
| `source/e2e/pr56-acceptance-regressions.spec.ts:136` | sidebar scrollbar thumb resolves paint tokens | Pending |
| `source/e2e/pr56-acceptance-regressions.spec.ts:147` | sidebar row hover wash is inset from the rail edge | Pending |
| `source/e2e/pr56-acceptance-regressions.spec.ts:171` | new chat row matches session row vertical alignment and shows hover wash | Pending |
| `source/e2e/pr56-acceptance-regressions.spec.ts:218` | composer footer chips match main geometry and typography | Pending |
| `source/e2e/pr56-acceptance-regressions.spec.ts:245` | host picker draws separator after OpenMA account row | Pending |
| `source/e2e/pr56-acceptance-regressions.spec.ts:432` | model picker search hides empty provider headings | Pending |
| `source/e2e/pr56-acceptance-regressions.spec.ts:483` | model picker keeps provider heading while searching | Pending |
| `source/e2e/pr56-acceptance-regressions.spec.ts:520` | selected session row stays opaque on hover | Pending |
| `source/e2e/pr56-acceptance-regressions.spec.ts:557` | project sessions share the coordinator grid without clipping | Pending |
| `source/e2e/pr56-acceptance-regressions.spec.ts:702` | capture acceptance evidence @pr56 | Pending |
| `source/e2e/pr56-acceptance-regressions.spec.ts:747` | project picker search keeps cmdk best-match order for re | Pending |
| `source/e2e/pr56-acceptance-regressions.spec.ts:758` | project picker bounds long results and fits a short query | Pending |
| `source/e2e/pr56-acceptance-regressions.spec.ts:872` | workspace picker bounds many worktrees and fits a short query | Pending |
| `source/e2e/pr56-acceptance-regressions.spec.ts:981` | new chat hover wash matches the shared mesh button box | Pending |
| `source/e2e/pr56-acceptance-regressions.spec.ts:1033` | host picker panels draw a single framed surface | Pending |
| `source/e2e/pr56-acceptance-regressions.spec.ts:1175` | composer footer menus open upward inside a short window | Pending |
| `source/e2e/pr56-item08-evidence.spec.ts:22` | highlight token doc | Pending |
| `source/e2e/pr56-item08-evidence.spec.ts:28` | ${picker} ${language} | Pending |
| `source/e2e/pr56-item08-evidence.spec.ts:38` | write comment.md | Pending |
| `source/e2e/process-collapse-geometry.spec.ts:4` | process collapse clips height without changing paragraph width or scaling text | Pending |
| `source/e2e/process-text-annotation.spec.ts:4` | interim assistant text remains annotatable during a running turn | Pending |
| `source/e2e/project-actions.spec.ts:4` | removing a project preserves chats and stays removed after reload | Pending |
| `source/e2e/project-actions.spec.ts:29` | archive project chats asks first and retains the saved project | Pending |
| `source/e2e/project-auth-recovery.spec.ts:9` | project coordinator recovers legacy Codex auth through ${recovery} without replaying its failed turn | Pending |
| `source/e2e/project-conversation.spec.ts:13` | project coordinator uses the ordinary chat surface | Pending |
| `source/e2e/project-conversation.spec.ts:42` | unconfigured projects open directly in chat with an unlocked Run picker | Pending |
| `source/e2e/project-conversation.spec.ts:55` | first coordinator send uses the Run picker selection without a setup save | Pending |
| `source/e2e/project-coordinator-pi.real.spec.ts:214` | Pi coordinator delegates a red-green repair and reviews the worker result in the same session | Pending |
| `source/e2e/project-coordinator-pi.real.spec.ts:695` | Pi uses the WorkThread outcome tools | Pending |
| `source/e2e/project-creation.spec.ts:7` | opening a legacy coordinator promotes one project without splitting its workspace chats | Pending |
| `source/e2e/project-creation.spec.ts:238` | creates a durable project container from the sidebar | Verified behavior — native real clicks create durable Chinese/emoji project, reopen settings. [Capture](evidence/project-created.png). |
| `source/e2e/project-icon-settings.spec.ts:3` | project settings persist icon, color and name without coordinator setup | Pending |
| `source/e2e/projects-work.spec.ts:6` | project workspace saves instructions and runs durable coordinator and worker turns | Partial — native project create/settings/send/delegate and durable backend exercised; complete multi-worker/cloud matrix pending. [Capture](evidence/project-create-unicode.png). |
| `source/e2e/prompt-queue-capability.spec.ts:5` | global queue off keeps pending rows visible (steering=${supportsSteering}) | Pending |
| `source/e2e/quit-confirmation.spec.ts:5` | cancelling quit keeps a local agent alive; confirming quit stops the app | Pending |
| `source/e2e/readme-screenshots.spec.ts:148` | captures README screenshots | Pending |
| `source/e2e/renderer-recovery.spec.ts:5` | a real renderer crash reloads the GUI without stopping or resending a running prompt | Pending |
| `source/e2e/restart-interruption.spec.ts:4` | reopening unfinished persisted work without a live prompt shows interruption, not running | Pending |
| `source/e2e/restart-interruption.spec.ts:19` | typed restartable Codex exit is interruption, not a stuck error gate | Pending |
| `source/e2e/right-panel-task.spec.ts:6` | right sidebar opens resources from a temporary New tab page | Pending |
| `source/e2e/right-panel-task.spec.ts:268` | right-panel expansion belongs to each main session | Pending |
| `source/e2e/right-rail.spec.ts:8` | a newly created chat does not inherit an opened rail | Pending |
| `source/e2e/right-rail.spec.ts:25` | returning to a chat restores the rail left there | Pending |
| `source/e2e/running-config-options.spec.ts:4` | running session can change approvals, model and reasoning without ending its prompt | Pending |
| `source/e2e/scheduled.spec.ts:3` | creates and manages a one-time scheduled task | Pending |
| `source/e2e/send-scroll-continuity.spec.ts:4` | prompt DOM remains stable through first output and completion | Pending |
| `source/e2e/session-loading.spec.ts:5` | history=${withHistory}: switching to an unloaded session shows the startup animation until history arrives | Pending |
| `source/e2e/session-scoped-warning.spec.ts:3` | ownerless diagnostic text is a session notice not a phantom running answer | Pending |
| `source/e2e/settle-stability.spec.ts:27` | settling a turn does not move what the turn already rendered | Pending |
| `source/e2e/shell-consistency.spec.ts:3` | scheduled tasks and settings share the application shell and page scrollbar | Pending |
| `source/e2e/shell-permission-presentation.spec.ts:37` | shows a denied shell as not run, and keeps a real failure at the end of the row | Partial — rejected shell is not run and tool result is recorded; exact row/icon styling remains unchecked. [Receipt](evidence/native-chat-validation.json). |
| `source/e2e/sidebar-activity.spec.ts:4` | activity shares the far-right menu slot without propagating to structural ancestors | Pending |
| `source/e2e/sidebar-custom-sections.spec.ts:4` | organizes a chat in a custom section across reload and restores it when removed | Pending |
| `source/e2e/sidebar-grid-tracks.spec.ts:23` | sidebar rows share icon and trailing column x-positions | Partial — source grid tracks centralized and real home capture checked; workspace/contextual rows still need complete dimension matrix. [Grid baseline](evidence/sidebar-grid-baseline.json). |
| `source/e2e/sidebar-ink-hierarchy.spec.ts:4` | navigation and session ink is stronger than structural headings | Pending |
| `source/e2e/sidebar-project-collapse-stability.spec.ts:3` | project collapse reaches zero without a second layout step when children unmount | Pending |
| `source/e2e/sidebar-resize.spec.ts:3` | sidebar edge resizes above, beside, and below its scroll area | Verified behavior — real drag at top, scroll middle and footer resizes edge; original 200/560 clamps verified. [Drag receipt](evidence/native-sidebar-drag.jsonl), [clamp receipt](evidence/native-sidebar-clamp.jsonl). |
| `source/e2e/sidebar-section-density.spec.ts:4` | sidebar navigation scrolls together while new chat and search stay fixed | Partial — fixed New chat/Search and scrollable navigation implemented and captured; long-content scroll behavior pending. |
| `source/e2e/sidebar-section-header-trailing-inset.spec.ts:34` | section header and row trailing icons share one column | Pending |
| `source/e2e/sidebar-track-continuity.spec.ts:4` | project text and child icon share a rail; glyph stays inside its track | Partial — source icon/label/depth rails ported; workspace node added later and requires capture. [Grid baseline](evidence/sidebar-grid-baseline.json). |
| `source/e2e/smoke.spec.ts:6` | e2e launch keeps the window hidden by default | Pending |
| `source/e2e/smoke.spec.ts:16` | empty state renders composer + sidebar chrome | Partial — native empty-agent home/sidebar/composer and source geometry captured. [Native](evidence/native-home-v7.png), [original](evidence/original-home-dark.png). |
| `source/e2e/smoke.spec.ts:49` | renders the sidebar as an opaque surface without backdrop compositing | Partial — opaque native sidebar rendered; source semantic token tests pass. [Capture](evidence/native-home-v7.png). |
| `source/e2e/smoke.spec.ts:82` | uses semantic opaque surfaces and a distinct raised state | Pending |
| `source/e2e/smoke.spec.ts:127` | multi-clicking a composer control never selects transcript text | Pending |
| `source/e2e/smoke.spec.ts:172` | keeps chrome text unselectable while editors keep real selections | Pending |
| `source/e2e/smoke.spec.ts:203` | applies the Cursor-aligned default light palette and interaction overlays | Pending |
| `source/e2e/smoke.spec.ts:262` | aligns the Settings icon with the primary sidebar icon track | Partial — measured native chrome/rail aligned to actual source geometry. [Computed baseline](evidence/sidebar-grid-baseline.json), [capture](evidence/native-home-v7.png). |
| `source/e2e/smoke.spec.ts:291` | uses the compact row-action matrix for every sidebar overflow menu | Pending |
| `source/e2e/smoke.spec.ts:403` | keeps equal space around the runtime row | Pending |
| `source/e2e/smoke.spec.ts:438` | separates Settings from ACP updates and upgrades directly from a popover | Pending |
| `source/e2e/smoke.spec.ts:518` | keeps suggestion cards visually level with the resting composer | Pending |
| `source/e2e/smoke.spec.ts:534` | returns from Settings to the active conversation | Pending |
| `source/e2e/smoke.spec.ts:566` | preserves an unfinished draft while visiting Settings | Pending |
| `source/e2e/smoke.spec.ts:576` | uses a native CJK font stack for chat prose while code stays monospace | Pending |
| `source/e2e/smoke.spec.ts:617` | keeps runtime location out of the model menu | Pending |
| `source/e2e/smoke.spec.ts:638` | marks the model trigger with the harness identity | Pending |
| `source/e2e/smoke.spec.ts:663` | uses the selected surface for an open compact selector | Pending |
| `source/e2e/smoke.spec.ts:744` | uses the shared compact width for the project selector | Pending |
| `source/e2e/smoke.spec.ts:755` | opens the project selector on its single current choice | Pending |
| `source/e2e/smoke.spec.ts:767` | aligns activity icons and lets tool details collapse again | Pending |
| `source/e2e/smoke.spec.ts:846` | uses an inset thin overlay thumb that grows on hover without a native gutter | Pending |
| `source/e2e/smoke.spec.ts:913` | shows sidebar boundary lines only while content continues beyond that edge | Pending |
| `source/e2e/smoke.spec.ts:980` | keeps the model selector and submit hover states independent | Pending |
| `source/e2e/smoke.spec.ts:1034` | keeps compact composer controls above a transparent runtime and context footer | Pending |
| `source/e2e/smoke.spec.ts:1100` | shows the shared open-state wash on the runtime trigger | Pending |
| `source/e2e/smoke.spec.ts:1112` | keeps the context meter out of native text selection | Pending |
| `source/e2e/smoke.spec.ts:1130` | aligns footer icons to the activity rail and keeps the attachment inset square | Pending |
| `source/e2e/smoke.spec.ts:1183` | uses the same product-owned scroll area in Settings | Pending |
| `source/e2e/smoke.spec.ts:1196` | home suggestion selection creates an editable composer template | Pending |
| `source/e2e/smoke.spec.ts:1210` | injected session.ready surfaces in sidebar + topbar | Pending |
| `source/e2e/smoke.spec.ts:1222` | native subagent renders a side-chat task and result | Pending |
| `source/e2e/smoke.spec.ts:1257` | selected assistant text becomes a response annotation on the next prompt | Verified behavior — real mouse selection → Add to prompt → Chinese comment → annotation-only send → actual ACP wire and SQLite metadata. [Selection](evidence/native-response-selection.png), [wire](evidence/native-response-annotation-wire.json). |
| `source/e2e/smoke.spec.ts:1448` | selected response text can start a side chat with its annotation | Verified behavior — real Chinese response selection → Ask in side chat → explicit send; actual wire and persisted metadata. [Created](evidence/native-response-side-created.png), [sent](evidence/native-response-side-sent.png), [wire](evidence/native-response-side-wire.json). |
| `source/e2e/smoke.spec.ts:1490` | title bar text drags, its buttons do not, and chats compose starts a new chat | Pending |
| `source/e2e/smoke.spec.ts:1536` | side panel chrome blanks drag, and an expanded tab is not covered by a drag title | Pending |
| `source/e2e/steer-message-consistency.spec.ts:4` | injected image input shares prompt presentation without adding a turn | Pending |
| `source/e2e/steer-outside-process.spec.ts:3` | injected user message stays visible outside collapsed process without reordering | Pending |
| `source/e2e/steer-outside-process.spec.ts:37` | injected annotation-only input renders a reference instead of an internal placeholder | Pending |
| `source/e2e/storage.spec.ts:38` | uses an isolated Backchat home for persistent files | Pending |
| `source/e2e/storage.spec.ts:52` | restores each session composer draft after switching and reloading | Pending |
| `source/e2e/storage.spec.ts:106` | replays a completed conversation after relaunch | Pending |
| `source/e2e/storage.spec.ts:151` | replays every numeric chunk in completed Claude thought text | Pending |
| `source/e2e/storage.spec.ts:254` | replays a UI-created conversation after relaunch | Pending |
| `source/e2e/storage.spec.ts:394` | replays Cursor todo merge semantics through SQL after relaunch | Pending |
| `source/e2e/storage.spec.ts:481` | replays OpenCode-family todowrite snapshots through canonical SQL after relaunch | Pending |
| `source/e2e/storage.spec.ts:557` | replays a correlated Monitor event through SQL after relaunch | Pending |
| `source/e2e/storage.spec.ts:638` | replays Claude Monitor and native Agent lifecycle through SQL after relaunch | Pending |
| `source/e2e/storage.spec.ts:744` | rebuilds visible history from transcript files when the SQLite index is missing | Pending |
| `source/e2e/storage.spec.ts:843` | does not resurrect a hard-deleted session after rebuilding the SQLite index | Pending |
| `source/e2e/storage.spec.ts:922` | replays the submitted prompt after a turn error | Pending |
| `source/e2e/storage.spec.ts:987` | does not restore an empty draft as a durable session | Pending |
| `source/e2e/storage.spec.ts:1009` | finds persisted prose in command palette search after relaunch | Partial — persisted Chinese text found through native palette and session reopened; full original case not rerun. [Capture](evidence/native-chat-search.png). |
| `source/e2e/storage.spec.ts:1062` | finds archived prose in command palette search after relaunch | Pending |
| `source/e2e/streaming-order.spec.ts:23` | commentary after a tool call streams where it arrived | Pending |
| `source/e2e/streaming-tail.spec.ts:4` | a streaming paragraph shows its newest character while the turn runs | Pending |
| `source/e2e/streaming-tail.spec.ts:35` | a live burst catches up without waiting for turn completion | Pending |
| `source/e2e/task-resource-rail.spec.ts:4` | task rail collects review links, persists manual associations and switches open tabs | Pending |
| `source/e2e/task-resource-rail.spec.ts:60` | resource docking preserves the visible paragraph in a long transcript | Pending |
| `source/e2e/task-resource-rail.spec.ts:88` | resource overlay does not squeeze a medium-width conversation | Pending |
| `source/e2e/task-resource-rail.spec.ts:106` | task chrome uses the shared typography roles at actual size | Pending |
| `source/e2e/theme-screenshots.spec.ts:7` | captures the v1 default and image-led theme presentations | Pending |
| `source/e2e/thinking-fallback.spec.ts:4` | unresolved text and completed tools keep exactly one live indicator | Pending |
| `source/e2e/traffic-light-track.spec.ts:3` | native red traffic light stays centered on sidebar icon rail at every zoom | Pending |
| `source/e2e/turn-settle-layout.spec.ts:12` | a settling turn does not move the transcript | Pending |
| `source/e2e/turn-settle-layout.spec.ts:156` | the thinking fallback sits one block gap under the process header | Pending |
| `source/e2e/ui-audit.spec.ts:3` | audit desktop shells at standard and minimum widths | Pending |
| `source/e2e/virtual-conversation-context.spec.ts:3` | crossing the virtual transcript threshold preserves host scroll consumers | Pending |
| `source/e2e/window-resize.spec.ts:4` | live window resize freezes the browser guest and simplifies panel compositing | Pending |
| `source/e2e/workspace-discovery.spec.ts:9` | a picked parent folder offers a workspace with a worktree per nested repository | Partial — native two-repository workspace create and first prompt use actual Git worktrees/additional directories. [Receipt](evidence/workspace-first-turn-receipt.json), [capture](evidence/workspace-first-turn.png). |
| `source/e2e/workspace-discovery.spec.ts:95` | new-chat worktree choices auto-match branches but allow independent main and mixed selections | Pending |
| `source/e2e/workspace-discovery.spec.ts:163` | global new chats stay outside projects while project new chats keep their project | Pending |
| `source/e2e/workspace-draft.spec.ts:4` | starting from a legacy workspace keeps its parent project and workspace selected | Pending |
| `source/e2e/workspace-loading-layout.spec.ts:6` | workspace pending indicator keeps the same single-line footer geometry | Pending |
