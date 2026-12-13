<#
.SYNOPSIS
  Start the last local Windows build, or build it on request or when missing.
.EXAMPLE
  ./scripts/start-dev.ps1 -CheckOnly
  ./scripts/start-dev.ps1 -Build -Offline -Release
#>
param(
    [switch] $CheckOnly,
    [switch] $Offline,
    [switch] $Release,
    [switch] $Build
)
$ErrorActionPreference = 'Stop'
$Root = Split-Path -Parent $PSScriptRoot
$LogPath = Join-Path $Root 'log\start-dev.log'
$LogStream = $null
$LogWriter = $null
$ExitCode = 1

function Find-RustTools {
    $candidates = @()
    if ($env:PHOTOCRAFT_RUST_DIR) {
        # An explicit override must fail clearly rather than run another toolchain.
        $candidates = @(Join-Path $env:PHOTOCRAFT_RUST_DIR 'bin\cargo.exe')
    } else {
        $onPath = Get-Command cargo.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($onPath) { $candidates += $onPath.Source }
        if ($env:CARGO_HOME) { $candidates += Join-Path $env:CARGO_HOME 'bin\cargo.exe' }
        if ($env:USERPROFILE) { $candidates += Join-Path $env:USERPROFILE '.cargo\bin\cargo.exe' }
        if ($env:LOCALAPPDATA) { $candidates += Join-Path $env:LOCALAPPDATA 'PhotoCraft\dev-tools\rust\bin\cargo.exe' }
    }
    foreach ($candidate in $candidates) {
        $compiler = Join-Path (Split-Path -Parent $candidate) 'rustc.exe'
        if ((Test-Path -LiteralPath $candidate -PathType Leaf) -and (Test-Path -LiteralPath $compiler -PathType Leaf)) {
            return @{ Cargo = $candidate; Rustc = $compiler }
        }
    }
    throw '没有找到 Rust 编译工具。需要安装 Rust MSVC 工具链，或将 PHOTOCRAFT_RUST_DIR 指向含 bin\cargo.exe 和 bin\rustc.exe 的工具目录。'
}

function Enable-Msvc([string] $HostTriple) {
    if ((Get-Command cl.exe -ErrorAction SilentlyContinue) -and
        (Get-Command link.exe -ErrorAction SilentlyContinue) -and
        (Get-Command rc.exe -ErrorAction SilentlyContinue)) { return }

    $developerCommand = $null
    $programFiles86 = [Environment]::GetEnvironmentVariable('ProgramFiles(x86)')
    foreach ($base in @($programFiles86, $env:ProgramFiles) | Select-Object -Unique) {
        if (-not $base) { continue }
        $vswhere = Join-Path $base 'Microsoft Visual Studio\Installer\vswhere.exe'
        if (Test-Path -LiteralPath $vswhere -PathType Leaf) {
            $installation = & $vswhere -latest -products '*' -requires Microsoft.VisualStudio.Component.VC.Tools.x86.x64 -property installationPath
            if ($LASTEXITCODE -eq 0 -and $installation) {
                $candidate = Join-Path ($installation | Select-Object -First 1) 'Common7\Tools\VsDevCmd.bat'
                if (Test-Path -LiteralPath $candidate -PathType Leaf) { $developerCommand = $candidate; break }
            }
        }
        # Some installations keep VsDevCmd without the separate vswhere executable.
        $pattern = Join-Path $base 'Microsoft Visual Studio\*\*\Common7\Tools\VsDevCmd.bat'
        $fallback = Get-ChildItem -Path $pattern -File -ErrorAction SilentlyContinue | Sort-Object LastWriteTime -Descending | Select-Object -First 1
        if ($fallback) { $developerCommand = $fallback.FullName; break }
    }
    if (-not $developerCommand) {
        throw '没有找到 Visual Studio C++ 编译环境。请在 Visual Studio Installer 中安装“使用 C++ 的桌面开发”，包含 MSVC 和 Windows SDK。'
    }
    $architecture = switch -Regex ($HostTriple) {
        '^x86_64-' { 'x64'; break }
        '^i686-' { 'x86'; break }
        '^aarch64-' { 'arm64'; break }
        default { throw "不支持的 Rust 主机架构：$HostTriple" }
    }
    Write-Host '[2/3] 正在准备 Visual Studio 编译环境……'
    $env:PHOTOCRAFT_VSDEVCMD = $developerCommand
    # Import the environment in memory only; never print or log its contents.
    $setup = 'call "%PHOTOCRAFT_VSDEVCMD%" -no_logo -arch=' + $architecture + ' >nul 2>nul && set'
    $environmentLines = & $env:ComSpec /d /s /c $setup
    $setupExit = $LASTEXITCODE
    if ($setupExit -ne 0) { throw 'Visual Studio 编译环境初始化失败，请检查 MSVC 和 Windows SDK 是否安装完整。' }
    foreach ($line in $environmentLines) {
        if ($line -match '^([^=]+)=(.*)$') {
            [Environment]::SetEnvironmentVariable($Matches[1], $Matches[2], 'Process')
        }
    }
    if (-not (Get-Command cl.exe -ErrorAction SilentlyContinue) -or
        -not (Get-Command link.exe -ErrorAction SilentlyContinue) -or
        -not (Get-Command rc.exe -ErrorAction SilentlyContinue)) {
        throw '编译工具不完整：需要 MSVC C++ 编译器、链接器及 Windows SDK 的资源编译器。'
    }
}

function Enable-InterfaceCatalogs {
    if (-not $env:CRAFT_I18N_DIR -and $env:LOCALAPPDATA) {
        $pinPath = Join-Path $Root 'craft-i18n.rev'
        if (Test-Path -LiteralPath $pinPath -PathType Leaf) {
            $revision = (Get-Content -LiteralPath $pinPath -Raw -Encoding UTF8).Trim()
            if ($revision -notmatch '^[0-9a-f]{40}$') { throw 'craft-i18n.rev 中的翻译版本无效。' }
            # Match this project's pin so another checkout's catalogs cannot be picked silently.
            $cacheRoot = Join-Path $env:LOCALAPPDATA 'PhotoCraft\dev-tools\craft-i18n'
            $candidate = Join-Path $cacheRoot $revision
            if (Test-Path -LiteralPath $candidate -PathType Container) { $env:CRAFT_I18N_DIR = $candidate }
        }
    }
    if (-not $env:CRAFT_I18N_DIR) {
        if ($env:CRAFT_I18N_REQUIRED -eq '1') { throw '此编译要求完整语言包，请设置 CRAFT_I18N_DIR。' }
        $bundled = Join-Path $Root 'crates\ui-egui\src\i18n\bundled\zh-hans'
        if (-not (Test-Path -LiteralPath (Join-Path $bundled 'photocraft.tsv') -PathType Leaf) -or
            -not (Test-Path -LiteralPath (Join-Path $bundled 'common.tsv') -PathType Leaf)) {
            throw '项目内置的简体中文词库不完整，请恢复源码中的语言资源。'
        }
        Write-Host '编译时将使用项目内置的简体中文词库。'
        return
    }
    if (-not [System.IO.Path]::IsPathRooted($env:CRAFT_I18N_DIR)) { throw 'CRAFT_I18N_DIR 必须使用绝对路径。' }
    $locales = Join-Path $env:CRAFT_I18N_DIR 'locales'
    $hasCatalog = $false
    if (Test-Path -LiteralPath $locales -PathType Container) {
        foreach ($locale in Get-ChildItem -LiteralPath $locales -Directory) {
            if (Test-Path -LiteralPath (Join-Path $locale.FullName 'photocraft.tsv') -PathType Leaf) { $hasCatalog = $true; break }
        }
    }
    if (-not $hasCatalog) { throw '翻译资源不完整：CRAFT_I18N_DIR 中没有 locales\<语言>\photocraft.tsv。' }
    # Validate the selected multilingual checkout during the build.
    if (-not $env:CRAFT_I18N_REQUIRED) { $env:CRAFT_I18N_REQUIRED = '1' }
    Write-Host '界面翻译资源已找到，编译时会嵌入软件。'
}

function Enable-DependencyDownloads {
    # Prefer the system Git transport when available; this also uses its existing network setup.
    # Keep changes in this launcher process and respect explicit caller overrides.
    if (-not $env:CARGO_NET_GIT_FETCH_WITH_CLI -and (Get-Command git.exe -CommandType Application -ErrorAction SilentlyContinue)) {
        $env:CARGO_NET_GIT_FETCH_WITH_CLI = 'true'
    }
    if (-not $env:CARGO_HTTP_TIMEOUT) { $env:CARGO_HTTP_TIMEOUT = '60' }
    if (-not $env:CARGO_NET_RETRY) { $env:CARGO_NET_RETRY = '2' }
    if (-not $env:GIT_HTTP_LOW_SPEED_LIMIT) { $env:GIT_HTTP_LOW_SPEED_LIMIT = '1024' }
    if (-not $env:GIT_HTTP_LOW_SPEED_TIME) { $env:GIT_HTTP_LOW_SPEED_TIME = '60' }
    if (-not $env:GIT_TERMINAL_PROMPT) { $env:GIT_TERMINAL_PROMPT = '0' }
    if (-not $env:GCM_INTERACTIVE) { $env:GCM_INTERACTIVE = 'Never' }
    if ($env:CARGO_NET_GIT_FETCH_WITH_CLI -eq 'true') {
        Write-Host '依赖源码将使用本机 Git 下载；网络中断或长时间无传输时会报错重试。'
    }
}

function Get-LocalExecutable {
    $targetDir = $env:CARGO_TARGET_DIR
    if (-not $targetDir) { $targetDir = $env:CARGO_BUILD_TARGET_DIR }
    if (-not $targetDir) { $targetDir = Join-Path $Root 'target' }
    $targetDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($targetDir)
    if ($env:CARGO_BUILD_TARGET) {
        $targetName = [IO.Path]::GetFileNameWithoutExtension($env:CARGO_BUILD_TARGET)
        $targetDir = Join-Path $targetDir $targetName
    }
    $profile = if ($Release) { 'release' } else { 'debug' }
    return Join-Path (Join-Path $targetDir $profile) 'photoxi.exe'
}

function Invoke-Logged([string] $Executable, [string[]] $Arguments, [switch] $ShowOutput) {
    $previousPreference = $ErrorActionPreference
    try {
        # Windows PowerShell 5.1 represents native stderr with ErrorRecords.
        $ErrorActionPreference = 'Continue'
        & $Executable @Arguments 2>&1 | ForEach-Object {
            $line = if ($_ -is [System.Management.Automation.ErrorRecord]) { $_.Exception.Message } else { $_.ToString() }
            if ($ShowOutput) { Write-Host $line }
            $LogWriter.WriteLine($line)
        }
        return $LASTEXITCODE
    } finally { $ErrorActionPreference = $previousPreference }
}

try {
    Set-Location -LiteralPath $Root
    $manifestPath = Join-Path $Root 'Cargo.toml'
    if (-not (Test-Path -LiteralPath $manifestPath -PathType Leaf)) { throw '项目文件不完整：找不到 Cargo.toml。请保留 bat 和 scripts 文件夹在原项目中。' }
    New-Item -ItemType Directory -Force -Path (Split-Path -Parent $LogPath) | Out-Null
    try {
        $LogStream = [IO.File]::Open($LogPath, 'Create', 'Write', 'Read')
    } catch [IO.IOException] {
        # Another launcher may still be writing the default log while its window is open.
        $LogPath = Join-Path (Split-Path -Parent $LogPath) "start-dev-$PID.log"
        $LogStream = [IO.File]::Open($LogPath, 'Create', 'Write', 'Read')
    }
    $LogWriter = [IO.StreamWriter]::new($LogStream, [Text.Encoding]::Unicode)
    $LogWriter.AutoFlush = $true
    $LogWriter.WriteLine('PhotoXi development launcher')
    $LogWriter.WriteLine((Get-Date -Format 'yyyy-MM-dd HH:mm:ss'))

    Write-Host 'PhotoXi 开发测试启动器'
    Write-Host "日志位置：$LogPath"
    $executable = Get-LocalExecutable
    if (-not $CheckOnly -and -not $Build -and -not $Offline -and (Test-Path -LiteralPath $executable -PathType Leaf)) {
        if (-not $env:PHOTOCRAFT_CONFIG_DIR) { $env:PHOTOCRAFT_CONFIG_DIR = Join-Path $Root 'log\dev-profile' }
        Write-Host '正在启动上次编译的 PhotoXi……'
        $LogWriter.WriteLine("Launching existing executable: $executable")
        $ExitCode = Invoke-Logged $executable @('--new-instance')
        if ($ExitCode -ne 0) { throw "PhotoXi 启动失败（退出码 $ExitCode）。" }
        exit 0
    }

    Write-Host '[1/3] 正在检查 Rust 编译工具……'
    $tools = Find-RustTools
    $env:PATH = (Split-Path -Parent $tools.Cargo) + ';' + $env:PATH
    $env:RUSTC = $tools.Rustc
    $previousPreference = $ErrorActionPreference
    try {
        $ErrorActionPreference = 'Continue'
        $rustInfo = & $tools.Rustc --version --verbose 2>&1 | ForEach-Object { $_.ToString() }
        $rustExit = $LASTEXITCODE
    } finally { $ErrorActionPreference = $previousPreference }
    if ($rustExit -ne 0) { throw 'Rust 工具无法运行，请检查 Rust 工具链是否安装完整。' }
    $rustText = $rustInfo -join [Environment]::NewLine
    if ($rustText -notmatch '(?m)^release:\s*(\d+\.\d+\.\d+)') { throw '无法读取 Rust 版本。' }
    $installedVersion = [version]$Matches[1]
    $manifest = Get-Content -LiteralPath $manifestPath -Raw -Encoding UTF8
    if ($manifest -notmatch '(?ms)^\[workspace\.package\]\s*(.*?)(?=^\[|\z)') { throw '无法读取 workspace.package。' }
    $package = $Matches[1]
    if ($package -notmatch '(?m)^\s*rust-version\s*=\s*"([^"]+)"') { throw '无法读取项目要求的 Rust 版本。' }
    $minimumVersion = [version]$Matches[1]
    if ($installedVersion -lt $minimumVersion) { throw "Rust 版本过旧：当前 $installedVersion，项目需要 $minimumVersion 或更高版本。" }
    if ($rustText -notmatch '(?m)^host:\s*(\S+-pc-windows-msvc)\s*$') { throw '需要 Windows MSVC 版本的 Rust，当前工具链不适用。' }
    $hostTriple = $Matches[1]
    Write-Host "Rust $installedVersion ($hostTriple)"
    Enable-Msvc $hostTriple
    Write-Host '[2/3] Windows 编译工具已就绪。'
    Enable-InterfaceCatalogs

    if ($CheckOnly) {
        Write-Host '环境检查通过；本次没有下载依赖、编译或启动应用。'
        $ExitCode = 0
    } else {
        if (-not $Offline) { Enable-DependencyDownloads }
        if (-not $env:PHOTOCRAFT_CONFIG_DIR) { $env:PHOTOCRAFT_CONFIG_DIR = Join-Path $Root 'log\dev-profile' }
        $runArguments = @('run', '--locked', '-p', 'photocraft')
        if ($Offline) { $runArguments += '--offline' }
        if ($Release) { $runArguments += '--release' }
        $runArguments += @('--', '--new-instance')
        Write-Host '[3/3] 正在编译并启动 PhotoXi……'
        Write-Host '首次编译耗时较长。修改代码后，可用 启动PhotoXi.bat -Build 编译测试。'
        if (-not $Offline) { Write-Host '缺少的依赖会从源码托管站点和 crates.io 下载，不需要登录 GitHub。' }
        $ExitCode = Invoke-Logged $tools.Cargo $runArguments -ShowOutput
        if ($ExitCode -ne 0) { throw "编译或启动失败（退出码 $ExitCode）。请查看上面的第一条 error；网络错误时检查连接后重试。" }
    }
} catch {
    $message = $_.Exception.Message
    Write-Host ''
    Write-Host "启动未完成：$message" -ForegroundColor Red
    if ($LogWriter) { try { $LogWriter.WriteLine($message) } catch {} }
    Write-Host "日志位置：$LogPath"
    if ($ExitCode -eq 0) { $ExitCode = 1 }
} finally {
    if ($LogWriter) { $LogWriter.Dispose() }
    elseif ($LogStream) { $LogStream.Dispose() }
}
exit $ExitCode
