//! Source shell/ArchiveScheduledChatDialog.tsx and useArchiveSessions.
use super::*;
use backchat_core::schedules::ScheduleInfo;

#[derive(Clone, Debug, serde::Serialize)]
struct ArchiveRequest {
    session_ids: Vec<String>,
    task_names: Vec<String>,
    after_home: bool,
    project_name: Option<String>,
    remove_project: Option<String>,
    source_folders: Vec<String>,
}
struct WaitingCommit {request:ArchiveRequest,next:usize,reply:std::sync::mpsc::Receiver<Result<(),String>>}
pub(super) struct ArchiveState {
    removal:Option<std::sync::mpsc::Receiver<Result<(),String>>>,
    hidden:HashSet<String>,
    backend:Option<std::sync::mpsc::Sender<String>>,
    completed:Option<std::sync::mpsc::Receiver<(String,Result<(),String>)>>,
    waiting:Vec<WaitingCommit>,
    jobs:usize,
    backend_errors:Vec<String>,
    pending: Option<ArchiveRequest>,
    container: FocusHandle,
    cancel: FocusHandle,
    confirm: FocusHandle,
    close: FocusHandle,
    return_focus: Option<FocusHandle>,
    focus_pending: bool,
}
impl ArchiveState {
    pub fn new(cx: &App) -> Self {
        Self {removal:None,hidden:HashSet::new(),backend:None,completed:None,waiting:vec![],jobs:0,backend_errors:vec![],pending: None, container: cx.focus_handle(), cancel: cx.focus_handle().tab_stop(true),
            confirm: cx.focus_handle().tab_stop(true), close: cx.focus_handle().tab_stop(true),
            return_focus: None, focus_pending: false }
    }
}
pub(super) fn probe_due(age:Option<Duration>)->bool {age.is_none_or(|age|age>=Duration::from_secs(60))}
pub(super) fn live_names(schedules: &[ScheduleInfo], ids: &[String]) -> Vec<String> {
    schedules.iter().filter(|s| ids.contains(&s.source_session_id) && s.status != "completed")
        .map(|s| s.name.clone()).collect()
}
fn copy_kind(session_count: usize, task_count: usize) -> &'static str {
    if session_count > 1 { "chats" } else if task_count > 1 { "tasks" } else { "task" }
}
fn listed_names(names: &[String], zh: bool) -> String { names.join(if zh { "、" } else { ", " }) }
fn body_parts(body: &str, name: &str) -> Vec<(String, bool)> {
    if !name.is_empty() { if let Some(index)=body.find(name) {
        return vec![(body[..index].into(),false),(name.into(),true),(body[index+name.len()..].into(),false)];
    }}
    vec![(body.into(),false)]
}
#[cfg(test)]
fn commit_sequential(ids:&[String],mut archive:impl FnMut(&str)->Result<(),String>)->Result<(),String>{
    for id in ids {archive(id)?;}
    Ok(())
}
impl Backchat {
    pub(super) fn archive_dialog_open(&self)->bool {self.archive_dialog.pending.is_some()}
    pub(super) fn request_archive_sessions(&mut self,ids:Vec<String>,after_home:bool,w:&mut Window,cx:&mut Context<Self>) {
        if ids.is_empty(){return;}
        let opener=self.archive_dialog.return_focus.clone().or_else(||w.focused(cx));
        self.popup=None;
        // Source fetchQuery accepts its60s fresh cache; failed probes retain cached data.
        let names=self.scheduler.archive_names(&ids);
        let request=ArchiveRequest{session_ids:ids,task_names:names,after_home,project_name:None,remove_project:None,source_folders:vec![]};
        if request.task_names.is_empty(){self.commit_archive_request(request,w,cx);}
        else {self.archive_dialog.pending=Some(request);self.archive_dialog.return_focus=opener;self.archive_dialog.focus_pending=true;cx.notify();}
    }
    pub(super) fn request_project_archive(&mut self,project_id:&str,w:&mut Window,cx:&mut Context<Self>){
        let Some(project)=self.projects.iter().find(|p|p.id==project_id)else{return};
        let workspaces=self.workspaces.iter().filter(|ws|ws.project_id.as_deref()==Some(project_id)).map(|ws|ws.id.as_str()).collect::<HashSet<_>>();
        let mut seen=HashSet::new();
        let mut ids:Vec<String>=self.sessions.iter().filter(|s| !s.id.starts_with("openma:") &&
            (s.project_id.as_deref()==Some(project_id)||project.source_folders.contains(&s.cwd)||s.workspace_id.as_deref().is_some_and(|id|workspaces.contains(id))))
            .filter(|s|seen.insert(s.id.clone())).map(|s|s.id.clone()).collect();
        if self.active.starts_with("draft-") && self.project.as_deref()==Some(project_id) && !self.archive_hidden(&self.active){ids.push(self.active.clone());}
        self.archive_dialog.pending=Some(ArchiveRequest{session_ids:ids,task_names:vec![],after_home:false,project_name:Some(project.name.clone()),remove_project:None,source_folders:project.source_folders.clone()});
        self.archive_dialog.return_focus=w.focused(cx);self.archive_dialog.focus_pending=true;self.popup=None;cx.notify();
    }
    pub(super) fn request_project_remove(&mut self,project_id:&str,w:&mut Window,cx:&mut Context<Self>){
        let Some(project)=self.projects.iter().find(|p|p.id==project_id)else{return};
        self.archive_dialog.pending=Some(ArchiveRequest{session_ids:vec![],task_names:vec![],after_home:false,project_name:Some(project.name.clone()),remove_project:Some(project_id.into()),source_folders:project.source_folders.clone()});
        self.archive_dialog.return_focus=w.focused(cx);self.archive_dialog.focus_pending=true;self.popup=None;cx.notify();
    }
    pub(super) fn archive_hidden(&self,id:&str)->bool {self.archive_dialog.hidden.contains(id)}
    pub(super) fn reset_archive_visibility(&mut self){self.archive_dialog.hidden.clear();}
    fn dispatch_local_archive(&mut self,id:String){
        if self.archive_dialog.backend.is_none(){
            let (tx,rx)=std::sync::mpsc::channel::<String>();let(done,completed)=std::sync::mpsc::channel();let root=self.root.clone();
            std::thread::spawn(move||{for id in rx {
                let result=(||->anyhow::Result<()> {
                    let schedules=backchat_core::schedules::ScheduleStore::open(root.join("schedules.db"))?;
                    let store=SessionStore::open(root.join("sessions.db"))?;
                    schedules.delete_by_source_session(&id)?;
                    store.archive_session(&id)?;Ok(())
                })().map_err(|e|e.to_string());
                if let Err(error)=&result {eprintln!("Error invoking remote method 'sessions:archive': {error}");}
                let _=done.send((id,result));
            }});
            self.archive_dialog.backend=Some(tx);self.archive_dialog.completed=Some(completed);
        }
        self.archive_dialog.jobs+=1;
        let _=self.archive_dialog.backend.as_ref().unwrap().send(id);
    }
    fn commit_archive_request(&mut self,request:ArchiveRequest,w:&mut Window,cx:&mut Context<Self>){
        self.advance_archive_commit(request,0,w,cx);
    }
    fn advance_archive_commit(&mut self,request:ArchiveRequest,start:usize,w:&mut Window,cx:&mut Context<Self>){
        for index in start..request.session_ids.len(){
            let id=&request.session_ids[index];
            if let Some(reply)=self.archive_openma_task(id){
                self.archive_dialog.waiting.push(WaitingCommit{request,next:index+1,reply});cx.notify();return;
            }
            // The original local SessionStore.archive is optimistic and does
            // not await its IPC promise. Preserve even its late-rejection path.
            if !self.sessions.iter().any(|row|row.id==*id)&&!self.chats.contains_key(id)&&!self.archive_dialog.hidden.contains(id)&&self.active!=*id{continue;}
            self.archive_dialog.hidden.insert(id.clone());self.sessions.retain(|row|row.id!=*id);
            self.dispatch_local_archive(id.clone());
        }
        self.scheduler.invalidate_archive_cache();
        self.cancel_archive_dialog(w,cx);if request.after_home {self.new_chat(w,cx);}
    }
    fn confirm_archive_dialog(&mut self,w:&mut Window,cx:&mut Context<Self>){
        let Some(request)=self.archive_dialog.pending.clone()else{return};
        if let Some(id)=request.remove_project.clone(){if self.archive_dialog.removal.is_some(){return;}self.archive_dialog.removal=Some(self.begin_sidebar_project_removal(id));cx.notify();}
        else if request.project_name.is_some(){if request.session_ids.is_empty(){return;}self.request_archive_sessions(request.session_ids,request.after_home,w,cx);}
        else{self.commit_archive_request(request,w,cx);}
    }
    pub(super) fn cancel_archive_dialog(&mut self,w:&mut Window,cx:&mut Context<Self>){
        if self.archive_dialog.removal.is_some(){return;}
        self.archive_dialog.pending=None;self.archive_dialog.focus_pending=false;
        if let Some(focus)=self.archive_dialog.return_focus.take(){w.focus(&focus);}cx.notify();
    }
    pub(super) fn sync_archive_dialog(&mut self,w:&mut Window,cx:&mut Context<Self>){
        if self.archive_dialog.focus_pending&&self.archive_dialog.pending.is_some(){w.focus(&self.archive_dialog.cancel);self.archive_dialog.focus_pending=false;}
        while let Some(Ok((_,result)))=self.archive_dialog.completed.as_ref().map(|rx|rx.try_recv()){
            self.archive_dialog.jobs=self.archive_dialog.jobs.saturating_sub(1);
            if let Err(error)=result {self.archive_dialog.backend_errors.push(error);}
            self.scheduler.refresh();cx.notify();
        }
        if let Some(result)=self.archive_dialog.removal.as_ref().and_then(|rx|match rx.try_recv(){Ok(v)=>Some(v),Err(std::sync::mpsc::TryRecvError::Disconnected)=>Some(Err("Project removal stopped unexpectedly".into())),Err(_)=>None}) {
            self.archive_dialog.removal=None;
            match result {Ok(())=>{if let Some(request)=self.archive_dialog.pending.clone(){self.remember_removed_project(&request.source_folders);let reset=self.active.starts_with("draft-")&&(self.project==request.remove_project||request.source_folders.iter().any(|p|std::path::Path::new(p)==self.cwd));self.refresh();self.cancel_archive_dialog(w,cx);if reset{self.new_chat(w,cx);}}},Err(error)=>self.show_error_toast(error,cx)}
        }
        let waiting=std::mem::take(&mut self.archive_dialog.waiting);
        for commit in waiting {match commit.reply.try_recv(){
            Ok(Ok(()))=>self.advance_archive_commit(commit.request,commit.next,w,cx),
            Ok(Err(error))=>{self.show_error_toast(error,cx);},
            Err(std::sync::mpsc::TryRecvError::Empty)=>self.archive_dialog.waiting.push(commit),
            Err(std::sync::mpsc::TryRecvError::Disconnected)=>{self.show_error_toast("Couldn't archive the task".into(),cx);}
        }}
    }
    fn archive_copy(&self,request:&ArchiveRequest)->(String,Vec<(String,bool)>,Option<String>){
        if let Some(project)=&request.project_name {
            if request.remove_project.is_some(){return (self.translated("sidebar.removeProjectTitle").replace("{name}",project),vec![(self.translated("sidebar.removeProjectBody"),false)],None);}
            return (self.translated("sidebar.archiveProjectTitle").replace("{count}",&request.session_ids.len().to_string()),
                vec![(self.translated("sidebar.archiveProjectBody").replace("{name}",project),false)],None);
        }
        let kind=copy_kind(request.session_ids.len(),request.task_names.len());
        let (title,body)=match kind {"chats"=>("scheduled.archiveTitleChats","scheduled.archiveBodyChats"),"tasks"=>("scheduled.archiveTitlePlural","scheduled.archiveBodyPlural"),_=>("scheduled.archiveTitle","scheduled.archiveBody")};
        let names=listed_names(&request.task_names,self.zh());let body=self.translated(body).replace("{name}",&names);
        (self.translated(title),body_parts(&body,&names),Some(self.translated(if kind=="task"{"scheduled.archiveHint"}else{"scheduled.archiveHintPlural"})))
    }
    pub(super) fn render_archive_dialog(&self,cx:&Context<Self>)->Option<AnyElement>{
        let request=self.archive_dialog.pending.as_ref()?;let t=self.theme;let l=self.layout();let d=l.dialog;
        let (title,parts,hint)=self.archive_copy(request);let project=request.project_name.is_some();let busy=self.archive_dialog.removal.is_some();let disabled=busy||(project&&request.remove_project.is_none()&&request.session_ids.is_empty());
        let button=|id:&str,label:String,destructive:bool,focus:&FocusHandle,disabled:bool|{
            div().id(SharedString::from(id.to_owned())).track_focus(&focus.clone().tab_stop(!disabled)).relative()
                .child(crate::accessibility::marker(id.to_owned(),accesskit::Role::Button,label.clone(),None,disabled))
                .flex().items_center().justify_center().flex_shrink_0().h(px(d.button_height)).px(px(d.button_padding))
                .border(px(l.scale.floor().max(1.))).border_color(rgba(0)).rounded(px(l.px(8.))).font_weight(FontWeight::MEDIUM)
                .text_size(px(l.px(14.))).line_height(px(l.px(20.)))
                .bg(if destructive{t.danger.opacity(if t.dark{0.2}else{0.1})}else{rgba(0).into()})
                .opacity(if disabled{0.5}else{1.}).text_color(if destructive{t.danger}else{t.fg})
                .when(!disabled,|d|d.cursor_pointer().hover(move|s|s.bg(if destructive{t.danger.opacity(if t.dark{0.3}else{0.2})}else{t.control.hover})))
                .when(!disabled,|d|d.focus_visible(move|s|s.border_color(if destructive{t.danger.opacity(0.4)}else{t.control.focus_ring})))
                .child(crate::backdrop::button_focus_ring_scaled(if destructive{t.danger.opacity(if t.dark{0.8}else{0.4})}else{t.control.focus_ring},l.px(8.),disabled,l.scale))
                .when(id=="archive-confirm"&&busy,|d|d.gap(px(l.px(8.))).child(crate::chat_animation::spinner("archive-project-busy",t.danger,l.px(16.))))
                .when(id!="archive-close",|d|d.child(label))
        };
        let body=parts.iter().map(|(text,_)|text.as_str()).collect::<String>();
        let mut style=TextStyle::default();style.color=if project{t.muted}else{t.fg};style.font_weight=FontWeight(430.);
        let runs=parts.iter().filter(|(s,_)|!s.is_empty()).map(|(s,bold)|{let mut style=style.clone();if *bold{style.font_weight=FontWeight::BOLD;}style.to_run(s.len())}).collect::<Vec<_>>();
        let card=div().id("archive-dialog-card").relative().w(px(l.px(448.))).max_w(px((self.viewport_width-l.px(32.)).max(0.)))
            .p(px(d.padding)).rounded(px(d.radius)).bg(t.bg).text_color(t.fg).font_weight(FontWeight(430.)).text_size(px(l.px(14.))).line_height(px(l.px(20.)))
            .flex().flex_col().gap(px(d.gap)).on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation())
            .child(crate::backdrop::dialog_surface_ring_scaled(t.fg,d.radius,l.scale))
            .child(div().text_size(px(l.px(16.))).line_height(px(l.px(16.))).font_weight(FontWeight::MEDIUM).child(title.clone()))
            .child(div().flex().flex_col().gap(px(l.px(8.))).child(StyledText::new(body).with_runs(runs)).children(hint.map(|hint|div().text_color(t.muted).child(hint))))
            .child(div().flex().items_center().when(project,|d|d.justify_end().gap(px(l.px(8.)))).when(!project,|d|d.justify_between())
                .child(button("archive-cancel",self.translated("common.cancel"),false,&self.archive_dialog.cancel,busy).on_click(cx.listener(|s,_,w,cx|s.cancel_archive_dialog(w,cx))))
                .child(button("archive-confirm",self.translated(if request.remove_project.is_some(){"sidebar.removeProject"}else if project{"sidebar.archiveAll"}else{"scheduled.archiveConfirm"}),true,&self.archive_dialog.confirm,disabled)
                    .when(!disabled,|d|d.on_click(cx.listener(|s,_,w,cx|s.confirm_archive_dialog(w,cx))))))
            .child(button("archive-close","Close".into(),false,&self.archive_dialog.close,false).absolute().top(px(l.px(8.))).right(px(l.px(8.))).size(px(l.px(28.))).p_0()
                .children(None::<String>).child(icon("x.svg",l.px(16.))).on_click(cx.listener(|s,_,w,cx|s.cancel_archive_dialog(w,cx))));
        Some(div().id("archive-overlay").track_focus(&self.archive_dialog.container).absolute().inset_0().flex().items_center().justify_center()
            .child(crate::backdrop::dialog_backdrop_scaled(l.scale))
            .on_mouse_down(MouseButton::Left,cx.listener(|s,_,w,cx|s.cancel_archive_dialog(w,cx)))
            .on_key_down(cx.listener(|s,e:&KeyDownEvent,w,cx|{
                if e.keystroke.key=="escape"{s.cancel_archive_dialog(w,cx);w.prevent_default();cx.stop_propagation();}
                else if e.keystroke.key=="tab"&&!e.keystroke.modifiers.platform&&!e.keystroke.modifiers.control&&!e.keystroke.modifiers.alt {
                    for _ in 0..128 {if e.keystroke.modifiers.shift{w.focus_prev();}else{w.focus_next();}if s.archive_dialog.container.contains_focused(w,cx){break;}}
                    w.prevent_default();cx.stop_propagation();cx.notify();
                }
            })).child(crate::accessibility::modal("archive-dialog",title,"",card.into_any_element())).into_any_element())
    }
    pub(crate) fn archive_test_snapshot(&self)->Value{
        json!({"optimisticHidden":self.archive_dialog.hidden,"backendJobs":self.archive_dialog.jobs,"backendErrors":self.archive_dialog.backend_errors,"remotePending":self.archive_dialog.waiting.len(),"pending":self.archive_dialog.pending,"active":self.active,"copy":self.archive_dialog.pending.as_ref().map(|p|self.archive_copy(p))})
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[::core::prelude::v1::test]
    fn original_archive_selection_and_copy_oracle(){
        let fixture:Value=serde_json::from_str(include_str!("../../../../fixtures/archive.json")).unwrap();
        for case in fixture["model"].as_array().unwrap(){
            let ids:Vec<String>=serde_json::from_value(case["ids"].clone()).unwrap();
            let rows:Vec<ScheduleInfo>=serde_json::from_value(case["schedules"].clone()).unwrap();
            let names=live_names(&rows,&ids);
            assert_eq!(json!({"kind":copy_kind(ids.len(),names.len()),"listed":listed_names(&names,case["locale"].as_str().unwrap().starts_with("zh")),"names":names}),case["expected"]);
        }
        for case in fixture["cache"].as_array().unwrap(){assert_eq!(probe_due(case["age"].as_u64().map(Duration::from_millis)),case["probes"]==1);}
    }
    #[::core::prelude::v1::test]
    fn original_commit_order_stops_on_first_failure(){
        let fixture:Value=serde_json::from_str(include_str!("../../../../fixtures/archive.json")).unwrap();
        for case in fixture["scenarios"].as_array().unwrap(){
            let cfg=&case["config"];let ids:Vec<String>=serde_json::from_value(cfg["ids"].clone()).unwrap();
            let schedules:Vec<ScheduleInfo>=serde_json::from_value(if cfg["probeError"]==true{cfg["cached"].clone()}else{cfg["fresh"].clone()}).unwrap();
            let names=live_names(&schedules,&ids);let mut calls=vec![];let mut errors=vec![];
            if !ids.is_empty()&&(names.is_empty()||cfg["action"]=="confirm"){
                let result=commit_sequential(&ids,|id|{calls.push(id.to_string());if cfg["failId"]==id{Err(format!("archive failed {id}"))}else{Ok(())}});
                if let Err(error)=result{errors.push(error);}
            }
            assert_eq!(json!(calls),case["expected"]["archives"],"{}",cfg["name"]);
            assert_eq!(json!(errors),case["expected"]["errors"],"{}",cfg["name"]);
        }
    }
    #[::core::prelude::v1::test]
    fn names_are_bold_only_at_the_first_literal_occurrence(){
        assert_eq!(body_parts("甲、乙 with 甲、乙","甲、乙"),vec![("".into(),false),("甲、乙".into(),true),(" with 甲、乙".into(),false)]);
        assert_eq!(body_parts("none",""),vec![("none".into(),false)]);
    }
}
