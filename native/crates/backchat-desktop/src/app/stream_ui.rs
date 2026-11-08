//! Per-surface presentation pacing; canonical text and turn boundaries are never
//! delayed. Like ChatTurn, only the last live timeline item owns a pacer.
use super::*;
use super::stream_pacer::StreamTextPacer;
use std::{cell::RefCell,time::Instant};
struct StreamSurface {
    source: String,
    visible: String,
    pacer: StreamTextPacer,
    render_cost: f64,
    session: String,
    turn: String,
    scope: Option<crate::selection::Scope>,
}
pub(super) struct StreamUi {
    origin: Instant,
    surfaces: RefCell<HashMap<String, StreamSurface>>,
    mounted: RefCell<HashSet<String>>,
}
impl Default for StreamUi {
    fn default()->Self {Self {origin:Instant::now(),surfaces:Default::default(),mounted:Default::default()}}
}
impl StreamUi {
    fn now(&self)->f64 {self.origin.elapsed().as_secs_f64()*1000.}
    fn display(&self,key:&str,text:&str,live:bool)->String {
        self.display_at(key,text,live,self.now())
    }
    fn display_at(&self,key:&str,text:&str,live:bool,now:f64)->String {
        let mut surfaces=self.surfaces.borrow_mut();
        if !live {
            if let Some(mut surface)=surfaces.remove(key) {
                // Unmount flushes the parser before the complete renderer takes
                // over. The complete source, not the reveal queue, is authority.
                surface.pacer.flush(now,|_|0.);
                surface.pacer.dispose(now);
            }
            return text.into();
        }
        let surface=surfaces.entry(key.into()).or_insert_with(||StreamSurface {
            source:String::new(),visible:String::new(),pacer:StreamTextPacer::new(now),render_cost:0.,session:String::new(),turn:String::new(),scope:None,
        });
        if !text.starts_with(&surface.source) {
            surface.pacer.dispose(now);
            surface.source.clear();surface.visible.clear();surface.pacer=StreamTextPacer::new(now);
        }
        if text.len()>surface.source.len() {
            let suffix=&text[surface.source.len()..];
            let cost=surface.render_cost;
            surface.pacer.enqueue(suffix,now,|chunk|{surface.visible.push_str(chunk);cost});
            surface.source=text.into();
        }
        surface.visible.clone()
    }
    fn tick(&self)->bool {self.tick_at(self.now())}
    fn tick_at(&self,now:f64)->bool {
        let mut surfaces=self.surfaces.borrow_mut();let mut changed=false;
        for surface in surfaces.values_mut() {
            if surface.pacer.scheduled().is_some_and(|s|s.deadline_ms<=now+1.) {
                let cost=surface.render_cost;
                surface.pacer.tick(now,|chunk|{surface.visible.push_str(chunk);changed=true;cost});
            }
        }
        changed
    }
}
impl Backchat {
    pub(super) fn begin_stream_frame(&self, w:&Window, cx:&mut Context<Self>) {
        self.stream_ui.mounted.borrow_mut().clear();
        let weak=cx.entity().downgrade();
        w.defer(cx, move |_,cx| { let _=weak.update(cx,|view,_| {
            let mounted=view.stream_ui.mounted.borrow();
            view.stream_ui.surfaces.borrow_mut().retain(|key,surface| {
                let retain=mounted.contains(key);
                if !retain { if let Some(scope)=&surface.scope {crate::markdown::release_stream(scope);} }
                retain
            });
        }); });
    }
    pub(super) fn poll_stream_text(&mut self,cx:&mut Context<Self>) {
        let visible=self.visible_history_sessions();
        self.transcript_ui.processes.borrow_mut().retain(|_,state| visible.contains(&state.session));
        self.stream_ui.surfaces.borrow_mut().retain(|_,surface| {
            let retain = visible.contains(&surface.session) && self.chats.get(&surface.session)
                .and_then(|chat|chat.turn_meta.get(&surface.turn)).is_some_and(|meta|meta.status=="running");
            if !retain { if let Some(scope)=&surface.scope { crate::markdown::release_stream(scope); } }
            retain
        });
        if self.stream_ui.tick() {cx.notify();}
    }
    pub(super) fn render_stream_markdown(&self,session:&str,scope:&crate::selection::Scope,text:&str,live:bool,cx:&Context<Self>)->Div {
        let key=format!("{session}:{}:{}",scope.turn,scope.surface);
        if live {self.stream_ui.mounted.borrow_mut().insert(key.clone());}
        let visible=self.stream_ui.display(&key,text,live);
        let started=Instant::now();
        // Original ChatTurn mounts StreamingMarkdown for the live surface.
        // Inline visualization directives are interpreted only by the settled
        // StreamdownText branch, never while an incomplete directive is arriving.
        let rendered=if live {
            let cwd=self.sessions.iter().find(|s|s.id==session).map(|s|PathBuf::from(&s.cwd)).unwrap_or_else(||self.cwd.clone());
            crate::markdown::render_streaming(&visible,self.theme,Some(&cwd),scope)
        } else {
            crate::markdown::release_stream(scope);
            let style=if scope.surface.starts_with("thought-") {crate::markdown::MarkdownStyle::Thought} else {crate::markdown::MarkdownStyle::Assistant};
            self.render_visualized_markdown_styled(session,&scope.surface,&visible,Some(scope),style,cx)
        };
        if let Some(surface)=self.stream_ui.surfaces.borrow_mut().get_mut(&key) {
            // GPUI layout runs later; feed the measured synchronous Markdown/
            // element construction cost into the next write's scheduling.
            surface.render_cost=started.elapsed().as_secs_f64()*1000.;
            surface.session=session.into();surface.turn=scope.turn.clone();
            surface.scope=Some(scope.clone());
        }
        rendered
    }
    pub(crate) fn stream_test_snapshot(&self)->Value {
        json!(self.stream_ui.surfaces.borrow().iter().map(|(key,s)|json!({"key":key,"source":s.source,"visible":s.visible,"pendingUtf16":s.pacer.pending_units(),"renderCost":s.render_cost})).collect::<Vec<_>>())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn live_replay_paces_but_completion_never_waits_for_animation() {
        let ui=StreamUi::default();let source="abcdefghij世界🦀".repeat(50);
        let first=ui.display_at("answer",&source,true,0.);
        assert!(!first.is_empty() && first.len()<source.len());
        assert_eq!(ui.surfaces.borrow()["answer"].source,source);
        assert!(ui.tick_at(16.));
        assert!(ui.display_at("answer",&source,true,16.).len()>first.len());
        assert_eq!(ui.display_at("answer",&source,false,17.),source);
        assert!(ui.surfaces.borrow().is_empty());
    }
    #[::core::prelude::v1::test]
    fn append_and_replacement_keep_surfaces_independent_and_lossless() {
        let ui=StreamUi::default();let first="hello🦀 ".repeat(50);
        ui.display_at("a",&first,true,0.);ui.display_at("b","other",true,0.);
        let updated=format!("{first}new 中文");ui.display_at("a",&updated,true,20.);
        for ms in (32..5000).step_by(16) {ui.tick_at(ms as f64);}
        assert_eq!(ui.display_at("a",&updated,true,5000.),updated);
        assert_eq!(ui.display_at("a","replacement",true,5001.),"replacement");
        assert_eq!(ui.display_at("b","other",true,5001.),"other");
    }
}
