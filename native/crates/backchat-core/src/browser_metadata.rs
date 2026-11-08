//! Original browser-webview-events.ts and browser-history.ts metadata rules.
use serde_json::{Value, json};
pub fn title(raw: &str) -> Option<&str> {
    let value=raw.trim_matches(|c|matches!(c,'\u{0009}'..='\u{000d}'|'\u{0020}'|'\u{00a0}'|'\u{1680}'|'\u{2000}'..='\u{200a}'|'\u{2028}'|'\u{2029}'|'\u{202f}'|'\u{205f}'|'\u{3000}'|'\u{feff}'));
    (!value.is_empty()).then_some(value)
}
fn prefix(raw: &str, prefix: &str) -> bool {
    raw.get(..prefix.len())
        .is_some_and(|v| v.eq_ignore_ascii_case(prefix))
}
pub fn image_data_url(raw: &str) -> bool {
    prefix(raw, "data:image/")
}
pub fn first_favicon(urls: &[String]) -> Option<&str> {
    urls.iter()
        .find(|s| prefix(s, "http:") || prefix(s, "https:") || prefix(s, "data:"))
        .map(String::as_str)
}
pub fn favicon_script(url: Option<&str>) -> String {
    // CEF's OnFaviconURLChange may report a previously selected cached favicon
    // after navigation. Electron instead supplies current document candidates.
    // Reconcile that platform callback against the live document before applying
    // the original fetch contract; the dom-ready path still selects its first link.
    let source=url.map(|v|format!(r#"(()=>{{const candidate={};const links=Array.from(document.querySelectorAll('link[rel~="icon"],link[rel="shortcut icon"]')).map(link=>link.href);if(links.length)return links.includes(candidate)?candidate:(links.find(url=>/^(https?|data):/i.test(url))??null);return /^https?:$/i.test(location.protocol)?new URL('/favicon.ico',location.href).href:null;}})()"#,serde_json::to_string(v).unwrap())).unwrap_or_else(||"document.querySelector('link[rel~=\"icon\"], link[rel=\"shortcut icon\"]')?.href ?? null".into());
    include_str!("../assets/browser-favicon.js").replace("__FAVICON_URL__", &source)
}
pub fn update_history(row: &mut Value, new_title: Option<&str>, favicon: Option<&str>) -> bool {
    let before = row.clone();
    if let Some(value) = new_title.and_then(title) {
        row["title"] = json!(value);
    }
    if let Some(value) = favicon.filter(|v| !v.is_empty() && v.encode_utf16().count() <= 8192) {
        row["faviconUrl"] = json!(value);
    }
    *row != before
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn titles_candidates_and_history_follow_original_rules() {
        assert_eq!(title("\u{feff}  Settings \n"), Some("Settings"));
        assert_eq!(title("\t \n"), None);
        assert_eq!(title("\u{85}Keep"), Some("\u{85}Keep"));
        let urls = vec![
            "file:///a.ico".into(),
            "data:text/plain,wrong".into(),
            "https://site.test/a.ico".into(),
        ];
        assert_eq!(first_favicon(&urls), Some("data:text/plain,wrong"));
        assert!(!image_data_url(first_favicon(&urls).unwrap()));
        assert!(image_data_url("DATA:IMAGE/png;base64,eA=="));
        let mut row = json!({"title":"Old","faviconUrl":"data:image/png,old"});
        assert!(!update_history(
            &mut row,
            Some("   "),
            Some(&"🙂".repeat(4097))
        ));
        assert!(update_history(
            &mut row,
            Some(" New "),
            Some(&"x".repeat(8192))
        ));
        assert_eq!(row["title"], "New");
        assert_eq!(row["faviconUrl"].as_str().unwrap().len(), 8192);
    }
}
