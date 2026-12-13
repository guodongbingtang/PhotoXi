//! Writes PhotoXi CLI's PowerShell completion script into a directory.
//!
//! ```powershell
//! cargo run -p photocraft-cli --example powershell-completion -- .\completion
//! ```

use std::path::Path;
use std::process::ExitCode;

use clap_complete::Shell;

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let (Some(dir), None) = (args.next(), args.next()) else {
        eprintln!("usage: powershell-completion <out-dir>");
        return ExitCode::from(2);
    };
    let dir = Path::new(&dir);
    match generate(dir) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {}: {e}", dir.display());
            ExitCode::FAILURE
        }
    }
}

fn generate(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    clap_complete::generate_to(Shell::PowerShell, &mut photocraft_cli::command(), "photoxi-cli", dir)?;
    Ok(())
}
