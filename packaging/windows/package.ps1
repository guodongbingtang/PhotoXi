<#
.SYNOPSIS
  Build, sign and package PhotoXi for Windows.

.DESCRIPTION
  Produces, in $env:DIST (default: dist/release):
    photoxi-<version>-windows-<arch>.msi            installer (WiX v5, per-user by default, per-machine optional)

  The binaries link the C runtime statically (+crt-static), so the MSI needs no Visual C++
  redistributable. Signing is delegated to sign.ps1 (skipped with a warning when no signing
  secrets are set).

  Needs: Rust (MSVC toolchain + the target), the Windows SDK (rc.exe, signtool.exe),
  and WiX v5: dotnet tool install --global wix --version 5.0.2
             wix extension add -g WixToolset.UI.wixext/5.0.2 WixToolset.Util.wixext/5.0.2

.EXAMPLE
  pwsh packaging/windows/package.ps1 -Arch x64
  pwsh packaging/windows/package.ps1 -Arch x86 -SkipBuild
  pwsh packaging/windows/package.ps1 -Arch arm64     # cross-compiled; needs the MSVC ARM64 build tools
#>
param(
  [ValidateSet('x64', 'x86', 'arm64')] [string] $Arch = 'x64',
  [switch] $SkipBuild
)
$ErrorActionPreference = 'Stop'
$Root = (Resolve-Path (Join-Path $PSScriptRoot '..\..')).Path

function Invoke-Native([string] $What, [scriptblock] $Block) {
  Write-Output "==> $What"
  & $Block
  if ($LASTEXITCODE -ne 0) { throw "$What failed with exit code $LASTEXITCODE" }
}

# The version lives in one place: [workspace.package] version in the root Cargo.toml.
$Version = $env:PHOTOCRAFT_VERSION
if (-not $Version) {
  $inPkg = $false
  foreach ($line in Get-Content (Join-Path $Root 'Cargo.toml')) {
    if ($line -match '^\s*\[') { $inPkg = ($line.Trim() -eq '[workspace.package]'); continue }
    if ($inPkg -and $line -match '^\s*version\s*=\s*"([^"]+)"') { $Version = $Matches[1]; break }
  }
}
if (-not $Version) { throw 'could not read [workspace.package] version from Cargo.toml' }
# MSI ProductVersion is numeric (major.minor.build); pre-release tags are dropped there.
$MsiVersion = ($Version -split '-')[0]

$Target = switch ($Arch) { 'x64' { 'x86_64-pc-windows-msvc' } 'x86' { 'i686-pc-windows-msvc' } 'arm64' { 'aarch64-pc-windows-msvc' } }
$Dist = if ($env:DIST) { $env:DIST } else { Join-Path $Root 'dist\release' }
$TargetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $Root 'target' }
New-Item -ItemType Directory -Force -Path $Dist | Out-Null

function Enable-InterfaceCatalogs {
  # The built-in catalog supplies Simplified Chinese. Use the pinned checkout from the
  # development launcher when available to include additional interface languages.
  if (-not $env:CRAFT_I18N_DIR -and $env:LOCALAPPDATA) {
    $pinPath = Join-Path $Root 'craft-i18n.rev'
    if (Test-Path -LiteralPath $pinPath -PathType Leaf) {
      $revision = (Get-Content -LiteralPath $pinPath -Raw -Encoding UTF8).Trim()
      if ($revision -notmatch '^[0-9a-f]{40}$') { throw 'craft-i18n.rev must contain a 40-character commit hash.' }
      $cacheRoot = Join-Path $env:LOCALAPPDATA 'PhotoCraft\dev-tools\craft-i18n'
      $candidate = Join-Path $cacheRoot $revision
      if (Test-Path -LiteralPath $candidate -PathType Container) { $env:CRAFT_I18N_DIR = $candidate }
    }
  }
  $chineseCatalog = Join-Path $Root 'crates\ui-egui\src\i18n\bundled\zh-hans\photocraft.tsv'
  if (-not (Test-Path -LiteralPath $chineseCatalog -PathType Leaf)) {
    throw 'The bundled Simplified Chinese catalog is missing.'
  }
  $env:CRAFT_I18N_REQUIRED = '1'
  Write-Output "Simplified Chinese catalog: $chineseCatalog"
}

if (-not $env:PHOTOCRAFT_BUILD_SHA) {
  # Source archives and copied project folders often have no .git directory. Keep packaging
  # self-contained in that case; release builds still use the commit SHA when one is available.
  if (Test-Path (Join-Path $Root '.git')) {
    try {
      $sha = (& git -C $Root rev-parse HEAD 2>$null | Out-String).Trim()
      $env:PHOTOCRAFT_BUILD_SHA = if ($LASTEXITCODE -eq 0 -and $sha) { $sha } else { 'unknown' }
    } catch { $env:PHOTOCRAFT_BUILD_SHA = 'unknown' }
  } else {
    $env:PHOTOCRAFT_BUILD_SHA = 'unknown'
  }
}
if (-not $env:PHOTOCRAFT_BUILD_DATE) { $env:PHOTOCRAFT_BUILD_DATE = (Get-Date).ToUniversalTime().ToString('yyyy-MM-dd') }

Write-Output "PhotoXi $Version for Windows $Arch ($Target)"

if ($SkipBuild) {
  Write-Warning 'Skipping compilation: existing executables keep the language catalogs they were built with. Rebuild without -SkipBuild to embed Chinese catalogs.'
} else {
  Enable-InterfaceCatalogs
  # Static CRT: no VC++ redistributable needed. Scoped to the target so host build scripts and
  # proc-macros are unaffected.
  $flagVar = 'CARGO_TARGET_' + ($Target.ToUpper() -replace '-', '_') + '_RUSTFLAGS'
  [Environment]::SetEnvironmentVariable($flagVar, '-C target-feature=+crt-static')
  # Fail the build (rather than warn) if the icon/VERSIONINFO can't be embedded.
  $env:PHOTOCRAFT_REQUIRE_WINRES = '1'
  Invoke-Native "cargo build ($Target)" { cargo build --release --locked -p photocraft -p photocraft-cli --features heif --target $Target }
}

$Bin = Join-Path $TargetDir "$Target\release"

# Check both binaries' PE headers before packaging. Machine (COFF header) must match -Arch, so an
# x64 build can never ship labelled arm64. Subsystem (optional header): 2 = Windows GUI, 3 = console.
# The app must be GUI (no console window opens with it); the CLI must stay console so its output
# reaches the terminal.
function Get-PeHeader([string] $Path) {
  $bytes = [System.IO.File]::ReadAllBytes($Path)
  $pe = [BitConverter]::ToInt32($bytes, 0x3C)
  return @{ Machine = [BitConverter]::ToUInt16($bytes, $pe + 4); Subsystem = [BitConverter]::ToUInt16($bytes, $pe + 0x5C) }
}
$Machine = switch ($Arch) { 'x64' { 0x8664 } 'x86' { 0x14C } 'arm64' { 0xAA64 } }
foreach ($check in @(@('photoxi.exe', 2), @('photoxi-cli.exe', 3))) {
  $h = Get-PeHeader (Join-Path $Bin $check[0])
  if ($h.Machine -ne $Machine) { throw "$($check[0]) is for machine 0x$('{0:X}' -f $h.Machine), expected 0x$('{0:X}' -f $Machine) ($Arch)" }
  if ($h.Subsystem -ne $check[1]) { throw "$($check[0]) has PE subsystem $($h.Subsystem), expected $($check[1])" }
  Write-Output "ok $($check[0]): $Arch, PE subsystem $($h.Subsystem)"
}
$PackageWork = Join-Path $TargetDir 'windows-package'
$Stage = Join-Path $PackageWork $Arch
Remove-Item -Recurse -Force $Stage -ErrorAction SilentlyContinue
New-Item -ItemType Directory -Force -Path $Stage | Out-Null
Copy-Item (Join-Path $Bin 'photoxi.exe'), (Join-Path $Bin 'photoxi-cli.exe') $Stage

& (Join-Path $PSScriptRoot 'sign.ps1') (Join-Path $Stage 'photoxi.exe') (Join-Path $Stage 'photoxi-cli.exe')

# ---- font notices for the MSI ------------------------------------------------------------------
# Stage the complete notices before MSI creation.
$Docs = Join-Path $Stage 'font-licences'
New-Item -ItemType Directory -Force -Path $Docs | Out-Null
# The existing MSI document group also carries notices for bundled egui font inputs.
Copy-Item -LiteralPath (Join-Path $Root 'NOTICE'), (Join-Path $Root 'ATTRIBUTION.md') -Destination $Docs
$HasCraftFontLicences = 1
if ($env:CRAFT_FONTS_DIR) {
  foreach ($ofl in Get-ChildItem -Path (Join-Path $env:CRAFT_FONTS_DIR 'fonts\*\OFL.txt') -File -ErrorAction SilentlyContinue) {
    Copy-Item -LiteralPath $ofl.FullName -Destination (Join-Path $Docs "OFL-$($ofl.Directory.Name).txt")
    $HasCraftFontLicences = 1
  }
}
# ---- end font notices for the MSI --------------------------------------------------------------

# ---- MSI ---------------------------------------------------------------------------------------
# The 24-bit bitmap provides the white header on each page. The installer draws
# the text and controls beneath it in the active Windows theme.
function New-InstallerBanner([string] $IconPng, [string] $Output) {
  Add-Type -AssemblyName System.Drawing
  $icon = [Drawing.Image]::FromFile($IconPng)
  $font = [Drawing.Font]::new('Segoe UI', 16, [Drawing.FontStyle]::Bold, [Drawing.GraphicsUnit]::Pixel)
  $ink = [Drawing.SolidBrush]::new([Drawing.Color]::FromArgb(26, 29, 38))
  $bitmap = [Drawing.Bitmap]::new(493, 58, [Drawing.Imaging.PixelFormat]::Format24bppRgb)
  try {
    $graphics = [Drawing.Graphics]::FromImage($bitmap)
    try {
      $graphics.Clear([Drawing.Color]::White)
      $graphics.InterpolationMode = [Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
      $graphics.TextRenderingHint = [Drawing.Text.TextRenderingHint]::AntiAliasGridFit
      $graphics.DrawImage($icon, 18, 20, 18, 18)
      $graphics.DrawString('PhotoXi', $font, $ink, 42, 19)
    } finally { $graphics.Dispose() }
    $bitmap.Save($Output, [Drawing.Imaging.ImageFormat]::Bmp)
  } finally {
    $bitmap.Dispose()
    $ink.Dispose()
    $font.Dispose()
    $icon.Dispose()
  }
}
$Banner = Join-Path $Stage 'installer-banner.bmp'
New-InstallerBanner (Join-Path $Root 'assets\app-icon\photocraft-256.png') $Banner

$Msi = Join-Path $Dist "photoxi-$Version-windows-$Arch.msi"
& (Join-Path $PSScriptRoot 'check-icons.ps1')
Invoke-Native 'wix build' {
  wix build (Join-Path $PSScriptRoot 'photocraft.wxs') -arch $Arch `
    -ext WixToolset.UI.wixext -ext WixToolset.Util.wixext `
    -culture zh-CN -loc (Join-Path $PSScriptRoot 'photocraft.zh-cn.wxl') `
    -d "Version=$MsiVersion" -d "DisplayVersion=$Version" -d "BinDir=$Stage" -d "IconPath=$(Join-Path $Root 'assets\app-icon\photocraft.ico')" `
    -d "BannerBmp=$Banner" `
    -d "DocsDir=$Docs" -d "HasCraftFontLicences=$HasCraftFontLicences" `
    -o $Msi
}
Invoke-Native 'MSI shortcut icon validation (ICE50)' {
  wix msi validate $Msi -ice ICE50 -intermediateFolder (Join-Path $Stage 'msi-validation')
}
# Inspect the compiled tables and evaluate the duplicate guards with Windows Installer.
# ICE validation alone cannot catch a well-formed condition with its meaning reversed.
& (Join-Path $PSScriptRoot 'check-install-policy.ps1') -MsiPath $Msi
# wix writes its debug symbols (.wixpdb) next to the MSI; keep them out of the release assets.
Remove-Item -Force -ErrorAction SilentlyContinue ([IO.Path]::ChangeExtension($Msi, '.wixpdb'))
& (Join-Path $PSScriptRoot 'sign.ps1') $Msi

# Smoke-test the CLI when this machine can run it. An ARM64 build made on an x64 runner can't run
# here. Use a matching Windows machine to exercise the installed executable.
$HostArch = [System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture.ToString().ToLowerInvariant()
if ($Arch -ne 'arm64' -or $HostArch -eq 'arm64') {
  Invoke-Native 'photoxi-cli --version' { & (Join-Path $Stage 'photoxi-cli.exe') --version }
} else {
  Write-Output "skipping photoxi-cli --version: an $Arch build doesn't run on this $HostArch machine"
}
Get-Item $Msi | Format-Table Name, Length
