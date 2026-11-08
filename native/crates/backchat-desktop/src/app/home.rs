//! Original EmptyStateIntro and container-query suggestions, driven by theme data.
use super::*;
pub(super) fn picture(name: &'static str) -> Img {
    img(ImageSource::Resource(Resource::Embedded(name.into()))).object_fit(ObjectFit::Cover)
}
impl Backchat {
    pub(super) fn render_home(&self, cx: &Context<Self>) -> Div {
        let l = self.layout();
        let theme = self.theme;
        let definition = theme.definition();
        let presentation = &definition["presentation"];
        let locale = if self.zh() { "zh-CN" } else { "en" };
        let has_agent = self.config["agents"]
            .as_array()
            .is_some_and(|agents| agents.iter().any(|a| a["enabled"] == true));
        let hero_asset = theme.asset("home-hero-background");
        let customized = hero_asset.is_some();
        let main_width = (self.viewport_width
            - if self.sidebar {
                l.shell.sidebar_footprint
            } else {
                0.
            }
            - l.shell.stage_inset
            - if self.browser_panel.visible {
                self.browser_panel.width
            } else if self.right {
                l.shell.resource_width
            } else {
                0.
            })
        .max(0.);
        let container_width = (main_width - l.px(32.)).min(if customized {
            l.px(presentation["homeComposer"]["width"]
                .as_f64()
                .unwrap_or(880.) as f32)
        } else {
            l.home.suggestions_width
        });
        let mut home = div()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .when(!customized, |d| d.h_full().justify_center())
            .when(customized, |d| {
                d.min_h_full().pt(px(l.px(12.))).pb(px(l.px(24.)))
            });
        let default_title = if has_agent {
            self.tr("What can I help with?", "有什么可以帮你？")
        } else {
            self.tr("Pick an agent", "请选择智能体")
        };
        let title = if has_agent {
            theme_text(&presentation["homeSlogan"]["text"], locale).unwrap_or(default_title)
        } else {
            default_title
        };
        let mut hero = div().relative().w_full().flex().flex_col().items_center();
        if let Some(asset) = hero_asset {
            let framed = presentation["homeHero"]["surface"] != "flush";
            let height = l.px(presentation["homeHero"]["height"].as_f64().unwrap_or(480.) as f32);
            hero = hero
                .h(px(height))
                .overflow_hidden()
                .when(framed, |d| {
                    d.rounded(px(l.px(20.)))
                        .border_1()
                        .border_color(theme.control.focus_ring)
                })
                .child(picture(asset).absolute().inset_0().size_full());
            let masthead = &presentation["homeMasthead"];
            if let Some(title) = masthead["title"].as_str() {
                hero = hero.child(
                    div()
                        .absolute()
                        .top(px(l.px(18.)))
                        .left(px(l.px(36.)))
                        .flex()
                        .items_center()
                        .gap(px(l.px(12.)))
                        .text_color(theme.brand)
                        .child(
                            div()
                                .size(px(l.px(44.)))
                                .text_size(px(l.px(34.)))
                                .child(masthead["icon"].as_str().unwrap_or("").to_string()),
                        )
                        .child(
                            div()
                                .child(
                                    div()
                                        .font_family("Iowan Old Style")
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_size(px(l.px(20.)))
                                        .child(title.to_owned()),
                                )
                                .child(
                                    div()
                                        .mt(px(l.px(3.)))
                                        .text_size(px(l.type_scale.caption))
                                        .text_color(theme.text.muted)
                                        .child(
                                            masthead["subtitle"].as_str().unwrap_or("").to_string(),
                                        ),
                                ),
                        ),
                );
            }
            let top = presentation["homeSlogan"]["vertical"] == "top";
            let size = l.px(presentation["homeSlogan"]["fontSize"]
                .as_f64()
                .unwrap_or(34.) as f32);
            let family = if presentation["homeSlogan"]["fontFamily"] == "ui" {
                ".AppleSystemUIFont"
            } else {
                "Iowan Old Style"
            };
            let mut copy = div()
                .relative()
                .w(relative(0.46))
                .flex()
                .flex_col()
                .gap(px(l.px(16.)))
                .child(
                    div()
                        .font_family(family)
                        .text_size(px(size))
                        .line_height(px(size * 1.15))
                        .font_weight(FontWeight(
                            presentation["homeSlogan"]["fontWeight"]
                                .as_f64()
                                .unwrap_or(400.) as f32,
                        ))
                        .child(title.to_owned()),
                );
            if has_agent {
                if let Some(subtitle) = theme_text(&presentation["homeSlogan"]["subtitle"], locale)
                {
                    copy = copy.child(
                        div()
                            .text_size(px(l.type_scale.body))
                            .text_color(theme.text.muted)
                            .child(subtitle.to_owned()),
                    );
                }
            } else {
                copy = copy.child(self.home_no_agent_description());
            }
            hero = hero.child(
                div()
                    .relative()
                    .size_full()
                    .px(px(l.px(48.)))
                    .pt(px(l.px(if top { 100. } else { 42. })))
                    .pb(px(l.px(72.)))
                    .flex()
                    .flex_col()
                    .when(!top, |d| d.justify_center())
                    .child(copy),
            );
        } else {
            hero = hero
                .child(
                    div()
                        .size(px(l.home.mark_box))
                        .mb(px(l.home.mark_bottom))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            icon("openma-logo.svg", l.home.mark_icon)
                                .text_color(theme.text.subtle)
                                .opacity(0.78),
                        ),
                )
                .child(
                    div()
                        .text_size(px(l.home.title))
                        .line_height(px(l.home.title_leading))
                        .child(title.to_owned()),
                );
            if !has_agent {
                hero = hero.child(self.home_no_agent_description());
            }
        }
        let stack_margin = -(self.viewport_height * 0.03).clamp(l.px(12.), l.px(24.));
        let mut stack = div()
            .w_full()
            .flex()
            .flex_col()
            .items_center()
            .when(!customized, |d| d.mt(px(stack_margin)))
            .child(hero);
        let fallback = [
            (
                "understand",
                "Make sense of something",
                "理清一件事",
                "brain.svg",
            ),
            ("shape", "Shape an idea", "打磨一个想法", "zap.svg"),
            (
                "refine",
                "Improve what I have",
                "完善手头内容",
                "file-pen.svg",
            ),
            (
                "unblock",
                "Help me get unstuck",
                "帮我打开局面",
                "branch.svg",
            ),
        ];
        let configured = presentation["homeSuggestions"]["items"].as_array();
        let card = &presentation["homeSuggestions"]["card"];
        let center = card["align"] == "center";
        let count = l.suggestion_count(container_width);
        let spacing = if customized {
            l.px(presentation["homeSuggestions"]["offsetY"]
                .as_f64()
                .unwrap_or(-98.4) as f32)
        } else {
            l.home.suggestions_top
        };
        let mut cards = div()
            .w(px(container_width))
            .max_w_full()
            .min_h(px(l.home.suggestion_stage_height))
            .mt(px(spacing))
            .flex()
            .items_start()
            .gap(px(l.home.suggestions_gap));
        for index in 0..count {
            let custom = configured.and_then(|items| items.get(index));
            let kind = custom
                .and_then(|v| v["kind"].as_str())
                .unwrap_or(fallback[index].0);
            let source = fallback.iter().position(|f| f.0 == kind).unwrap_or(index);
            let (_, en, zh, icon_name) = fallback[source];
            let label = custom
                .and_then(|v| theme_text(&v["label"], locale))
                .unwrap_or(self.tr(en, zh));
            let icon_asset = theme.asset(&format!("suggestion-{kind}-icon"));
            let background = theme.asset(&format!("suggestion-{kind}-background"));
            let icon_size = l.px(card["iconSize"]
                .as_f64()
                .unwrap_or(if icon_asset.is_some() { 38. } else { 22. })
                as f32);
            let height = l.px(card["minHeight"].as_f64().unwrap_or(104.) as f32);
            let radius = l.px(card["borderRadius"].as_f64().unwrap_or(16.) as f32);
            let kind = kind.to_owned();
            let mut element = div()
                .id(("suggestion", index))
                .focusable().tab_stop(true)
                .child(crate::accessibility::marker(format!("suggestion-{index}"),accesskit::Role::Button,label.to_string(),None,false))
                .relative()
                .flex_1()
                .min_w_0()
                .min_h(px(height))
                .p(px(l.suggestion_padding(container_width)))
                .flex()
                .flex_col()
                .justify_center()
                .gap(px(l.suggestion_inner_gap(container_width)))
                .rounded(px(radius))
                .overflow_hidden()
                .border_1()
                .border_color(theme.surface.panel_border)
                .bg(theme.surface.panel)
                .cursor_pointer()
                .when(center, |d| d.items_center())
                .hover(|d| d.bg(theme.control.hover));
            if let Some(asset) = background {
                element = element.child(picture(asset).absolute().inset_0().size_full());
            }
            let art = if let Some(asset) = icon_asset {
                picture(asset).size(px(icon_size)).into_any_element()
            } else {
                icon(icon_name, icon_size)
                    .text_color(theme.suggestion(source))
                    .into_any_element()
            };
            element = element.child(div().relative().flex_shrink_0().child(art));
            let font = Font {
                weight: FontWeight::MEDIUM,
                ..gpui::font(".AppleSystemUIFont")
            };
            let font_id = cx.text_system().resolve_font(&font);
            let ch = cx
                .text_system()
                .ch_advance(font_id, px(l.type_scale.body))
                .unwrap_or(px(l.type_scale.body * 0.5));
            let mut copy = div()
                .relative()
                .min_w_0()
                .max_w(ch * 16.)
                .text_size(px(l.type_scale.body))
                .line_height(px(l.px(19.25)))
                .font_weight(FontWeight::MEDIUM)
                .when(center, |d| d.text_center())
                .child(label.to_owned());
            if let Some(description) = custom.and_then(|v| theme_text(&v["description"], locale)) {
                copy = copy.child(
                    div()
                        .mt(px(l.px(5.)))
                        .text_size(px(l.type_scale.caption))
                        .text_color(theme.text.muted)
                        .child(description.to_owned()),
                );
            }
            cards =
                cards.child(element.child(copy).on_click(
                    cx.listener(move |s, _, w, cx| s.select_home_suggestion(&kind, w, cx)),
                ));
        }
        stack = stack.child(cards);
        home.child(stack)
    }
    fn home_no_agent_description(&self) -> Div {
        let l = self.layout();
        div()
            .mt(px(l.home.subtitle_gap))
            .max_w(px(l.px(384.)))
            .text_size(px(l.type_scale.body))
            .line_height(px(l.type_scale.ui_leading))
            .text_color(self.theme.text.muted)
            .child(self.tr(
                "Open Settings → Agents to choose one.",
                "请前往“设置 → 智能体”选择一个默认智能体。",
            ))
    }
    fn select_home_suggestion(&mut self, kind: &str, w: &mut Window, cx: &mut Context<Self>) {
        let flows: Value =
            serde_json::from_str(include_str!("../assets/suggestion-flows.json")).unwrap();
        let locale = if self.zh() { "zh-CN" } else { "en" };
        let prefix = flows[kind][locale]["prefix"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        self.suggestion = Some(kind.into());
        self.template = None;
        self.input.update(cx, |i, cx| i.set_text(prefix, cx));
        w.focus(&self.input.read(cx).focus);
        cx.notify();
    }
}
pub(super) fn theme_text<'a>(v: &'a Value, locale: &str) -> Option<&'a str> {
    v.as_str()
        .or_else(|| v[locale].as_str())
        .or_else(|| v["en"].as_str())
}
