use clap_complete::Shell;

#[test]
fn command_is_consistent() {
    photocraft_cli::command().debug_assert();
}

#[test]
fn completions_name_the_windows_cli() {
    let mut out = Vec::new();
    clap_complete::generate(Shell::PowerShell, &mut photocraft_cli::command(), "photoxi-cli", &mut out);
    let script = String::from_utf8(out).unwrap();
    assert!(script.contains("Register-ArgumentCompleter"));
    assert!(script.contains("photoxi-cli"));
}
