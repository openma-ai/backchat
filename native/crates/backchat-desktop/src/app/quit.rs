//! Original main/index.ts QuitCoordinator: confirmation precedes any cleanup.
use super::*;
impl Backchat {
    pub(crate) fn request_quit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let needs_confirmation = self
            .runtime
            .as_ref()
            .is_some_and(|r| r.sender().has_local_processes())
            || self
                .openma
                .runner
                .as_ref()
                .is_some_and(|r| r.state()["hosting"] == "backchat");
        let zh = self.tr("en", "zh") == "zh";
        crate::quit_coordinator::request(needs_confirmation, zh, Some(w), cx);
    }

    pub(crate) fn dispose_window_work(&mut self, cx: &mut Context<Self>) {
        self.terminal_panel.stop_all(cx);
        self.side_chats.stop_terminals(cx);
        crate::openma_services::stop_process_services(&self.root);
    }
}
