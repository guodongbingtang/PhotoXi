# Building

Install Windows C++ Build Tools, the Windows SDK and the Rust MSVC toolchain. From the
repository root, run:

```powershell
cargo build --locked -p photocraft -p photocraft-cli
.\target\debug\photoxi.exe
.\target\debug\photoxi-cli.exe --help
```

The developer launcher is `启动PhotoXi.bat`.

## Local checks

```powershell
cargo fmt --all -- --check
cargo test --workspace --locked
cargo clippy --workspace --all-targets -- -D warnings
cargo xtask layers
```
