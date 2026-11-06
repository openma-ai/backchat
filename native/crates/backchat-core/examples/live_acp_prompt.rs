//! Small genuine adapter smoke. No authentication files are read by this probe.
//! The adapter uses its normal sign-in, with an isolated working directory and no tools.
use backchat_core::acp::{AgentCommand, Connection, WireEvent};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::PathBuf, time::Duration};
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let cwd = PathBuf::from(args.next().expect("isolated working directory"));
    std::fs::create_dir_all(&cwd)?;
    let program = args.next().expect("adapter executable");
    let command = AgentCommand {
        program,
        args: args.collect(),
        env: BTreeMap::new(),
    };
    let (mut connection, mut events) = Connection::spawn(&command, &cwd)?;
    let init=connection.request("initialize",json!({"protocolVersion":1,"clientInfo":{"name":"backchat-native-live-smoke","version":"0.0.20"},"clientCapabilities":{"fs":{"readTextFile":false,"writeTextFile":false},"terminal":false}}))?;
    let mut step = "initialize";
    let mut expected = init;
    let mut output = String::new();
    let mut chunks = 0;
    let mut initialized = false;
    let mut session_created = false;
    let result=tokio::time::timeout(Duration::from_secs(100),async{while let Some(event)=events.recv().await{match event{WireEvent::Message(value)=>{if value.get("method").is_some()&&value.get("id").is_some(){connection.respond(value["id"].clone(),Err(json!({"code":-32601,"message":"No tools are available in this validation probe"})))?;}else if value["method"]=="session/update"{let update=&value["params"]["update"];if update["sessionUpdate"]=="agent_message_chunk"{if let Some(text)=update["content"]["text"].as_str(){output.push_str(text);chunks+=1;}}}else if value["id"]==expected{if let Some(error)=value.get("error"){return Err(anyhow::anyhow!("{step}: {}",error["message"].as_str().unwrap_or("adapter error")))}match step{"initialize"=>{initialized=true;step="session/new";expected=connection.request("session/new",json!({"cwd":cwd,"mcpServers":[]}))?},"session/new"=>{session_created=true;step="session/prompt";expected=connection.request("session/prompt",json!({"sessionId":value["result"]["sessionId"],"prompt":[{"type":"text","text":"Reply with exactly BACKCHAT_NATIVE_OK. Do not use tools, inspect files, or take any other action."}]}))?},_=>return Ok(value["result"].clone())}}},WireEvent::Exited(code)=>anyhow::bail!("adapter exited {code:?}"),WireEvent::Error(error)=>anyhow::bail!(error),_=>{}}}anyhow::bail!("adapter connection closed")}).await;
    connection.close();
    let result: Result<Value, String> = match result {
        Ok(Ok(value)) => Ok(value),
        Ok(Err(error)) => Err(error.to_string()),
        Err(_) => Err(format!("{step}: timed out")),
    };
    println!(
        "{}",
        json!({"initialized":initialized,"session_created":session_created,"stream_chunks":chunks,"reply_matches":output.trim()=="BACKCHAT_NATIVE_OK","response":result.as_ref().ok(),"error":result.as_ref().err()})
    );
    anyhow::ensure!(
        result.is_ok() && output.trim() == "BACKCHAT_NATIVE_OK",
        "live prompt did not complete exact response"
    );
    Ok(())
}
