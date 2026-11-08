//! The native accessibility tree is collected from the same painted controls as
//! the GPUI UI. Actions return through those controls' normal input handlers.
//! AccessKit is attached before the NSView is shown; it owns no application data.
use accesskit::{Action, ActionRequest, Node, NodeId, Role, TreeId, TreeInfo, TreeUpdate};
use gpui::{prelude::*, *};
use std::{cell::RefCell, collections::HashMap, rc::{Rc, Weak}, sync::mpsc, time::Duration};

const ROOT: NodeId = NodeId(1);
pub type Handler = Rc<dyn Fn(ActionRequest, &mut Window, &mut App)>;
struct Entry { key: String, id: NodeId, node: Node, handler: Option<Handler>, focus_handle: Option<FocusHandle> }
#[derive(Default)]
struct State {
    ids: HashMap<String, NodeId>,
    entries: Vec<Entry>,
    snapshot: Option<TreeUpdate>,
    focus: Option<NodeId>,
    suppressed: usize,
    modal_scope: Option<(NodeId, Vec<NodeId>)>,
    space_pressed: Option<NodeId>,
    keyboard_focus_visible: bool,
    painted_focus_outline: serde_json::Value,
}
impl State {
    fn id(&mut self, key: &str) -> NodeId {
        let next = NodeId(self.ids.len() as u64 + 2);
        *self.ids.entry(key.to_owned()).or_insert(next)
    }
}
thread_local! {
    static WINDOWS: RefCell<HashMap<WindowId, Weak<RefCell<State>>>> = RefCell::new(HashMap::new());
}
fn state(window: &Window) -> Option<Rc<RefCell<State>>> {
    WINDOWS.with(|windows| windows.borrow().get(&window.window_handle().window_id()).and_then(Weak::upgrade))
}

/// Mirrors browser :focus-visible input modality without changing focus ownership.
pub fn keyboard_focus_visible(window: &Window) -> bool {
    window.keyboard_focus_visible()
}
pub fn set_keyboard_focus_visible(value: bool, window: &mut Window) {
    window.set_keyboard_focus_visible(value);
    if let Some(state)=state(window) {
        let changed={let mut state=state.borrow_mut();let changed=state.keyboard_focus_visible!=value;state.keyboard_focus_visible=value;changed};
        if changed {window.refresh();}
    }
}
pub fn control_hovered(key: &str, window: &Window) -> bool {
    let Some(state)=state(window) else {return false};let state=state.borrow();
    state.entries.iter().find(|entry|entry.key==key).is_some_and(|entry| {
        if entry.node.is_disabled() {return false}
        let p=window.mouse_position();
        entry.node.bounds().is_some_and(|b| f32::from(p.x)>=b.x0 as f32 && f32::from(p.x)<b.x1 as f32 && f32::from(p.y)>=b.y0 as f32 && f32::from(p.y)<b.y1 as f32)
    })
}
/// Sidebar disclosure glyph shares its real row's pointer/keyboard visibility.
pub fn sidebar_caret(key: String, open: bool, theme: crate::theme::Theme, scale: f32) -> impl IntoElement {
    canvas(|_,_,_|(),move|bounds,_,window,cx| {
        if !open || control_hovered_or_focus_visible(&key,window) || control_hovered_or_focus_visible(&format!("{key}-action"),window) {
            let _=window.paint_svg(bounds,if open {"chevron-down.svg"}else{"chevron-right.svg"}.into(),TransformationMatrix::unit(),theme.muted,cx);
        }
    }).size(px(12.*scale)).flex_shrink_0()
}

/// CSS outline is outside layout and never moves neighboring controls.
pub fn focus_outline(color: Hsla, radius: f32, offset: f32, scale: f32, left_bleed: f32) -> impl IntoElement {
    canvas(|_,window,cx| window.parent_element_focus_handle(cx).is_some_and(|focus|focus.is_focused(window)),
        move |mut bounds,focused,window,_| {
            if focused && keyboard_focus_visible(window) {
                bounds.origin.x-=px(left_bleed*scale);bounds.size.width+=px(left_bleed*scale);
                window.paint_quad(quad(bounds.dilate(px((offset+2.)*scale)),px((radius+offset+2.).max(0.)*scale),rgba(0),px(2.*scale),color,BorderStyle::Solid));
            }
        }).absolute().inset_0().size_full()
}

pub fn control_hovered_or_focus_visible(key: &str, window: &Window) -> bool {
    let Some(state)=state(window) else {return false};let state=state.borrow();
    state.entries.iter().find(|entry|entry.key==key).is_some_and(|entry| {
        if entry.node.is_disabled() {return false}
        let pointer=window.mouse_position();
        entry.node.bounds().is_some_and(|b| f32::from(pointer.x)>=b.x0 as f32 && f32::from(pointer.x)<b.x1 as f32 && f32::from(pointer.y)>=b.y0 as f32 && f32::from(pointer.y)<b.y1 as f32)
            || state.keyboard_focus_visible && state.focus==Some(entry.id)
    })
}

/// Draw above each control's own overflow clip, like CSS outline; geometry is
/// measured from the actual focus target rather than a duplicate layout grid.
pub fn focus_overlay(theme: crate::theme::Theme, layout: crate::layout::LayoutTokens) -> impl IntoElement {
    canvas(|_,_,_|(),move |_,_,window,_| {
        let Some(state)=state(window) else {return};
        let mut state=state.borrow_mut();state.painted_focus_outline=serde_json::Value::Null;
        if !keyboard_focus_visible(window) {return}
        let Some(entry)=state.entries.iter().find(|e|Some(e.id)==state.focus && !e.node.is_disabled()) else{return};
        let key=entry.key.clone();let Some(rect)=entry.node.bounds() else{return};
        let mut bounds=Bounds::new(point(px(rect.x0 as f32),px(rect.y0 as f32)),size(px((rect.x1-rect.x0)as f32),px((rect.y1-rect.y0)as f32)));
        let z=layout.scale;
        let (radius,offset,color)=if matches!(key.as_str(),"attach"|"sidebar-toggle"|"history-back"|"history-forward") {(8.,2.,theme.control.focus_ring)}
        else if key.starts_with("suggestion-"){(layout.home.suggestion_radius/z,3.,theme.control.focus_ring)}
        else if key=="new-chat" {bounds.origin.x-=px(layout.sidebar.content_inset);bounds.size.width+=px(layout.sidebar.content_inset);(8.,-2.,theme.control.focus_ring)}
        else if key=="search" {(0.,-2.,theme.control.focus_ring)}
        else if key.starts_with("section-") || key=="settings" {(0.,-2.,theme.control.focus_ring)}
        else if key.starts_with("compaction:") {(0.,2.,theme.muted)}
        else if key=="activity-refresh" {(8.,2.,theme.control.focus_ring)}
        else if key=="activity-heatmap-scroll" {(0.,2.,theme.control.focus_ring)}
        else if key.starts_with("activity-metric-") {(6.,2.,theme.control.focus_ring)}
        else if key.starts_with("nav-") || key.starts_with("settings-"){(8.,-2.,theme.control.focus_ring)}
        else if key.starts_with("activity:") || key.starts_with("activity-group:") || key.starts_with("tool-body:") || key.starts_with("process:") {(4.,1.,crate::theme::alpha(theme.fg,0.08))}
        else {return};
        let outer=bounds.dilate(px((offset+2.)*z));
        window.paint_quad(quad(outer,px((radius+offset+2.).max(0.)*z),rgba(0),px(2.*z),color,BorderStyle::Solid));
        if key=="search" || key.ends_with("-action") && key.starts_with("section-") {
            let side=if key=="search" {layout.sidebar.navigation_height-4.*z}else{layout.sidebar.navigation_height-6.*z};
            let wash=Bounds::new(bounds.center()-point(px(side/2.),px(side/2.)),size(px(side),px(side)));
            window.paint_quad(quad(wash,px(if key=="search" {6.*z}else{5.*z}),rgba(0),px(2.*z),color,BorderStyle::Solid));
        }
        state.painted_focus_outline=serde_json::json!({"key":key,"bounds":self::rect(outer),"radius":(radius+offset+2.).max(0.)*z,"width":2.*z,"offset":offset*z});
    }).absolute().inset_0().size_full()
}

#[cfg(target_os = "macos")]
struct Activation(Weak<RefCell<State>>);
#[cfg(target_os = "macos")]
impl accesskit::ActivationHandler for Activation {
    fn request_initial_tree(&mut self) -> Option<TreeUpdate> {
        self.0.upgrade().and_then(|state| state.borrow().snapshot.clone())
    }
}
#[cfg(target_os = "macos")]
struct Actions(mpsc::Sender<ActionRequest>);
#[cfg(target_os = "macos")]
impl accesskit::ActionHandler for Actions {
    fn do_action(&mut self, request: ActionRequest) { let _ = self.0.send(request); }
}

pub struct Accessibility {
    window_id: WindowId,
    state: Rc<RefCell<State>>,
    #[cfg(target_os = "macos")]
    adapter: Rc<RefCell<Option<accesskit_macos::SubclassingAdapter>>>,
}
impl Accessibility {
    pub fn new(window: &mut Window, cx: &mut App) -> Self {
        let state = Rc::new(RefCell::new(State { keyboard_focus_visible:true, ..Default::default() }));
        let window_id = window.window_handle().window_id();
        WINDOWS.with(|windows| { windows.borrow_mut().insert(window_id, Rc::downgrade(&state)); });
        let (sender, receiver) = mpsc::channel();
        #[cfg(target_os = "macos")]
        let adapter = {
            use raw_window_handle::{HasWindowHandle, RawWindowHandle};
            let adapter = HasWindowHandle::window_handle(window).ok().and_then(|handle| {
                let RawWindowHandle::AppKit(handle) = handle.as_raw() else { return None };
                // Borrowed live NSView, on its owning AppKit main thread. The
                // adapter retains the view and restores its class when dropped.
                Some(unsafe { accesskit_macos::SubclassingAdapter::new(
                    handle.ns_view.as_ptr(), Activation(Rc::downgrade(&state)), Actions(sender),
                ) })
            });
            Rc::new(RefCell::new(adapter))
        };
        #[cfg(not(target_os = "macos"))]
        drop(sender);
        let weak = Rc::downgrade(&state);
        let handle = window.window_handle();
        cx.spawn(async move |cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(16)).await;
                let Some(state) = weak.upgrade() else { break };
                for request in receiver.try_iter() {
                    let callback = state.borrow().entries.iter()
                        .find(|entry| entry.id == request.target_node)
                        .and_then(|entry| entry.handler.clone());
                    if let Some(callback) = callback {
                        let _ = handle.update(cx, |_, window, cx| callback(request, window, cx));
                    }
                }
            }
        }).detach();
        Self { window_id, state, #[cfg(target_os = "macos")] adapter }
    }
    pub fn focused_control_key(&self,window:&Window)->Option<String> {
        if !keyboard_focus_visible(window) {return None}
        self.state.borrow().entries.iter().find(|e|e.focus_handle.as_ref().is_some_and(|f|f.is_focused(window))).map(|e|e.key.clone())
    }
    pub fn control_bounds(&self, key: &str) -> Option<Bounds<Pixels>> {
        self.state.borrow().entries.iter().find(|entry| entry.key == key).and_then(|entry| entry.node.bounds()).map(|rect|
            Bounds::new(point(px(rect.x0 as f32),px(rect.y0 as f32)),size(px((rect.x1-rect.x0) as f32),px((rect.y1-rect.y0) as f32))))
    }
    pub fn begin_frame(&self, window: &Window, cx: &mut App) {
        let mut state = self.state.borrow_mut();
        state.entries.clear();
        state.modal_scope=None;
        state.focus = None;
        drop(state);
        let weak = Rc::downgrade(&self.state);
        #[cfg(target_os = "macos")]
        let weak_adapter = Rc::downgrade(&self.adapter);
        window.defer(cx, move |window, _| {
            let Some(state) = weak.upgrade() else { return };
            let mut state = state.borrow_mut();
            if let Some((modal, ids))=state.modal_scope.clone() {
                state.entries.retain(|entry|ids.contains(&entry.id));
                if !state.focus.is_some_and(|focus|ids.contains(&focus)) {state.focus=Some(modal);}
            }
            let mut root = Node::new(Role::Window);
            root.set_label(window.window_title());
            root.set_bounds(rect(Bounds::new(point(px(0.),px(0.)), window.viewport_size())));
            let descendants: std::collections::HashSet<_> = state.entries.iter()
                .flat_map(|entry| entry.node.children().iter().copied()).collect();
            root.set_children(state.entries.iter().filter(|entry| !descendants.contains(&entry.id)).map(|entry| entry.id).collect::<Vec<_>>());
            let mut nodes = vec![(ROOT, root)];
            nodes.extend(state.entries.iter().map(|entry| (entry.id, entry.node.clone())));
            let mut tree = TreeInfo::new(ROOT);
            tree.toolkit_name = Some("GPUI".into());
            tree.toolkit_version = Some("0.2.2".into());
            let update = TreeUpdate { nodes, tree: Some(tree), tree_id: TreeId::ROOT, focus: state.focus.unwrap_or(ROOT) };
            let changed = state.snapshot.as_ref() != Some(&update);
            state.snapshot = Some(update.clone());
            drop(state);
            #[cfg(target_os = "macos")]
            if let Some(adapter) = weak_adapter.upgrade() {
                // Raising notifications outside the RefCell borrow permits
                // AppKit to synchronously query the tree without reentrancy.
                let events = adapter.borrow_mut().as_mut().and_then(|adapter| {
                    if changed { adapter.update_if_active(|| update) } else { None }
                });
                if let Some(events) = events { events.raise(); }
                let events = adapter.borrow_mut().as_mut().and_then(|adapter| adapter.update_view_focus_state(window.is_window_active()));
                if let Some(events) = events { events.raise(); }
            }
            #[cfg(not(target_os = "macos"))]
            let _ = changed;
        });
    }
}
impl Drop for Accessibility {
    fn drop(&mut self) { WINDOWS.with(|windows| { windows.borrow_mut().remove(&self.window_id); }); }
}

pub fn rect(bounds: Bounds<Pixels>) -> accesskit::Rect {
    accesskit::Rect::new(f32::from(bounds.origin.x) as f64, f32::from(bounds.origin.y) as f64,
        f32::from(bounds.right()) as f64, f32::from(bounds.bottom()) as f64)
}
pub fn node_id(key: &str, window: &Window) -> Option<NodeId> {
    state(window).map(|state| state.borrow_mut().id(key))
}
pub fn register(key: String, node: Node, focused: bool, handler: Option<Handler>, window: &Window) {
    let Some(state) = state(window) else { return };
    let mut state = state.borrow_mut();
    if state.suppressed > 0 { return }
    let id = state.id(&key);
    if focused { state.focus = Some(id); }
    // A same-id control can be painted twice in one frame during measurement.
    if let Some(entry) = state.entries.iter_mut().find(|entry| entry.id == id) {
        *entry = Entry { key, id, node, handler, focus_handle:None };
    } else { state.entries.push(Entry { key, id, node, handler, focus_handle:None }); }
}
/// A closing disclosure remains painted but is immediately inert/aria-hidden,
/// exactly like the original AnimatedCollapse. Nested scopes compose safely.
pub fn without_subtree<R>(window: &mut Window, f: impl FnOnce(&mut Window) -> R) -> R {
    struct Guard(Option<Rc<RefCell<State>>>);
    impl Drop for Guard { fn drop(&mut self) { if let Some(state)=&self.0 { state.borrow_mut().suppressed -= 1; } } }
    let state=state(window);
    if let Some(state)=&state { state.borrow_mut().suppressed += 1; }
    let _guard=Guard(state);
    f(window)
}
pub fn marker(key: impl Into<String>, role: Role, label: impl Into<String>, selected: Option<bool>, disabled: bool) -> impl IntoElement {
    marker_outset(key, role, label, selected, disabled, 0.)
}

pub fn marker_outset(key: impl Into<String>, role: Role, label: impl Into<String>, selected: Option<bool>, disabled: bool, outset: f32) -> impl IntoElement {
    let key=key.into();
    let mut node=Node::new(role);
    node.set_label(label.into());
    if let Some(selected)=selected {node.set_selected(selected);}
    if disabled {node.set_disabled();}
    if role==Role::Link {
        if key=="settings" {node.set_url("file:///settings/activity");}
        else if key.starts_with("nav-") {node.set_url("file:///scheduled");}
    }
    control_marker_outset(key,node,outset)
}
pub fn disclosure_marker(key: impl Into<String>, label: impl Into<String>, open: bool) -> impl IntoElement {
    let mut node=Node::new(Role::Button);
    node.set_label(label.into());
    node.set_expanded(open);
    control_marker(key,node)
}
/// A semantic, non-interactive region. It must never acquire a synthetic click.
pub fn semantic_marker(key: impl Into<String>, role: Role, label: impl Into<String>) -> impl IntoElement {
    semantic_marker_outset(key, role, label, 0.)
}

/// Absolute marker children occupy the padding box. Include a caller's border
/// when its accessible bounds correspond to the original DOM border box.
pub fn semantic_marker_outset(key: impl Into<String>, role: Role, label: impl Into<String>, outset: f32) -> impl IntoElement {
    let key=key.into();let label=label.into();
    canvas(move|bounds,window,_| {
        let bounds=window.visual_bounds(bounds.dilate(px(outset)));
        let clipped=bounds.intersect(&window.content_mask().bounds);
        if clipped.size.width<=px(0.) || clipped.size.height<=px(0.) {return}
        let mut node=Node::new(role);node.set_label(label.clone());node.set_bounds(rect(bounds));
        if role==Role::Status {node.set_live(accesskit::Live::Polite);node.set_live_atomic();}
        register(key.clone(),node,false,None,window);
    },|_,_,_,_|{}).absolute().inset_0().size_full()
}

/// Preserve an overflow container's scroll/focus actions without button
/// semantics. The heatmap's final month label can overflow even at wide widths.
pub fn horizontal_scroll_marker(key: impl Into<String>, scroll: ScrollHandle) -> impl IntoElement {
    let key=key.into();
    canvas(move|_,window,cx| {
        let bounds=window.visual_bounds(scroll.bounds());
        let clipped=bounds.intersect(&window.content_mask().bounds);
        if clipped.size.width<=px(0.) || clipped.size.height<=px(0.) {return}
        let focus=window.parent_element_focus_handle(cx);
        let focused=focus.as_ref().is_some_and(|f|f.is_focused(window));
        let registered_focus=focus.clone();let mut node=Node::new(Role::ScrollView);
        node.set_bounds(rect(bounds));node.add_action(Action::Focus);
        node.set_scroll_x(-f32::from(scroll.offset().x) as f64);
        node.set_scroll_x_min(0.);node.set_scroll_x_max(f32::from(scroll.max_offset().width) as f64);
        if scroll.offset().x<px(0.) {node.add_action(Action::ScrollLeft)}
        if -scroll.offset().x<scroll.max_offset().width {node.add_action(Action::ScrollRight)}
        let scroll=scroll.clone();
        let handler:Handler=Rc::new(move|request,window,_| {
            match request.action {
                Action::Focus=>{set_keyboard_focus_visible(true,window);if let Some(focus)=&focus {window.focus(focus)}},
                Action::ScrollLeft|Action::ScrollRight=>{
                    let mut offset=scroll.offset();offset.x+=px(if request.action==Action::ScrollLeft {40.} else {-40.});
                    scroll.set_offset(offset);window.refresh();
                },
                _=>{}
            }
        });
        register(key.clone(),node,focused,Some(handler),window);
        if let Some(state)=state(window) {if let Some(entry)=state.borrow_mut().entries.iter_mut().find(|e|e.key==key) {entry.focus_handle=registered_focus;}}
    },|_,_,_,_|{}).absolute().inset_0().size_full()
}

/// A focusable semantic container without an invented click action.
pub fn focus_marker(key: impl Into<String>, role: Role, label: impl Into<String>) -> impl IntoElement {
    focus_marker_outset(key, role, label, 0.)
}

pub fn focus_marker_outset(key: impl Into<String>, role: Role, label: impl Into<String>, outset: f32) -> impl IntoElement {
    let key=key.into();let label=label.into();
    canvas(move|bounds,window,cx|{
        let bounds=window.visual_bounds(bounds.dilate(px(outset)));let clipped=bounds.intersect(&window.content_mask().bounds);
        if clipped.size.width<=px(0.)||clipped.size.height<=px(0.) {return}
        let focus=window.parent_element_focus_handle(cx);let focused=focus.as_ref().is_some_and(|f|f.is_focused(window));
        let mut node=Node::new(role);node.set_label(label.clone());node.set_bounds(rect(bounds));
        if focus.is_some(){node.add_action(Action::Focus);}
        let saved=focus.clone();let handler:Handler=Rc::new(move|request,window,_|{if request.action==Action::Focus {set_keyboard_focus_visible(true,window);if let Some(focus)=&focus {window.focus(focus)}}});
        register(key.clone(),node,focused,Some(handler),window);
        if let Some(state)=state(window){if let Some(entry)=state.borrow_mut().entries.iter_mut().find(|entry|entry.key==key){entry.focus_handle=saved;}}
    },|_,_,_,_|{}).absolute().inset_0().size_full()
}

/// A source Radix dialog accessibility subtree (its aria-modal is unset).
/// The painted dialog supplies all descendants;
/// background nodes and their action handlers are excluded until it unmounts.
/// Native focus/trapping/restoration remain owned by the dialog's normal UI.
pub fn modal(key: impl Into<String>, label: impl Into<String>, description: impl Into<String>, content: AnyElement) -> Div {
    let key=key.into();let label=label.into();let description=description.into();
    let start=Rc::new(std::cell::Cell::new(0usize));let begin=start.clone();
    div().relative().child(canvas(move|_,window,_|{
        if let Some(state)=state(window){begin.set(state.borrow().entries.len());}
    },|_,_,_,_|{}).absolute().inset_0()).child(content).child(canvas(move|bounds,window,cx|{
        let Some(state_ref)=state(window)else{return};
        let focus=window.parent_element_focus_handle(cx);
        let mut state=state_ref.borrow_mut();let id=state.id(&key);
        let entries=&state.entries[start.get().min(state.entries.len())..];
        let mut ids=entries.iter().map(|entry|entry.id).collect::<Vec<_>>();
        let descendants=entries.iter().flat_map(|entry|entry.node.children().iter().copied()).collect::<std::collections::HashSet<_>>();
        let children=ids.iter().copied().filter(|id|!descendants.contains(id)).collect::<Vec<_>>();
        let mut node=Node::new(Role::Dialog);node.set_label(label.clone());if !description.is_empty(){node.set_description(description.clone());}node.set_children(children);node.set_bounds(rect(window.visual_bounds(bounds)));
        if focus.is_some(){node.add_action(Action::Focus);}
        let saved=focus.clone();let handler:Handler=Rc::new(move|request,window,_|{if request.action==Action::Focus {if let Some(focus)=&focus{window.focus(focus)}}});
        state.entries.push(Entry{key:key.clone(),id,node,handler:Some(handler),focus_handle:saved});ids.push(id);state.modal_scope=Some((id,ids));
    },|_,_,_,_|{}).absolute().inset_0())
}

/// Radix modal menus isolate the background while retaining their Menu role.
/// Reuse the painted focus marker as the root instead of inventing a Dialog.
pub fn isolate(key: impl Into<String>, content: AnyElement) -> Div {
    let key=key.into();let start=Rc::new(std::cell::Cell::new(0usize));let begin=start.clone();
    div().relative().child(canvas(move|_,window,_|{
        if let Some(state)=state(window){begin.set(state.borrow().entries.len());}
    },|_,_,_,_|{}).absolute().inset_0()).child(content).child(canvas(move|_,window,_|{
        let Some(state_ref)=state(window)else{return};let mut state=state_ref.borrow_mut();
        let first=start.get().min(state.entries.len());
        let Some(index)=(first..state.entries.len()).find(|index|state.entries[*index].key==key)else{return};
        let id=state.entries[index].id;let entries=&state.entries[first..];
        let ids=entries.iter().map(|entry|entry.id).collect::<Vec<_>>();
        let descendants=entries.iter().flat_map(|entry|entry.node.children().iter().copied()).collect::<std::collections::HashSet<_>>();
        let children=ids.iter().copied().filter(|child|*child!=id&&!descendants.contains(child)).collect::<Vec<_>>();
        state.entries[index].node.set_children(children);state.modal_scope=Some((id,ids));
    },|_,_,_,_|{}).absolute().inset_0())
}

pub fn control_marker(key: impl Into<String>, node: Node) -> impl IntoElement {
    control_marker_outset(key, node, 0.)
}

pub fn control_marker_outset(key: impl Into<String>, mut node: Node, outset: f32) -> impl IntoElement {
    let key = key.into();
    let disabled = node.is_disabled();
    canvas(move |bounds, window, cx| {
        let bounds=window.visual_bounds(bounds.dilate(px(outset)));
        let clipped = bounds.intersect(&window.content_mask().bounds);
        if node.label().is_none_or(str::is_empty) || clipped.size.width <= px(0.) || clipped.size.height <= px(0.) { return }
        node.set_bounds(rect(bounds));
        let focus = window.parent_element_focus_handle(cx);
        let focused = focus.as_ref().is_some_and(|focus| focus.is_focused(window));
        if disabled { node.set_disabled(); } else {
            node.add_action(Action::Click);
            if focus.is_some() { node.add_action(Action::Focus); }
        }
        let center = clipped.center();
        let registered_focus=focus.clone();
        let handler: Handler = Rc::new(move |request, window, cx| {
            if disabled { return }
            if request.action == Action::Focus {
                set_keyboard_focus_visible(true, window);
                if let Some(focus) = &focus { window.focus(focus); }
                return;
            }
            if request.action != Action::Click { return }
            window.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent { position: center, ..Default::default() }), cx);
            window.dispatch_event(PlatformInput::MouseDown(MouseDownEvent { position: center, button: MouseButton::Left, click_count: 1, ..Default::default() }), cx);
            window.dispatch_event(PlatformInput::MouseUp(MouseUpEvent { position: center, button: MouseButton::Left, click_count: 1, modifiers: Modifiers::default() }), cx);
        });
        register(key.clone(), node, focused, Some(handler), window);
        if let Some(state)=state(window) {if let Some(entry)=state.borrow_mut().entries.iter_mut().find(|e|e.key==key) {entry.focus_handle=registered_focus;}}
    }, |_, _, _, _| {}).absolute().inset_0().size_full()
}

/// Native buttons share HTML's Enter/Space activation semantics. Dispatch is
/// deferred until the current keyboard event has returned to GPUI.
/// GPUI's generic Div also emits Enter/Space clicks on key-up. Controls
/// collected here implement HTML timing themselves; suppress the framework's
/// second click before it bubbles (links must not activate on Space at all).
pub fn prevent_duplicate_keyboard_click(key:&Keystroke,window:&mut Window) {
    if key.modifiers.modified() || !matches!(key.key.as_str(),"enter"|"space") {return}
    let controlled=state(window).is_some_and(|state| {
        let state=state.borrow();state.entries.iter().any(|entry|Some(entry.id)==state.focus&&entry.node.supports_action(Action::Click))
    });
    if controlled {window.prevent_default();}
}

pub fn control_key(key: &Keystroke, down: bool, window: &mut Window, cx: &mut App) -> bool {
    if key.modifiers.platform || key.modifiers.control || key.modifiers.alt { return false }
    let Some(state) = state(window) else { return false };
    let mut state = state.borrow_mut();
    let Some(focused) = state.focus else { return false };
    let Some(entry) = state.entries.iter().find(|entry| entry.id == focused && entry.node.supports_action(Action::Click) && !entry.node.is_disabled()) else { return false };
    let Some(handler) = entry.handler.clone() else { return false };
    if entry.node.role()==Role::Link && key.key=="space" {return false}
    let space_on_down = entry.key.starts_with("activity-group:") || entry.key.starts_with("activity:");
    let activate = match key.key.as_str() {
        "space" if space_on_down => down,
        "enter" if down => true,
        "space" if down => { state.space_pressed=Some(focused); false },
        "space" => state.space_pressed.take()==Some(focused),
        _ => return false,
    };
    drop(state);
    if activate { window.defer(cx, move |window, cx| {
        handler(ActionRequest { action:Action::Click,target_tree:TreeId::ROOT,target_node:focused,data:None }, window, cx);
        // AX/button activation uses normal click handlers, but that synthetic
        // pointer event must not erase the keyboard's focus-visible state.
        set_keyboard_focus_visible(true,window);
    }); }
    true
}

pub fn test_snapshot(window: &Window) -> serde_json::Value {
    state(window).map(|state| {
        let state = state.borrow();
        serde_json::json!({"keyboardFocusVisible":state.keyboard_focus_visible,"focusOutline":state.painted_focus_outline,"tree":state.snapshot,"controls":state.entries.iter().map(|entry|
            serde_json::json!({"key":entry.key,"id":entry.id,"role":entry.node.role(),"label":entry.node.label(),"bounds":entry.node.bounds()})).collect::<Vec<_>>()})
    }).unwrap_or(serde_json::Value::Null)
}

/// Queries the actual NSAccessibility objects (not the Rust model) on locked
/// validation Macs, where the external AX server does not enumerate windows.
#[cfg(target_os = "macos")]
pub fn test_native(window: &Window, request: &serde_json::Value) -> anyhow::Result<serde_json::Value> {
    use objc::{class, msg_send, runtime::Object, sel, sel_impl};
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    anyhow::ensure!(std::env::var("BACKCHAT_TEST_HOOKS").as_deref()==Ok("1") && std::env::var_os("BACKCHAT_HOME").is_some(), "Native accessibility test bridge is disabled");
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct NativeRange { location: usize, length: usize }
    unsafe impl objc::Encode for NativeRange {
        fn encode() -> objc::Encoding { unsafe { objc::Encoding::from_str("{_NSRange=QQ}") } }
    }
    unsafe fn text(value: *mut Object) -> String {
        if value.is_null() { return String::new() }
        unsafe { let p: *const std::os::raw::c_char=msg_send![value, UTF8String]; if p.is_null() { String::new() } else { std::ffi::CStr::from_ptr(p).to_string_lossy().into_owned() } }
    }
    unsafe fn visit(node: *mut Object, depth: usize, seen: &mut std::collections::HashSet<usize>, result: &mut Vec<serde_json::Value>, target: &mut *mut Object, request: &serde_json::Value) {
        if node.is_null() || depth>30 || !seen.insert(node as usize) { return }
        unsafe {
            let role: *mut Object=msg_send![node, accessibilityRole];
            let label: *mut Object=msg_send![node, accessibilityTitle];
            let placeholder: *mut Object=msg_send![node, accessibilityPlaceholderValue];
            let role=text(role); let label=text(label);
            let enabled: bool=msg_send![node, isAccessibilityEnabled];
            let focused: bool=msg_send![node, isAccessibilityFocused];
            let value: *mut Object=msg_send![node, accessibilityValue];
            let value=if value.is_null(){String::new()}else{let desc: *mut Object=msg_send![value, description];text(desc)};
            if target.is_null() && request["action"].is_string()
                && request["label"].as_str().is_none_or(|wanted| wanted==label)
                && request["role"].as_str().is_none_or(|wanted| wanted==role)
                && request["matchValue"].as_str().is_none_or(|wanted| wanted==value) { *target=node; }
            result.push(serde_json::json!({"role":role,"label":label,"value":value,"placeholder":text(placeholder),"enabled":enabled,"focused":focused,"depth":depth}));
            let children: *mut Object=msg_send![node, accessibilityChildren];
            let count: usize=msg_send![children, count];
            for index in 0..count { let child: *mut Object=msg_send![children, objectAtIndex:index]; visit(child,depth+1,seen,result,target,request); }
        }
    }
    let handle=HasWindowHandle::window_handle(window).map_err(|error| anyhow::anyhow!("AppKit window handle: {error}"))?;
    let RawWindowHandle::AppKit(handle)=handle.as_raw() else { anyhow::bail!("Window is not an AppKit view") };
    unsafe {
        let view=handle.ns_view.as_ptr() as *mut Object;
        let children: *mut Object=msg_send![view, accessibilityChildren];
        let count: usize=msg_send![children, count];
        let mut nodes=vec![]; let mut target=std::ptr::null_mut::<Object>();let mut seen=Default::default();
        for index in 0..count { let child: *mut Object=msg_send![children, objectAtIndex:index]; visit(child,0,&mut seen,&mut nodes,&mut target,request); }
        let action=if let Some(action)=request["action"].as_str() {
            anyhow::ensure!(!target.is_null(),"Native accessibility target not found");
            match action {
                "press"=>{let performed: bool=msg_send![target, accessibilityPerformPress];serde_json::json!({"performed":performed})},
                "focus"=>{let _: ()=msg_send![target, setAccessibilityFocused:true];serde_json::json!({"performed":true})},
                "selectText"=>{
                    let range=NativeRange { location:request["range"]["location"].as_u64().unwrap_or(0) as usize, length:request["range"]["length"].as_u64().unwrap_or(0) as usize };
                    let _: ()=msg_send![target, setAccessibilitySelectedTextRange:range];
                    serde_json::json!({"performed":true})
                },
                "setValue"=>{
                    let value=request["value"].as_str().unwrap_or("");
                    let string: *mut Object=msg_send![class!(NSString), alloc];
                    let string: *mut Object=msg_send![string, initWithBytes:value.as_ptr() length:value.len() encoding:4usize];
                    let _: ()=msg_send![target, setAccessibilityValue:string];
                    let _: ()=msg_send![string, release];
                    serde_json::json!({"performed":true})
                },
                _=>anyhow::bail!("Unsupported native accessibility test action"),
            }
        } else { serde_json::Value::Null };
        Ok(serde_json::json!({"nodes":nodes,"action":action}))
    }
}
#[cfg(not(target_os = "macos"))]
pub fn test_native(_: &Window, _: &serde_json::Value) -> anyhow::Result<serde_json::Value> { anyhow::bail!("AppKit accessibility requires macOS") }
