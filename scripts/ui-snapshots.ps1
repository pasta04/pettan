# UI snapshots (spec 07 §5, 08 §3.2). For each tests/snapshots/<name>.jsonl, runs
#   pettan.exe --window-size=<size> --script=<name>.jsonl --ui-snapshot=dist/snapshots/<name>.png <images>
# and fails when an exit code is not 0. The images are not compared: people look at the
# uploaded PNGs. The size is 1400x900 unless $sizes says otherwise. "${ASSETS}" in a script is replaced with the target/assets folder.
# Usage: ./scripts/ui-snapshots.ps1   (after building pettan.exe and running make-assets.ps1)
$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
$exe = Join-Path $root "target/release/pettan.exe"
$assets = Join-Path $root "target/assets"
$scripts = Join-Path $root "tests/snapshots"
$out = Join-Path $root "dist/snapshots"

# Input images of each script (files in target/assets), opened from the command line.
$inputs = @{
    "empty"      = @()
    "open_one"   = @("scan_3items.png")
    "open_two"   = @("scan_3items.png")
    "zoom_400"   = @("scan_text.png")
    "crop_frame" = @("scan_3items.png")
    "crop_outside" = @("scan_3items.png")
    "straighten_extent" = @("scan_3items.png")
    "regions"    = @("scan_3items.png")
    "adjusted"   = @("photo_24mp.jpg")
    "binarized"  = @("scan_text.png")
    "layers"     = @("scan_3items.png")
}

# Window sizes other than 1400x900: the layer section is below the adjustments, so a taller
# window shows it without scrolling.
$sizes = @{
    "layers" = "1400x1500"
}

if (-not (Test-Path $exe)) { throw "$exe がありません。先に cargo build --release -p pettan-app を実行してください" }
New-Item -ItemType Directory -Force $out | Out-Null
$assetsForJson = ($assets -replace '\\', '/')

$failed = @()
foreach ($file in Get-ChildItem -Path $scripts -Filter *.jsonl | Sort-Object Name) {
    $name = $file.BaseName
    if (-not $inputs.ContainsKey($name)) { throw "$name の入力画像が scripts/ui-snapshots.ps1 に書かれていません" }
    $images = @($inputs[$name] | ForEach-Object { Join-Path $assets $_ })
    foreach ($img in $images) {
        if (-not (Test-Path $img)) { throw "$img がありません。先に ./scripts/make-assets.ps1 を実行してください" }
    }

    $script = Join-Path $out "$name.jsonl"
    $png = Join-Path $out "$name.png"
    $text = (Get-Content -Raw $file.FullName).Replace('${ASSETS}', $assetsForJson)
    # Without a BOM: each line must be plain JSON.
    [System.IO.File]::WriteAllText($script, $text)
    Remove-Item $png, "$script.err", "$png.err" -ErrorAction SilentlyContinue

    $size = if ($sizes.ContainsKey($name)) { $sizes[$name] } else { "1400x900" }
    $argList = @("--window-size=$size", "`"--script=$script`"", "`"--ui-snapshot=$png`"") +
        ($images | ForEach-Object { "`"$_`"" })
    $p = Start-Process -FilePath $exe -ArgumentList $argList -PassThru
    $null = $p.Handle # keeps ExitCode readable after exit
    if (-not $p.WaitForExit(120000)) {
        $p.Kill()
        $failed += "${name}: 120 秒で終わりませんでした"
        continue
    }
    if ($p.ExitCode -ne 0) {
        $detail = @("$script.err", "$png.err") | Where-Object { Test-Path $_ } | ForEach-Object { Get-Content -Raw $_ }
        $failed += "${name}: 終了コード $($p.ExitCode) $detail"
        continue
    }
    if (-not (Test-Path $png)) {
        $failed += "${name}: $png が作られませんでした"
        continue
    }
    Write-Host "made $png"
}

if ($failed.Count -gt 0) {
    $failed | ForEach-Object { Write-Host $_ }
    throw "UI スナップショットに失敗しました($($failed.Count) 件)"
}
