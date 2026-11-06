//! Native counterpart of SidebarGridRow.tsx and index.css sidebar tracks.
use super::*;
impl Backchat{
 pub(super) fn sidebar_grid(&self,id:impl Into<SharedString>,depth:usize,selected:bool)->Stateful<Div>{
  let l=self.layout();let t=self.theme;let mut wash=t.text.primary;wash.a=0.045;let id=id.into();let paint_hover=id.as_ref()!="new-chat-grid";
  div().id(ElementId::Name(id)).group("sidebar-row").relative().flex().items_center().flex_shrink_0().min_w_0().h(px(l.sidebar.navigation_height)).ml(px(depth as f32*l.sidebar.indent)).px(px(l.sidebar.content_inset)).gap(px(l.sidebar.column_gap)).rounded(px(l.control.radius)).text_size(px(l.type_scale.ui)).line_height(px(l.type_scale.ui_leading)).font_weight(FontWeight(if selected{500.}else{l.type_scale.ui_weight})).text_color(if selected{t.text.primary}else{t.text.subtle}).cursor_pointer().when(selected,|d|d.bg(t.surface.selected)).when(paint_hover,|d|d.hover(move|d|d.bg(if selected{t.surface.selected}else{wash}).text_color(t.text.primary)))
 }
 pub(super) fn sidebar_action(&self,id:impl Into<SharedString>,name:&'static str)->Stateful<Div>{let l=self.layout();let t=self.theme;div().id(ElementId::Name(id.into())).size(px(l.sidebar.action_size)).flex_shrink_0().flex().items_center().justify_center().rounded(px(l.sidebar.action_radius)).cursor_pointer().text_color(t.text.subtle).hover(move|d|d.bg(t.control.hover).text_color(t.text.primary)).child(icon(name,l.control.icon).text_color(t.text.subtle))}
 fn sidebar_label(&self,text:impl Into<SharedString>)->Div{div().flex_1().min_w_0().truncate().child(text.into())}
 pub(super) fn render_window_chrome(&self,cx:&Context<Self>)->Div{
  let l=self.layout();let history_left=l.shell.chrome_anchor+l.control.height+l.shell.chrome_gap;
  let toggle=self.button("sidebar-toggle","").size(px(l.control.height)).p(px(l.control.padding_inline)).child(icon("panel-left.svg",l.control.icon).text_color(self.theme.text.subtle)).on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation()).on_click(cx.listener(|s,_,_,cx|{s.sidebar=!s.sidebar;cx.stop_propagation();cx.notify()}));
  let history=div().absolute().left(px(history_left)).top(px(l.shell.chrome_top)).flex().gap(px(l.shell.history_gap))
   .child(self.button("history-back","").size(px(l.control.height)).p_0().child(icon("arrow-left.svg",l.sidebar.action_size).text_color(self.theme.text.subtle)).when(self.nav_index==0,|d|d.opacity(0.35)).on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation()).on_click(cx.listener(|s,_,w,cx|{cx.stop_propagation();s.history_move(-1,w,cx)})))
   .child(self.button("history-forward","").size(px(l.control.height)).p_0().child(icon("arrow-right.svg",l.sidebar.action_size).text_color(self.theme.text.subtle)).when(self.nav_index+1==self.nav_history.len(),|d|d.opacity(0.35)).on_mouse_down(MouseButton::Left,|_,_,cx|cx.stop_propagation()).on_click(cx.listener(|s,_,w,cx|{cx.stop_propagation();s.history_move(1,w,cx)})));
  div().absolute().top_0().left_0().w(px(history_left+2.*l.control.height+l.shell.history_gap)).h(px(l.shell.chrome_top+l.control.height)).child(div().absolute().left(px(l.shell.chrome_anchor)).top(px(l.shell.chrome_top)).child(toggle)).child(history)
 }
 pub(super) fn render_sidebar(&self,cx:&Context<Self>)->Div{
  let l=self.layout();let t=self.theme;
  let mut panel=div().relative().flex().flex_col().size_full().bg(t.surface.sidebar).border(px(l.composer.border)).border_color(t.surface.panel_border).rounded(px(l.shell.radius)).overflow_hidden().when_some(t.asset("sidebar-background"),|d,asset|d.child(home::picture(asset).absolute().inset_0().size_full().opacity(0.82)))
   .child(div().h(px(l.shell.sidebar_spacer)).flex_shrink_0().on_mouse_down(MouseButton::Left,|event,w,_|{if event.click_count==2{w.zoom_window()}else{w.start_window_move()}}));
  if matches!(self.page,Page::Settings(_)){
   let mut inner=div().flex_1().min_h_0().flex().flex_col().px(px(l.sidebar.surface_inset)).pt(px(l.sidebar.content_inset)).gap(px(l.sidebar.row_gap)).child(self.button("back-settings",self.tr("←  Back to app","←  返回应用")).on_click(cx.listener(|s,_,_,cx|{s.page=s.previous_page.clone();cx.notify()}))).child(self.section(self.tr("Personal","个人")));
   for (key,en,zh,name) in [("openma","OpenMA","OpenMA","openma-logo.svg"),("activity","Activity","活动","database.svg"),("agents","Agents","智能体","participants.svg"),("appearance","Appearance","外观","palette.svg"),("mcp-servers","MCP servers","MCP 服务器","server.svg"),("browser","Browser","浏览器","browser.svg"),("archive","Archived chats","已归档对话","archive.svg"),("about","About","关于","openma-logo.svg")]{inner=inner.child(self.nav(Page::Settings(key.into()),self.tr(en,zh),name,cx));}
   panel=panel.child(inner);
  }else{
   // The header is the same icon/label grid. Its last track is two24px
   // targets separated by4px; search occupies the last target, not the
   // whole trailing cell. This reservation is also used by the original.
   let header_action=l.sidebar.navigation_height-l.shell.history_gap;let header_trailing=2.*header_action+l.shell.history_gap;
   let primary=div().id("new-chat").flex().items_center().flex_1().min_w_0().h_full().gap(px(l.sidebar.column_gap)).text_color(t.text.muted).cursor_pointer().hover(move|d|d.text_color(t.text.primary)).child(icon("compose.svg",l.sidebar.icon).text_color(t.text.muted)).child(self.sidebar_label(self.tr("New chat","新对话"))).on_click(cx.listener(|s,_,w,cx|s.new_chat(w,cx)));
   let search=div().id("search").size(px(header_action)).flex().items_center().justify_center().rounded(px(l.control.padding_inline)).cursor_pointer().hover(move|d|d.bg(t.control.hover).text_color(t.text.primary)).child(icon("search.svg",l.control.icon).text_color(t.text.subtle)).on_click(cx.listener(|s,_,w,cx|{s.toggle_search(w,cx);cx.stop_propagation()}));
   let header=self.sidebar_grid("new-chat-grid",0,false).child(primary).child(div().flex_shrink_0().w(px(header_trailing)).flex().justify_end().items_center().child(search));
   panel=panel.child(div().flex_shrink_0().px(px(l.sidebar.surface_inset)).pt(px(l.sidebar.content_inset)).child(header));
   let mut list=div().id("sidebar-scroll").flex_1().min_h_0().overflow_y_scroll().child(div().px(px(l.sidebar.surface_inset)).pt(px(l.sidebar.row_gap)).child(self.nav(Page::Scheduled,self.tr("Scheduled","定时任务"),"schedule.svg",cx)));
   let projects_closed=self.expanded.contains("sidebar-projects-closed");let chats_closed=self.expanded.contains("sidebar-chats-closed");
   let mut nav=div().px(px(l.sidebar.surface_inset)).pt(px(l.sidebar.section_gap)).pb(px(l.sidebar.content_inset)).child(self.render_openma_tenants(cx)).child(self.render_custom_sections(cx));
   nav=nav.child(self.sidebar_heading("projects",self.tr("Projects","项目"),"sidebar-projects-closed",Some("plus.svg"),cx));
   if !projects_closed{for p in &self.projects{let id=p.id.clone();let path=PathBuf::from(&p.primary_folder);let key=format!("sidebar-project-{}",p.id);let closed=self.expanded.contains(&key);let toggle=key.clone();
    nav=nav.child(self.sidebar_grid(format!("project-{}",p.id),0,false).mt(px(l.sidebar.row_gap)).child(icon("folder-closed.svg",l.sidebar.icon).text_color(t.text.subtle)).child(self.sidebar_label(p.name.clone()).text_size(px(l.type_scale.body))).child(self.sidebar_action(format!("project-toggle-{}",p.id),if closed{"chevron-right.svg"}else{"chevron-down.svg"}).on_click(cx.listener(move|s,_,_,cx|{if !s.expanded.remove(&toggle){s.expanded.insert(toggle.clone());}s.persist_sidebar();cx.stop_propagation();cx.notify()}))).on_click(cx.listener(move|s,_,w,cx|{s.open_project(id.clone(),w,cx);})));
    if !closed{for row in self.sessions.iter().filter(|r|!self.is_side_session(&r.id)).filter(|r|r.project_id.as_deref()==Some(&p.id)&&r.pinned_at.is_none()&&self.custom_section_for(&r.id).is_none()){nav=nav.child(self.session_row_at(row,1,cx).mt(px(l.sidebar.row_gap)));}}
   }}
   nav=nav.child(div().mt(px(l.px(12.))).child(self.sidebar_heading("chats",self.tr("Chats","对话"),"sidebar-chats-closed",Some("more.svg"),cx)));
   if !chats_closed{for row in self.sessions.iter().filter(|s|!self.is_side_session(&s.id)).filter(|s|s.project_id.is_none()&&s.pinned_at.is_none()&&self.custom_section_for(&s.id).is_none()){nav=nav.child(self.session_row_at(row,0,cx).mt(px(l.sidebar.row_gap)));}}
   list=list.child(nav);
   let footer=self.sidebar_grid("settings",0,false).gap(px(l.shell.history_gap)).child(icon("settings.svg",l.sidebar.icon).text_color(t.text.subtle)).child(self.sidebar_label(self.tr("Settings","设置")).pl(px(l.control.padding_inline))).on_click(cx.listener(|s,_,_,cx|{s.previous_page=s.page.clone();s.page=Page::Settings("activity".into());cx.notify()}));
   panel=panel.child(list).child(div().flex_shrink_0().px(px(l.sidebar.surface_inset)).py(px(l.shell.stage_inset)).child(footer));
  }
  div().w(px(l.shell.sidebar_footprint)).flex_shrink_0().h_full().pl(px(l.shell.stage_inset)).py(px(l.shell.stage_inset)).child(panel)
 }
 pub(super) fn sidebar_heading(&self,id:&str,label:&str,collapse_key:&str,action:Option<&'static str>,cx:&Context<Self>)->Stateful<Div>{
  let l=self.layout();let key=collapse_key.to_string();let action_id=id.to_string();let closed=self.expanded.contains(collapse_key);
  self.sidebar_grid(format!("section-{id}"),0,false).child(self.sidebar_label(label.to_owned()).text_size(px(l.px(11.))).text_color(self.theme.text.muted)).child(div().flex().items_center().gap(px(l.shell.history_gap)).w(px(2.*l.sidebar.action_size+l.shell.history_gap)).flex_shrink_0().child(icon(if closed{"chevron-right.svg"}else{"chevron-down.svg"},l.control.icon).opacity(0.).group_hover("sidebar-row",|d|d.opacity(1.))).when_some(action,|d,name|d.child(self.sidebar_action(format!("section-{id}-action"),name).opacity(0.).group_hover("sidebar-row",|d|d.opacity(1.)).on_click(cx.listener(move|s,_,_,cx|{cx.stop_propagation();if action_id=="projects"{s.new_project(cx)}else{s.sidebar_menu(action_id.strip_prefix("custom-").map(str::to_owned),cx)}}))))).on_click(cx.listener(move|s,_,_,cx|{if !s.expanded.remove(&key){s.expanded.insert(key.clone());}s.persist_sidebar();cx.notify()}))
 }
 pub(super) fn session_row_at(&self,r:&PersistedSession,depth:usize,cx:&Context<Self>)->Stateful<Div>{
  let l=self.layout();let id=r.id.clone();let menu=id.clone();let context=id.clone();let running=self.chats.get(&r.id).is_some_and(|c|c.running);let agent=self.agents.iter().find(|a|a.id==r.agent_id);
  let glyph=agent.and_then(|a|a.icon.clone()).filter(|s|s.starts_with("https:")).map(|url|img(url).size(px(l.sidebar.icon)).into_any_element()).unwrap_or_else(||icon("chat.svg",l.sidebar.icon).text_color(self.theme.text.subtle).into_any_element());
  self.sidebar_grid(format!("chat-{}",r.id),depth,self.active==r.id&&self.page==Page::Chat).child(glyph).child(self.sidebar_label(if r.title.is_empty(){r.id.clone()}else{r.title.clone()})).child(div().relative().size(px(l.sidebar.action_size)).flex_shrink_0().when(running,|d|d.child(icon("schedule.svg",l.control.icon).text_color(self.theme.text.subtle).group_hover("sidebar-row",|d|d.opacity(0.)))).child(self.sidebar_action(format!("menu-{}",r.id),"more.svg").absolute().inset_0().opacity(0.).group_hover("sidebar-row",|d|d.opacity(1.)).on_click(cx.listener(move|s,_,_,cx|{cx.stop_propagation();s.popup=Some(Popup::Session(menu.clone()));cx.notify()})))).on_mouse_down(MouseButton::Right,cx.listener(move|s,_,_,cx|{s.popup=Some(Popup::Session(context.clone()));cx.stop_propagation();cx.notify()})).on_click(cx.listener(move|s,_,w,cx|s.open_session(id.clone(),w,cx)))
 }
 pub(super) fn session_row(&self,r:&PersistedSession,cx:&Context<Self>)->Stateful<Div>{self.session_row_at(r,0,cx)}
}
