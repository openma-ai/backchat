//! Opt-in native-window integration harness. Absent unless original BACKCHAT_TEST_HOOKS gate is set.
//! Routes real GPUI mouse/key events; it does not bypass widgets or replace runtime responses.
use gpui::*;
use serde_json::{Value, json};
use std::{io::Write, path::PathBuf, time::Duration};
pub fn install(handle: AnyWindowHandle, cx: &mut App) {
    if std::env::var("BACKCHAT_TEST_HOOKS").as_deref() != Ok("1") {
        return;
    }
    let Some(root) = std::env::var_os("BACKCHAT_HOME").map(PathBuf::from) else {
        return;
    };
    let input = root.join("native-test-input.jsonl");
    let output = root.join("native-test-output.jsonl");
    // A new process must not replay a prior run's input events.
    let mut consumed = std::fs::metadata(&input)
        .map(|m| m.len() as usize)
        .unwrap_or(0);
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(35))
                .await;
            // macOS suspends the display link while locked; use the real render pipeline.
            if handle
                .update(cx, |_, w, cx| {
                    w.refresh();
                    w.draw(cx).clear();
                    w.present();
                })
                .is_err()
            {
                break;
            }
            let Ok(bytes) = std::fs::read(&input) else {
                continue;
            };
            if bytes.len() < consumed {
                consumed = 0
            }
            let Some(end) = bytes[consumed..]
                .iter()
                .rposition(|b| *b == b'\n')
                .map(|n| consumed + n + 1)
            else {
                continue;
            };
            for line in bytes[consumed..end]
                .split(|b| *b == b'\n')
                .filter(|l| !l.is_empty())
            {
                let Ok(value) = serde_json::from_slice::<Value>(line) else {
                    continue;
                };
                let result = handle.update(cx, |_, window, cx| dispatch(&value, window, cx));
                let reply = match result {
                    Ok(Ok(data)) => json!({"id":value["id"],"ok":true,"data":data}),
                    Ok(Err(e)) => json!({"id":value["id"],"error":e.to_string()}),
                    Err(e) => json!({"id":value["id"],"error":e.to_string()}),
                };
                if let Ok(mut file) = std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(&output)
                {
                    let _ = writeln!(file, "{reply}");
                }
            }
            consumed = end;
        }
    })
    .detach();
}
fn dispatch(v: &Value, w: &mut Window, cx: &mut App) -> anyhow::Result<Value> {
    if v["op"] == "settingsSnapshot" {
        return Ok(w
            .root::<crate::app::Backchat>()
            .flatten()
            .map(|view| view.read(cx).settings_test_snapshot(w, cx))
            .unwrap_or(Value::Null));
    }
    if v["op"] == "attachmentSnapshot" {
        return Ok(w
            .root::<crate::app::Backchat>()
            .flatten()
            .map(|view| view.read(cx).attachment_test_snapshot(w, cx))
            .unwrap_or(Value::Null));
    }
    if v["op"] == "updateSnapshot" {
        return Ok(w
            .root::<crate::app::Backchat>()
            .flatten()
            .map(|view| view.read(cx).update_test_snapshot())
            .unwrap_or(Value::Null));
    }
    if v["op"] == "layoutSnapshot" {
        return Ok(w
            .root::<crate::app::Backchat>()
            .flatten()
            .map(|view| view.read(cx).layout_test_snapshot())
            .unwrap_or(Value::Null));
    }
    if v["op"] == "workspaceSnapshot" {
        return Ok(w
            .root::<crate::app::Backchat>()
            .flatten()
            .map(|view| view.read(cx).workspace_test_snapshot())
            .unwrap_or(Value::Null));
    }
    if v["op"] == "browserAnnotationSnapshot" {
        return Ok(w
            .root::<crate::app::Backchat>()
            .flatten()
            .map(|view| view.read(cx).browser_annotation_test_snapshot(cx))
            .unwrap_or(Value::Null));
    }
    if v["op"] == "visualizationSnapshot" {
        return Ok(w
            .root::<crate::app::Backchat>()
            .flatten()
            .map(|view| view.read(cx).visualization_test_snapshot(cx))
            .unwrap_or(Value::Null));
    }
    if v["op"] == "responseSelectionSnapshot" {
        return Ok(w
            .root::<crate::app::Backchat>()
            .flatten()
            .map(|view| view.read(cx).response_selection_test_snapshot())
            .unwrap_or(Value::Null));
    }
    if v["op"] == "chatSnapshot" {
        return Ok(w
            .root::<crate::app::Backchat>()
            .flatten()
            .map(|view| view.read(cx).chat_test_snapshot(cx))
            .unwrap_or(Value::Null));
    }
    if v["op"] == "sideSnapshot" {
        return Ok(w
            .root::<crate::app::Backchat>()
            .flatten()
            .map(|view| view.read(cx).side_test_snapshot())
            .unwrap_or(Value::Null));
    }
    if v["op"] == "browserDescriptor" {
        return Ok(w
            .root::<crate::app::Backchat>()
            .flatten()
            .and_then(|view| view.read(cx).browser_test_descriptor())
            .unwrap_or(Value::Null));
    }
    if v["op"] == "browserPluginDescriptor" {
        return Ok(w
            .root::<crate::app::Backchat>()
            .flatten()
            .and_then(|view| view.read(cx).browser_plugin_test_descriptor())
            .unwrap_or(Value::Null));
    }
    if v["op"] == "filesSnapshot" {
        return Ok(w
            .root::<crate::app::Backchat>()
            .flatten()
            .map(|view| view.read(cx).files_test_snapshot())
            .unwrap_or(Value::Null));
    }
    if v["op"] == "mcpAppsSnapshot" {
        return Ok(w
            .root::<crate::app::Backchat>()
            .flatten()
            .map(|view| view.read(cx).mcp_apps_test_snapshot(cx))
            .unwrap_or(Value::Null));
    }
    if v["op"] == "projectSnapshot" {
        return Ok(w
            .root::<crate::app::Backchat>()
            .flatten()
            .map(|view| view.read(cx).project_test_snapshot())
            .unwrap_or(Value::Null));
    }
    let p = point(
        px(v["x"].as_f64().unwrap_or(0.) as f32),
        px(v["y"].as_f64().unwrap_or(0.) as f32),
    );
    let m = Modifiers {
        platform: v["cmd"].as_bool().unwrap_or(false),
        control: v["ctrl"].as_bool().unwrap_or(false),
        alt: v["alt"].as_bool().unwrap_or(false),
        shift: v["shift"].as_bool().unwrap_or(false),
        ..Default::default()
    };
    let button = if v["button"] == "right" {
        MouseButton::Right
    } else {
        MouseButton::Left
    };
    match v["op"].as_str().unwrap_or("") {
        "click" => {
            w.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: p,
                    modifiers: m,
                    ..Default::default()
                }),
                cx,
            );
            w.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    position: p,
                    button,
                    modifiers: m,
                    click_count: 1,
                    ..Default::default()
                }),
                cx,
            );
            w.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    position: p,
                    button,
                    modifiers: m,
                    click_count: 1,
                }),
                cx,
            );
        }
        "mouseDown" => {
            w.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    position: p,
                    button,
                    modifiers: m,
                    click_count: v["count"].as_u64().unwrap_or(1) as usize,
                    ..Default::default()
                }),
                cx,
            );
        }
        "mouseUp" => {
            w.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    position: p,
                    button,
                    modifiers: m,
                    click_count: v["count"].as_u64().unwrap_or(1) as usize,
                }),
                cx,
            );
        }
        "move" => {
            w.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: p,
                    modifiers: m,
                    pressed_button: if v["drag"] == true {
                        Some(button)
                    } else {
                        None
                    },
                }),
                cx,
            );
        }
        "key" => {
            w.dispatch_keystroke(Keystroke::parse(v["key"].as_str().unwrap_or(""))?, cx);
        }
        "text" => {
            for c in v["text"].as_str().unwrap_or("").chars() {
                w.dispatch_keystroke(
                    Keystroke {
                        modifiers: Modifiers::default(),
                        key: c.to_string(),
                        key_char: Some(c.to_string()),
                    },
                    cx,
                );
            }
        }
        "pasteImage" => {
            let bytes = std::fs::read(
                v["path"]
                    .as_str()
                    .ok_or_else(|| anyhow::anyhow!("Missing image path"))?,
            )?;
            let image = Image::from_bytes(ImageFormat::Png, bytes);
            cx.write_to_clipboard(ClipboardItem::new_image(&image));
            w.dispatch_keystroke(Keystroke::parse("cmd-v")?, cx);
        }
        "paste" => {
            cx.write_to_clipboard(ClipboardItem::new_string(
                v["text"].as_str().unwrap_or("").into(),
            ));
            w.dispatch_keystroke(Keystroke::parse("cmd-v")?, cx);
        }
        "refresh" => w.refresh(),
        op => anyhow::bail!("unknown native integration operation: {op}"),
    }
    w.refresh();
    Ok(Value::Null)
}
