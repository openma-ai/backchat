//! Native download Save dialog. CEF 148's default panel loses the supplied
//! directory on macOS; Electron's browser-data-broker explicitly supplies it.
#![allow(unexpected_cfgs)]
use cef::{CefStringList, FileDialogCallback, ImplFileDialogCallback};
use objc::runtime::{NO, Object, YES};
use objc::{class, msg_send, sel, sel_impl};
use std::{
    cell::RefCell,
    ffi::{CStr, CString},
    path::Path,
};
unsafe fn ns(text: &str) -> *mut Object {
    let text = CString::new(text).expect("filesystem paths have no NUL");
    unsafe { msg_send![class!(NSString),stringWithUTF8String:text.as_ptr()] }
}
pub fn show(path: &Path, title: Option<&str>, callback: FileDialogCallback) {
    unsafe {
        let panel: *mut Object = msg_send![class!(NSSavePanel), savePanel];
        let _: *mut Object = msg_send![panel, retain];
        let directory = path.parent().unwrap_or(Path::new("."));
        let url: *mut Object = msg_send![class!(NSURL),fileURLWithPath:ns(directory.to_string_lossy().as_ref()) isDirectory:YES];
        let _: () = msg_send![panel,setDirectoryURL:url];
        let _: () = msg_send![panel,setNameFieldStringValue:ns(path.file_name().unwrap_or_default().to_string_lossy().as_ref())];
        let _: () = msg_send![panel,setCanCreateDirectories:YES];
        let _: () = msg_send![panel,setShowsTagField:NO];
        let _: () = msg_send![panel,setCanSelectHiddenExtension:YES];
        let _: () = msg_send![panel,setExtensionHidden:NO];
        if let Some(title) = title.filter(|v| !v.is_empty()) {
            let _: () = msg_send![panel,setTitle:ns(title)];
        }
        let callback = RefCell::new(Some(callback));
        let completion = block::ConcreteBlock::new(move |response: isize| {
            if let Some(callback) = callback.borrow_mut().take() {
                if response == 1 {
                    let url: *mut Object = msg_send![panel, URL];
                    let path: *mut Object = msg_send![url, path];
                    let utf8: *const std::ffi::c_char = msg_send![path, UTF8String];
                    if utf8.is_null() {
                        callback.cancel()
                    } else {
                        let path = CStr::from_ptr(utf8).to_string_lossy().into_owned();
                        let mut paths = CefStringList::new();
                        paths.append(&path);
                        callback.cont(Some(&mut paths));
                    }
                } else {
                    callback.cancel()
                }
            }
            let _: () = msg_send![panel, release];
        })
        .copy();
        let _: () = msg_send![panel,beginWithCompletionHandler:&*completion];
    }
}
