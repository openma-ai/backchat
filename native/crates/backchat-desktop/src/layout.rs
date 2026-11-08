//! Layout contracts transcribed from renderer/styles/index.css, AppLayout.tsx,
//! HomeSuggestions.tsx and six measured Chromium baselines in migration/.
//! All pixels flow through one zoom multiplier, including theme overrides.
use crate::theme::Theme;
#[derive(Clone, Copy, Debug)]
pub struct Shell {
    pub stage_inset: f32,
    pub sidebar_width: f32,
    pub sidebar_footprint: f32,
    pub header_height: f32,
    /// AppShell without topbar: 36px drag row + stage inset, before ContentPage padding.
    pub page_top: f32,
    pub sidebar_spacer: f32,
    pub chat_header_height: f32,
    pub chrome_top: f32,
    pub chrome_anchor: f32,
    pub chrome_gap: f32,
    pub history_gap: f32,
    pub radius: f32,
    pub resource_width: f32,
    pub resource_top: f32,
}
#[derive(Clone, Copy, Debug)]
pub struct Control {
    pub height: f32,
    pub icon: f32,
    pub gap: f32,
    pub padding_inline: f32,
    pub radius: f32,
}
#[derive(Clone, Copy, Debug)]
pub struct Typography {
    pub caption: f32,
    pub caption_leading: f32,
    pub ui: f32,
    pub ui_leading: f32,
    pub body: f32,
    pub body_leading: f32,
    pub heading: f32,
    pub heading_leading: f32,
    pub code_leading: f32,
    pub prose_leading: f32,
    pub ui_weight: f32,
}
#[derive(Clone, Copy, Debug)]
pub struct Sidebar {
    pub row_height: f32,
    pub navigation_height: f32,
    pub content_inset: f32,
    pub surface_inset: f32,
    pub icon: f32,
    pub column_gap: f32,
    pub indent: f32,
    pub section_gap: f32,
    pub action_size: f32,
    pub action_radius: f32,
    pub row_gap: f32,
    /// CSS --row-gap-y; outer content inset, distinct from 2px sibling rows.
    pub outer_gap: f32,
}
#[derive(Clone, Copy, Debug)]
pub struct Composer {
    pub frame_width: f32,
    pub frame_inline: f32,
    pub border: f32,
    pub padding_block: f32,
    pub padding_inline: f32,
    pub body_offset: f32,
    pub body_min_height: f32,
    pub body_inline: f32,
    pub section_gap: f32,
    pub resting_height: f32,
    pub footer_gap: f32,
    pub footer_inline: f32,
    pub radius: f32,
    pub menu_width: f32,
}
#[derive(Clone, Copy, Debug)]
pub struct Transcript {
    pub width: f32,
    pub inset: f32,
    pub top: f32,
    pub bottom: f32,
    pub turn_gap: f32,
    pub prompt_gap: f32,
    pub block_gap: f32,
    pub prompt_inset: f32,
    pub prompt_block: f32,
    pub prompt_radius: f32,
    pub action_size: f32,
    pub process_leading: f32,
}
#[derive(Clone, Copy, Debug)]
pub struct Home {
    pub suggestions_width: f32,
    pub suggestions_gap: f32,
    pub suggestion_min_height: f32,
    pub suggestion_stage_height: f32,
    pub suggestion_radius: f32,
    pub mark_box: f32,
    pub mark_icon: f32,
    pub mark_bottom: f32,
    pub title: f32,
    pub title_leading: f32,
    pub subtitle_gap: f32,
    pub suggestions_top: f32,
}
/// Shared source DropdownMenu sizing. Distinct menu widths retain their role;
/// spacing and radii reuse the same base units as the sidebar and composer.
#[derive(Clone, Copy, Debug)]
pub struct Menu {
    pub provider_context_min_width: f32,
    pub padding: f32,
    pub item_padding_inline: f32,
    pub item_padding_block: f32,
    pub item_gap: f32,
    pub separator_gap: f32,
    pub adjacent_gap: f32,
    pub viewport_margin: f32,
}
/// Source ui/dialog default surface and form controls, before class overrides.
#[derive(Clone, Copy, Debug)]
pub struct Dialog {
    pub width: f32,
    pub padding: f32,
    pub gap: f32,
    pub radius: f32,
    pub input_height: f32,
    pub input_padding: f32,
    pub button_height: f32,
    pub button_padding: f32,
}
#[derive(Clone, Copy, Debug)]
pub struct LayoutTokens {
    pub scale: f32,
    pub shell: Shell,
    pub control: Control,
    pub type_scale: Typography,
    pub sidebar: Sidebar,
    pub composer: Composer,
    pub menu: Menu,
    pub dialog: Dialog,
    pub transcript: Transcript,
    pub home: Home,
}
impl LayoutTokens {
    pub fn new(theme: Theme, zoom: f32) -> Self {
        let z = zoom.clamp(0.5, 2.);
        let s = |v: f32| v * z;
        // One 2px spacing unit plus a hairline. Semantic roles below derive from
        // these shared primitives; they do not maintain independent copies.
        let unit = s(2.);
        let hairline = s(1.);
        let stage = 3. * unit;
        let radius = 4. * unit;
        let icon = 7. * unit;
        let control_height = 14. * unit;
        let body_size = icon;
        let control = Control {
            height: control_height,
            icon,
            gap: unit,
            padding_inline: stage,
            radius,
        };
        let type_scale = Typography {
            caption: 6. * unit,
            caption_leading: 9. * unit,
            ui: s(13.),
            ui_leading: 10. * unit,
            body: body_size,
            body_leading: 12. * unit,
            heading: s(15.),
            heading_leading: 12. * unit,
            code_leading: 11. * unit,
            prose_leading: s(21.),
            ui_weight: 430.,
        };
        let panel_radius = 2. * radius;
        let padding = 5. * unit;
        let body_offset = stage / 2.;
        let body_min = s(45.);
        let content_inset = 16. * unit;
        let icon_rail = content_inset + icon / 2.;
        let action_edge = hairline + padding;
        let composer = Composer {
            frame_width: s(theme.definition()["presentation"]["homeComposer"]["width"]
                .as_f64()
                .unwrap_or(768.) as f32),
            frame_inline: icon_rail - action_edge - control_height / 2.,
            border: hairline,
            padding_block: padding,
            padding_inline: padding,
            body_offset,
            body_min_height: body_min,
            body_inline: icon / 2.,
            section_gap: stage,
            resting_height: 2. * hairline
                + 2. * padding
                + body_offset
                + body_min
                + stage
                + control_height,
            footer_gap: stage - hairline,
            footer_inline: action_edge,
            radius: panel_radius,
            menu_width: s(280.),
        };
        let sidebar_width = s(theme.definition()["layout"]["sidebarWidth"]
            .as_f64()
            .unwrap_or(240.) as f32);
        Self {
            scale: z,
            control,
            type_scale,
            composer,
            menu: Menu {
                provider_context_min_width: s(164.),
                padding: 2. * unit,
                item_padding_inline: stage,
                item_padding_block: stage,
                item_gap: stage,
                separator_gap: 2. * unit,
                adjacent_gap: stage,
                viewport_margin: radius,
            },
            dialog: Dialog {
                width: s(384.),
                padding: 2. * radius,
                gap: 2. * radius,
                radius: 2. * stage,
                input_height: 18. * unit,
                input_padding: 2. * stage,
                button_height: 16. * unit,
                button_padding: padding,
            },
            transcript: Transcript {
                width: s(768.),
                inset: content_inset,
                top: type_scale.body_leading,
                bottom: control_height - hairline,
                turn_gap: 20. * unit,
                prompt_gap: 20. * unit,
                block_gap: 2. * stage,
                prompt_inset: 2. * stage,
                prompt_block: radius,
                prompt_radius: radius,
                action_size: control_height,
                process_leading: type_scale.body_leading,
            },
            shell: Shell {
                stage_inset: stage,
                sidebar_width,
                sidebar_footprint: sidebar_width + stage,
                header_height: control_height + padding,
                page_top: s(36.) + stage,
                sidebar_spacer: control_height + radius,
                chat_header_height: control_height + 2. * padding + unit,
                chrome_top: 2. * stage,
                chrome_anchor: s(30.) + 60.,
                chrome_gap: stage,
                history_gap: 2. * unit,
                radius: panel_radius,
                resource_width: s(300.),
                resource_top: s(52.),
            },
            sidebar: Sidebar {
                row_height: type_scale.body_leading,
                navigation_height: control_height,
                content_inset: radius,
                surface_inset: radius - hairline,
                icon,
                column_gap: stage,
                indent: icon + stage,
                section_gap: type_scale.ui_leading,
                action_size: panel_radius,
                action_radius: stage - hairline,
                row_gap: unit,
                outer_gap: radius,
            },
            home: Home {
                suggestions_width: s(672.),
                suggestions_gap: 2. * stage,
                suggestion_min_height: composer.resting_height,
                suggestion_stage_height: 8. * icon,
                suggestion_radius: panel_radius,
                mark_box: s(76.),
                mark_icon: s(68.),
                mark_bottom: type_scale.ui_leading,
                title: type_scale.body_leading,
                title_leading: s(30.),
                subtitle_gap: radius,
                suggestions_top: content_inset,
            },
        }
    }
    pub fn px(self, base: f32) -> f32 {
        base * self.scale
    }
    pub fn suggestion_count(self, container_width: f32) -> usize {
        let w = container_width / self.scale;
        if w <= 480. {
            2
        } else if w <= 640. {
            3
        } else {
            4
        }
    }
    pub fn suggestion_padding(self, container_width: f32) -> f32 {
        (container_width * 0.02).clamp(self.px(12.), self.px(18.))
    }
    pub fn suggestion_inner_gap(self, container_width: f32) -> f32 {
        (container_width * 0.02).clamp(self.px(10.), self.px(18.))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn composer_shared_rails_and_height_match_measured_original() {
        let l = LayoutTokens::new(Theme::new(false), 1.);
        assert_eq!(l.composer.frame_width - 2. * l.composer.frame_inline, 740.);
        assert_eq!(
            2. * l.composer.border
                + 2. * l.composer.padding_block
                + l.composer.body_offset
                + l.composer.body_min_height
                + l.composer.section_gap
                + l.control.height,
            l.composer.resting_height
        );
        assert_eq!(
            l.composer.footer_inline + l.control.height / 2. + l.composer.frame_inline,
            32. + 14. / 2.
        );
        assert_eq!(l.suggestion_count(436.), 2);
        assert_eq!(l.suggestion_count(672.), 4);
    }
    #[test]
    fn zoom_and_theme_width_have_one_source() {
        let l = LayoutTokens::new(Theme::named("rose-garden-light"), 1.25);
        assert_eq!(l.shell.sidebar_width, 345.);
        assert_eq!(l.control.height, 35.);
    }
}
