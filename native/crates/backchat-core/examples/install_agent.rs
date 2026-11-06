//! Exercise the same managed installer used by the native agent settings page.
use backchat_core::installer::SetupService;
fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let root = args.next().ok_or_else(|| {
        anyhow::anyhow!("usage: install_agent ROOT AGENT_ID [install|upgrade|uninstall]")
    })?;
    let id = args
        .next()
        .ok_or_else(|| anyhow::anyhow!("Agent id required"))?;
    let operation = args.next().unwrap_or_else(|| "install".into());
    let service = SetupService::new(std::path::PathBuf::from(root));
    let receipt = match operation.as_str() {
        "install" => service.install(&id)?,
        "upgrade" => service.upgrade(&id)?,
        "uninstall" => service.uninstall(&id)?,
        _ => anyhow::bail!("Unknown operation"),
    };
    println!("{}", serde_json::to_string_pretty(&receipt)?);
    Ok(())
}
