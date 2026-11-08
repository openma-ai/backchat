//! Explicitly gated Cocoa input bridge for real native controls on locked test Macs.
//! No dialog answer, quit callback, or button action is invoked directly.
#![allow(unexpected_cfgs)]
use serde_json::{Value, json};
pub(crate) fn is_native(v: &Value) -> bool {
    matches!(
        v["op"].as_str(),
        Some("nativeWindows" | "nativeClick" | "nativeKey")
    )
}
#[cfg(target_os = "macos")]
pub(crate) fn dispatch(v: &Value) -> anyhow::Result<Value> {
    use core_graphics::geometry::{CGPoint, CGRect};
    use objc::{class, msg_send, runtime::Object, sel, sel_impl};
    anyhow::ensure!(
        std::env::var("BACKCHAT_TEST_HOOKS").as_deref() == Ok("1")
            && std::env::var_os("BACKCHAT_HOME").is_some(),
        "Native test input is disabled"
    );
    unsafe fn text(obj: *mut Object) -> String {
        unsafe {
            if obj.is_null() {
                return String::new();
            }
            let ptr: *const std::os::raw::c_char = msg_send![obj, UTF8String];
            if ptr.is_null() {
                String::new()
            } else {
                std::ffi::CStr::from_ptr(ptr).to_string_lossy().into_owned()
            }
        }
    }
    unsafe fn string(s: &str) -> *mut Object {
        unsafe {
            let a: *mut Object = msg_send![class!(NSString), alloc];
            let a: *mut Object =
                msg_send![a,initWithBytes:s.as_ptr() length:s.len() encoding:4usize];
            msg_send![a, autorelease]
        }
    }
    unsafe fn controls(view: *mut Object, depth: usize, out: &mut Vec<Value>) {
        unsafe {
            if view.is_null() || depth > 20 {
                return;
            }
            let button: bool = msg_send![view,isKindOfClass:class!(NSButton)];
            if button {
                let title: *mut Object = msg_send![view, title];
                let bounds: CGRect = msg_send![view, bounds];
                let bounds: CGRect =
                    msg_send![view,convertRect:bounds toView:std::ptr::null_mut::<Object>()];
                let tag: isize = msg_send![view, tag];
                let key: *mut Object = msg_send![view, keyEquivalent];
                out.push(json!({"title":text(title),"tag":tag,"key":text(key),"x":bounds.origin.x,"y":bounds.origin.y,"width":bounds.size.width,"height":bounds.size.height}));
            }
            let children: *mut Object = msg_send![view, subviews];
            let count: usize = msg_send![children, count];
            for i in 0..count {
                let child: *mut Object = msg_send![children,objectAtIndex:i];
                controls(child, depth + 1, out);
            }
        }
    }
    unsafe {
        let app: *mut Object = msg_send![class!(NSApplication), sharedApplication];
        let windows: *mut Object = msg_send![app, windows];
        let count: usize = msg_send![windows, count];
        let mut result = vec![];
        let mut target = std::ptr::null_mut::<Object>();
        for i in 0..count {
            let window: *mut Object = msg_send![windows,objectAtIndex:i];
            let number: isize = msg_send![window, windowNumber];
            if v["window"].as_i64() == Some(number as i64) {
                target = window
            }
            let title: *mut Object = msg_send![window, title];
            let frame: CGRect = msg_send![window, frame];
            let visible: bool = msg_send![window, isVisible];
            let content: *mut Object = msg_send![window, contentView];
            let mut buttons = vec![];
            controls(content, 0, &mut buttons);
            let sheet: *mut Object = msg_send![window, sheetParent];
            let default: *mut Object = msg_send![window, defaultButtonCell];
            let default_title = if default.is_null() {
                String::new()
            } else {
                let title: *mut Object = msg_send![default, title];
                text(title)
            };
            let mut chrome = vec![];
            for (index, name) in [(0usize, "close"), (1, "minimize"), (2, "zoom")] {
                let button: *mut Object = msg_send![window,standardWindowButton:index];
                if !button.is_null() {
                    let bounds: CGRect = msg_send![button, bounds];
                    let bounds: CGRect =
                        msg_send![button,convertRect:bounds toView:std::ptr::null_mut::<Object>()];
                    chrome.push(json!({"kind":name,"x":bounds.origin.x,"y":bounds.origin.y,"width":bounds.size.width,"height":bounds.size.height}));
                }
            }
            result.push(json!({"window":number,"title":text(title),"visible":visible,"sheet":!sheet.is_null(),"x":frame.origin.x,"y":frame.origin.y,"width":frame.size.width,"height":frame.size.height,"defaultButton":default_title,"buttons":buttons,"chrome":chrome}));
        }
        if v["op"] == "nativeWindows" {
            return Ok(json!(result));
        }
        anyhow::ensure!(
            !target.is_null(),
            "Native window does not belong to this process"
        );
        let number: isize = msg_send![target, windowNumber];
        let process: *mut Object = msg_send![class!(NSProcessInfo), processInfo];
        let stamp: f64 = msg_send![process, systemUptime];
        let _: () = msg_send![target, makeKeyWindow];
        if v["op"] == "nativeClick" {
            let point = CGPoint::new(v["x"].as_f64().unwrap_or(0.), v["y"].as_f64().unwrap_or(0.));
            for kind in [1usize, 2usize] {
                let event: *mut Object = msg_send![class!(NSEvent),mouseEventWithType:kind location:point modifierFlags:0usize timestamp:stamp windowNumber:number context:std::ptr::null_mut::<Object>() eventNumber:0isize clickCount:1isize pressure:1f32];
                if v["queue"] == true {
                    let _: () = msg_send![app,postEvent:event atStart:false];
                } else {
                    let _: () = msg_send![target,sendEvent:event];
                }
            }
        } else {
            let chars = match v["key"].as_str().unwrap_or("") {
                "escape" => "\u{1b}",
                "enter" => "\r",
                "space" => " ",
                "tab" => "\t",
                "down" => "\u{f701}",
                "up" => "\u{f700}",
                "left" => "\u{f702}",
                "right" => "\u{f703}",
                s => s,
            };
            let code = match v["key"].as_str().unwrap_or("") {
                "escape" => 53u16,
                "enter" => 36,
                "space" => 49,
                "tab" => 48,
                "down" => 125,
                "up" => 126,
                "left" => 123,
                "right" => 124,
                "t" => 17,
                "c" => 8,
                _ => 0,
            };
            let flags = (if v["shift"] == true { 1usize << 17 } else { 0 }) | (if v["control"]==true {1usize<<18}else{0}) | (if v["alt"]==true {1usize<<19}else{0}) | (if v["cmd"]==true {1usize<<20}else{0});
            for kind in [10usize, 11usize] {
                let event: *mut Object = msg_send![class!(NSEvent),keyEventWithType:kind location:CGPoint::new(0.,0.) modifierFlags:flags timestamp:stamp windowNumber:number context:std::ptr::null_mut::<Object>() characters:string(chars) charactersIgnoringModifiers:string(chars) isARepeat:false keyCode:code];
                if v["queue"] == true {
                    let _: () = msg_send![app,postEvent:event atStart:false];
                } else {
                    let _: () = msg_send![app,sendEvent:event];
                }
            }
        }
        Ok(json!({"nativeEvent":true,"window":number}))
    }
}
#[cfg(not(target_os = "macos"))]
pub(crate) fn dispatch(_: &Value) -> anyhow::Result<Value> {
    anyhow::bail!("Native Cocoa input is macOS-only")
}

/// AppKit modal loops do not poll GPUI foreground tasks. Keep gated Cocoa input
/// on an actual native timer so windowless alerts can receive normal NSEvents.
#[cfg(target_os = "macos")]
pub(crate) fn install(root: &std::path::Path) {
    use objc::{class, msg_send, runtime::Object, sel, sel_impl};
    use std::{
        cell::Cell,
        io::Write,
        rc::Rc,
        sync::atomic::{AtomicBool, Ordering},
    };
    static INSTALLED: AtomicBool = AtomicBool::new(false);
    if std::env::var("BACKCHAT_TEST_HOOKS").as_deref() != Ok("1")
        || std::env::var_os("BACKCHAT_HOME").is_none()
        || INSTALLED.swap(true, Ordering::SeqCst)
    {
        return;
    }
    let input = root.join("native-test-input.jsonl");
    let output = root.join("native-test-output.jsonl");
    let consumed = Rc::new(Cell::new(
        std::fs::metadata(&input)
            .map(|m| m.len() as usize)
            .unwrap_or(0),
    ));
    unsafe {
        let callback = block::ConcreteBlock::new(move |_: *mut Object| {
            let Ok(bytes) = std::fs::read(&input) else {
                return;
            };
            if bytes.len() < consumed.get() {
                consumed.set(0)
            }
            let start = consumed.get();
            let Some(end) = bytes[start..]
                .iter()
                .rposition(|b| *b == b'\n')
                .map(|n| start + n + 1)
            else {
                return;
            };
            consumed.set(end);
            for line in bytes[start..end]
                .split(|b| *b == b'\n')
                .filter(|l| !l.is_empty())
            {
                let Ok(value) = serde_json::from_slice::<Value>(line) else {
                    continue;
                };
                if !is_native(&value) {
                    continue;
                }
                let reply = match dispatch(&value) {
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
        })
        .copy();
        let timer: *mut Object =
            msg_send![class!(NSTimer),timerWithTimeInterval:0.035f64 repeats:true block:callback];
        let loop_: *mut Object = msg_send![class!(NSRunLoop), mainRunLoop];
        for mode in [
            "kCFRunLoopCommonModes",
            "NSModalPanelRunLoopMode",
            "NSEventTrackingRunLoopMode",
        ] {
            let string: *mut Object = msg_send![class!(NSString), alloc];
            let string: *mut Object =
                msg_send![string,initWithBytes:mode.as_ptr() length:mode.len() encoding:4usize];
            let _: () = msg_send![loop_,addTimer:timer forMode:string];
            let _: () = msg_send![string, release];
        }
    }
}
#[cfg(not(target_os = "macos"))]
pub(crate) fn install(_: &std::path::Path) {}
