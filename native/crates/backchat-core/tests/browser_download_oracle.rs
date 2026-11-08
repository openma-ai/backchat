use backchat_core::browser_downloads;
use serde_json::Value;
use std::path::Path;
#[test]
fn original_download_destinations() {
    let cases: Vec<Value> =
        serde_json::from_str(include_str!("fixtures/browser-download-oracle.json")).unwrap();
    assert_eq!(cases.len(), 96);
    for (i, c) in cases.iter().enumerate() {
        let directory =
            browser_downloads::directory(c["configured"].as_str(), Path::new("/fixture/Downloads"));
        assert_eq!(
            directory.to_string_lossy(),
            c["directory"].as_str().unwrap(),
            "directory {i}"
        );
        let path = browser_downloads::path(
            &directory,
            c["name"].as_str().unwrap(),
            123456,
            "12345678-aaaa-bbbb-cccc-123456789012",
        );
        assert_eq!(
            path.to_string_lossy(),
            c["path"].as_str().unwrap(),
            "path {i}"
        );
    }
}
