//! Shared in-memory download registry matching browser-data-broker.ts.
use super::*;
use std::cell::RefCell;
#[derive(Default)]
pub(crate) struct Downloads {
    pub settings: Value,
    pub rows: HashMap<u32, Value>,
    pub callbacks: HashMap<u32, DownloadItemCallback>,
}
impl Downloads {
    pub fn emit(&self) {
        let mut rows = self.rows.values().cloned().collect::<Vec<_>>();
        rows.sort_by_key(|v| std::cmp::Reverse(v["startedAt"].as_i64().unwrap_or(0)));
        emit(json!({"event":"downloads","downloads":rows}));
    }
    pub fn cancel(&self, id: &str) {
        if let Some((key, _)) = self.rows.iter().find(|(_, v)| v["id"] == id) {
            if let Some(callback) = self.callbacks.get(key) {
                callback.cancel();
            }
        }
    }
}
pub(crate) type SharedDownloads = Shared<RefCell<Downloads>>;
wrap_download_handler! {
 pub(crate) struct DownloadEvents{state:Shared<State>}
 impl DownloadHandler{
  fn can_download(&self,_browser:Option<&mut Browser>,_url:Option<&CefString>,_method:Option<&CefString>)->i32{1}
  fn on_before_download(&self,_browser:Option<&mut Browser>,item:Option<&mut DownloadItem>,suggested:Option<&CefString>,callback:Option<&mut BeforeDownloadCallback>)->i32{
   let(Some(item),Some(callback))=(item,callback)else{return 0};let name=suggested.map(ToString::to_string).filter(|s|!s.is_empty()).unwrap_or_else(||"download".into());let key=item.id();let id=uuid::Uuid::new_v4().to_string();let now=chrono::Utc::now().timestamp_millis();let settings=self.state.downloads.borrow().settings.clone();let directory=settings["download_path"].as_str().filter(|s|!s.trim().is_empty()).map(PathBuf::from).unwrap_or_else(||PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("Downloads"));
   if let Err(error)=std::fs::create_dir_all(&directory){emit(json!({"event":"error","tab":self.state.id,"message":format!("Could not create download directory: {error}")}));return 1}
   let path=directory.join(format!("{now}-{}-{}",&id[..8],safe_name(&name)));let value=json!({"id":id,"fileName":name,"url":CefString::from(&item.url()).to_string(),"savePath":path.to_string_lossy(),"state":"progressing","receivedBytes":item.received_bytes(),"totalBytes":item.total_bytes(),"startedAt":now});{let mut downloads=self.state.downloads.borrow_mut();downloads.rows.insert(key,value);downloads.emit();}callback.cont(Some(&path.to_string_lossy().as_ref().into()),settings["ask_before_download"].as_bool().unwrap_or(false) as i32);1
  }
  fn on_download_updated(&self,_browser:Option<&mut Browser>,item:Option<&mut DownloadItem>,callback:Option<&mut DownloadItemCallback>){let Some(item)=item else{return};let mut downloads=self.state.downloads.borrow_mut();let id=item.id();if let Some(callback)=callback{downloads.callbacks.insert(id,callback.clone());}if let Some(row)=downloads.rows.get_mut(&id){row["state"]=json!(if item.is_complete()==1{"completed"}else if item.is_canceled()==1{"cancelled"}else if item.is_interrupted()==1{"interrupted"}else{"progressing"});row["receivedBytes"]=json!(item.received_bytes());row["totalBytes"]=json!(item.total_bytes());let path=CefString::from(&item.full_path()).to_string();if !path.is_empty(){row["savePath"]=json!(path)}}downloads.emit();}
 }
}
fn safe_name(raw: &str) -> String {
    let basename = std::path::Path::new(raw)
        .file_name()
        .unwrap_or_default()
        .to_string_lossy();
    let mut out = String::new();
    let mut dash = false;
    for ch in basename.chars() {
        if ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '-') {
            out.push(ch);
            dash = false;
        } else if !dash {
            out.push('-');
            dash = true
        }
    }
    if out.is_empty() {
        "download".into()
    } else {
        out
    }
}
