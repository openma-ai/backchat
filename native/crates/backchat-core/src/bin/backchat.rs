fn main() {
    #[cfg(unix)]
    std::process::exit(backchat_core::control_server::cli::run(
        &std::env::args().skip(1).collect::<Vec<_>>(),
    ));
    #[cfg(not(unix))]
    {
        eprintln!("This build does not include the Windows named-pipe client");
        std::process::exit(1);
    }
}
