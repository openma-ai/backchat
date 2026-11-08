//! Source: main/quit-coordinator.ts. A denied/failed prompt never stops work.
use gpui::{App, Global, PromptButton, PromptLevel, Window};

#[derive(Default)]
struct QuitState {
    pending: bool,
}
impl Global for QuitState {}

pub(crate) fn pending(cx: &App) -> bool {
    cx.has_global::<QuitState>() && cx.global::<QuitState>().pending
}

pub(crate) fn request(
    needs_confirmation: bool,
    zh: bool,
    window: Option<&mut Window>,
    cx: &mut App,
) {
    if pending(cx) {
        return;
    }
    if !needs_confirmation {
        cx.quit();
        return;
    }
    if !cx.has_global::<QuitState>() {
        cx.set_global(QuitState::default());
    }
    cx.global_mut::<QuitState>().pending = true;
    let message = if zh {
        "退出会终止 Backchat 正在本机执行的任务。"
    } else {
        "Quitting will terminate tasks running locally in Backchat."
    };
    let detail = if zh {
        "Backchat 托管的本机 Runner 和 Agent 进程将停止，正在执行的任务不会交接。独立 daemon 和云端任务不受影响。"
    } else {
        "Backchat's local runner and agent processes will stop. Running tasks will not be handed off. Independent daemons and cloud tasks are unaffected."
    };
    let answers = [
        PromptButton::cancel(if zh { "继续运行" } else { "Keep running" }),
        PromptButton::new(if zh {
            "终止任务并退出"
        } else {
            "Stop tasks and quit"
        }),
    ];
    let answer = if let Some(window) = window {
        window.prompt(PromptLevel::Warning, message, Some(detail), &answers, cx)
    } else {
        standalone_prompt(message, detail, answers, cx)
    };
    cx.spawn(async move |cx| {
        let approved = answer.await.ok() == Some(1);
        let _ = cx.update(|cx| {
            cx.global_mut::<QuitState>().pending = false;
            if approved {
                cx.quit();
            }
        });
    })
    .detach();
}

#[cfg(target_os = "macos")]
fn standalone_prompt(
    message: &str,
    detail: &str,
    answers: [PromptButton; 2],
    cx: &App,
) -> futures::channel::oneshot::Receiver<usize> {
    use objc::{class, msg_send, runtime::Object, sel, sel_impl};
    let message = message.to_owned();
    let detail = detail.to_owned();
    let (tx, rx) = futures::channel::oneshot::channel();
    // The modal loop runs on the native main thread without holding an App
    // borrow. A windowless Dock Quit therefore does not create a new chat UI.
    cx.foreground_executor().spawn(async move {
        unsafe fn string(s:&str)->*mut Object { unsafe {
            let value:*mut Object=msg_send![class!(NSString),alloc];
            let value:*mut Object=msg_send![value,initWithBytes:s.as_ptr() length:s.len() encoding:4usize];
            let value:*mut Object=msg_send![value,autorelease];value
        }}
        unsafe {
            let alert:*mut Object=msg_send![class!(NSAlert),new];
            let _:()=msg_send![alert,setAlertStyle:0usize];
            let _:()=msg_send![alert,setMessageText:string(&message)];
            let _:()=msg_send![alert,setInformativeText:string(&detail)];
            let first:*mut Object=msg_send![alert,addButtonWithTitle:string(answers[0].label())];
            let _: *mut Object=msg_send![alert,addButtonWithTitle:string(answers[1].label())];
            let _:()=msg_send![first,setKeyEquivalent:string("\u{1b}")];
            let window:*mut Object=msg_send![alert,window];
            let cell:*mut Object=msg_send![first,cell];
            let _:()=msg_send![window,setDefaultButtonCell:cell];
            let _:()=msg_send![window,setInitialFirstResponder:first];
            let keys=block::ConcreteBlock::new(move |event:*mut Object|->*mut Object{
                let target:*mut Object=msg_send![event,window];let key:u16=msg_send![event,keyCode];
                if target==window && key==53 {let _:()=msg_send![first,performClick:std::ptr::null_mut::<Object>()];std::ptr::null_mut()} else {event}
            }).copy();
            let monitor:*mut Object=msg_send![class!(NSEvent),addLocalMonitorForEventsMatchingMask:(1u64<<10) handler:keys];
            let reply:isize=msg_send![alert,runModal];
            let _:()=msg_send![class!(NSEvent),removeMonitor:monitor];
            let _:()=msg_send![alert,release];
            if (1000..1002).contains(&reply) { let _=tx.send((reply-1000)as usize); }
        }
    }).detach();
    rx
}
#[cfg(not(target_os = "macos"))]
fn standalone_prompt(
    _: &str,
    _: &str,
    _: [PromptButton; 2],
    _: &App,
) -> futures::channel::oneshot::Receiver<usize> {
    let (tx, rx) = futures::channel::oneshot::channel();
    drop(tx);
    rx
}
