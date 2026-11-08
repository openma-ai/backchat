fn main() {
    let args: Vec<_> = std::env::args_os().collect();
    if args.len() != 3 || args[1] != "--install-plan" {
        eprintln!("Usage: backchat-update-helper --install-plan <private-plan.json>");
        std::process::exit(2);
    }
    if let Err(error) =
        backchat_core::app_update_installer::run_handoff(std::path::Path::new(&args[2]))
    {
        eprintln!("{error:#}");
        std::process::exit(1);
    }
}
