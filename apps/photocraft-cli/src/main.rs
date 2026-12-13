#![deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::unimplemented, clippy::todo, clippy::unreachable)]

#[cfg(not(windows))]
compile_error!("PhotoXi CLI targets Windows. Use a Windows MSVC target.");

fn main() {
    // The git commit of a dev build's checkout, for `--version` (build.rs, #5247). Before `run`:
    // clap reads the version string once.
    photocraft_engine::build_info::set_checkout(option_env!("PHOTOCRAFT_CHECKOUT_SHA"));
    // Let clap report malformed path arguments.
    let code = photocraft_cli::run(std::env::args_os().skip(1), &mut std::io::stdout(), &mut std::io::stderr());
    std::process::exit(code);
}
