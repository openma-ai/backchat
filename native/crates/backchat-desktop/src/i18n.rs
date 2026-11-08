//! Original i18n.ts system-language resolution, backed by the native preferred
//! language list (Finder-launched applications do not reliably have LANG).
use std::sync::OnceLock;
pub fn is_chinese(preference: &str) -> bool {
    static SYSTEM: OnceLock<Vec<String>> = OnceLock::new();
    resolve_chinese(preference,SYSTEM.get_or_init(system_languages))
}
fn resolve_chinese(preference:&str,system:&[String])->bool {
    match preference {
        "zh-CN"=>true,
        "en"=>false,
        _=>system.iter().any(|locale|locale.to_lowercase().starts_with("zh")),
    }
}
fn system_languages()->Vec<String> {
    #[cfg(target_os="macos")]
    {
        use objc::{class,msg_send,sel,sel_impl};
        use std::ffi::CStr;
        unsafe {
            let languages:*mut objc::runtime::Object=msg_send![class!(NSLocale),preferredLanguages];
            let count:usize=msg_send![languages,count];
            (0..count).filter_map(|index| {
                let language:*mut objc::runtime::Object=msg_send![languages,objectAtIndex:index];
                let utf8:*const std::ffi::c_char=msg_send![language,UTF8String];
                (!utf8.is_null()).then(||CStr::from_ptr(utf8).to_string_lossy().into_owned())
            }).collect()
        }
    }
    #[cfg(not(target_os="macos"))]
    {
        std::env::var("LANGUAGE").or_else(|_|std::env::var("LC_ALL"))
            .or_else(|_|std::env::var("LANG")).unwrap_or_else(|_|"en".into())
            .split(':').map(str::to_owned).collect()
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_locale_resolution_includes_secondary_chinese_preferences() {
        for (preference,languages,expected) in [
            ("system",vec!["zh-Hans-CN"],true),
            ("system",vec!["en-US"],false),
            ("system",vec!["en-US","zh-TW"],true),
            ("system",vec!["ZH-hant"],true),
            ("system",vec![],false),
            ("en",vec!["zh-CN"],false),
            ("zh-CN",vec!["en-US"],true),
        ] {assert_eq!(resolve_chinese(preference,&languages.into_iter().map(str::to_owned).collect::<Vec<_>>()),expected);}
    }
}
