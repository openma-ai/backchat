//! Isolated MCP Apps resource origin and minimal postMessage transport to native Rust.
use crate::{
    browser::{BrowserService, BrowserTab},
    mcp_app_bridge::{Bridge, Effect},
    mcp_apps::Documents,
};
use anyhow::{Context, Result, ensure};
use axum::{
    Router,
    extract::{Path, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
    time::Duration,
};
struct Resources {
    documents: Arc<Documents>,
    hosts: Mutex<VecDeque<(String, String)>>,
}
pub struct ResourceServer {
    pub base: String,
    state: Arc<Resources>,
    task: tokio::task::AbortHandle,
}
impl Drop for ResourceServer {
    fn drop(&mut self) {
        self.task.abort();
    }
}
impl ResourceServer {
    pub async fn start(documents: Arc<Documents>) -> Result<Self> {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
        let base = format!("http://{}", listener.local_addr()?);
        let state = Arc::new(Resources {
            documents,
            hosts: Mutex::new(VecDeque::new()),
        });
        let app = Router::new()
            .route("/view/{token}", get(app_document))
            .route("/host/{token}", get(host_document))
            .route("/__assets/lucide@1.17.0.js", get(lucide))
            .with_state(state.clone());
        let task = tokio::spawn(async move {
            let _ = axum::serve(listener, app).await;
        });
        Ok(Self {
            base,
            state,
            task: task.abort_handle(),
        })
    }
    /// Inline visualizations have scripts only: no forms or same-origin privilege.
    pub fn visualization_host(&self, document_url: &str) -> Result<String> {
        let document = url::Url::parse(document_url)?;
        ensure!(
            document.scheme() == "oma-mcp-app" && document.host_str() == Some("view"),
            "Visualization document URL is invalid"
        );
        let token = document.path().trim_start_matches('/');
        ensure!(
            self.state.documents.token(token).is_some(),
            "Visualization document is unavailable"
        );
        let body = format!(
            "<!doctype html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; frame-src {}; style-src 'unsafe-inline'; script-src 'none'\"><style>html,body{{margin:0;width:100%;height:100%;overflow:hidden;background:transparent}}iframe{{display:block;border:0;width:100%;height:100%;background:transparent}}</style></head><body><iframe id=\"app\" sandbox=\"allow-scripts\" data-src=\"{}/view/{token}\"></iframe></body></html>",
            self.base, self.base
        );
        let id = uuid::Uuid::new_v4().to_string();
        let mut hosts = self.state.hosts.lock().unwrap();
        if hosts.len() >= 128 {
            hosts.pop_front();
        }
        hosts.push_back((id.clone(), body));
        Ok(format!("{}/host/{id}", self.base))
    }
    pub fn host(&self, resource: &Value) -> Result<String> {
        let document = url::Url::parse(
            resource["document_url"]
                .as_str()
                .context("MCP App document URL is missing")?,
        )?;
        ensure!(
            document.scheme() == "oma-mcp-app" && document.host_str() == Some("view"),
            "MCP App document URL is invalid"
        );
        let token = document.path().trim_start_matches('/');
        ensure!(
            self.state.documents.token(token).is_some(),
            "MCP App document is unavailable"
        );
        let allow = crate::mcp_app_bridge::allow(&resource["meta"]["permissions"]);
        let body = format!(
            "<!doctype html><html><head><meta charset=\"utf-8\"><meta http-equiv=\"Content-Security-Policy\" content=\"default-src 'none'; frame-src {}; style-src 'unsafe-inline'; script-src 'none'\"><style>html,body{{margin:0;width:100%;height:100%;overflow:hidden;background:transparent}}iframe{{display:block;border:0;width:100%;height:100%;background:transparent}}</style></head><body><iframe id=\"app\" sandbox=\"allow-scripts allow-forms\" allow=\"{allow}\" data-src=\"{}/view/{token}\"></iframe></body></html>",
            self.base, self.base
        );
        let id = uuid::Uuid::new_v4().to_string();
        let mut hosts = self.state.hosts.lock().unwrap();
        if hosts.len() >= 128 {
            hosts.pop_front();
        }
        hosts.push_back((id.clone(), body));
        Ok(format!("{}/host/{id}", self.base))
    }
}
fn html(body: Option<String>) -> Response {
    match body {
        Some(body) => (
            [
                (header::CONTENT_TYPE, "text/html; charset=utf-8"),
                (header::CACHE_CONTROL, "no-store"),
                (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            ],
            body,
        )
            .into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}
async fn app_document(State(state): State<Arc<Resources>>, Path(token): Path<String>) -> Response {
    html(state.documents.token(&token))
}
async fn host_document(State(state): State<Arc<Resources>>, Path(token): Path<String>) -> Response {
    html(
        state
            .hosts
            .lock()
            .unwrap()
            .iter()
            .find(|(id, _)| id == &token)
            .map(|(_, body)| body.clone()),
    )
}
async fn lucide() -> Response {
    (
        [
            (header::CONTENT_TYPE, "text/javascript; charset=utf-8"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        include_str!("../assets/lucide-1.17.0.js"),
    )
        .into_response()
}
/// The isolated world contains transport only. All dispatch, permission and UI state lives in Rust.
fn bootstrap(key: &str) -> String {
    format!(
        r#"(()=>{{if(window!==window.top)return;const key={};const begin=()=>{{const frame=document.getElementById('app');if(!frame)return;window.__backchatDeliver=(message)=>frame.contentWindow.postMessage(message,'*');window.addEventListener('message',(event)=>{{if(event.source!==frame.contentWindow)return;if(!event.data||typeof event.data!=='object'||event.data.jsonrpc!=='2.0')return;__backchatMcpPost(JSON.stringify({{key,message:event.data}}));}});__backchatMcpPost(JSON.stringify({{key,ready:true}}));frame.src=frame.dataset.src;}};if(document.readyState==='loading')document.addEventListener('DOMContentLoaded',begin,{{once:true}});else begin();}})();"#,
        json!(key)
    )
}
pub struct AppChannel {
    service: BrowserService,
    tab: String,
    key: String,
    context: Option<i64>,
    pub bridge: Bridge,
    pub url: String,
}
impl AppChannel {
    pub fn create(
        service: BrowserService,
        resources: &ResourceServer,
        resource: &Value,
        context: Value,
        tool: Value,
    ) -> Result<(BrowserTab, Self)> {
        let url = resources.host(resource)?;
        let mut tab = service.create_tab("about:blank", 800, 360)?;
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        loop {
            if tab.poll().iter().any(|e| e["event"] == "created") {
                break;
            }
            ensure!(
                std::time::Instant::now() < deadline,
                "Chromium MCP App tab did not start"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let key = uuid::Uuid::new_v4().to_string();
        let timeout = Duration::from_secs(10);
        service.cdp(&tab.id, "Page.enable", json!({}), timeout)?;
        service.cdp(&tab.id, "Runtime.enable", json!({}), timeout)?;
        service.cdp(
            &tab.id,
            "Runtime.addBinding",
            json!({"name":"__backchatMcpPost","executionContextName":"backchat-mcp-transport"}),
            timeout,
        )?;
        service.cdp(
            &tab.id,
            "Page.addScriptToEvaluateOnNewDocument",
            json!({"source":bootstrap(&key),"worldName":"backchat-mcp-transport"}),
            timeout,
        )?;
        tab.navigate(&url)?;
        let channel = Self {
            service,
            tab: tab.id.clone(),
            key,
            context: None,
            bridge: Bridge::new(resource["meta"].clone(), context, tool),
            url,
        };
        Ok((tab, channel))
    }
    pub fn event(&mut self, event: &Value) -> Vec<Effect> {
        let message = &event["message"];
        if event["event"] != "cdp"
            || message["method"] != "Runtime.bindingCalled"
            || message["params"]["name"] != "__backchatMcpPost"
        {
            return vec![];
        }
        let Some(payload) = message["params"]["payload"]
            .as_str()
            .and_then(|s| serde_json::from_str::<Value>(s).ok())
        else {
            return vec![];
        };
        if payload["key"] != self.key {
            return vec![];
        }
        let context = message["params"]["executionContextId"].as_i64();
        if payload["ready"] == true {
            self.context = context;
            return vec![];
        }
        if context != self.context {
            return vec![];
        }
        self.bridge.receive(&payload["message"])
    }
    pub fn send(&self, message: Value) -> Result<()> {
        let context = self
            .context
            .context("MCP App frame transport is not initialized")?;
        self.service.dispatch_cdp(&self.tab,"Runtime.evaluate",json!({"expression":format!("window.__backchatDeliver({});",message),"contextId":context,"returnByValue":true}))?;
        Ok(())
    }
    pub fn send_effects(&self, effects: &[Effect]) -> Result<()> {
        for effect in effects {
            if let Effect::Send(value) = effect {
                self.send(value.clone())?
            }
        }
        Ok(())
    }
    pub fn update_tool(&mut self, tool: Value) -> Result<()> {
        if let Some(message) = self.bridge.update_tool(tool) {
            self.send(message)?
        }
        Ok(())
    }
    pub fn update_context(&mut self, context: Value) -> Result<()> {
        if let Some(message) = self.bridge.update_context(context) {
            self.send(message)?
        }
        Ok(())
    }
    pub fn teardown(&mut self) -> Result<bool> {
        if let Some(message) = self.bridge.teardown() {
            self.send(message)?;
            Ok(true)
        } else {
            Ok(false)
        }
    }
}
