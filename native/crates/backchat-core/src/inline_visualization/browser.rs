//! Opaque-origin iframe bridge. Native callbacks are restricted to resize and follow-up.
use crate::{
    browser::{BrowserService, BrowserTab},
    mcp_app_browser::ResourceServer,
    mcp_apps::Documents,
};
use anyhow::{Result, ensure};
use serde_json::{Value, json};
use std::time::Duration;
pub struct Channel {
    pub url: String,
    key: String,
    context: Option<i64>,
}
fn bootstrap(key: &str) -> String {
    format!(
        r#"(()=>{{if(window!==window.top)return;const key={};const begin=()=>{{const frame=document.getElementById('app');if(!frame)return;window.addEventListener('message',(event)=>{{if(event.source!==frame.contentWindow||!event.data||typeof event.data!=='object')return;const type=event.data.type;if(type!=='openma:inline-visualization:resize'&&type!=='openma:inline-visualization:follow-up')return;__backchatVisualizationPost(JSON.stringify({{key,message:event.data}}));}});__backchatVisualizationPost(JSON.stringify({{key,ready:true}}));frame.src=frame.dataset.src;}};if(document.readyState==='loading')document.addEventListener('DOMContentLoaded',begin,{{once:true}});else begin();}})();"#,
        json!(key)
    )
}
impl Channel {
    pub fn create(
        service: &BrowserService,
        resources: &ResourceServer,
        documents: &Documents,
        html: &str,
    ) -> Result<(BrowserTab, Self)> {
        let body = html
            .replace(
                "oma-mcp-app://view/__assets/",
                &format!("{}/__assets/", resources.base),
            )
            .replace("oma-mcp-app:", &resources.base);
        let document = documents.register(body)?;
        let url = resources.visualization_host(&document)?;
        let mut tab = service.create_tab("about:blank", 800, 1)?;
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        loop {
            if tab.poll().iter().any(|e| e["event"] == "created") {
                break;
            }
            ensure!(
                std::time::Instant::now() < deadline,
                "Chromium visualization tab did not start"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let key = uuid::Uuid::new_v4().to_string();
        let timeout = Duration::from_secs(10);
        service.cdp(&tab.id, "Page.enable", json!({}), timeout)?;
        service.cdp(&tab.id, "Runtime.enable", json!({}), timeout)?;
        service.cdp(&tab.id,"Runtime.addBinding",json!({"name":"__backchatVisualizationPost","executionContextName":"backchat-visualization-transport"}),timeout)?;
        service.cdp(
            &tab.id,
            "Page.addScriptToEvaluateOnNewDocument",
            json!({"source":bootstrap(&key),"worldName":"backchat-visualization-transport"}),
            timeout,
        )?;
        tab.navigate(&url)?;
        Ok((
            tab,
            Self {
                url,
                key,
                context: None,
            },
        ))
    }
    pub fn event(&mut self, event: &Value) -> Option<Value> {
        let m = &event["message"];
        if event["event"] != "cdp"
            || m["method"] != "Runtime.bindingCalled"
            || m["params"]["name"] != "__backchatVisualizationPost"
        {
            return None;
        }
        let p = m["params"]["payload"]
            .as_str()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())?;
        if p["key"] != self.key {
            return None;
        }
        let context = m["params"]["executionContextId"].as_i64();
        if p["ready"] == true {
            self.context = context;
            return None;
        }
        if context != self.context {
            return None;
        }
        let data = &p["message"];
        match data["type"].as_str()? {
            "openma:inline-visualization:resize" if data["height"].is_number() => {
                Some(json!({"type":"resize","height":super::clamp_height(data["height"].as_f64())}))
            }
            "openma:inline-visualization:follow-up" => {
                let prompt = data["prompt"].as_str()?.trim();
                (!prompt.is_empty()).then(|| json!({"type":"follow-up","prompt":prompt}))
            }
            _ => None,
        }
    }
}
