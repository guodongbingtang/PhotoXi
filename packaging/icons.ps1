# Regenerate Windows icons from the supplied PNG. Requires PowerShell/System.Drawing.
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$repoRoot = Split-Path $PSScriptRoot -Parent
$iconDir = Join-Path $repoRoot 'assets/app-icon'
$source = Join-Path $iconDir 'photoxi-source.png'
$sourceImage = [System.Drawing.Image]::FromFile($source)
if ($sourceImage.Width -ne $sourceImage.Height) {
    $sourceImage.Dispose()
    throw 'The icon source must be square.'
}
$tempDir = Join-Path ([IO.Path]::GetTempPath()) ('photocraft-icons-' + [guid]::NewGuid().ToString('N'))
New-Item -ItemType Directory -Path $tempDir | Out-Null
Push-Location $repoRoot
try {
    foreach ($size in @(128, 256, 1024)) {
        $output = Join-Path $iconDir "photocraft-$size.png"
        $bitmap = New-Object System.Drawing.Bitmap($size, $size, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
        $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
        $graphics.Clear([System.Drawing.Color]::Transparent)
        $graphics.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $graphics.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
        $graphics.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
        $graphics.DrawImage($sourceImage, 0, 0, $size, $size)
        $graphics.Dispose()
        $bitmap.Save($output, [System.Drawing.Imaging.ImageFormat]::Png)
        $bitmap.Dispose()
    }
    $icoSizes = @(16, 20, 24, 32, 40, 48, 64, 128, 256)
    $frames = foreach ($size in $icoSizes) {
        $frame = Join-Path $tempDir "ico-$size.png"
        $bitmap = New-Object System.Drawing.Bitmap($size, $size, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
        $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
        $graphics.Clear([System.Drawing.Color]::Transparent)
        $graphics.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
        $graphics.PixelOffsetMode = [System.Drawing.Drawing2D.PixelOffsetMode]::HighQuality
        $graphics.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
        $graphics.DrawImage($sourceImage, 0, 0, $size, $size)
        $graphics.Dispose()
        $bitmap.Save($frame, [System.Drawing.Imaging.ImageFormat]::Png)
        $bitmap.Dispose()
        $frame
    }
    # Keep icon regeneration independent from Rust/Cargo. PNG-compressed ICO entries are
    # supported by Windows Vista and later and preserve the alpha channel at every shell size.
    $pngs = New-Object 'System.Collections.Generic.List[byte[]]'
    foreach ($frame in $frames) { $pngs.Add([IO.File]::ReadAllBytes($frame)) }
    $stream = New-Object IO.MemoryStream
    $writer = New-Object IO.BinaryWriter($stream)
    try {
        $writer.Write([uint16]0)
        $writer.Write([uint16]1)
        $writer.Write([uint16]$pngs.Count)
        $offset = 6 + 16 * $pngs.Count
        foreach ($sizeIndex in 0..($pngs.Count - 1)) {
            $size = $icoSizes[$sizeIndex]
            $dimension = if ($size -eq 256) { [byte]0 } else { [byte]$size }
            $writer.Write($dimension)
            $writer.Write($dimension)
            $writer.Write([byte]0)
            $writer.Write([byte]0)
            $writer.Write([uint16]1)
            $writer.Write([uint16]32)
            $writer.Write([uint32]$pngs[$sizeIndex].Length)
            $writer.Write([uint32]$offset)
            $offset += $pngs[$sizeIndex].Length
        }
        foreach ($png in $pngs) { $writer.Write($png) }
        [IO.File]::WriteAllBytes((Join-Path $iconDir 'photocraft.ico'), $stream.ToArray())
    } finally {
        $writer.Dispose()
        $stream.Dispose()
    }
    # Embed the largest ICO frame to preserve its exact colour and transparency.
    $svgSize = $icoSizes[-1]
    $svgPng = [Convert]::ToBase64String($pngs[$pngs.Count - 1])
    $svg = @"
<svg xmlns="http://www.w3.org/2000/svg" width="$svgSize" height="$svgSize" viewBox="0 0 $svgSize $svgSize">
  <image width="$svgSize" height="$svgSize" href="data:image/png;base64,$svgPng"/>
</svg>
"@
    [IO.File]::WriteAllText((Join-Path $iconDir 'photocraft.svg'), $svg + [Environment]::NewLine, [Text.UTF8Encoding]::new($false))
    Write-Host "Icons written to $iconDir"
} finally {
    Pop-Location
    $sourceImage.Dispose()
    # Only delete named PNGs created in this unique temporary directory.
    foreach ($size in $icoSizes) {
        $frame = Join-Path $tempDir "ico-$size.png"
        if (Test-Path -LiteralPath $frame) { Remove-Item -LiteralPath $frame }
    }
    Remove-Item -LiteralPath $tempDir
}
