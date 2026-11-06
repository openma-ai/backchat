//! Source-compatible task-scoped remote files. Membership is verified before every read.
use crate::{openma_cloud::segment, openma_tasks::RemoteClient};
use anyhow::{Context, Result, bail};
use base64::{Engine, engine::general_purpose::STANDARD};
use futures_util::StreamExt;
use reqwest::Method;
use serde_json::{Value, json};
pub const DOWNLOAD_LIMIT: usize = 64 * 1024 * 1024;
pub const PREVIEW_LIMIT: usize = 4 * 1024 * 1024;
const TOO_LARGE: &str = "File is too large to open here. Download it from OpenMA.";
pub struct RemoteFile {
    pub file: Value,
    pub bytes: Vec<u8>,
    pub media_type: String,
}
pub struct OpenmaFiles<'a> {
    pub client: &'a RemoteClient,
    pub session_id: &'a str,
}
fn basename(path: Option<&str>, fallback: &Value) -> Value {
    path.and_then(|p| p.rsplit('/').next())
        .filter(|s| !s.is_empty())
        .map(|s| json!(s))
        .unwrap_or_else(|| fallback.clone())
}
fn resource(file: &Value, prefix: &str) -> Value {
    let mut out = json!({"id":format!("{prefix}{}",file["file_id"].as_str().unwrap_or("")),"name":basename(file["mount_path"].as_str(),&file["file_id"])});
    if let Some(path) = file.get("mount_path") {
        out["path"] = path.clone();
    }
    out
}
impl OpenmaFiles<'_> {
    pub async fn list(&self) -> Result<Vec<Value>> {
        let sid = segment(self.session_id);
        Ok(match self.client{
  RemoteClient::Direct(client)=>match client.connection().provider.as_deref(){
   Some("cursor-cloud")=>vec![],
   Some("openai-agents")=>client.pages(&format!("/agents/sessions/{sid}/artifacts"),&[]).await?.iter().map(|file|{let mut out=json!({"id":file["id"],"name":basename(file["path"].as_str(),&file["id"])});for(src,dst)in[("path","path"),("size_bytes","size")]{if let Some(v)=file.get(src){out[dst]=v.clone();}}out}).collect(),
   _=>client.pages(&format!("/v1/sessions/{sid}/resources?beta=true"),&[]).await?.iter().filter(|f|f["type"]=="file").map(|f|resource(f,"")).collect()
  },
  RemoteClient::Cloud(client)=>{let outputs_path=format!("/v1/sessions/{sid}/outputs");let resources_path=format!("/v1/sessions/{sid}/resources?beta=true");let(outputs,resources)=tokio::try_join!(client.request_json(Method::GET,&outputs_path,&[],None),client.list_all(&resources_path,&[]))?;let mut files:Vec<Value>=outputs["data"].as_array().into_iter().flatten().filter(|f|f["filename"].as_str().is_some_and(|n|!n.contains('/')&&!n.contains('\\')&&!n.contains(".."))).map(|f|{let mut v=json!({"id":format!("output:{}",f["filename"].as_str().unwrap()),"name":f["filename"]});for(src,dst)in[("size_bytes","size"),("media_type","mediaType")]{if let Some(s)=f.get(src){v[dst]=s.clone();}}v}).collect();files.extend(resources.iter().filter(|r|r["type"]=="file").map(|f|resource(f,"file:")));files}
 })
    }
    pub async fn read(&self, id: &str, limit: usize) -> Result<RemoteFile> {
        let file = self
            .list()
            .await?
            .into_iter()
            .find(|f| f["id"] == id)
            .context("This file is not available in the remote task")?;
        let sid = segment(self.session_id);
        let response = match self.client {
            RemoteClient::Direct(client) => {
                let path = if client.connection().provider.as_deref() == Some("openai-agents") {
                    format!("/agents/sessions/{sid}/artifacts/{}/content", segment(id))
                } else {
                    format!("/v1/files/{}/content?beta=true", segment(id))
                };
                client
                    .response(Method::GET, &path, &[], None, None, false)
                    .await?
            }
            RemoteClient::Cloud(client) => {
                let path = if id.starts_with("output:") {
                    format!(
                        "/v1/sessions/{sid}/outputs/{}",
                        segment(file["name"].as_str().unwrap_or(""))
                    )
                } else {
                    format!(
                        "/v1/files/{}/content?beta=true",
                        segment(id.strip_prefix("file:").unwrap_or(id))
                    )
                };
                client.response(Method::GET, &path, &[], None, None).await?
            }
        };
        if response
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|s| s.parse::<u64>().ok())
            .is_some_and(|n| n > limit as u64)
        {
            bail!(TOO_LARGE)
        }
        let media_type = response
            .headers()
            .get("content-type")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.split(';').next().unwrap_or(s))
            .or(file["mediaType"].as_str())
            .unwrap_or("application/octet-stream")
            .to_owned();
        let mut stream = response.bytes_stream();
        let mut bytes = vec![];
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            if bytes.len().saturating_add(chunk.len()) > limit {
                bail!(TOO_LARGE)
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(RemoteFile {
            file,
            bytes,
            media_type,
        })
    }
    pub async fn preview(&self, id: &str) -> Result<Value> {
        let file = self.read(id, PREVIEW_LIMIT).await?;
        let mut out = json!({"file":file.file});
        if ["image/png", "image/jpeg", "image/webp", "image/gif"]
            .contains(&file.media_type.as_str())
        {
            out["dataUrl"] = json!(format!(
                "data:{};base64,{}",
                file.media_type,
                STANDARD.encode(&file.bytes)
            ));
        } else {
            let extension = file.file["name"]
                .as_str()
                .unwrap_or("")
                .rsplit_once('.')
                .map(|(_, e)| e.to_ascii_lowercase())
                .unwrap_or_default();
            if file.media_type.starts_with("text/")
                || ["json", "xml", "javascript"]
                    .iter()
                    .any(|v| file.media_type.contains(v))
                || [
                    "md", "txt", "csv", "json", "log", "yaml", "yml", "toml", "py", "js", "jsx",
                    "ts", "tsx", "mjs", "mjsx", "mts", "mtsx", "cjs", "cjsx", "cts", "ctsx",
                ]
                .contains(&extension.as_str())
            {
                let text = String::from_utf8_lossy(&file.bytes);
                out["text"] = json!(text.strip_prefix('\u{feff}').unwrap_or(&text));
            }
        }
        Ok(out)
    }
}
