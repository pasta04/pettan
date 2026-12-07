# Verifies that a release tag matches the versions in the repository (spec 07 §6).
# Usage: ./scripts/check-version.ps1 v0.1.0[-rc.1]
param([Parameter(Mandatory = $true)][string]$Tag)
$ErrorActionPreference = "Stop"

if ($Tag -notmatch '^v(\d+\.\d+\.\d+)(-[0-9A-Za-z.-]+)?$') {
    throw "Tag '$Tag' is not of the form vX.Y.Z or vX.Y.Z-suffix"
}
$version = $Matches[1]
$root = Split-Path -Parent $PSScriptRoot

$cargo = Get-Content (Join-Path $root "Cargo.toml") -Raw
if ($cargo -notmatch '(?ms)^\[workspace\.package\].*?^version\s*=\s*"([^"]+)"') {
    throw "workspace.package.version not found in Cargo.toml"
}
if ($Matches[1] -ne $version) {
    throw "Cargo.toml version $($Matches[1]) does not match tag $Tag"
}

$plugin = Join-Path $root "streamdeck"
if (Test-Path $plugin) {
    $manifest = Get-Content (Join-Path $plugin "com.pasta04.pettan.sdPlugin/manifest.json") -Raw | ConvertFrom-Json
    $mv = ($manifest.Version -split '\.')[0..2] -join '.'
    if ($mv -ne $version) { throw "manifest.json Version $($manifest.Version) does not match tag $Tag" }
    $package = Get-Content (Join-Path $plugin "package.json") -Raw | ConvertFrom-Json
    if ($package.version -ne $version) { throw "package.json version $($package.version) does not match tag $Tag" }
}

Write-Output "Version $version OK"
