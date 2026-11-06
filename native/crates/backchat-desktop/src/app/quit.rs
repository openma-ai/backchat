//! Original main/index.ts QuitCoordinator: confirmation precedes any cleanup.
use super::*;
impl Backchat {
    pub(super) fn request_quit(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.quit_requested {
            return;
        }
        let needs_confirmation = self
            .runtime
            .as_ref()
            .is_some_and(|r| r.sender().has_local_processes())
            || self
                .openma
                .runner
                .as_ref()
                .is_some_and(|r| r.state()["hosting"] == "backchat");
        if !needs_confirmation {
            cx.quit();
            return;
        }
        self.quit_requested = true;
        let answer=w.prompt(PromptLevel::Warning,self.tr("Quitting will terminate tasks running locally in Backchat.","退出会终止 Backchat 正在本机执行的任务。"),Some(self.tr("Backchat's local runner and agent processes will stop. Running tasks will not be handed off. Independent daemons and cloud tasks are unaffected.","Backchat 托管的本机 Runner 和 Agent 进程将停止，正在执行的任务不会交接。独立 daemon 和云端任务不受影响。")),&[self.tr("Keep running","继续运行"),self.tr("Stop tasks and quit","终止任务并退出")],cx);
        cx.spawn(async move |weak, cx| {
            let approved = answer.await.ok() == Some(1);
            weak.update(cx, |s, cx| {
                s.quit_requested = false;
                if approved { cx.quit() } else { cx.notify() }
            })
            .ok();
        })
        .detach();
    }
    pub(crate) fn dispose_window_work(&mut self, cx: &mut Context<Self>) {
        self.terminal_panel.stop_all(cx);
        self.side_chats.stop_terminals(cx);
        if let Some(tasks) = &self.openma.tasks {
            tasks.close();
        }
        if let Some(runner) = &self.openma.runner {
            runner.stop();
        }
        if let Some(account) = &self.openma.account {
            account.cancel_login();
        }
    }
}
