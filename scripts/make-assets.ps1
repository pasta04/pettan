# Generates the test images into target/assets/ with `pettan-headless --make-asset` (spec 07 §5).
# Usage: ./scripts/make-assets.ps1   (after `cargo build --release -p pettan-headless`)
$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
$exe = Join-Path $root "target/release/pettan-headless.exe"
if (-not (Test-Path $exe)) {
    throw "$exe not found. Run 'cargo build --release -p pettan-headless' first."
}
$dir = Join-Path $root "target/assets"
New-Item -ItemType Directory -Force $dir | Out-Null

$assets = [ordered]@{
    "photo_24mp"  = "photo_24mp.jpg"
    "scan_3items" = "scan_3items.png"
    "scan_text"   = "scan_text.png"
    "gray16"      = "gray16.tif"
}
foreach ($kind in $assets.Keys) {
    $path = Join-Path $dir $assets[$kind]
    & $exe --make-asset $kind $path | Out-Null
    if ($LASTEXITCODE -ne 0) {
        throw "pettan-headless --make-asset $kind failed with exit code $LASTEXITCODE"
    }
    Write-Host "made $path"
}
