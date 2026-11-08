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
    crate::native_testing::install(&root);
    let input = root.join("native-test-input.jsonl");
    let output = root.join("native-test-output.jsonl");
    // A new process must not replay a prior run's input events.
    let mut consumed = std::fs::metadata(&input)
        .map(|m| m.len() as usize)
        .unwrap_or(0);
    let _ = std::fs::write(root.join("native-test-ready.json"), json!({"pid":std::process::id(),"windowId":handle.window_id().as_u64()}).to_string());
    cx.spawn(async move |cx| {
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(35))
                .await;
            // macOS suspends the display link while locked; use the real render pipeline.
            let _ = handle.update(cx, |_, w, cx| {
                w.refresh();
                w.draw(cx).clear();
                w.present();
            });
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
                if crate::native_testing::is_native(&value) { continue; }
                let result = handle.update(cx, |_, window, cx| dispatch(&value, window, cx)).and_then(|v|v);
                let reply = match result {
                    Ok(data) => json!({"id":value["id"],"ok":true,"data":data}),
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
    if v["op"]=="archiveSnapshot" {return Ok(w.root::<crate::app::Backchat>().flatten().map(|view|view.read(cx).archive_test_snapshot()).unwrap_or(Value::Null));}
    if v["op"]=="renameSnapshot" {return Ok(w.root::<crate::app::Backchat>().flatten().map(|view|view.read(cx).rename_test_snapshot(cx)).unwrap_or(Value::Null));}
    if v["op"]=="transcriptLayoutSnapshot" {return Ok(w.root::<crate::app::Backchat>().flatten().map(|view|view.read(cx).transcript_layout_test_snapshot()).unwrap_or(Value::Null));}
    if v["op"]=="composerAuthSnapshot" {return Ok(w.root::<crate::app::Backchat>().flatten().map(|view|view.read(cx).composer_auth_test_snapshot(cx)).unwrap_or(Value::Null));}
    if v["op"] == "composerMenuSnapshot" { return Ok(w.root::<crate::app::Backchat>().flatten().map(|view|view.read(cx).composer_menu_test_snapshot(w,cx)).unwrap_or(Value::Null)); }
    if v["op"] == "accessibilitySnapshot" { return Ok(crate::accessibility::test_snapshot(w)); }
    if v["op"] == "accessibilityNative" { return crate::accessibility::test_native(w, v); }
    if v["op"] == "disclosureSnapshot" { return Ok(crate::disclosure::snapshot()); }
    if v["op"] == "openmaSnapshot" { return Ok(w.root::<crate::app::Backchat>().flatten().map(|view|view.read(cx).openma_test_snapshot(cx)).unwrap_or(Value::Null)); }
    if v["op"] == "timelineSnapshot" {
        return Ok(w.root::<crate::app::Backchat>().flatten().map(|view|view.read(cx).conversation_timeline_test_snapshot()).unwrap_or(Value::Null));
    }
    if v["op"] == "streamSnapshot" {
        return Ok(w.root::<crate::app::Backchat>().flatten().map(|view|view.read(cx).stream_test_snapshot()).unwrap_or(Value::Null));
    }
    if v["op"] == "historySnapshot" {
        return Ok(w.root::<crate::app::Backchat>().flatten()
            .map(|view| view.read(cx).history_test_snapshot()).unwrap_or(Value::Null));
    }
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
    if v["op"]=="runtimeUpdateSnapshot" {return Ok(w.root::<crate::app::Backchat>().flatten().map(|view|view.read(cx).runtime_update_snapshot()).unwrap_or(Value::Null));}
    if v["op"]=="agentUpdateSnapshot" {return Ok(w.root::<crate::app::Backchat>().flatten().map(|view|view.read(cx).agent_update_snapshot()).unwrap_or(Value::Null));}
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
        "wheel" => {
            w.dispatch_event(PlatformInput::ScrollWheel(ScrollWheelEvent {
                position:p, modifiers:m,
                delta:ScrollDelta::Pixels(point(px(v["dx"].as_f64().unwrap_or(0.) as f32),px(v["dy"].as_f64().unwrap_or(0.) as f32))),
                touch_phase:TouchPhase::Moved,
            }),cx);
        }
        "resize" => w.resize(size(px(v["width"].as_f64().unwrap_or(1280.) as f32),px(v["height"].as_f64().unwrap_or(820.) as f32))),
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
        "keyUp" => { w.dispatch_event(PlatformInput::KeyUp(KeyUpEvent { keystroke:Keystroke::parse(v["key"].as_str().unwrap_or(""))? }), cx); }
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
