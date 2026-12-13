# Windows packaging

Run `.\packaging\windows\package.ps1 -Arch x64` from PowerShell in the source directory.
See [Windows packaging](../../docs/releasing.md) and the [installer policy checks](INSTALLATION.md).

The MSI uses a compact Simplified Chinese wizard with a PhotoXi header. The wizard
offers per-user or all-users setup, an install directory, an optional desktop shortcut, and
launch on completion. Upgrades use the existing installation's folder and preserve settings.
