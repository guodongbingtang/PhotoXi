# PhotoXi Windows packaging

Install the Rust MSVC toolchain, Windows SDK and WiX 5.0.2. In PowerShell, run:

```powershell
dotnet tool install -g wix --version 5.0.2
wix extension add -g WixToolset.UI.wixext/5.0.2 WixToolset.Util.wixext/5.0.2
.\packaging\windows\package.ps1 -Arch x64
```

The script builds `photoxi.exe` and `photoxi-cli.exe` and creates
`dist\release\photoxi-0.25.2-windows-x64.msi`. Use `-Arch x86` or `-Arch arm64` with the
matching MSVC build tools.

The script embeds Simplified Chinese. Set `CRAFT_I18N_DIR` for additional languages or
`CRAFT_FONTS_DIR` for optional font assets. Signing uses [sign.ps1](../packaging/windows/sign.ps1).
See the [installer policy](../packaging/windows/INSTALLATION.md) for local validation.
