//! Bundled original Backchat icons and canonical OpenMA mark.
use gpui::*;
use std::borrow::Cow;
mod material {
    include!("material_assets.rs");
}
mod agent_assets { include!("agent_assets.rs"); }
pub struct Assets;
impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        if let Some(name)=path.strip_prefix("agent-brand/"){return Ok(agent_assets::load(name));}
        if let Some(name) = path.strip_prefix("material/") {
            return Ok(material::load(name));
        }
        Ok(match path {
            "pin-off.svg" => Some(Cow::Borrowed(include_bytes!("assets/pin-off.svg"))),
            "circle-stop.svg" => Some(Cow::Borrowed(include_bytes!("assets/circle-stop.svg"))),
            "external-source.svg" => Some(Cow::Borrowed(include_bytes!("assets/external-source.svg"))),
            "braces.svg" => Some(Cow::Borrowed(include_bytes!("assets/braces.svg"))),
            "details-closed.svg" => Some(Cow::Borrowed(include_bytes!("assets/details-closed.svg"))),
            "details-open.svg" => Some(Cow::Borrowed(include_bytes!("assets/details-open.svg"))),
            "log-in.svg" => Some(Cow::Borrowed(include_bytes!("assets/log-in.svg"))),
            "cpu.svg" => Some(Cow::Borrowed(include_bytes!("assets/cpu.svg"))),
            "info.svg" => Some(Cow::Borrowed(include_bytes!("assets/info.svg"))),
            "message-circle-plus.svg" => Some(Cow::Borrowed(include_bytes!(
                "assets/message-circle-plus.svg"
            ))),
            "message-circle.svg" => {
                Some(Cow::Borrowed(include_bytes!("assets/message-circle.svg")))
            }
            "annotation-badge-fill.svg" => Some(Cow::Borrowed(include_bytes!(
                "assets/annotation-badge-fill.svg"
            ))),

            "scan-search.svg" => Some(Cow::Borrowed(include_bytes!("assets/scan-search.svg"))),
            "message-square-text.svg" => Some(Cow::Borrowed(include_bytes!(
                "assets/message-square-text.svg"
            ))),

            "play.svg" => Some(Cow::Borrowed(include_bytes!("assets/play.svg"))),
            "pause.svg" => Some(Cow::Borrowed(include_bytes!("assets/pause.svg"))),
            "target.svg" => Some(Cow::Borrowed(include_bytes!("assets/target.svg"))),
            "send.svg" => Some(Cow::Borrowed(include_bytes!("assets/send.svg"))),
            "send-horizontal.svg" => Some(Cow::Borrowed(include_bytes!("assets/send-horizontal.svg"))),
            "arrow-down.svg" => Some(Cow::Borrowed(include_bytes!("assets/arrow-down.svg"))),
            "arrow-up.svg" => Some(Cow::Borrowed(include_bytes!("assets/arrow-up.svg"))),
            "grip-vertical.svg" => Some(Cow::Borrowed(include_bytes!("assets/grip-vertical.svg"))),
            "circle.svg" => Some(Cow::Borrowed(include_bytes!("assets/circle.svg"))),
            "wrench.svg" => Some(Cow::Borrowed(include_bytes!("assets/wrench.svg"))),
            "lightbulb.svg" => Some(Cow::Borrowed(include_bytes!("assets/lightbulb.svg"))),
            "at-sign.svg" => Some(Cow::Borrowed(include_bytes!("assets/at-sign.svg"))),
            "corner-down-left.svg" => {
                Some(Cow::Borrowed(include_bytes!("assets/corner-down-left.svg")))
            }
            "key-round.svg" => Some(Cow::Borrowed(include_bytes!("assets/key-round.svg"))),

            "upload.svg" => Some(Cow::Borrowed(include_bytes!("assets/upload.svg"))),

            "smartphone.svg" => Some(Cow::Borrowed(include_bytes!("assets/smartphone.svg"))),

            "printer.svg" => Some(Cow::Borrowed(include_bytes!("assets/printer.svg"))),

            "external-link.svg" => Some(Cow::Borrowed(include_bytes!("assets/external-link.svg"))),

            "ellipsis-vertical.svg" => Some(Cow::Borrowed(include_bytes!(
                "assets/ellipsis-vertical.svg"
            ))),

            "git-pull-request-closed.svg" => Some(Cow::Borrowed(include_bytes!(
                "assets/git-pull-request-closed.svg"
            ))),
            "git-pull-request.svg" => {
                Some(Cow::Borrowed(include_bytes!("assets/git-pull-request.svg")))
            }
            "git-merge.svg" => Some(Cow::Borrowed(include_bytes!("assets/git-merge.svg"))),
            "git-compare.svg" => Some(Cow::Borrowed(include_bytes!("assets/git-compare.svg"))),
            "code.svg" => Some(Cow::Borrowed(include_bytes!("assets/code.svg"))),
            "eye.svg" => Some(Cow::Borrowed(include_bytes!("assets/eye.svg"))),
            "list-tree.svg" => Some(Cow::Borrowed(include_bytes!("assets/list-tree.svg"))),
            "list-checks.svg" => Some(Cow::Borrowed(include_bytes!("assets/list-checks.svg"))),
            "rotate-ccw.svg" => Some(Cow::Borrowed(include_bytes!("assets/rotate-ccw.svg"))),
            "pencil.svg" => Some(Cow::Borrowed(include_bytes!("assets/pencil.svg"))),
            "copy.svg" => Some(Cow::Borrowed(include_bytes!("assets/copy.svg"))),
            "minimize.svg" => Some(Cow::Borrowed(include_bytes!("assets/minimize.svg"))),

            "maximize.svg" => Some(Cow::Borrowed(include_bytes!("assets/maximize.svg"))),

            "x.svg" => Some(Cow::Borrowed(include_bytes!("assets/x.svg"))),

            "chart.svg" => Some(Cow::Borrowed(include_bytes!("assets/chart.svg"))),

            "picture-in-picture.svg" => Some(Cow::Borrowed(include_bytes!(
                "assets/picture-in-picture.svg"
            ))),

            "bot.svg" => Some(Cow::Borrowed(include_bytes!("assets/bot.svg"))),

            "refresh.svg" => Some(Cow::Borrowed(include_bytes!("assets/refresh.svg"))),

            "archive.svg" => Some(Cow::Borrowed(include_bytes!("assets/archive.svg"))),
            "bell-muted.svg" => Some(Cow::Borrowed(include_bytes!("assets/bell-muted.svg"))),
            "bell.svg" => Some(Cow::Borrowed(include_bytes!("assets/bell.svg"))),
            "book.svg" => Some(Cow::Borrowed(include_bytes!("assets/book.svg"))),
            "brain.svg" => Some(Cow::Borrowed(include_bytes!("assets/brain.svg"))),
            "branch.svg" => Some(Cow::Borrowed(include_bytes!("assets/branch.svg"))),
            "browser.svg" => Some(Cow::Borrowed(include_bytes!("assets/browser.svg"))),
            "camera.svg" => Some(Cow::Borrowed(include_bytes!("assets/camera.svg"))),
            "chat.svg" => Some(Cow::Borrowed(include_bytes!("assets/chat.svg"))),
            "chats.svg" => Some(Cow::Borrowed(include_bytes!("assets/chats.svg"))),
            "check.svg" => Some(Cow::Borrowed(include_bytes!("assets/check.svg"))),
            "chevron-down.svg" => Some(Cow::Borrowed(include_bytes!("assets/chevron-down.svg"))),
            "loader-circle.svg" => Some(Cow::Borrowed(include_bytes!("assets/loader-circle.svg"))),
            "disclosure-chevron.svg" => Some(Cow::Borrowed(include_bytes!("assets/disclosure-chevron.svg"))),
            "chevron-right.svg" => Some(Cow::Borrowed(include_bytes!("assets/chevron-right.svg"))),
            "cloud.svg" => Some(Cow::Borrowed(include_bytes!("assets/cloud.svg"))),
            "compose.svg" => Some(Cow::Borrowed(include_bytes!("assets/compose.svg"))),
            "coordination.svg" => Some(Cow::Borrowed(include_bytes!("assets/coordination.svg"))),
            "database.svg" => Some(Cow::Borrowed(include_bytes!("assets/database.svg"))),
            "file-pen.svg" => Some(Cow::Borrowed(include_bytes!("assets/file-pen.svg"))),
            "markdown-file-live.svg" => Some(Cow::Borrowed(include_bytes!("assets/markdown-file-live.svg"))),
            "file-text.svg" => Some(Cow::Borrowed(include_bytes!("assets/file-text.svg"))),
            "file.svg" => Some(Cow::Borrowed(include_bytes!("assets/file.svg"))),
            "folder-closed.svg" => Some(Cow::Borrowed(include_bytes!("assets/folder-closed.svg"))),
            "folder-open.svg" => Some(Cow::Borrowed(include_bytes!("assets/folder-open.svg"))),
            "globe.svg" => Some(Cow::Borrowed(include_bytes!("assets/globe.svg"))),
            "monitor.svg" => Some(Cow::Borrowed(include_bytes!("assets/monitor.svg"))),
            "moon-star.svg" => Some(Cow::Borrowed(include_bytes!("assets/moon-star.svg"))),
            "moon.svg" => Some(Cow::Borrowed(include_bytes!("assets/moon.svg"))),
            "more.svg" => Some(Cow::Borrowed(include_bytes!("assets/more.svg"))),
            "openma-logo.svg" => Some(Cow::Borrowed(include_bytes!("assets/openma-logo.svg"))),
            "palette.svg" => Some(Cow::Borrowed(include_bytes!("assets/palette.svg"))),
            "panel-left.svg" => Some(Cow::Borrowed(include_bytes!("assets/panel-left.svg"))),
            "panel-right.svg" => Some(Cow::Borrowed(include_bytes!("assets/panel-right.svg"))),
            "panel-top.svg" => Some(Cow::Borrowed(include_bytes!("assets/panel-top.svg"))),
            "participants.svg" => Some(Cow::Borrowed(include_bytes!("assets/participants.svg"))),
            "pin.svg" => Some(Cow::Borrowed(include_bytes!("assets/pin.svg"))),
            "plugin.svg" => Some(Cow::Borrowed(include_bytes!("assets/plugin.svg"))),
            "plus.svg" => Some(Cow::Borrowed(include_bytes!("assets/plus.svg"))),
            "projects.svg" => Some(Cow::Borrowed(include_bytes!("assets/projects.svg"))),
            "review-closed.svg" => Some(Cow::Borrowed(include_bytes!("assets/review-closed.svg"))),
            "review-merged.svg" => Some(Cow::Borrowed(include_bytes!("assets/review-merged.svg"))),
            "review-open.svg" => Some(Cow::Borrowed(include_bytes!("assets/review-open.svg"))),
            "schedule.svg" => Some(Cow::Borrowed(include_bytes!("assets/schedule.svg"))),
            "search.svg" => Some(Cow::Borrowed(include_bytes!("assets/search.svg"))),
            "server.svg" => Some(Cow::Borrowed(include_bytes!("assets/server.svg"))),
            "settings.svg" => Some(Cow::Borrowed(include_bytes!("assets/settings.svg"))),
            "shield-ask.svg" => Some(Cow::Borrowed(include_bytes!("assets/shield-ask.svg"))),
            "shield-check.svg" => Some(Cow::Borrowed(include_bytes!("assets/shield-check.svg"))),
            "shield-restricted.svg" => Some(Cow::Borrowed(include_bytes!(
                "assets/shield-restricted.svg"
            ))),
            "shield.svg" => Some(Cow::Borrowed(include_bytes!("assets/shield.svg"))),
            "star-filled.svg" => Some(Cow::Borrowed(include_bytes!("assets/star-filled.svg"))),
            "star.svg" => Some(Cow::Borrowed(include_bytes!("assets/star.svg"))),
            "sun.svg" => Some(Cow::Borrowed(include_bytes!("assets/sun.svg"))),
            "terminal.svg" => Some(Cow::Borrowed(include_bytes!("assets/terminal.svg"))),
            "trash.svg" => Some(Cow::Borrowed(include_bytes!("assets/trash.svg"))),
            "zap.svg" => Some(Cow::Borrowed(include_bytes!("assets/zap.svg"))),
            "theme-red-horizon-suggestion-shape.svg" => Some(Cow::Borrowed(include_bytes!(
                "assets/theme-red-horizon-suggestion-shape.svg"
            ))),
            "theme-red-horizon-hero.png" => Some(Cow::Borrowed(include_bytes!(
                "assets/theme-red-horizon-hero.png"
            ))),
            "theme-red-horizon-sidebar.svg" => Some(Cow::Borrowed(include_bytes!(
                "assets/theme-red-horizon-sidebar.svg"
            ))),
            "theme-red-horizon-suggestion-refine.svg" => Some(Cow::Borrowed(include_bytes!(
                "assets/theme-red-horizon-suggestion-refine.svg"
            ))),
            "theme-red-horizon-suggestion-unblock.svg" => Some(Cow::Borrowed(include_bytes!(
                "assets/theme-red-horizon-suggestion-unblock.svg"
            ))),
            "theme-red-horizon-suggestion-understand.svg" => Some(Cow::Borrowed(include_bytes!(
                "assets/theme-red-horizon-suggestion-understand.svg"
            ))),
            "theme-red-horizon-suggestion-background.svg" => Some(Cow::Borrowed(include_bytes!(
                "assets/theme-red-horizon-suggestion-background.svg"
            ))),
            "theme-rose-garden-suggestion-unblock.svg" => Some(Cow::Borrowed(include_bytes!(
                "assets/theme-rose-garden-suggestion-unblock.svg"
            ))),
            "theme-rose-garden-suggestion-background.svg" => Some(Cow::Borrowed(include_bytes!(
                "assets/theme-rose-garden-suggestion-background.svg"
            ))),
            "theme-rose-garden-suggestion-understand.svg" => Some(Cow::Borrowed(include_bytes!(
                "assets/theme-rose-garden-suggestion-understand.svg"
            ))),
            "theme-rose-garden-suggestion-shape.svg" => Some(Cow::Borrowed(include_bytes!(
                "assets/theme-rose-garden-suggestion-shape.svg"
            ))),
            "theme-rose-garden-suggestion-refine.svg" => Some(Cow::Borrowed(include_bytes!(
                "assets/theme-rose-garden-suggestion-refine.svg"
            ))),
            "theme-rose-garden-background.svg" => Some(Cow::Borrowed(include_bytes!(
                "assets/theme-rose-garden-background.svg"
            ))),
            "theme-rose-garden-portrait-hero.png" => Some(Cow::Borrowed(include_bytes!(
                "assets/theme-rose-garden-portrait-hero.png"
            ))),
            "theme-rose-garden-sidebar.svg" => Some(Cow::Borrowed(include_bytes!(
                "assets/theme-rose-garden-sidebar.svg"
            ))),
            "arrow-left.svg" => Some(Cow::Borrowed(include_bytes!("assets/arrow-left.svg"))),
            "arrow-right.svg" => Some(Cow::Borrowed(include_bytes!("assets/arrow-right.svg"))),
            _ => None,
        })
    }
    fn list(&self, _: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(vec![])
    }
}
pub fn icon(name: &'static str, size: f32) -> Svg {
    svg().path(name).size(px(size)).flex_shrink_0()
}

pub fn agent_brand_path(id:&str)->Option<&'static str>{match id{
"gemini"=>Some("agent-brand/gemini.svg"),
"pi-acp"=>Some("agent-brand/pi-acp.svg"),
"openclaw"=>Some("agent-brand/openclaw.svg"),
"dsh-acp"=>Some("agent-brand/dsh-acp.svg"),
"opencode"=>Some("agent-brand/opencode.svg"),
"hermes"=>Some("agent-brand/hermes.svg"),
"codex-acp"=>Some("agent-brand/codex-acp.svg"),
"claude-acp"=>Some("agent-brand/claude-acp.svg"),
_=>None}}
