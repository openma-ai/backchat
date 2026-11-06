//! Initializes a real adapter without creating a conversation or sending a prompt.
use backchat_core::acp::{AgentCommand, Connection, WireEvent};
use serde_json::json;
#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let program = args
        .next()
        .ok_or_else(|| anyhow::anyhow!("usage: acp_smoke executable [args...]"))?;
    let mut environment = std::collections::BTreeMap::new();
    // Restrict only this child adapter's standard configuration directory.
    if let Ok(directory) = std::env::var("BACKCHAT_CODEX_SMOKE_STATE") {
        environment.insert("CODEX_HOME".into(), directory);
    }
    let command = AgentCommand {
        program,
        args: args.collect(),
        env: environment,
    };
    let (mut connection, mut events) = Connection::spawn(&command, &std::env::current_dir()?)?;
    let id=connection.request("initialize",json!({"protocolVersion":1,"clientInfo":{"name":"backchat-native-smoke","version":"0.0.20"},"clientCapabilities":{"fs":{"readTextFile":true,"writeTextFile":true},"terminal":true,"session":{"configOptions":{"boolean":{}}},"_meta":{"subagent-transcript":true,"terminal_output":true}}}))?;
    tokio::time::timeout(std::time::Duration::from_secs(40), async {
        while let Some(event) = events.recv().await {
            match event {
                WireEvent::Message(value) if value["id"] == id => {
                    println!("{}", serde_json::to_string_pretty(&value)?);
                    if let Some(error) = value.get("error") {
                        anyhow::bail!("initialize: {error}");
                    }
                    connection.close();
                    return Ok(());
                }
                WireEvent::Error(error) => anyhow::bail!("{error}"),
                WireEvent::Exited(code) => anyhow::bail!("Exited before initialize: {code:?}"),
                WireEvent::Stderr(text) => eprint!("{text}"),
                _ => {}
            }
        }
        anyhow::bail!("Connection closed")
    })
    .await??;
    Ok(())
}
