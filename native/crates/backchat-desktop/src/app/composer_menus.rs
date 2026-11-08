//! Source ComposerSessionControls + grouped-command-menu + footer picker contracts.
use super::*;
use std::{cell::RefCell, rc::Rc};
mod model;
#[derive(Clone, PartialEq, Debug)]
enum MenuKind {
    Run,
    Agents,
    Config(String),
    Permissions,
    Projects,
    Runtime,
    Workspace,
}
#[derive(Clone)]
enum Action {
    Sub(MenuKind),
    Config(String, Value),
    Agent(String),
    Reset,
    Permission(String),
    Project(String, PathBuf),
    Directory(PathBuf),
    Browse,
    NoProject,
    Runtime(Value),
    Workspace(String),
    Settings,
    Auth,
}
#[derive(Clone)]
struct Entry {
    id: String,
    label: String,
    value: String,
    keywords: Vec<String>,
    group: String,
    hint: String,
    trailing: String,
    icon: String,
    checked: bool,
    disabled: bool,
    plain: bool,
    separator: bool,
    pinned: bool,
    heading_only: bool,
    action: Action,
}
impl Entry {
    fn new(id: impl Into<String>, label: impl Into<String>, action: Action) -> Self {
        let id = id.into();
        let label = label.into();
        Self {
            id: id.clone(),
            value: label.clone(),
            keywords: vec![],
            label,
            group: String::new(),
            hint: String::new(),
            trailing: String::new(),
            icon: String::new(),
            checked: false,
            disabled: false,
            plain: false,
            separator: false,
            pinned: false,
            heading_only: false,
            action,
        }
    }
    fn from_value(v: Value, action: Action) -> Self {
        let mut e = Self::new(
            v["id"].as_str().unwrap_or(""),
            v["label"].as_str().unwrap_or(""),
            action,
        );
        e.value = v["value"].as_str().unwrap_or(&e.label).into();
        e.keywords = v["keywords"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect();
        e.hint = v["hint"].as_str().unwrap_or("").into();
        e.trailing = v["trailing"].as_str().unwrap_or("").into();
        e.icon = v["icon"].as_str().unwrap_or("").into();
        e.checked = v["checked"] == true;
        e.disabled = v["disabled"] == true;
        e.plain = v["plain"] == true;
        e.separator = v["separator"] == true;
        e.pinned = v["pinned"] == true;
        e.heading_only = v["headingOnly"] == true;
        e
    }
}
pub(super) struct ComposerMenus {
    query: Entity<TextInput>,
    root: Option<MenuKind>,
    child: Option<MenuKind>,
    index: usize,
    root_index: usize,
    roving: bool,
    menu_focus: FocusHandle,
    focuses: HashMap<String, FocusHandle>,
    return_to: String,
    bounds: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    row_bounds: Rc<RefCell<HashMap<String, Bounds<Pixels>>>>,
    scroll: ScrollHandle,
    last_signature: String,
    summary_overflow: HashMap<String, bool>,
}
impl ComposerMenus {
    pub fn new(w: &mut Window, cx: &mut Context<Backchat>) -> Self {
        let query = cx.new(|cx| {
            let mut input = TextInput::new("Search…", false, cx);
            input.completion_active = true;
            input.menu_navigation = true;
            input.min_height = 24.;
            input.max_height = 24.;
            input.font_size = 12.;
            input.line_height = 16.;
            input
        });
        cx.subscribe_in(&query, w, |s, _, event, w, cx| match event {
            InputEvent::Changed(_) => {
                s.composer_menus.index = 0;
                s.composer_menus.scroll.set_offset(point(px(0.), px(0.)));
                cx.notify();
            }
            InputEvent::Navigate(delta) => s.navigate_composer_menu(*delta, cx),
            InputEvent::NavigateEdge(end) => {
                if let Some(kind) = s.current_menu_kind() {
                    let rows = s.filtered_composer_entries(&kind, cx);
                    s.composer_menus.index = if *end {
                        rows.len().saturating_sub(1)
                    } else {
                        0
                    };
                    s.composer_menus.roving = true;
                    s.scroll_composer_selection(&rows);
                    cx.notify();
                }
            }
            InputEvent::Submit { .. } => s.select_composer_menu(w, cx),
            InputEvent::Escape => s.close_composer_menu(w, cx),
            _ => {}
        })
        .detach();
        Self {
            query,
            root: None,
            child: None,
            index: 0,
            root_index: 0,
            roving: false,
            menu_focus: cx.focus_handle(),
            focuses: [
                "permissions",
                "agent-picker",
                "runtime-location",
                "project-picker",
                "workspace-picker",
            ]
            .into_iter()
            .map(|id| (id.into(), cx.focus_handle()))
            .collect(),
            return_to: String::new(),
            bounds: Rc::default(),
            row_bounds: Rc::default(),
            scroll: ScrollHandle::new(),
            last_signature: String::new(),
            summary_overflow: HashMap::new(),
        }
    }
    pub fn apply_theme(&self, t: Theme, cx: &mut Context<Backchat>) {
        self.query.update(cx, |i, cx| {
            i.foreground = t.fg;
            i.hint = t.subtle;
            cx.notify();
        });
    }
}
impl Backchat {
    fn composer_menu_kind(&self) -> Option<MenuKind> {
        match &self.popup {
            Some(Popup::Run) => Some(MenuKind::Run),
            Some(Popup::Agents) => Some(MenuKind::Agents),
            Some(Popup::Config(id)) => Some(MenuKind::Config(id.clone())),
            Some(Popup::Permissions) => Some(MenuKind::Permissions),
            Some(Popup::Projects) => Some(MenuKind::Projects),
            Some(Popup::RuntimeLocations) => Some(MenuKind::Runtime),
            _ if self.workspace_menu_open() => Some(MenuKind::Workspace),
            _ => None,
        }
    }
    fn menu_trigger_key(&self, kind: &MenuKind) -> String {
        match kind {
            MenuKind::Run | MenuKind::Agents => "agent-picker".into(),
            MenuKind::Config(id) => {
                if crate::composer_logic::permission_option(&self.composer_options())
                    .is_some_and(|o| o["id"] == *id)
                {
                    "permissions".into()
                } else {
                    format!("config-{id}")
                }
            }
            MenuKind::Permissions => "permissions".into(),
            MenuKind::Projects => "project-picker".into(),
            MenuKind::Runtime => "runtime-location".into(),
            MenuKind::Workspace => "workspace-picker".into(),
        }
    }
    pub(super) fn sync_composer_menus(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.sync_composer_auth(w, cx);
        for option in self.composer_options() {
            if let Some(id) = option["id"].as_str() {
                self.composer_menus
                    .focuses
                    .entry(format!("config-{id}"))
                    .or_insert_with(|| cx.focus_handle());
            }
            let text = config_label(&option);
            if !self.composer_menus.summary_overflow.contains_key(&text) {
                let run = TextRun {
                    inline_box: None,
                    font_size: None,
                    len: text.len(),
                    font: font(".AppleSystemUIFont"),
                    color: self.theme.fg,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                    letter_spacing: px(0.),
                };
                let overflow = w
                    .text_system()
                    .shape_line(text.replace('\n', " ").into(), px(12.), &[run], None)
                    .width
                    > px(140.);
                self.composer_menus.summary_overflow.insert(text, overflow);
            }
        }
        let kind = self.composer_menu_kind();
        if kind == self.composer_menus.root {
            if let Some(current) = self.current_menu_kind() {
                let entries = self.composer_entries(&current);
                let selected = entries
                    .iter()
                    .find(|e| e.checked)
                    .map(|e| e.id.clone())
                    .unwrap_or_default();
                if selected != self.composer_menus.last_signature {
                    self.composer_menus.last_signature = selected;
                    self.composer_menus
                        .query
                        .update(cx, |i, cx| i.set_text("", cx));
                    self.composer_menus.index = entries.iter().position(|e| e.checked).unwrap_or(0);
                    self.composer_menus.roving = false;
                    self.scroll_composer_selection(&entries);
                    cx.notify();
                }
            }
            return;
        }
        self.composer_menus.root = kind.clone();
        self.composer_menus.child = None;
        self.composer_menus.roving = false;
        self.composer_menus.last_signature.clear();
        if let Some(kind) = kind {
            self.composer_menus.return_to = self.menu_trigger_key(&kind);
            let placeholder = self.menu_placeholder(&kind);
            self.composer_menus.query.update(cx, |i, cx| {
                i.placeholder = placeholder.into();
                i.set_text("", cx)
            });
            let entries = self.composer_entries(&kind);
            self.composer_menus.last_signature = entries
                .iter()
                .find(|e| e.checked)
                .map(|e| e.id.clone())
                .unwrap_or_default();
            self.composer_menus.index = entries.iter().position(|e| e.checked).unwrap_or(0);
            self.composer_menus.root_index = 0;
            self.composer_menus.scroll.set_offset(point(px(0.), px(0.)));
            if self.menu_shows_search(&kind, &entries) {
                w.focus(&self.composer_menus.query.read(cx).focus);
            } else {
                w.focus(&self.composer_menus.menu_focus);
            }
            cx.notify();
        }
    }
    pub(super) fn composer_menu_trigger(
        &self,
        id: impl Into<String>,
        label: &str,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let id = id.into();
        let focus = self
            .composer_menus
            .focuses
            .get(&id)
            .cloned()
            .unwrap_or_else(|| self.composer_menus.menu_focus.clone());
        let bounds = self.composer_menus.bounds.clone();
        let key = id.to_string();
        let open = self
            .composer_menus
            .root
            .as_ref()
            .is_some_and(|kind| self.menu_trigger_key(kind) == id);
        let t = self.theme;
        let paint_focus = focus.clone();
        let disabled = (matches!(id.as_str(), "project-picker" | "workspace-picker")
            && !self.active.starts_with("draft"))
            || (id == "agent-picker" && self.composer_auth_status().1);
        let focus = focus.tab_stop(!disabled);
        let accessible = match id.as_str() {
            "agent-picker" => {
                let options = self.composer_options();
                let summary = options
                    .iter()
                    .find(|o| o["category"] == "model")
                    .map(config_label)
                    .unwrap_or_else(|| self.translated("chat.configure"));
                let agent = self
                    .agents
                    .iter()
                    .find(|a| a.id == self.selected_agent)
                    .map(|a| a.label.as_str())
                    .unwrap_or("");
                if agent.is_empty() {
                    format!(
                        "Run on {} with no harness setup",
                        self.runtime_location_label()
                    )
                } else {
                    format!(
                        "Run on {} with {} using {}",
                        self.runtime_location_label(),
                        agent,
                        summary
                    )
                }
            }
            "permissions" => crate::composer_logic::permission_option(&self.composer_options())
                .map(config_label)
                .unwrap_or_else(|| match self.config["default"]["permission_mode"].as_str() {
                    Some("auto") => self.tr("Full access", "完全访问"),
                    Some("read_only") => self.tr("Read-only", "只读"),
                    _ => self.tr("Ask each time", "每次询问"),
                }.into()),
            "runtime-location" => self.runtime_location_label(),
            "project-picker" => self
                .projects
                .iter()
                .find(|p| Some(&p.id) == self.project.as_ref())
                .map(|p| p.name.clone())
                .unwrap_or_else(|| self.translated("chat.chooseProject")),
            "workspace-picker" => self
                .workspace_menu_entries()
                .iter()
                .find(|e| e["checked"] == true)
                .and_then(|e| e["label"].as_str())
                .unwrap_or("Local")
                .into(),
            _ => label.into(),
        };
        self.button(id.clone(), label.to_owned())
            .relative()
            .track_focus(&focus)
            .focusable()
            .tab_stop(!disabled)
            .child(crate::accessibility::marker(
                id.clone(),
                accesskit::Role::Button,
                accessible,
                None,
                disabled,
            ))
            .when(open, |d| d.bg(t.control.hover))
            .when(!open, |d| {
                d.focus_visible(move |style| style.bg(t.control.open))
            })
            .child(
                canvas(
                    move |bounds_here, _, _| {
                        bounds.borrow_mut().insert(key.clone(), bounds_here);
                    },
                    move |bounds, _, w, _| {
                        if !open
                            && paint_focus.is_focused(w)
                            && crate::accessibility::keyboard_focus_visible(w)
                        {
                            w.paint_quad(quad(
                                bounds.dilate(px(4.)),
                                px(12.),
                                rgba(0),
                                px(2.),
                                t.fg,
                                BorderStyle::Solid,
                            ));
                        }
                    },
                )
                .absolute()
                .inset_0(),
            )
            .on_key_down(cx.listener(move |s, e: &KeyDownEvent, w, cx| {
                if !disabled
                    && matches!(e.keystroke.key.as_str(), "enter" | "space" | "down" | "up")
                {
                    match id.as_str() {
                        "agent-picker" => s.popup = Some(Popup::Run),
                        "permissions" => {
                            s.popup = Some(
                                crate::composer_logic::permission_option(&s.composer_options())
                                    .and_then(|v| v["id"].as_str())
                                    .map(|id| Popup::Config(id.into()))
                                    .unwrap_or(Popup::Permissions),
                            )
                        }
                        "project-picker" => s.popup = Some(Popup::Projects),
                        "runtime-location" => {
                            s.popup = Some(Popup::RuntimeLocations);
                            s.load_runtime_locations(cx);
                        }
                        "workspace-picker" => s.open_workspace_menu_from_keyboard(cx),
                        _ => {
                            if let Some(config) = id.strip_prefix("config-") {
                                s.popup = Some(Popup::Config(config.into()));
                            }
                        }
                    }
                    s.sync_composer_menus(w, cx);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
    }
    fn close_composer_menu(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.popup = None;
        self.workspace_menu_close();
        self.composer_menus.root = None;
        self.composer_menus.child = None;
        if let Some(focus) = self
            .composer_menus
            .focuses
            .get(&self.composer_menus.return_to)
        {
            w.focus(focus);
        }
        cx.notify();
    }
    fn current_menu_kind(&self) -> Option<MenuKind> {
        self.composer_menus
            .child
            .clone()
            .or_else(|| self.composer_menus.root.clone())
    }
    fn menu_placeholder(&self, kind: &MenuKind) -> String {
        self.translated(match kind {
            MenuKind::Projects => "chat.chooseProject",
            MenuKind::Runtime => "chat.whereRuns",
            MenuKind::Workspace => "workspace.search",
            _ => "chat.searchOptions",
        })
    }
    fn menu_shows_search(&self, kind: &MenuKind, entries: &[Entry]) -> bool {
        matches!(
            kind,
            MenuKind::Projects | MenuKind::Runtime | MenuKind::Workspace
        ) || (!matches!(kind, MenuKind::Run | MenuKind::Permissions)
            && (entries.len() >= 8 || entries.iter().any(|e| !e.group.is_empty())))
    }
    fn open_composer_submenu(&mut self, kind: MenuKind, w: &mut Window, cx: &mut Context<Self>) {
        if self.composer_menus.child.as_ref() == Some(&kind) {
            return;
        }
        self.composer_menus.root_index = self.composer_menus.index;
        self.composer_menus.child = Some(kind.clone());
        let placeholder = self.menu_placeholder(&kind);
        self.composer_menus.query.update(cx, |i, cx| {
            i.placeholder = placeholder.into();
            i.set_text("", cx)
        });
        let entries = self.composer_entries(&kind);
        self.composer_menus.last_signature = entries
            .iter()
            .find(|e| e.checked)
            .map(|e| e.id.clone())
            .unwrap_or_default();
        self.composer_menus.index = entries.iter().position(|e| e.checked).unwrap_or(0);
        self.composer_menus.roving = false;
        self.composer_menus.scroll.set_offset(point(px(0.), px(0.)));
        if self.menu_shows_search(&kind, &entries) {
            w.focus(&self.composer_menus.query.read(cx).focus);
        } else {
            w.focus(&self.composer_menus.menu_focus);
        }
        cx.notify();
    }
    fn navigate_composer_menu(&mut self, delta: isize, cx: &mut Context<Self>) {
        let Some(kind) = self.current_menu_kind() else {
            return;
        };
        let rows = self.filtered_composer_entries(&kind, cx);
        if rows.is_empty() {
            return;
        }
        let mut index = self.composer_menus.index.min(rows.len() - 1);
        for _ in 0..rows.len() {
            index = (index as isize + delta).rem_euclid(rows.len() as isize) as usize;
            if !rows[index].disabled && !rows[index].heading_only {
                break;
            }
        }
        self.composer_menus.index = index;
        self.composer_menus.roving = true;
        self.scroll_composer_selection(&rows);
        cx.notify();
    }
    fn scroll_composer_selection(&self, rows: &[Entry]) {
        let mut child = 0;
        let mut group = "";
        for (index, row) in rows.iter().enumerate() {
            if row.separator && index > 0 {
                child += 1;
            }
            if !row.group.is_empty() && row.group != group {
                child += 1;
            }
            group = &row.group;
            if index == self.composer_menus.index {
                self.composer_menus.scroll.scroll_to_item(child);
                break;
            }
            child += 1;
        }
    }
    fn select_composer_menu(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(kind) = self.current_menu_kind() {
            if let Some(entry) = self
                .filtered_composer_entries(&kind, cx)
                .get(self.composer_menus.index)
                .cloned()
            {
                self.apply_composer_menu(entry, w, cx);
            }
        }
    }
    fn apply_composer_menu(&mut self, entry: Entry, w: &mut Window, cx: &mut Context<Self>) {
        if entry.disabled || entry.heading_only {
            return;
        }
        match entry.action {
            Action::Sub(kind) => {
                self.open_composer_submenu(kind, w, cx);
                return;
            }
            Action::Config(id, value) => {
                self.set_composer_config(id.clone(), value, cx);
                if crate::composer_logic::permission_option(&self.composer_options())
                    .is_some_and(|o| o["id"] == id)
                    && self.config["default"]["permission_mode"] != "ask"
                {
                    self.setting("default", "permission_mode", json!("ask"), cx);
                }
            }
            Action::Agent(id) => {
                self.selected_agent = id;
            }
            Action::Reset => {
                self.composer_state.overrides.remove(&self.active);
                if let Some(values) = self.composer_state.recent["configByAgent"].as_object_mut() {
                    values.remove(&self.selected_agent);
                }
                if let Ok(bytes) = serde_json::to_vec(&self.composer_state.recent) {
                    let _ = std::fs::write(
                        self.root.join("backchat-native-run-preferences.json"),
                        bytes,
                    );
                }
            }
            Action::Permission(value) => {
                self.setting("default", "permission_mode", json!(value), cx)
            }
            Action::Project(id, path) => {
                self.project = Some(id);
                self.cwd = path;
            }
            Action::Directory(path) => {
                self.project = self
                    .projects
                    .iter()
                    .find(|p| p.primary_folder == path.to_string_lossy())
                    .map(|p| p.id.clone());
                self.cwd = path;
            }
            Action::NoProject => {
                self.project = None;
                self.cwd = self.root.join("workspaces");
            }
            Action::Browse => {
                self.close_composer_menu(w, cx);
                self.choose_folder(false, cx);
                return;
            }
            Action::Runtime(value) => self.select_runtime_menu_entry(&value, cx),
            Action::Workspace(id) => {
                self.select_workspace_menu_entry(&id, w, cx);
                if id == "new-workspace" {
                    self.popup = None;
                    self.composer_menus.root = None;
                    self.composer_menus.child = None;
                    cx.notify();
                    return;
                }
            }
            Action::Auth => {
                self.close_composer_menu(w, cx);
                self.open_composer_auth(w, cx);
                return;
            }
            Action::Settings => {
                self.previous_page = self.page.clone();
                self.page = Page::Settings("agents".into());
            }
        }
        self.close_composer_menu(w, cx);
    }
    fn composer_entries(&self, kind: &MenuKind) -> Vec<Entry> {
        match kind {
            MenuKind::Run => {
                let mut agent = Entry::new(
                    "harness",
                    self.translated("chat.harness"),
                    Action::Sub(MenuKind::Agents),
                );
                agent.icon = "bot.svg".into();
                agent.trailing = self
                    .agents
                    .iter()
                    .find(|a| a.id == self.selected_agent)
                    .map(|a| a.label.clone())
                    .unwrap_or_else(|| self.translated("chat.noHarness"));
                let mut rows = vec![agent];
                for option in crate::composer_logic::run_options(&self.composer_options()) {
                    let id = option["id"].as_str().unwrap_or("");
                    let mut row = Entry::new(
                        id,
                        if option["category"] == "model" {
                            self.translated("chat.model")
                        } else if option["category"] == "thought_level" {
                            self.translated("chat.effort")
                        } else if crate::composer_logic::fast_option(&option) {
                            self.translated("chat.fast")
                        } else {
                            option["name"].as_str().unwrap_or("").into()
                        },
                        Action::Sub(MenuKind::Config(id.into())),
                    );
                    row.icon = option_icon(&option).into();
                    row.trailing = if option["type"] == "boolean" {
                        if option["currentValue"] == true {
                            "On"
                        } else {
                            "Off"
                        }
                        .into()
                    } else {
                        config_label(&option)
                    };
                    row.separator = rows.len() == 1;
                    rows.push(row);
                }
                if rows.len() > 1 && self.active.starts_with("draft") {
                    let mut reset = Entry::new(
                        "reset",
                        self.translated("chat.resetToDefault"),
                        Action::Reset,
                    );
                    reset.icon = "rotate-ccw.svg".into();
                    reset.separator = true;
                    rows.push(reset);
                }
                rows
            }
            MenuKind::Agents => {
                let mut rows = self
                    .agents
                    .iter()
                    .filter(|a| a.enabled && a.installed)
                    .map(|a| {
                        let mut row = Entry::new(&a.id, &a.label, Action::Agent(a.id.clone()));
                        row.value = format!("{} {}", a.label, a.id);
                        row.keywords = vec![a.label.clone(), a.id.clone()];
                        row.checked = a.id == self.selected_agent;
                        row.disabled = !self.active.starts_with("draft");
                        row.icon = "bot.svg".into();
                        row
                    })
                    .collect::<Vec<_>>();
                let needed = self.composer_auth_status().0;
                let logout = self
                    .chats
                    .get(&self.active)
                    .and_then(|c| c.auth_state.supports_logout)
                    == Some(true)
                    || self
                        .agent_setup
                        .inspections
                        .get(&self.selected_agent)
                        .is_some_and(|i| i.auth["supportsLogout"] == true);
                if needed || logout {
                    let mut auth = Entry::new(
                        "auth",
                        self.translated(if needed {
                            "chat.signIn"
                        } else {
                            "auth.switchAccount"
                        }),
                        Action::Auth,
                    );
                    auth.icon = "log-in.svg".into();
                    rows.insert(0, auth);
                }
                if rows.is_empty() {
                    let mut row = Entry::new(
                        "__settings__",
                        self.translated("chat.noHarness"),
                        Action::Settings,
                    );
                    row.hint = "Open Settings to install and enable".into();
                    row.icon = "terminal.svg".into();
                    rows.push(row);
                }
                rows
            }
            MenuKind::Config(id) => {
                let Some(option) = self.composer_options().into_iter().find(|o| o["id"] == *id)
                else {
                    return vec![];
                };
                if option["type"] == "boolean" {
                    let mut row = Entry::new(
                        id,
                        option["name"].as_str().unwrap_or(""),
                        Action::Config(id.clone(), json!(option["currentValue"] != true)),
                    );
                    row.checked = option["currentValue"] == true;
                    row.hint = option["description"]
                        .as_str()
                        .unwrap_or(if row.checked { "On" } else { "Off" })
                        .into();
                    row.icon = option_icon(&option).into();
                    return vec![row];
                }
                crate::composer_logic::flat_values(&option)
                    .into_iter()
                    .map(|item| {
                        let value = item["value"].as_str().unwrap_or("");
                        let label = item["name"].as_str().unwrap_or("");
                        let group = item["groupName"].as_str().unwrap_or("");
                        let mut row = Entry::new(
                            value,
                            label,
                            Action::Config(id.clone(), item["value"].clone()),
                        );
                        row.group = group.trim().into();
                        row.hint =
                            crate::composer_logic::option_hint(&option, &item).unwrap_or_default();
                        row.checked = option["currentValue"] == item["value"];
                        row.icon = option_icon(&option).into();
                        row.value = [label, group, &row.hint, group, value]
                            .into_iter()
                            .filter(|s| !s.is_empty())
                            .collect::<Vec<_>>()
                            .join(" ");
                        row.keywords = [label, group, value, row.hint.as_str()]
                            .into_iter()
                            .filter(|s| !s.is_empty())
                            .map(str::to_owned)
                            .collect();
                        row
                    })
                    .collect()
            }
            MenuKind::Permissions => [
                (
                    "auto",
                    self.tr("Full access", "完全访问"),
                    "Auto-approve every tool. Use with trusted agents.",
                ),
                (
                    "ask",
                    self.tr("Ask each time", "每次询问"),
                    "Show a modal for every tool call.",
                ),
                (
                    "read_only",
                    self.tr("Read-only", "只读"),
                    "Auto-reject anything that writes.",
                ),
            ]
            .into_iter()
            .map(|(id, label, hint)| {
                let mut row = Entry::new(id, label, Action::Permission(id.into()));
                row.hint = hint.into();
                row.checked = self.config["default"]["permission_mode"] == id;
                row.icon = "shield-ask.svg".into();
                row
            })
            .collect(),
            MenuKind::Projects => {
                let mut rows = vec![];
                let mut seen = HashSet::new();
                let mut projects = self.projects.iter().collect::<Vec<_>>();
                projects.sort_by(|a, b| b.updated_at.cmp(&a.updated_at).then(b.id.cmp(&a.id)));
                for project in projects {
                    seen.extend(project.source_folders.iter().cloned());
                    let mut row = Entry::new(
                        &project.id,
                        &project.name,
                        Action::Project(project.id.clone(), PathBuf::from(&project.primary_folder)),
                    );
                    row.value = project.primary_folder.clone();
                    row.keywords = std::iter::once(project.name.clone())
                        .chain(project.source_folders.iter().cloned())
                        .collect();
                    row.group = self.translated("sidebar.projects");
                    row.icon = "folder-open.svg".into();
                    row.checked = self.project.as_deref() == Some(&project.id);
                    rows.push(row);
                }
                let mut recent_count = 0;
                for session in self.sessions.iter().take(50) {
                    let cwd = session.cwd.trim();
                    let parts = cwd
                        .split(['/', '\\'])
                        .filter(|s| !s.is_empty())
                        .collect::<Vec<_>>();
                    let managed = parts.windows(2).any(|v| v == [".oma", "worktrees"]);
                    let per_session = parts.len() >= 2
                        && parts[parts.len() - 2] == "sessions"
                        && (parts[parts.len() - 1].starts_with("sess-")
                            || parts[parts.len() - 1].starts_with("fork-"));
                    if cwd.is_empty()
                        || session.workspace_id.is_some()
                        || managed
                        || per_session
                        || !seen.insert(cwd.into())
                    {
                        continue;
                    }
                    let path = PathBuf::from(cwd);
                    let mut row = Entry::new(
                        &session.cwd,
                        path.file_name().unwrap_or_default().to_string_lossy(),
                        Action::Directory(path.clone()),
                    );
                    row.value = session.cwd.clone();
                    row.group = self.translated("chat.recentDirectories");
                    row.icon = "folder-open.svg".into();
                    row.checked = self.cwd == path;
                    rows.push(row);
                    recent_count += 1;
                    if recent_count >= 8 {
                        break;
                    }
                }
                let mut browse =
                    Entry::new("browse", self.translated("common.browse"), Action::Browse);
                browse.value = format!("{} browse", browse.label);
                browse.icon = "folder-open.svg".into();
                browse.separator = !rows.is_empty();
                rows.push(browse);
                let mut no = Entry::new(
                    "no-project",
                    self.translated("chat.noProject"),
                    Action::NoProject,
                );
                no.value = format!("{} no project", no.label);
                no.checked = self.project.is_none() && self.cwd == self.root.join("workspaces");
                no.icon = "x.svg".into();
                rows.push(no);
                rows
            }
            MenuKind::Runtime => self
                .runtime_menu_entries()
                .into_iter()
                .map(|v| Entry::from_value(v.clone(), Action::Runtime(v)))
                .collect(),
            MenuKind::Workspace => self
                .workspace_menu_entries()
                .into_iter()
                .map(|v| {
                    let id = v["id"].as_str().unwrap_or("").to_owned();
                    Entry::from_value(v, Action::Workspace(id))
                })
                .collect(),
        }
    }
    fn filtered_composer_entries(&self, kind: &MenuKind, cx: &App) -> Vec<Entry> {
        let entries = self.composer_entries(kind);
        let query = if self.menu_shows_search(kind, &entries) {
            self.composer_menus.query.read(cx).text()
        } else {
            String::new()
        };
        if query.trim().is_empty() {
            return entries;
        }
        let mut groups: Vec<Vec<(usize, f64, Entry)>> = vec![];
        let mut name = String::new();
        for (i, entry) in entries.into_iter().enumerate() {
            if groups.is_empty() || entry.group != name || entry.separator {
                groups.push(vec![]);
                name = entry.group.clone();
            }
            let score = model::item_score(&entry.value, &entry.keywords, &query);
            if score > 0. || entry.pinned {
                groups.last_mut().unwrap().push((i, score, entry));
            }
        }
        groups
            .into_iter()
            .flat_map(|mut group| {
                group.sort_by(|a, b| {
                    b.2.pinned
                        .cmp(&a.2.pinned)
                        .then(b.1.total_cmp(&a.1))
                        .then(a.0.cmp(&b.0))
                });
                group.into_iter().map(|(_, _, e)| e)
            })
            .collect()
    }
    fn composer_menu_height(&self, kind: &MenuKind, cx: &App) -> f32 {
        let comfortable = matches!(
            kind,
            MenuKind::Projects | MenuKind::Runtime | MenuKind::Workspace
        );
        let rows = self.filtered_composer_entries(kind, cx);
        let mut group = String::new();
        let mut height: f32 = 0.;
        for (index, row) in rows.iter().enumerate() {
            if row.separator && index > 0 {
                height += 9.;
            }
            if !row.group.is_empty() && row.group != group {
                height += 28.;
            }
            group = row.group.clone();
            height += if row.heading_only {
                32.
            } else if *kind == MenuKind::Run {
                40.
            } else {
                16. + if row.hint.is_empty() { 0. } else { 16. }
                    + if comfortable { 12. } else { 8. }
            };
        }
        if rows.is_empty() {
            height = if comfortable { 272. } else { 344. };
        }
        let search = self.menu_shows_search(kind, &self.composer_entries(kind));
        (10. + if search {
            if comfortable { 36. } else { 28. }
        } else {
            0.
        } + height.min(if comfortable { 288. } else { 360. }))
        .min(if comfortable { 334. } else { 420. })
    }
    fn composer_menu_panel(&self, kind: &MenuKind, child: bool, cx: &Context<Self>) -> Div {
        let t = self.theme;
        let comfortable = matches!(
            kind,
            MenuKind::Projects | MenuKind::Runtime | MenuKind::Workspace
        );
        let is_run = *kind == MenuKind::Run;
        let entries = if is_run {
            self.composer_entries(kind)
        } else {
            self.filtered_composer_entries(kind, cx)
        };
        let search = self.menu_shows_search(kind, &self.composer_entries(kind));
        let mut list = div()
            .id(if child {
                "composer-submenu-list"
            } else {
                "composer-menu-list"
            })
            .min_h_0()
            .max_h(px(if comfortable { 288. } else { 360. }))
            .overflow_y_scroll()
            .flex()
            .flex_col();
        if !is_run {
            list = list.track_scroll(&self.composer_menus.scroll);
        }
        let mut group = String::new();
        for (index, entry) in entries.iter().enumerate() {
            if entry.separator && index > 0 {
                list = list.child(div().h(px(1.)).my(px(4.)).bg(t.border));
            }
            if entry.group != group && !entry.group.is_empty() {
                list = list.child(
                    div()
                        .pl(px(if comfortable { 32. } else { 26. }))
                        .pr_2()
                        .py(px(6.))
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(t.muted)
                        .child(entry.group.clone()),
                );
            }
            group = entry.group.clone();
            if entry.heading_only {
                list = list.child(
                    div()
                        .px_2()
                        .py_2()
                        .text_size(px(12.))
                        .text_color(t.subtle)
                        .child(entry.label.clone()),
                );
                continue;
            }
            let selected = if is_run && self.composer_menus.child.is_some() {
                self.composer_menus.root_index == index
            } else {
                self.composer_menus.index == index && self.composer_menus.roving
            };
            let row_id = format!(
                "composer-{}-{}",
                if child { "child" } else { "root" },
                entry.id
            );
            let saved_id = row_id.clone();
            let accessibility_id = row_id.clone();
            let bounds = self.composer_menus.row_bounds.clone();
            let entry_click = entry.clone();
            let entry_hover = entry.clone();
            let parent = is_run;
            let mut row = div()
                .id(ElementId::Name(row_id.into()))
                .relative()
                .flex()
                .items_center()
                .min_w_0()
                .rounded(px(4.))
                .px(px(if is_run {
                    8.
                } else if comfortable {
                    8.
                } else {
                    6.
                }))
                .py(px(if is_run || comfortable { 6. } else { 4. }))
                .gap(px(if comfortable { 8. } else { 6. }))
                .text_size(px(if entry.plain { 14. } else { 12. }))
                .line_height(px(16.))
                .text_color(t.fg)
                .cursor_pointer()
                .when(is_run, |d| d.min_h(px(40.)))
                .when(entry.disabled, |d| d.opacity(0.5))
                .when(entry.checked, |d| d.bg(t.surface.selected))
                .when(selected && !entry.checked, |d| d.bg(t.control.hover))
                .when(!entry.checked && !entry.disabled, |d| {
                    d.hover(move |style| style.bg(t.control.hover))
                })
                .child(crate::accessibility::marker(
                    accessibility_id,
                    if is_run {
                        accesskit::Role::MenuItem
                    } else {
                        accesskit::Role::ListBoxOption
                    },
                    [
                        entry.label.as_str(),
                        entry.hint.as_str(),
                        entry.trailing.as_str(),
                    ]
                    .into_iter()
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(" "),
                    Some(entry.checked),
                    entry.disabled,
                ))
                .child(
                    canvas(
                        move |b, _, _| {
                            bounds.borrow_mut().insert(saved_id.clone(), b);
                        },
                        |_, _, _, _| {},
                    )
                    .absolute()
                    .inset_0(),
                )
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(
                    cx.listener(move |s, _, w, cx| {
                        s.apply_composer_menu(entry_click.clone(), w, cx)
                    }),
                )
                .on_mouse_move(cx.listener(move |s, _: &MouseMoveEvent, w, cx| {
                    if entry_hover.disabled {
                        return;
                    }
                    if parent {
                        if s.composer_menus.root_index != index || s.composer_menus.child.is_none()
                        {
                            s.composer_menus.index = index;
                            s.composer_menus.root_index = index;
                            s.composer_menus.roving = true;
                            if let Action::Sub(kind) = &entry_hover.action {
                                s.open_composer_submenu(kind.clone(), w, cx);
                            } else {
                                s.composer_menus.child = None;
                                cx.notify();
                            }
                        }
                    } else if s.composer_menus.index != index || !s.composer_menus.roving {
                        s.composer_menus.index = index;
                        s.composer_menus.roving = true;
                        cx.notify();
                    }
                }));
            if !entry.plain {
                row = row.child(
                    div()
                        .w(px(if comfortable { 16. } else { 14. }))
                        .flex_shrink_0()
                        .when(!entry.icon.is_empty(), |d| {
                            d.child(
                                svg()
                                    .path(entry.icon.clone())
                                    .size(px(if comfortable { 16. } else { 14. }))
                                    .flex_shrink_0()
                                    .text_color(t.subtle),
                            )
                        }),
                );
            }
            let label = div()
                .flex_1()
                .min_w_0()
                .child(div().truncate().child(entry.label.clone()))
                .when(!entry.hint.is_empty(), |d| {
                    d.child(
                        div()
                            .text_size(px(11.))
                            .line_height(px(16.))
                            .text_color(t.subtle)
                            .truncate()
                            .child(entry.hint.clone()),
                    )
                });
            row = row.child(label);
            if !entry.trailing.is_empty() {
                row = row.child(
                    div()
                        .max_w(px(120.))
                        .truncate()
                        .text_color(t.subtle)
                        .child(entry.trailing.clone()),
                );
            }
            if matches!(entry.action, Action::Sub(_)) {
                row = row.child(icon("chevron-right.svg", 14.).text_color(t.subtle));
            } else if !entry.plain {
                row = row.child(
                    div()
                        .w(px(if comfortable { 16. } else { 14. }))
                        .flex_shrink_0()
                        .when(entry.checked, |d| {
                            d.child(icon("check.svg", 14.).text_color(t.muted))
                        }),
                );
            }
            list = list.child(row);
        }
        if entries.is_empty() {
            list = list.child(
                div()
                    .h(px(if comfortable { 272. } else { 344. }))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.))
                    .text_color(t.subtle)
                    .child(self.translated("chat.noMatchingOptions")),
            );
        }
        let panel_bounds = self.composer_menus.bounds.clone();
        let panel_key = if child { "menu-child" } else { "menu-root" };
        let mut panel = div()
            .relative()
            .w(px(self.layout().composer.menu_width))
            .max_h(px(if comfortable { 334. } else { 420. }))
            .min_h_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(12.))
            .border_1()
            .border_color(t.border)
            .bg(t.panel)
            .shadow_lg()
            .p(px(4.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                canvas(
                    move |b, _, _| {
                        panel_bounds.borrow_mut().insert(panel_key.into(), b);
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            );
        if search {
            panel = panel.child(
                div()
                    .h(px(if comfortable { 36. } else { 28. }))
                    .flex_shrink_0()
                    .flex()
                    .items_center()
                    .gap(px(if comfortable { 8. } else { 6. }))
                    .px(px(if comfortable { 8. } else { 6. }))
                    .when(!comfortable, |d| {
                        d.border_b_1().border_color(t.border.opacity(0.55))
                    })
                    .child(
                        icon("search.svg", if comfortable { 16. } else { 14. })
                            .text_color(t.subtle),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(self.composer_menus.query.clone()),
                    ),
            );
        }
        panel.child(list)
    }
    pub(super) fn render_composer_menus(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if let Some(dialog) = self.render_composer_auth_dialog(cx) {
            return Some(dialog);
        }
        let kind = self.composer_menu_kind()?;
        let width = self.layout().composer.menu_width;
        let key = self.menu_trigger_key(&kind);
        let bounds = self.composer_menus.bounds.borrow().get(&key).cloned();
        let anchor = self.menu_anchor.unwrap_or(point(
            px(self.viewport_width - 40.),
            px(self.viewport_height - 70.),
        ));
        let top = bounds.map_or(f32::from(anchor.y) - 14., |b| f32::from(b.top()));
        let left = bounds.map_or(f32::from(anchor.x) - 14., |b| f32::from(b.left()));
        let right = bounds.map_or(f32::from(anchor.x) + 14., |b| f32::from(b.right()));
        let x = (if matches!(kind, MenuKind::Run | MenuKind::Agents) {
            right - width
        } else {
            left
        })
        .clamp(8., (self.viewport_width - width - 8.).max(8.));
        let bottom = (self.viewport_height - top + 6.).max(8.);
        let focus = self.composer_menus.menu_focus.clone();
        let mut overlay = div()
            .id("composer-menus-overlay")
            .absolute()
            .inset_0()
            .track_focus(&focus)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, _, w, cx| s.close_composer_menu(w, cx)),
            )
            .on_key_down(cx.listener(|s, e: &KeyDownEvent, w, cx| {
                if s.composer_menus.query.read(cx).focus.is_focused(w) {
                    return;
                }
                match e.keystroke.key.as_str() {
                    "escape" => s.close_composer_menu(w, cx),
                    "down" => s.navigate_composer_menu(1, cx),
                    "up" => s.navigate_composer_menu(-1, cx),
                    "enter" | "space" => s.select_composer_menu(w, cx),
                    "right" if s.composer_menus.child.is_none() => s.select_composer_menu(w, cx),
                    "left" if s.composer_menus.child.is_some() => {
                        s.composer_menus.child = None;
                        s.composer_menus.index = s.composer_menus.root_index;
                        w.focus(&s.composer_menus.menu_focus);
                        cx.notify();
                    }
                    "home" => {
                        s.composer_menus.index = 0;
                        s.composer_menus.roving = true;
                        cx.notify();
                    }
                    "end" => {
                        if let Some(kind) = s.current_menu_kind() {
                            s.composer_menus.index = s
                                .filtered_composer_entries(&kind, cx)
                                .len()
                                .saturating_sub(1);
                            s.composer_menus.roving = true;
                            cx.notify();
                        }
                    }
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .child(
                self.composer_menu_panel(&kind, false, cx)
                    .absolute()
                    .left(px(x))
                    .bottom(px(bottom))
                    .max_h(px((top - 14.).max(80.))),
            );
        if let Some(child) = &self.composer_menus.child {
            let child_x = if x + width + 6. + width <= self.viewport_width - 16. {
                x + width + 6.
            } else {
                (x - width - 6.).max(8.)
            };
            let entry = self
                .composer_entries(&kind)
                .get(self.composer_menus.root_index)
                .cloned();
            let row = entry.and_then(|e| {
                self.composer_menus
                    .row_bounds
                    .borrow()
                    .get(&format!("composer-root-{}", e.id))
                    .cloned()
            });
            let child_height = self.composer_menu_height(child, cx);
            let child_top = row
                .map_or((top - child_height).max(16.), |b| f32::from(b.top()))
                .clamp(16., (self.viewport_height - child_height - 16.).max(16.));
            overlay = overlay.child(
                self.composer_menu_panel(child, true, cx)
                    .absolute()
                    .left(px(child_x))
                    .top(px(child_top))
                    .max_h(px((self.viewport_height - child_top - 16.).max(80.))),
            );
        }
        Some(overlay.into_any_element())
    }
}
fn option_icon(option: &Value) -> &'static str {
    if option["category"] == "model" {
        "bot.svg"
    } else if option["category"] == "thought_level" {
        "brain.svg"
    } else if crate::composer_logic::fast_option(option) {
        "zap.svg"
    } else {
        "settings.svg"
    }
}

impl Backchat {
    pub(crate) fn composer_menu_test_snapshot(&self, w: &Window, cx: &App) -> Value {
        let kind = self.current_menu_kind();
        let entries = kind
            .as_ref()
            .map(|kind| self.filtered_composer_entries(kind, cx))
            .unwrap_or_default();
        json!({"root":self.composer_menus.root.as_ref().map(|v|format!("{v:?}")),"child":self.composer_menus.child.as_ref().map(|v|format!("{v:?}")),"query":self.composer_menus.query.read(cx).text(),"index":self.composer_menus.index,"queryFocused":self.composer_menus.query.read(cx).focus.is_focused(w),"focusedTriggers":self.composer_menus.focuses.iter().filter(|(_,f)|f.is_focused(w)).map(|(k,_)|k).collect::<Vec<_>>(),"entries":entries.iter().map(|e|json!({"id":e.id,"label":e.label,"hint":e.hint,"group":e.group,"checked":e.checked,"disabled":e.disabled})).collect::<Vec<_>>(),"options":self.composer_options(),"bounds":self.composer_menus.bounds.borrow().iter().map(|(key,b)|(key.clone(),json!({"x":f32::from(b.left()),"y":f32::from(b.top()),"width":f32::from(b.size.width),"height":f32::from(b.size.height)}))).collect::<serde_json::Map<String,Value>>(),"rows":self.composer_menus.row_bounds.borrow().iter().map(|(key,b)|(key.clone(),json!({"x":f32::from(b.left()),"y":f32::from(b.top()),"width":f32::from(b.size.width),"height":f32::from(b.size.height)}))).collect::<serde_json::Map<String,Value>>()})
    }
}

struct ComposerTooltip {
    text: String,
    theme: Theme,
}
impl Render for ComposerTooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .max_w(px(480.))
            .px_2()
            .py_1()
            .rounded_md()
            .bg(self.theme.surface.raised)
            .border_1()
            .border_color(self.theme.border)
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(self.theme.fg)
            .shadow_md()
            .child(self.text.clone())
    }
}
impl Backchat {
    pub(super) fn render_composer_summary(
        &self,
        text: String,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let overflow = self
            .composer_menus
            .summary_overflow
            .get(&text)
            .copied()
            .unwrap_or(false);
        let t = self.theme;
        let tooltip = text.clone();
        div()
            .id("composer-summary")
            .min_w_0()
            .max_w(px(140.))
            .truncate()
            .child(text)
            .when(overflow, |d| {
                d.tooltip(move |_, cx| {
                    cx.new(|_| ComposerTooltip {
                        text: tooltip.clone(),
                        theme: t,
                    })
                    .into()
                })
            })
    }
    pub(super) fn composer_footer_icon(&self, path: &'static str) -> Div {
        div()
            .w(px(28.))
            .h(px(28.))
            .flex_shrink_0()
            .flex()
            .items_center()
            .justify_center()
            .child(icon(path, 14.).text_color(self.theme.muted))
    }
    pub(super) fn render_composer_project_footer(&self, cx: &Context<Self>) -> Div {
        let draft = self.active.starts_with("draft");
        if self.is_openma() {
            return div();
        }
        let selected = self
            .projects
            .iter()
            .find(|p| Some(&p.id) == self.project.as_ref())
            .or_else(|| {
                self.projects.iter().find(|p| {
                    p.source_folders
                        .iter()
                        .any(|p| std::path::Path::new(p) == self.cwd)
                })
            });
        let label = selected.map(|p| p.name.clone()).unwrap_or_else(|| {
            if self.cwd != self.root.join("workspaces") {
                self.cwd
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned()
            } else {
                self.translated("chat.chooseProject")
            }
        });
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                self.composer_menu_trigger("project-picker", "", cx)
                    .pl_0()
                    .pr(px(6.))
                    .flex()
                    .items_center()
                    .gap_1()
                    .when(!draft, |d| d.opacity(0.5).cursor_default())
                    .child(self.composer_footer_icon("folder-open.svg"))
                    .child(div().max_w(px(200.)).truncate().child(label))
                    .when(draft, |d| {
                        d.child(icon("chevron-down.svg", 10.).text_color(self.theme.subtle))
                    })
                    .on_click(cx.listener(move |s, e: &ClickEvent, w, cx| {
                        if !draft {
                            return;
                        }
                        s.menu_anchor = Some(e.position());
                        s.popup = Some(Popup::Projects);
                        w.focus(&s.focus);
                        cx.notify();
                    })),
            )
            .child(self.render_workspace_chip(cx))
    }
}
