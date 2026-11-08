//! Native equivalents of HistoryPager and offscreen conversation containment.
//! Text and turn models stay alive when their measured layout is outside the view.
use super::*;
use std::{cell::RefCell, rc::Rc};
use backchat_core::storage::{HistoryPageOptions, PersistedEvent};
const HISTORY_PAGE_ROWS: usize = 1600;

#[derive(Default)]
pub(super) struct HistoryPage {
    pub rows: Vec<PersistedEvent>,
    pub has_more: bool,
    pub initial: bool,
    pub loading: bool,
    pub error: Option<String>,
    receiver: Option<std::sync::mpsc::Receiver<Result<Vec<PersistedEvent>, String>>>,
}

struct PrependAnchor {
    session: String,
    turn: Option<String>,
    offset: Pixels,
    previous_top: Pixels,
    previous_height: Pixels,
    frames: usize,
    geometry_frame: usize,
    paragraph: Option<(String, String, Pixels)>,
}

struct HistoryRecovery {
    captured_ids: Vec<String>,
    receiver: std::sync::mpsc::Receiver<backchat_core::runtime::RuntimeStatus>,
    requested: std::time::Instant,
}

/// Reconcile only the materialized history snapshot. A prompt sent while the
/// process query is in flight must not be cancelled by the older response.
fn reconcile_history_runtime(chat: &mut Chat, captured: &[String], active: &[String]) {
    for id in captured {
        if active.contains(id) || chat.queued_ids.contains(id)
            || chat.queued.iter().any(|(queued,_)| queued == id) { continue; }
        let Some(meta) = chat.turn_meta.get_mut(id) else { continue; };
        if !matches!(meta.status.as_str(), "running" | "pending") { continue; }
        meta.status = "cancelled".into();
        meta.stop_reason = "interrupted".into();
        meta.ended = meta.ended.or(Some(meta.started));
        meta.error = None;
    }
}

#[derive(Clone)]
pub(super) struct TurnBounds {
    pub bounds: Bounds<Pixels>,
    pub scroll: Point<Pixels>,
    pub viewport_width: Pixels,
    pub style: u64,
    pub frame: usize,
}

#[derive(Default)]
pub(super) struct HistoryGeometry {
    pub turns: HashMap<(String, String), TurnBounds>,
    pub rendered: HashMap<String, usize>,
    pub skipped: HashMap<String, usize>,
    pub frame: usize,
}

#[derive(Clone, Copy)]
struct ScrollMemory {
    from_bottom: Pixels,
}

struct DisclosureAnchor { key: String, top: Pixels, started: std::time::Instant, frame: usize }
#[derive(Clone, Copy)]
struct DisclosureSlack { value: Pixels, frame: usize }
#[derive(Default)]
pub(super) struct HistoryUi {
    disclosures: HashMap<String, DisclosureAnchor>,
    disclosure_slack: HashMap<String, DisclosureSlack>,
    pub geometry: Rc<RefCell<HistoryGeometry>>,
    pub pages: HashMap<String, HistoryPage>,
    recovery: HashMap<String, HistoryRecovery>,
    memory: HashMap<String, ScrollMemory>,
    pub(super) active: String,
    user_scrolled: bool,
    settle: Option<(std::time::Instant, Pixels)>,
    last_height: Pixels,
    stable_frames: usize,
    prepend: Option<PrependAnchor>,
    auxiliary: HashMap<String, AuxiliaryPane>,
}

impl Backchat {
    pub(super) fn disclosure_slack(&self, session: &str) -> Pixels {
        self.history_ui.disclosure_slack.get(session).map_or(px(0.), |slack| slack.value)
    }
    pub(super) fn begin_disclosure_anchor(&mut self, session: &str, key: &str, cx: &mut Context<Self>) {
        let Some(bounds)=self.accessibility.control_bounds(key) else { return };
        let Some(scroll)=self.transcript_scroll(session) else { return };
        self.cancel_transcript_scroll();
        if self.active==session && !self.is_pair() {
            self.follow=false;self.history_ui.user_scrolled=true;self.history_ui.settle=None;self.history_ui.prepend=None;
        } else {
            let pane=self.history_ui.auxiliary.entry(session.into()).or_insert_with(|| AuxiliaryPane::enter(px(0.),scroll.clone()));
            pane.following=false;pane.user_scrolled=true;pane.user_scroll_pending=false;pane.settle=None;pane.prepend=None;
        }
        let frame=self.history_ui.geometry.borrow().frame;
        self.history_ui.disclosures.insert(session.into(),DisclosureAnchor {key:key.into(),top:bounds.top(),started:std::time::Instant::now(),frame});
        // Source utils.ts escape buffer: one pixel beyond stick-to-bottom's70px band.
        if scroll.max_offset().height+scroll.offset().y<=px(70.) {
            let previous=self.disclosure_slack(session);
            self.history_ui.disclosure_slack.insert(session.into(),DisclosureSlack {value:previous.max(px(71.)),frame});
        }
        cx.notify();
    }
    fn poll_disclosure_anchors(&mut self, cx: &mut Context<Self>) {
        let visible=self.visible_history_sessions();
        self.history_ui.disclosures.retain(|session,_|visible.contains(session));
        self.history_ui.disclosure_slack.retain(|session,_|visible.contains(session));
        let frame=self.history_ui.geometry.borrow().frame;
        for session in visible {
            let Some(scroll)=self.transcript_scroll(&session) else { continue };
            let applied=self.disclosure_slack(&session);
            let max=scroll.max_offset().height;
            let real_max=max-applied;
            if let Some(mut anchor)=self.history_ui.disclosures.remove(&session) {
                if frame<=anchor.frame {self.history_ui.disclosures.insert(session,anchor);continue;}
                anchor.frame=frame;
                let elapsed=anchor.started.elapsed();
                let active=elapsed<Duration::from_millis(400);
                let delta=self.accessibility.control_bounds(&anchor.key).map_or(px(0.),|bounds|bounds.top()-anchor.top);
                let desired=(-scroll.offset().y+delta).max(px(0.));
                let needed=(desired-real_max).max(px(0.));
                let buffer=if active && (applied>px(0.) || max-desired<=px(70.)) {px(71.)}else{px(0.)};
                let next=needed+buffer;
                if (next-applied).abs()>px(0.5) {
                    if next>px(0.5) {self.history_ui.disclosure_slack.insert(session.clone(),DisclosureSlack{value:next,frame});}
                    else {self.history_ui.disclosure_slack.remove(&session);}
                    cx.notify();
                }
                if delta.abs()>px(0.5) {scroll.set_offset(point(scroll.offset().x,-desired));cx.notify();}
                if active {self.history_ui.disclosures.insert(session,anchor);cx.notify();}
            } else if let Some(slack)=self.history_ui.disclosure_slack.get(&session).copied().filter(|slack|frame>slack.frame) {
                let needed=(-scroll.offset().y-real_max).max(px(0.));
                if (needed-slack.value).abs()>px(0.5) {
                    if needed>px(0.5) {self.history_ui.disclosure_slack.insert(session,DisclosureSlack{value:needed,frame});}
                    else {self.history_ui.disclosure_slack.remove(&session);}
                    cx.notify();
                }
            }
        }
    }
    pub(super) fn transcript_scroll(&self, session: &str) -> Option<ScrollHandle> {
        if self.active == session && !self.is_pair() {
            Some(self.scroll.clone())
        } else {
            self.pair_ui.scroll.get(session).cloned().or_else(||self.side_chats.scroll_handle(session))
        }
    }

    pub(super) fn history_style_key(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.theme.id().hash(&mut h);
        self.zoom.to_bits().hash(&mut h);
        let mut expanded = self.expanded.iter().collect::<Vec<_>>();
        expanded.sort();
        expanded.hash(&mut h);
        self.config["appearance"].to_string().hash(&mut h);
        h.finish()
    }

    pub(super) fn history_leave(&mut self) {
        if !self.history_ui.active.is_empty() && self.history_ui.user_scrolled {
            let distance = (self.scroll.max_offset().height + self.scroll.offset().y).max(px(0.));
            self.history_ui.memory.insert(
                self.history_ui.active.clone(),
                ScrollMemory { from_bottom: if distance <= px(8.) { px(0.) } else { distance } },
            );
        }
        self.history_ui.settle = None;
        self.history_ui.active.clear();
    }

    pub(super) fn history_enter(&mut self, session: &str) {
        self.history_leave();
        self.history_ui.active = session.into();
        self.history_ui.user_scrolled = false;
        let distance = self.history_ui.memory.get(session).map_or(px(0.), |m| m.from_bottom);
        self.follow = distance == px(0.);
        self.history_ui.stable_frames = 0;
        self.history_ui.settle = Some((std::time::Instant::now(), distance));
        if self.follow { self.scroll.scroll_to_bottom(); }
    }

    pub(super) fn history_user_scroll(&mut self, cx: &mut Context<Self>) {
        self.cancel_transcript_scroll();
        self.history_ui.user_scrolled = true;
        self.history_ui.settle = None;
        self.history_ui.prepend = None;
        // A real wheel/key action owns the viewport immediately, as in HistoryPager.
        self.follow = false;
        cx.notify();
    }

    pub(super) fn poll_history(&mut self, cx: &mut Context<Self>) {
        self.poll_history_pages(cx);
        self.poll_history_recovery(cx);
        self.poll_disclosure_anchors(cx);
        self.poll_auxiliary_history(cx);
        if self.page != Page::Chat || self.is_pair() { return; }
        if let Some(jump) = self.search_ui.jump.as_mut().filter(|j|j.pending && j.session==self.active && !j.turn.is_empty()) {
            let row=self.history_ui.geometry.borrow().turns.get(&(jump.session.clone(),jump.turn.clone())).cloned();
            if let Some(row)=row.filter(|r|r.frame>jump.after_frame) {
                let viewport=self.scroll.bounds();
                let top=row.bounds.top()+self.scroll.offset().y-row.scroll.y;
                let target=self.scroll.offset().y-(top-viewport.top()-(viewport.size.height-row.bounds.size.height)/2.);
                let session=jump.session.clone();
                self.history_ui.settle=None;self.history_ui.prepend=None;self.follow=false;
                jump.pending=false;jump.highlighted_at=Some(std::time::Instant::now());
                self.start_transcript_scroll(&session,target.min(px(0.)),true,cx);cx.notify();
            }
        }
        if let Some(mut anchor) = self.history_ui.prepend.take() {
            if anchor.session == self.active {
                let found = anchor.turn.as_ref().and_then(|turn| self.history_ui.geometry.borrow()
                    .turns.get(&(anchor.session.clone(), turn.clone())).cloned());
                let frame = found.as_ref().map_or(self.history_ui.geometry.borrow().frame,|row|row.frame);
                if frame > anchor.geometry_frame {
                let paragraph = anchor.paragraph.as_ref().and_then(|(key,text,offset)|
                    self.transcript_ui.selection.borrow().restore_viewport_anchor(&anchor.session,key,text)
                        .map(|bounds| (bounds,*offset)));
                let target = if let Some((bounds,offset)) = paragraph {
                    self.scroll.offset().y - (bounds.top() - self.scroll.bounds().top() - offset)
                } else if let Some(row) = found {
                    self.scroll.offset().y - (row.bounds.top() + self.scroll.offset().y
                        - row.scroll.y - self.scroll.bounds().top() - anchor.offset)
                } else { -(anchor.previous_top + self.scroll.max_offset().height - anchor.previous_height) };
                self.scroll.set_offset(point(self.scroll.offset().x, target.min(px(0.))));
                anchor.frames += 1;
                anchor.geometry_frame = frame;
                }
                if anchor.frames < 3 { self.history_ui.prepend = Some(anchor); }
                cx.notify();
            }
        }
        if self.history_ui.settle.is_none() && self.history_ui.prepend.is_none() {
            let page = self.history_ui.pages.get(&self.active);
            if page.is_some_and(|p| p.has_more && !p.loading && p.error.is_none())
                && (-self.scroll.offset().y <= px(320.) || self.scroll.max_offset().height <= px(320.))
                && self.scroll.bounds().size.height > px(0.)
            { self.request_older_history(cx); }
        }
        let Some((started, distance)) = self.history_ui.settle else { return; };
        let height = self.scroll.max_offset().height;
        if height == self.history_ui.last_height { self.history_ui.stable_frames += 1; }
        else { self.history_ui.stable_frames = 0; self.history_ui.last_height = height; }
        let target = -(height - distance).max(px(0.));
        if (self.scroll.offset().y - target).abs() > px(1.) {
            self.scroll.set_offset(point(self.scroll.offset().x, target));
            cx.notify();
        }
        let elapsed = started.elapsed();
        if elapsed >= Duration::from_millis(1500)
            || (elapsed >= Duration::from_millis(300) && self.history_ui.stable_frames >= 6)
        { self.history_ui.settle = None; }
    }

    pub(super) fn inspect_history_runtime(&mut self, id: &str) {
        // Local runtime absence is never evidence about an OpenMA task.
        if self.openma.drafts.contains_key(id) || self.openma.snapshots.contains_key(id)
            || self.openma.rows.iter().any(|row| row["id"] == id) { return; }
        let Some(runtime) = &self.runtime else { return; };
        let captured_ids = self.chats.get(id).map(|chat| chat.turn_meta.keys().cloned().collect::<Vec<_>>()).unwrap_or_default();
        if captured_ids.is_empty() { return; }
        match runtime.sender().inspect_status(id) {
            Ok(receiver) => { self.history_ui.recovery.insert(id.into(), HistoryRecovery {
                captured_ids, receiver, requested: std::time::Instant::now(),
            }); }
            Err(error) => self.notice = Some(format!("Could not check conversation runtime: {error:#}")),
        }
    }

    fn poll_history_recovery(&mut self, cx: &mut Context<Self>) {
        let completed = self.history_ui.recovery.iter().filter_map(|(id, recovery)| {
            match recovery.receiver.try_recv() {
                Ok(status) => Some((id.clone(), Ok(status))),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Some((id.clone(), Err("Runtime status connection closed"))),
                Err(std::sync::mpsc::TryRecvError::Empty) if recovery.requested.elapsed() > Duration::from_secs(10) => Some((id.clone(), Err("Runtime status timed out"))),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
            }
        }).collect::<Vec<_>>();
        for (id, result) in completed {
            let recovery = self.history_ui.recovery.remove(&id).unwrap();
            match result {
                Ok(status) => if let Some(chat) = self.chats.get_mut(&id) {
                    reconcile_history_runtime(chat, &recovery.captured_ids, &status.active_turn_ids);
                },
                // I7: query failure is unknown, never permission to settle work.
                Err(error) => self.notice = Some(error.into()),
            }
            cx.notify();
        }
    }

    pub(super) fn open_history_window(&mut self, id: &str, cx: &mut Context<Self>) {
        if self.chats.get(id).is_some_and(|chat| chat.history_loaded) && self.history_ui.pages.contains_key(id) { return; }
        if self.history_ui.pages.get(id).is_some_and(|p| p.loading) { return; }
        self.chats.entry(id.into()).or_default();
        self.start_history_request(id, None, cx);
    }

    fn start_history_request(&mut self, id: &str, before: Option<i64>, cx: &mut Context<Self>) {
        let page = self.history_ui.pages.entry(id.into()).or_default();
        if page.loading { return; }
        let (tx, rx) = std::sync::mpsc::channel();
        page.loading = true;
        page.initial = before.is_none();
        page.error = None;
        page.receiver = Some(rx);
        let database = self.root.join("sessions.db");
        let session = id.to_string();
        let gate = (std::env::var("BACKCHAT_TEST_HOOKS").as_deref() == Ok("1"))
            .then(|| self.root.join(if before.is_some() { "native-test-older-history-gate" } else { "native-test-initial-history-gate" }));
        std::thread::spawn(move || {
            if let Some(gate) = gate {
                while gate.exists() { std::thread::sleep(Duration::from_millis(20)); }
            }
            let result = SessionStore::open(database).and_then(|store| store.load_history_page(
                &session, &HistoryPageOptions { before_seq: before, limit: Some(HISTORY_PAGE_ROWS) },
            )).map_err(|e| format!("{e:#}"));
            let _ = tx.send(result);
        });
        cx.notify();
    }

    fn capture_prepend_anchor_for(&self, session: &str, scroll: &ScrollHandle) -> PrependAnchor {
        let viewport = scroll.bounds();
        let offset = scroll.offset();
        let geometry = self.history_ui.geometry.borrow();
        let session_id = session;
        let row = geometry.turns.iter().filter(|((session,_),bounds)| {
            let y = bounds.bounds.top() + offset.y - bounds.scroll.y;
            session.as_str() == session_id && y + bounds.bounds.size.height > viewport.top() && y < viewport.bottom()
        }).min_by(|a,b| a.1.bounds.top().partial_cmp(&b.1.bounds.top()).unwrap_or(std::cmp::Ordering::Equal));
        PrependAnchor { session: session.into(), turn: row.map(|((_,t),_)| t.clone()),
            offset: row.map_or(px(0.), |(_,b)| b.bounds.top() + offset.y - b.scroll.y - viewport.top()),
            previous_top: -offset.y, previous_height: scroll.max_offset().height, frames: 0, geometry_frame: geometry.frame,
            paragraph: self.transcript_ui.selection.borrow().capture_viewport_anchor(session,viewport) }
    }

    pub(super) fn request_older_history(&mut self, cx: &mut Context<Self>) {
        self.request_older_history_for(&self.active.clone(),cx);
    }

    fn history_source_for<'a>(&'a self,id:&'a str)->String {
        if self.history_ui.pages.get(id).is_some_and(|p|p.has_more || p.loading || p.error.is_some()) { return id.into(); }
        if let Some(parent)=self.inherited_history_parent(id) {
            if self.history_ui.pages.get(&parent).is_some_and(|p|p.has_more || p.loading || p.error.is_some()) { return parent; }
        }
        id.into()
    }

    fn request_older_history_for(&mut self, id: &str, cx: &mut Context<Self>) {
        let source=self.history_source_for(id);
        let Some(page) = self.history_ui.pages.get(&source) else { return; };
        if page.loading || !page.has_more { return; }
        let Some(before) = page.rows.first().map(|r|r.seq) else { return; };
        if id == self.active && !self.is_pair() { self.follow = false; }
        if let Some(pane) = self.history_ui.auxiliary.get_mut(id) { pane.following = false; }
        self.start_history_request(&source, Some(before), cx);
    }

    fn poll_history_pages(&mut self, cx: &mut Context<Self>) {
        let completed = self.history_ui.pages.iter().filter_map(|(id,p)| {
            p.receiver.as_ref().and_then(|rx| match rx.try_recv() {
                Ok(value) => Some((id.clone(), value)),
                Err(std::sync::mpsc::TryRecvError::Disconnected) => Some((id.clone(),Err("History reader stopped unexpectedly".into()))),
                Err(std::sync::mpsc::TryRecvError::Empty) => None,
            })
        }).collect::<Vec<_>>();
        for (id, result) in completed {
            let initial = self.history_ui.pages[&id].initial;
            let main = self.active == id && !self.is_pair();
            let anchors = if !initial && result.is_ok() {
                self.visible_history_sessions().into_iter().filter(|session|*session==id || self.inherited_history_parent(session).as_deref()==Some(&id))
                    .filter_map(|session|self.transcript_scroll(&session).map(|scroll| {
                        let anchor=self.capture_prepend_anchor_for(&session,&scroll);(session,anchor)
                    })).collect::<Vec<_>>()
            } else { vec![] };
            let page = self.history_ui.pages.get_mut(&id).unwrap();
            page.receiver = None;
            page.loading = false;
            match result {
                Err(error) => { page.error = Some(error); }
                Ok(mut rows) => {
                    page.has_more = rows.len() >= HISTORY_PAGE_ROWS;
                    if initial { page.rows = rows; }
                    else {
                        rows.append(&mut page.rows);
                        rows.sort_by_key(|r|r.seq);
                        rows.dedup_by_key(|r|r.seq);
                        page.rows = rows;
                    }
                    let chat = self.chats.entry(id.clone()).or_default();
                    chat.history_loaded = false;
                    hydrate_history(chat, &page.rows);
                    if initial && main {
                        self.history_ui.settle = Some((std::time::Instant::now(),
                            self.history_ui.memory.get(&id).map_or(px(0.), |m| m.from_bottom)));
                    }
                    for (session,anchor) in anchors {
                        if session==self.active && !self.is_pair() { self.history_ui.prepend=Some(anchor); }
                        else if let Some(pane)=self.history_ui.auxiliary.get_mut(&session) { pane.prepend=Some(anchor); }
                    }
                    if initial {
                        if let Some(pane) = self.history_ui.auxiliary.get_mut(&id) {
                            if !pane.user_scrolled { pane.settle = Some((std::time::Instant::now(),self.history_ui.memory.get(&id).map_or(px(0.),|m|m.from_bottom))); }
                        }
                    }
                    self.side_history_materialized(&id);
                    self.inspect_history_runtime(&id);
                }
            }
            cx.notify();
        }
    }

    pub(super) fn render_history_status(&self, cx: &Context<Self>) -> Option<AnyElement> {
        self.render_history_status_for(&self.active,cx)
    }

    pub(super) fn render_history_status_for(&self, id: &str, cx: &Context<Self>) -> Option<AnyElement> {
        let source=self.history_source_for(id);
        let page = self.history_ui.pages.get(&source)?;
        let pending = if id == self.active && !self.is_pair() { self.history_ui.prepend.is_some() }
            else { self.history_ui.auxiliary.get(id).is_some_and(|p|p.prepend.is_some()) };
        let content = if let Some(error) = &page.error {
            let session=source.clone();
            div().rounded_full().bg(self.theme.panel).text_color(self.theme.danger).px_3().py_1()
                .flex().gap_2().child(error.clone())
                .child(self.button(format!("history-retry-{id}"), self.tr("Retry", "重试"))
                    .on_click(cx.listener(move |s,_,_,cx| {
                        let initial=s.history_ui.pages.get(&session).is_some_and(|p|p.initial);
                        if initial { s.start_history_request(&session,None,cx); }
                        else { s.request_older_history_for(&session,cx); }
                    })))
        } else if (!page.initial && page.loading) || pending {
            div().h(px(32.)).rounded_full().border_1().border_color(self.theme.border).bg(self.theme.panel)
                .px_3().flex().items_center().text_size(px(12.)).text_color(self.theme.muted)
                .child(self.tr("Loading earlier messages…", "正在加载更早的消息…"))
        } else { return None; };
        Some(div().absolute().top(px(12.)).left_0().right_0().flex().justify_center().child(content).into_any_element())
    }

    pub(crate) fn history_test_snapshot(&self) -> Value {
        let g = self.history_ui.geometry.borrow();
        let auxiliary=self.history_ui.auxiliary.iter().filter_map(|(id,pane)| {
            let scroll=self.transcript_scroll(id)?;
            Some((id.clone(),json!({"offset":f32::from(scroll.offset().y),"maxOffset":f32::from(scroll.max_offset().height),
                "viewport":{"x":f32::from(scroll.bounds().left()),"y":f32::from(scroll.bounds().top()),"width":f32::from(scroll.bounds().size.width),"height":f32::from(scroll.bounds().size.height)},
                "follow":pane.following,"settling":pane.settle.is_some(),"prepending":pane.prepend.is_some(),
                "rendered":g.rendered.get(id),"skipped":g.skipped.get(id),
                "visibleParagraph":self.transcript_ui.selection.borrow().capture_viewport_anchor(id,scroll.bounds()).map(|(key,text,offset)|json!({"key":key,"text":text,"offset":f32::from(offset)})),
                "page":self.history_ui.pages.get(id).map(|p|json!({"rows":p.rows.len(),"oldestSeq":p.rows.first().map(|r|r.seq),"hasMore":p.has_more,"loading":p.loading,"initial":p.initial,"error":p.error}))})))
        }).collect::<serde_json::Map<String,Value>>();
        json!({"searchJump":self.search_ui.jump.as_ref().map(|j|json!({"session":j.session,"turn":j.turn,"seq":j.seq,"pending":j.pending,"query":j.query,"highlight":self.search_turn_highlight(&j.session,&j.turn)})),"disclosureSlack":f32::from(self.disclosure_slack(&self.active)),"disclosureAnchors":self.history_ui.disclosures.keys().collect::<Vec<_>>(),"auxiliary":auxiliary,"visibleSessions":self.visible_history_sessions(),"session":self.active,"offset":f32::from(self.scroll.offset().y),
            "maxOffset":f32::from(self.scroll.max_offset().height),
            "viewport":{"x":f32::from(self.scroll.bounds().left()),"y":f32::from(self.scroll.bounds().top()),"width":f32::from(self.scroll.bounds().size.width),"height":f32::from(self.scroll.bounds().size.height)},
            "rendered":g.rendered.get(&self.active),"skipped":g.skipped.get(&self.active),
            "follow":self.follow,"settling":self.history_ui.settle.is_some(),
            "turnState":self.chats.get(&self.active).map(|chat|chat.turn_meta.iter().map(|(id,m)|(id.clone(),json!({"status":m.status,"stopReason":m.stop_reason,"started":m.started,"ended":m.ended}))).collect::<serde_json::Map<String,Value>>()),
            "page":self.history_ui.pages.get(&self.active).map(|p|json!({"rows":p.rows.len(),"oldestSeq":p.rows.first().map(|r|r.seq),"hasMore":p.has_more,"loading":p.loading,"initial":p.initial,"error":p.error})),
            "visibleParagraph":self.transcript_ui.selection.borrow().capture_viewport_anchor(&self.active,self.scroll.bounds()).map(|(key,text,offset)|json!({"key":key,"text":text,"offset":f32::from(offset)})),
            "turns":g.turns.iter().filter(|((s,_),_)|s==&self.active).map(|((_,id),b)|json!({"id":id,"top":f32::from(b.bounds.top()+self.scroll.offset().y-b.scroll.y),"height":f32::from(b.bounds.size.height)})).collect::<Vec<_>>()})
    }
}

#[cfg(test)]
mod history_recovery_tests {
    use super::*;
    fn running(id:&str)->(String,TurnMeta) {(id.into(),TurnMeta{started:42,status:"running".into(),..Default::default()})}
    #[::core::prelude::v1::test]
    fn cold_history_is_interrupted_without_cancelling_new_sends_or_surviving_tasks() {
        let mut chat=Chat::default();
        chat.turn_meta.extend([running("old"),running("surviving")]);
        let captured=chat.turn_meta.keys().cloned().collect::<Vec<_>>();
        chat.turn_meta.extend([running("new")]);
        reconcile_history_runtime(&mut chat,&captured,&["surviving".into()]);
        assert_eq!(chat.turn_meta["old"].status,"cancelled");
        assert_eq!(chat.turn_meta["old"].stop_reason,"interrupted");
        assert_eq!(chat.turn_meta["old"].ended,Some(42));
        assert_eq!(chat.turn_meta["surviving"].status,"running");
        assert_eq!(chat.turn_meta["new"].status,"running");
        assert!(chat.before_history.is_empty(),"Presentation recovery must not fabricate canonical events");
    }
    #[::core::prelude::v1::test]
    fn recovery_preserves_terminal_boundaries_and_pending_queue() {
        let mut chat=Chat::default();
        chat.turn_meta.extend([running("queued"),running("done"),running("pending")]);
        chat.queued_ids.push("queued".into());
        chat.turn_meta.get_mut("done").unwrap().status="complete".into();
        chat.turn_meta.get_mut("pending").unwrap().status="pending".into();
        reconcile_history_runtime(&mut chat,&["queued".into(),"done".into(),"pending".into()],&[]);
        assert_eq!(chat.turn_meta["queued"].status,"running");
        assert_eq!(chat.turn_meta["done"].status,"complete");
        assert_eq!(chat.turn_meta["pending"].stop_reason,"interrupted");
    }
}

struct AuxiliaryPane {
    scroll: ScrollHandle,
    following: bool,
    user_scrolled: bool,
    user_scroll_pending: bool,
    settle: Option<(std::time::Instant, Pixels)>,
    last_height: Pixels,
    stable_frames: usize,
    prepend: Option<PrependAnchor>,
}
impl AuxiliaryPane {
    fn enter(distance: Pixels, scroll: ScrollHandle) -> Self {
        Self { scroll, following: distance == px(0.), user_scrolled: false, user_scroll_pending: false,
            settle: Some((std::time::Instant::now(), distance)), last_height: px(0.),
            stable_frames: 0, prepend: None }
    }
    fn user_scroll(&mut self) {
        self.user_scrolled = true;
        self.user_scroll_pending = true;
        self.following = false;
        self.settle = None;
        self.prepend = None;
    }
}

impl Backchat {
    pub(super) fn visible_history_sessions(&self) -> Vec<String> {
        if self.page != Page::Chat { return vec![]; }
        let mut ids = self.pair_ui.groups.iter().find(|p| p.pair.id == self.active)
            .map(|pair| pair.members.iter().map(|m| m.id.clone()).collect::<Vec<_>>())
            .unwrap_or_else(|| vec![self.active.clone()]);
        if let Some(side) = self.visible_side_history_session() {
            if !ids.contains(&side) { ids.push(side); }
        }
        ids
    }

    pub(super) fn auxiliary_history_user_scroll(&mut self, id: &str, cx: &mut Context<Self>) {
        self.cancel_transcript_scroll();
        let scroll=self.transcript_scroll(id).unwrap_or_default();
        self.history_ui.auxiliary.entry(id.into()).or_insert_with(|| AuxiliaryPane::enter(px(0.),scroll)).user_scroll();
        cx.notify();
    }

    pub(super) fn auxiliary_history_follows(&self, id: &str) -> bool {
        self.history_ui.auxiliary.get(id).is_none_or(|pane| pane.following)
    }

    pub(super) fn render_auxiliary_scroll_button(&self, id: &str, cx: &Context<Self>) -> Option<AnyElement> {
        if self.auxiliary_history_follows(id) || self.transcript_scroll(id).is_some_and(|s|s.max_offset().height+s.offset().y<=px(8.)) { return None; }
        let session=id.to_owned();
        Some(div().absolute().bottom(px(16.)).left_0().right_0().flex().justify_center()
            .child(self.button(format!("history-bottom-{id}"), "")
                .size(px(32.)).min_w(px(32.)).p_0().rounded_full().border_1().border_color(self.theme.control.focus_ring)
                .bg(self.theme.bg).text_color(self.theme.muted).shadow_md().child(icon("arrow-down.svg",16.))
                .on_click(cx.listener(move |s,_,_,cx| {
                    if let Some(scroll)=s.transcript_scroll(&session) { scroll.scroll_to_bottom(); }
                    if let Some(pane)=s.history_ui.auxiliary.get_mut(&session) {
                        pane.following=true;pane.user_scrolled=true;pane.user_scroll_pending=false;pane.prepend=None;pane.settle=None;
                    }
                    cx.notify();
                }))).into_any_element())
    }

    fn poll_auxiliary_history(&mut self, cx: &mut Context<Self>) {
        let visible = self.visible_history_sessions().into_iter()
            .filter(|id| self.is_pair() || *id != self.active).collect::<HashSet<_>>();
        let left = self.history_ui.auxiliary.keys().filter(|id| !visible.contains(*id)).cloned().collect::<Vec<_>>();
        for id in left {
            if let Some(pane) = self.history_ui.auxiliary.remove(&id) {
                if pane.user_scrolled {
                    let scroll=&pane.scroll;
                    let distance = (scroll.max_offset().height + scroll.offset().y).max(px(0.));
                    self.history_ui.memory.insert(id, ScrollMemory { from_bottom: if distance <= px(8.) { px(0.) } else { distance } });
                }
            }
        }
        for id in visible {
            let Some(scroll) = self.transcript_scroll(&id) else { continue; };
            let distance = self.history_ui.memory.get(&id).map_or(px(0.), |m| m.from_bottom);
            let source=self.history_source_for(&id);
            let pane = self.history_ui.auxiliary.entry(id.clone()).or_insert_with(|| AuxiliaryPane::enter(distance,scroll.clone()));
            if pane.user_scroll_pending {
                pane.following=scroll.max_offset().height+scroll.offset().y<=px(8.);
                pane.user_scroll_pending=false;
            }
            if let Some(mut anchor) = pane.prepend.take() {
                let row = anchor.turn.as_ref().and_then(|turn| self.history_ui.geometry.borrow().turns.get(&(id.clone(),turn.clone())).cloned());
                let frame = row.as_ref().map_or(self.history_ui.geometry.borrow().frame,|row|row.frame);
                if frame > anchor.geometry_frame {
                let paragraph = anchor.paragraph.as_ref().and_then(|(key,text,offset)| self.transcript_ui.selection.borrow().restore_viewport_anchor(&id,key,text).map(|bounds|(bounds,*offset)));
                let target = if let Some((bounds,offset)) = paragraph {
                    scroll.offset().y - (bounds.top() - scroll.bounds().top() - offset)
                } else if let Some(row) = row {
                    scroll.offset().y - (row.bounds.top() + scroll.offset().y - row.scroll.y - scroll.bounds().top() - anchor.offset)
                } else { -(anchor.previous_top + scroll.max_offset().height - anchor.previous_height) };
                scroll.set_offset(point(scroll.offset().x,target.min(px(0.))));
                anchor.frames += 1;
                anchor.geometry_frame = frame;
                }
                if anchor.frames < 3 { pane.prepend = Some(anchor); }
                cx.notify();
            }
            if let Some((started, distance)) = pane.settle {
                let height = scroll.max_offset().height;
                if height == pane.last_height { pane.stable_frames += 1; }
                else { pane.stable_frames = 0; pane.last_height = height; }
                let target = -(height-distance).max(px(0.));
                if (scroll.offset().y-target).abs() > px(1.) { scroll.set_offset(point(scroll.offset().x,target)); cx.notify(); }
                if started.elapsed() >= Duration::from_millis(1500)
                    || (started.elapsed() >= Duration::from_millis(300) && pane.stable_frames >= 6) { pane.settle = None; }
            } else if pane.following && pane.prepend.is_none() {
                scroll.scroll_to_bottom();
            }
            if pane.settle.is_none() && pane.prepend.is_none()
                && self.history_ui.pages.get(&source).is_some_and(|p|p.has_more && !p.loading && p.error.is_none())
                && (-scroll.offset().y <= px(320.) || scroll.max_offset().height <= px(320.))
                && scroll.bounds().size.height > px(0.) {
                self.request_older_history_for(&id,cx);
            }
        }
    }
}
