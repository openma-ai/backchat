# Backchat native UI parity audit

Audit baseline: source archive `openma-ai-backchat-0d2dcf6`, package version 0.0.20, inspected 2026-11-06. Scope is complete UI/UX preservation, not a reduced core version. This document records the existing implementation; it is **not** a claim that native migration or runtime validation is complete.

The checked-in renderer has 608 files (including tests/assets). `ui-inventory.json` enumerates all of them with hashes, 287 syntactically extracted E2E test declarations, keyboard-handler locations, and the original 45-feature harness matrix. `UI_TEST_CASES.md` retains every extracted case and marks native validation pending. Parameterized declarations expand into additional cases at runtime. These inventories prevent absent features from silently disappearing; neither syntactic extraction nor source review proves behavioral equivalence.

## Routes and persistent navigation

Source: `src/renderer/src/router.tsx`, `components/shell/ShellLayout.tsx`, `AppShell.tsx`, `Sidebar.tsx`.

| Route | Original surface | Required behavior |
|---|---|---|
| `/` | NewChatPage | Cold local draft; no agent process until submit; theme hero/suggestions; editable suggestion templates; project, workspace, host and harness choices; auth gate; attachment/mention state. |
| `/chat/$sessionId` | ChatPage | Paginated/replayed conversation, streaming turn, tool activity, composer, status, resources and side workspace; preserve scroll position/drafts on switching. |
| `/pair/$pairId` | PairChatPage | Paired agent conversation with its own topbar; pair lifecycle and participant events. |
| `/projects` | ProjectsPage | Project list, durable project creation/editing and workspace selection. |
| `/projects/$projectId` | ProjectsPage | Coordinator uses ordinary chat surface; initial Run selection applies without separate setup; durable coordinator/worker turns. |
| `/scheduled` | ScheduledPage | Create, inspect, edit, run, enable/disable and remove scheduled tasks and execution history. |
| `/settings` | SettingsLayout | Redirect to activity; persistent settings sidebar and loading skeleton; return to prior chat/draft. |
| `/settings/activity` | Activity | Local persisted task/turn/tool/run totals; streaks, heatmap periods, harness shares; refresh/error/retry. |
| `/settings/agents` | Agents | Search installed/registry/custom agents; pin DeepSeek; installation/update/uninstall; enable/default/configuration; auth methods, terminal login, signout; prompt queue preference. |
| `/settings/openma` | OpenMA | Server and account login/cancel/logout, workspace selection/expiry, runner lifecycle; direct managed-agent connection tenants. |
| `/settings/mcp-servers` | McpServers | CRUD stdio/SSE/HTTP servers; command, args, URL, environment/headers; masked secret fields and validation. |
| `/settings/browser` | Browser | Enable built-in browser, select in-app/extension backend and status; normal/local link policy, zoom, annotation screenshots, site data and download destination/prompt. |
| `/settings/appearance` | Appearance | System/light/dark; separate light/dark theme choices and preview; system/English/Chinese language; sm/md/lg fonts; compact/default/roomy density. |
| `/settings/archive` | Archive | Local and scoped remote archived sessions; restore and permanent deletion; owner/account scoping. |
| `/settings/about` | About | Real build/version/config path; update check/download/install and explicit failure/block states. Stack identity text must accurately identify rewritten implementation. |
| `/settings/projects/$projectId` | ProjectSettings | Persist name/icon/color/folders and coordinator settings without requiring coordinator setup. |

The settings sidebar groups personal, integrations, archived and project items, filters labels by localized search, and keeps the current page visible while loading. Main sidebar includes host/workspace groups, projects/workspaces, chat/custom sections, activity status and action menus. Removing a project preserves chats; archiving project chats asks first and preserves the project. Structural headings must not inherit descendant activity or selected styling. Custom sections persist through reload and removing them restores contained chats. Tenant groups start collapsed and retain their execution owner.

## Shell geometry and visual behavior

- Default sidebar width 240 px; resize range 200–560 px. Right rail initially 380 px, same bounds. Bottom panel height persists under `openma:bottom-panel-h` and clamps 80–600 px. See `AppShell.tsx`.
- Sidebar, right rail, bottom panel and center canvas retain their source surface roles, corner radii, inset/edge behavior, and transitions. Sidebar peek on left-edge hover overlays the chat while collapsed. Drag resizing suppresses eased transitions.
- Source timing: shell transform 280 ms with cubic-bezier(0.32, 0.72, 0, 1), opacity 220 ms; window resize settles after 180 ms. Reduced-motion fallback is required.
- Right rail collapse and expansion belong to each main session; a new chat does not inherit the previous chat's open rail. Initial side chat/terminal panels are collapsed. No enabled harness means no right panel on agent-pick state. Cloud sessions suppress local terminal/side chrome.
- Resource panel docks only when a 300 px pane plus 12 px clearance fits beyond the content; otherwise overlays, preserving long-transcript reading position (`lib/resource-panel-layout.ts`). Expanded resource tabs occupy the normal main region.
- Native traffic lights stay aligned with the sidebar icon rail at all zoom levels. Title/blank chrome drags the window; buttons and expanded tab content do not. No duplicate New Chat action in top chrome.
- Sidebar row height 28 px and shared icon/text/trailing tracks; selected session backgrounds remain opaque. Source CSS defines thin inset overlay scrollbar, hover expansion, no native gutter, and edge boundaries only where content continues.
- Font, density, theme, focus ring, text-selection guards and popup alignment are contractual, not discretionary redesign. Chrome is not selectable; editors and transcript remain selectable. CJK prose uses native CJK sans fallback and code remains monospace.

## Composer and conversation

Sources: `components/chat/Composer.tsx`, `ComposerSessionControls.tsx`, `ComposerProjectControls.tsx`, `ComposerContentParts.tsx`, `ComposerAskPanel.tsx`, `ChatView.tsx`, `ChatTurn.tsx`, `ConversationTimeline.tsx`, `SessionMessages.tsx`, `lib/composer-prompt.ts`, `lib/chat-layout.ts`.

- Multiline editor with IME-safe Enter; Shift+Enter newline. Enter submits or steers by runtime capability; Alt+Enter explicitly queues. Slash picker intercepts arrows, Enter/Tab and Escape before submit; ghost hint completion supports Tab/right-click; dismissal does not alter prompt. Skill commands produce chips while transmitting proper instruction/text ordering.
- Local draft per session and initial draft survives settings visits, session switches and relaunch. Empty drafts never become durable sessions. Submit optimistic echo appears before host acceptance; error retains the submitted prompt in history. Native restart interruptions must not look permanently running.
- Session mentions are removable navigable inline chips; workspace files are inline references and real attachments. External files use native picker. Native upload attachments occupy a separate row. Paste works from clipboard bitmap, file paths and non-PNG images, including focus elsewhere; drag/drop provides feedback. Image previews are keyboard dismissible.
- Project/workspace/host selectors share grid, focus and menu geometry; model picker groups actual live provider/model options. Menus bound scrolling to viewport, open upward in short windows, preserve active/checked distinction, search ordering, empty-group removal, and stable parent highlight when submenu opens.
- Model/mode/reasoning/approval selectors derive from actual runtime config. Running turns can change them without terminating prompt. Auth state must not be fabricated after provider switch or recovery; selected harness identity is visible on model control. Runtime location remains outside model menu.
- One run-action slot switches between Send/Stop. Pending queue rows remain visible when queue is disabled. Goal progress is distinct from task-list progress and plan mode; completed goal leaves composer but result stays in transcript. Goal editing/cancel follows actual runtime.
- Transcript preserves event arrival order and canonical entity identity through streaming, settlement, history replay, pagination and virtualization. Settling must not move text, inject duplicate thought rows or change markdown geometry. History prepends preserve viewport and search jumps land on matched event.
- Thinking/reasoning, compaction, plans/task lists, notices, tool input/progress/output and terminal details retain type-specific presentation, nesting, collapse state and live indicator semantics. One live indicator; no false thinking while answer arrives; denied command is “not run”, real failure is distinct. Routine native reviews may hide, failures must remain.
- User prompt edit, copy, response annotations from selected text (including interim text), annotation editor and side-chat-from-selection are real interactions. Fork controls follow advertised capability and preserve requested boundary, errors, inherited history and cwd; unsupported fork is not silently replaced.
- Native subagent, side chat and promoted independent fork remain different levels. Detail, lifecycle, transcript and final result display use structured source events. Original `docs/turn-lifecycle-and-state.md` is authoritative for existing invariants; no source-reviewed behavior should be advertised as newly runtime-verified.

## Resource surfaces and native integration

Sources: `components/shell/SideChatPanel.tsx`, `TaskResourceRail.tsx`, `FileTree.tsx`, `FilePreviewPane.tsx`, `FileOpenMenu.tsx`, `BrowserTab.tsx`, `BrowserMenu.tsx`, `BrowserDataDialog.tsx`, `TerminalTab.tsx`, `BackgroundProcessTab.tsx`, `ArtifactTab.tsx`, `ScheduledTaskTab.tsx`; chat `McpAppView.tsx`, `InlineVisualizationView.tsx`, `InteractiveFrameSurface.tsx`.

| Surface | Preservation requirements | GPUI migration risk |
|---|---|---|
| Files | Hierarchical tree, path navigation, file/icon types, text/code/image previews, refresh/open/copy actions, owning workspace and external app integration. | Tree keyboard semantics, native file dialogs and syntax highlighting must be implemented. |
| Browser | Each task owns persistent multi-tab state; address/navigation/back/forward/reload/stop, zoom/find, history/site data, downloads, extension backend, visible status. DOM element and region annotation include correct screenshot/context; Shadow DOM and iframe use their own context. Escape/main-frame navigation cancel picker; subframe loads do not. | Real browser engine, embedding/compositing, security policy, CDP/extension bridge and focus integration. GPUI has no automatic Chromium compatibility. |
| Terminal | Actual PTY, input/resize/output/exit, Unicode11, selection/copy/paste, bracketed paste, find, clear, web links and terminal-specific keyboard handling. Background task and foreground terminal remain distinct. | Need VT parser/renderer with parity, not a multiline output label. |
| MCP Apps | Interactive tool UI with actual message bridge; inline, expanded and picture-in-picture containers; context/security and instance lifecycle. | Arbitrary HTML/JavaScript interaction requires a real compatible web surface or equivalent runtime. |
| Visualizations | Existing inline visualization documents remain interactive and inline; preserve sizing and storage. | Same embedded-document problem; static raster conversion is not parity. |
| Resources | PR/review links and manual associations persist; re-open refreshes metadata without changing review threads; switching existing tabs avoids duplicate views. | External integration, retained tab state and source ownership. |
| Scheduling | One-time and recurring rules, targets, prompt/files, enable/disable, run history/cancellation and resource tab representation. | Native recurrence/timezone/editor parity and durable background execution. |

## Keyboard and accessibility

`src/main/menu.ts` owns global bindings: Cmd/Ctrl+N new chat, Cmd/Ctrl+Shift+N new window, Cmd/Ctrl+K search; macOS Cmd+, settings; standard native About/Hide/Services/Quit/Edit/Window roles. Zoom Cmd/Ctrl+0, +, - uses 0.85/1/1.15/1.3/1.5 steps. Do not duplicate dispatch into two new chats.

Command palette: either Meta/Ctrl+K opens/toggles from any focus; Escape closes; arrows/Enter navigate/select. Query reset on close, 120 ms debounce for at least two trimmed characters; combines local/owner-scoped remote results, max 12, ordered descending time; MRU ring cap 10, visible recent cap 5, other chat cap 8. Search snippets preserve highlighted spans and event jump context.

Terminal Meta+F find; Meta+K clear; Meta/Ctrl+C copies and clears selection only when selected, otherwise remains terminal input; paste is bracketed-paste-safe. Search Escape closes, Enter advances. Browser Meta/Ctrl+F find and Escape close. Goal edit Meta/Ctrl+Enter submits. Annotation and prompt edits support Escape cancellation; IME composition must not accidentally submit. Resource launcher displays Cmd+P/Cmd+T/Ctrl+` hints, but these hints alone are not proof of wired bindings; use actual source handler inventory when porting.

All interactive elements require accessible labels, keyboard roving/focus return, full visible focus rings, selection behavior, reduced motion and localization. Default accessible semantics from Radix/cmdk/HTML must be replaced explicitly in native GPUI; reproducing pixels alone is insufficient.

## Theme and localized content

Six built-ins: Backchat Light/Dark, Workbench Light/Dark, Red Horizon Light, Rose Garden Light. Defaults are Backchat light/dark. Source `themes/THEME_SPEC.md`, `lib/theme-plugin.ts`, theme modules and bundled images are the contract. Full semantic token set originates in `@openma/common/brand` with Backchat overrides. Preserve preview colors, all theme assets, optional sidebar width, home hero/masthead/slogan/suggestion layout, localized text and composer width. Theme spec v1 rejects unknown versions, missing tokens, duplicate IDs, invalid bounds and executable content. Changing themes resets absent assets.

Language is system/en/zh-CN; preserve translation keys/copy from `lib/i18n.ts`. Font size and density are independent persisted settings. Custom plugin fields may change declarative home presentation within bounds but never interaction/focus order or core behavior.

## Validation obligations

Run the original E2E cases as behavioral specifications against equivalent native actions and actual production paths, not fixture injection alone. Original matrix covers 45 feature families × 7 harness fixtures; it is additional to account/cloud/projects/browser/scheduling/UI geometry cases and does not by itself prove live compatibility. Existing checked-in screenshots can establish source visual baselines, but do not prove current native output.

Required evidence includes real GPUI launch; light/dark + English/Chinese screenshots at normal and minimum window size; keyboard/IME/paste/drag tests; fresh and existing-data sessions; live adapter prompt/cancel/config/auth; streaming/replay/error/restart; terminal/browser/MCP App interaction; cross-session ownership; shutdown and recovery. Record each unsupported or untested item explicitly. As of this audit no native row is verified and no full-equivalence claim is warranted.

Protocol check note: official session-config-options documentation was reachable on 2026-11-06 and confirms preferring agent-provided config options, preserving order and in-turn updates. The `/protocol/v1` landing page failed through the web tool; specific protocol pages must still be checked before ACP-facing implementation. Source audit is secondary evidence for protocol semantics.
