<p align="center">
  <img src="assets/app-icon/photocraft-256.png" width="128" height="128" alt="PhotoXi 图标">
</p>

<h1 align="center">PhotoXi</h1>

PhotoXi 基于 PhotoCraft 0.24.6 二次开发，是专用于 Windows 的简体中文版开源图像编辑器，使用 Rust 编写。提供桌面编辑器和可独立运行的命令行工具，支持分层图像编辑和批量出图。[PhotoCraft 原仓库](https://github.com/storytold/photocraft)

## 主要功能

- 打开、编辑和保存分层 PSD，支持文字、蒙版、调整图层、智能对象和图层样式，效果还原接近原生图层。
- 导入 ibisPaint（`.ipv`）和 Procreate（`.procreate`）文档，保留可读取的图层供编辑。
- 在时间轴查看 PSD 帧动画和 GIF 的帧，支持导出动画 GIF。
- 使用 `photoxi-cli.exe` 转换文件、执行编辑命令和批量出图。

## Windows 启动和打包

支持 Windows 10 及以上。安装 Rust MSVC 工具链、Visual Studio C++ Build Tools 和 Windows SDK 后，在项目目录运行 `启动PhotoXi.bat`。首次启动时脚本会编译程序。

在 PowerShell 中可以单独构建命令行工具，并查看可用命令。

```powershell
cargo build --locked --bin photoxi-cli
.\target\debug\photoxi-cli.exe --help
```

安装 WiX 后，可以生成包含桌面版和命令行工具的 x64 MSI 安装包，产物位于 `dist\release`。

```powershell
.\packaging\windows\package.ps1 -Arch x64
```

[Windows 构建与命令](docs/windows-only.md) · [安装包构建](docs/releasing.md)

## 许可证

PhotoXi 源码采用 MIT 或 Apache 2.0 双许可证。第三方资源遵循各自的授权条款。[MIT](LICENSE-MIT) · [Apache 2.0](LICENSE-APACHE) · [版权声明](NOTICE) · [资源授权](ATTRIBUTION.md)
