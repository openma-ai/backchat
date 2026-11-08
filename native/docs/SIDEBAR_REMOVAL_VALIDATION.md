# Project and workspace removal

The GUI contracts are `src/main/ipc.ts` ProjectDelete and WorkspaceDelete, `control/handlers.ts` disposeProjectSessions/removeWorkspaceStoppingSessions, and SessionManager.stopForRemoval/dispose. CLI project.remove additionally deletes managed worktrees; GUI Remove project does not. `core::sidebar_removal` keeps these distinct.

- Workspace deletion first checks the original dirty/live/external restrictions. Refusal does not cancel or archive attached sessions.
- Attached sessions are processed sequentially. The runtime actor stops queue progression, cancels the active prompt, answers pending asks, and waits for its authoritative response up to3s. It then follows the pinned common disposal capability: best-effort session/close when advertised, then terminates its owned process and terminals. No pending prompt/restart is replayed.
- The service waits for disposal and the process-owned persistence barrier before soft-archiving each session. Conversation history remains.
- Workspace deletion then removes its managed checkout and workspace row (linked checkout rules remain in WorkspaceService).
- Project removal stops project/workspace-associated sessions, awaits ProjectWork.remove, and deletes project metadata. Physical managed worktrees and dirty files remain, including if the project view no longer references them.

Official ACP v1 prompt-turn/cancellation/session-setup documentation was consulted on2026-11-06. The3s graceful-removal interval and GUI/CLI difference come from the original application; they are not new protocol requirements. The actor preserves lifecycle I1/I5: only the prompt response closes its turn during the grace period.

Three real-process/repository tests pass in `migration/sidebar-removal-tests.log` (`runtime_restart_contract`, test-fixtures enabled): delayed cancel response before process disposal plus ignored cancel3s fallback/no queued replay; dirty-workspace refusal preserving a running prompt followed by clean checkout removal/archive; GUI project removal preserving dirty physical worktree and archived history. These are backend contracts; actual native menu/dialog acceptance is recorded by the sidebar UI validation separately.
