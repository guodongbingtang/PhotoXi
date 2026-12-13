# PhotoXi Windows 构建与命令

应用支持 Windows 10 及以上。打包脚本支持 Windows x64、x86 和 ARM64。安装包包含
`photoxi.exe` 和 `photoxi-cli.exe`。

## 开发和命令行

安装 Rust MSVC 工具链、Visual Studio C++ Build Tools 和 Windows SDK。从项目目录打开 PowerShell。

```powershell
.\scripts\start-dev.ps1 -CheckOnly
.\启动PhotoXi.bat -Build
cargo build --locked -p photocraft -p photocraft-cli
.\target\debug\photoxi-cli.exe --help
cargo run --locked -p photocraft-cli --example powershell-completion -- .\completion
```

`-CheckOnly` 只检查工具链。`-Build` 编译当前源码并启动。直接双击启动脚本会优先使用上次编好的程序。

## 安装包

安装 WiX 和相应的 MSVC 目标后，在 Windows PowerShell 运行以下命令。详见 [Windows 打包](releasing.md)。

```powershell
.\packaging\windows\package.ps1 -Arch x64
```

生成的 MSI 默认位于 `dist\release`，文件名为 `photoxi-0.25.2-windows-x64.msi`。

## 桌面编辑器功能

「存储为 Web 所用格式」、WebP 和沙盒 WebAssembly 滤镜都在 Windows 编辑器内运行。
示例滤镜使用 `examples\plugins\invert-rs\build.ps1` 单独构建。
