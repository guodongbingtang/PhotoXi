# Build a sandboxed filter plug-in used by the Windows app, not a browser app.
# Requires: rustup target add wasm32-unknown-unknown
$ErrorActionPreference = 'Stop'
Push-Location $PSScriptRoot
try {
    & cargo build --release --target wasm32-unknown-unknown
    if ($LASTEXITCODE -ne 0) { throw 'Invert plug-in build failed.' }
    $output = Join-Path $PSScriptRoot 'target/wasm32-unknown-unknown/release/photocraft_plugin_invert.wasm'
    $fixture = Join-Path $PSScriptRoot '../../../crates/plugins/tests/fixtures/invert.wasm'
    Copy-Item -LiteralPath $output -Destination $fixture
    Write-Host "Built invert.wasm ($((Get-Item -LiteralPath $output).Length) bytes)."
} finally {
    Pop-Location
}
