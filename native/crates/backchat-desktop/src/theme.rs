//! Theme data is exported without transformation from the six original Backchat
//! plugins. Semantic roles mirror styles/index.css and lib/text-roles.ts.
use gpui::{Hsla, Rgba};
use serde_json::Value;
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug)]
pub struct SurfaceTokens {
    pub canvas: Hsla,
    pub panel: Hsla,
    pub raised: Hsla,
    pub inset: Hsla,
    pub field: Hsla,
    pub selected: Hsla,
    pub panel_border: Hsla,
    pub raised_border: Hsla,
    pub sidebar: Hsla,
    pub overlay: Hsla,
}
#[derive(Clone, Copy, Debug)]
pub struct TextTokens {
    pub primary: Hsla,
    pub muted: Hsla,
    pub subtle: Hsla,
    pub faint: Hsla,
    pub disabled: Hsla,
}
#[derive(Clone, Copy, Debug)]
pub struct ControlTokens {
    pub foreground: Hsla,
    pub active: Hsla,
    pub hover: Hsla,
    pub open: Hsla,
    pub focus_ring: Hsla,
}
#[derive(Clone, Copy, Debug)]
pub struct FeedbackTokens {
    pub success: Hsla,
    pub warning: Hsla,
    pub danger: Hsla,
    pub info: Hsla,
    pub violet: Hsla,
}
#[derive(Clone, Copy, Debug)]
pub struct Theme {
    // Compatibility aliases resolve to the same semantic tokens; no independent palette.
    pub bg: Hsla,
    pub panel: Hsla,
    pub bubble: Hsla,
    pub fg: Hsla,
    pub muted: Hsla,
    pub subtle: Hsla,
    pub border: Hsla,
    pub brand: Hsla,
    pub hover: Hsla,
    pub danger: Hsla,
    pub dark: bool,
    pub surface: SurfaceTokens,
    pub text: TextTokens,
    pub control: ControlTokens,
    pub feedback: FeedbackTokens,
    pub brand_foreground: Hsla,
    pub brand_hover: Hsla,
    variant: usize,
}
pub fn definitions() -> &'static [Value] {
    static THEMES: OnceLock<Vec<Value>> = OnceLock::new();
    THEMES.get_or_init(|| {
        serde_json::from_str(include_str!("assets/themes.json")).expect("embedded original themes")
    })
}
impl Theme {
    pub fn new(dark: bool) -> Self {
        Self::named(if dark {
            "backchat-dark"
        } else {
            "backchat-light"
        })
    }
    pub fn from_settings(settings: &Value, system_dark: bool) -> Self {
        let a = &settings["appearance"];
        let dark = match a["theme"].as_str() {
            Some("dark") => true,
            Some("light") => false,
            _ => system_dark,
        };
        let id = a[if dark {
            "dark_theme_id"
        } else {
            "light_theme_id"
        }]
        .as_str()
        .unwrap_or(if dark {
            "backchat-dark"
        } else {
            "backchat-light"
        });
        let theme = Self::named(id);
        if theme.dark == dark {
            theme
        } else {
            Self::new(dark)
        }
    }
    pub fn named(id: &str) -> Self {
        let variant = definitions()
            .iter()
            .position(|t| t["id"] == id)
            .unwrap_or(1);
        let data = &definitions()[variant];
        let token = |name: &str| {
            parse_color(data["tokens"][name].as_str().unwrap_or("#000000"))
                .expect("original color token")
        };
        let bg = token("bg");
        let panel = token("bg-surface");
        let sidebar = token("bg-sidebar");
        let bubble = token("bg-bubble");
        let fg = token("fg");
        let muted = token("fg-muted");
        let subtle = token("fg-subtle");
        let border = token("border");
        let border_strong = token("border-strong");
        let hover = alpha(fg, 0.08);
        let danger = token("danger");
        Self {
            bg,
            panel,
            bubble,
            fg,
            muted,
            subtle,
            border,
            brand: token("brand"),
            hover,
            danger,
            dark: data["appearance"] == "dark",
            variant,
            surface: SurfaceTokens {
                canvas: bg,
                panel,
                raised: bubble,
                inset: bubble,
                field: bubble,
                selected: mix(fg, panel, 0.08, false),
                panel_border: alpha(border, 0.72),
                raised_border: alpha(border_strong, 0.72),
                sidebar,
                overlay: token("bg-overlay"),
            },
            text: TextTokens {
                primary: fg,
                muted,
                subtle,
                faint: weakest(fg, bg, &[bg, panel, sidebar], 3.),
                disabled: weakest(fg, bg, &[bg, panel, sidebar], 2.),
            },
            control: ControlTokens {
                foreground: muted,
                active: fg,
                hover,
                open: hover,
                focus_ring: border_strong,
            },
            feedback: FeedbackTokens {
                success: token("success"),
                warning: token("warning"),
                danger,
                info: token("info"),
                violet: token("accent-violet"),
            },
            brand_foreground: token("brand-fg"),
            brand_hover: token("brand-hover"),
        }
    }
    pub fn definition(self) -> &'static Value {
        &definitions()[self.variant]
    }
    pub fn id(self) -> &'static str {
        self.definition()["id"].as_str().unwrap()
    }
    pub fn asset(self, slot: &str) -> Option<&'static str> {
        self.definition()["assets"][slot].as_str()
    }
    pub fn color(self, name: &str) -> Option<Hsla> {
        self.definition()["tokens"][name]
            .as_str()
            .and_then(parse_color)
    }
    pub fn suggestion(self, index: usize) -> Hsla {
        [
            self.feedback.info,
            self.feedback.violet,
            self.feedback.success,
            self.feedback.warning,
        ][index % 4]
    }
}
pub fn alpha(mut color: Hsla, amount: f32) -> Hsla {
    color.a *= amount;
    color
}
pub fn mix(fg: Hsla, bg: Hsla, amount: f32, quantize: bool) -> Hsla {
    let fg: Rgba = fg.into();
    let bg: Rgba = bg.into();
    let channel = |f: f32, b: f32| {
        let v = f * amount + b * (1. - amount);
        if quantize {
            (v * 255.).round() / 255.
        } else {
            v
        }
    };
    Rgba {
        r: channel(fg.r, bg.r),
        g: channel(fg.g, bg.g),
        b: channel(fg.b, bg.b),
        a: 1.,
    }
    .into()
}
fn luminance(color: Hsla) -> f32 {
    let c: Rgba = color.into();
    let linear = |v: f32| {
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
}
pub fn contrast(fg: Hsla, bg: Hsla) -> f32 {
    let a = luminance(fg);
    let b = luminance(bg);
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}
fn weakest(fg: Hsla, bg: Hsla, surfaces: &[Hsla], floor: f32) -> Hsla {
    let worst = |c| {
        surfaces
            .iter()
            .map(|s| contrast(c, *s))
            .fold(f32::INFINITY, f32::min)
    };
    let (mut low, mut high, mut chosen) = (0., 1., 1.);
    for _ in 0..24 {
        let mid = (low + high) / 2.;
        if worst(mix(fg, bg, mid, true)) >= floor {
            chosen = mid;
            high = mid;
        } else {
            low = mid;
        }
    }
    for _ in 0..40 {
        let color = mix(fg, bg, chosen, true);
        if worst(color) >= floor {
            return color;
        }
        chosen = (chosen + 0.004).min(1.);
    }
    mix(fg, bg, chosen, true)
}
pub fn parse_color(text: &str) -> Option<Hsla> {
    if let Some(hex) = text.strip_prefix('#') {
        let full = if hex.len() == 3 {
            hex.chars().flat_map(|c| [c, c]).collect::<String>()
        } else {
            hex.to_owned()
        };
        let value = u32::from_str_radix(&full, 16).ok()?;
        return Some(if full.len() == 8 {
            gpui::rgba(value).into()
        } else {
            gpui::rgb(value).into()
        });
    }
    if let Some(inner) = text
        .strip_prefix("oklch(")
        .and_then(|v| v.strip_suffix(')'))
    {
        let parts = inner.replace('/', " ");
        let n = parts
            .split_whitespace()
            .map(str::parse::<f32>)
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        if n.len() >= 3 {
            let mut c = oklch(n[0], n[1], n[2]);
            c.a = n.get(3).copied().unwrap_or(1.);
            return Some(c);
        }
    }
    None
}
/// CSS Color 4 OKLCH conversion using the exact original text-role matrices.
pub fn oklch(l: f32, c: f32, h: f32) -> Hsla {
    let angle = h.to_radians();
    let a = c * angle.cos();
    let b = c * angle.sin();
    let x = (l + 0.39633778 * a + 0.21580376 * b).powi(3);
    let y = (l - 0.105561346 * a - 0.06385417 * b).powi(3);
    let z = (l - 0.08948418 * a - 1.2914855 * b).powi(3);
    let gamma = |v: f32| {
        let v = v.clamp(0., 1.);
        if v <= 0.0031308 {
            12.92 * v
        } else {
            1.055 * v.powf(1. / 2.4) - 0.055
        }
    };
    Rgba {
        r: gamma(4.0767417 * x - 3.3077116 * y + 0.23096994 * z),
        g: gamma(-1.268438 * x + 2.6097574 * y - 0.3413194 * z),
        b: gamma(-0.0041960863 * x - 0.7034186 * y + 1.7076147 * z),
        a: 1.,
    }
    .into()
}
pub fn suggestion_color(index: usize, dark: bool) -> Hsla {
    Theme::new(dark).suggestion(index)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn every_original_theme_has_contrast_roles() {
        for d in definitions() {
            let t = Theme::named(d["id"].as_str().unwrap());
            for surface in [t.bg, t.panel, t.surface.sidebar] {
                assert!(contrast(t.text.faint, surface) >= 2.999);
                assert!(contrast(t.text.disabled, surface) >= 1.999);
            }
            assert_eq!(t.surface.panel, t.panel);
        }
    }
    #[test]
    fn appearance_selection_is_scoped() {
        assert_eq!(Theme::from_settings(&serde_json::json!({"appearance":{"theme":"light","light_theme_id":"rose-garden-light"}}),true).id(),"rose-garden-light");
        assert_eq!(Theme::from_settings(&serde_json::json!({"appearance":{"theme":"dark","dark_theme_id":"rose-garden-light"}}),false).id(),"backchat-dark");
    }
}

#[cfg(test)]
mod original_text_role_oracle {
    use super::*;
    #[test]
    fn derived_roles_match_original_typescript_for_all_six_plugins() {
        let cases: Value =
            serde_json::from_str(include_str!("assets/theme-text-role-oracle.json")).unwrap();
        for row in cases.as_array().unwrap() {
            let t = Theme::named(row["id"].as_str().unwrap());
            for (field, actual) in [("faint", t.text.faint), ("disabled", t.text.disabled)] {
                let c: Rgba = actual.into();
                let hex = format!(
                    "#{:02x}{:02x}{:02x}",
                    (c.r * 255.).round() as u8,
                    (c.g * 255.).round() as u8,
                    (c.b * 255.).round() as u8
                );
                assert_eq!(hex, row[field].as_str().unwrap(), "{} {}", t.id(), field);
            }
        }
    }
}
