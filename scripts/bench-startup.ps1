# Startup benchmark (spec 07 §5, 05 §12). Runs `pettan.exe --bench-startup` 10 times without
# a file and, if it exists, 10 times with target/assets/photo_24mp.jpg, then prints the
# medians as a Markdown table (CI appends it to the job summary). No pass/fail: the runner's
# speed varies from run to run.
$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
$exe = Join-Path $root "target/release/pettan.exe"
$photo = Join-Path $root "target/assets/photo_24mp.jpg"
$runs = 10
$tmp = Join-Path ([System.IO.Path]::GetTempPath()) "pettan-bench-$PID"
New-Item -ItemType Directory -Force $tmp | Out-Null

if (-not (Test-Path $exe)) { throw "$exe がありません。先に cargo build --release -p pettan-app を実行してください" }

function Invoke-Bench([string[]] $files) {
    $results = @()
    for ($i = 0; $i -lt $runs; $i++) {
        $out = Join-Path $tmp "run-$i.json"
        Remove-Item $out -ErrorAction SilentlyContinue
        $argList = @("`"--bench-startup=$out`"") + ($files | ForEach-Object { "`"$_`"" })
        $p = Start-Process -FilePath $exe -ArgumentList $argList -PassThru
        $null = $p.Handle # keeps ExitCode readable after exit
        if (-not $p.WaitForExit(60000)) {
            $p.Kill()
            throw "pettan.exe --bench-startup が 60 秒で終わりませんでした"
        }
        if ($p.ExitCode -ne 0) { throw "pettan.exe --bench-startup が終了コード $($p.ExitCode) で終わりました" }
        $results += Get-Content $out -Raw | ConvertFrom-Json
    }
    return $results
}

function Get-Median($values) {
    $s = @($values | Where-Object { $null -ne $_ } | Sort-Object)
    if ($s.Count -eq 0) { return "—" }
    $m = [int][math]::Floor($s.Count / 2)
    $v = if ($s.Count % 2) { $s[$m] } else { ($s[$m - 1] + $s[$m]) / 2 }
    return "{0:N1}" -f $v
}

function Format-Row([string] $label, $results) {
    $main = Get-Median ($results | ForEach-Object { $_.main_ms })
    $inst = Get-Median ($results | ForEach-Object { $_.instance_ms })
    $shown = Get-Median ($results | ForEach-Object { $_.window_shown_ms })
    $frame = Get-Median ($results | ForEach-Object { $_.first_frame_ms })
    $image = Get-Median ($results | ForEach-Object { $_.first_image_ms })
    $full = Get-Median ($results | ForEach-Object { $_.full_image_ms })
    return "| $label | $main | $inst | $shown | $frame | $image | $full |"
}

$empty = Invoke-Bench @()
$lines = @(
    "## 起動時間(中央値、各 $runs 回、ミリ秒)",
    "",
    "| 条件 | main_ms | instance_ms | window_shown_ms | first_frame_ms | first_image_ms | full_image_ms |",
    "|------|--------:|------------:|----------------:|---------------:|---------------:|--------------:|",
    (Format-Row "ファイルなし" $empty)
)
if (Test-Path $photo) {
    $withPhoto = Invoke-Bench @($photo)
    $lines += Format-Row "photo_24mp.jpg" $withPhoto
}
$lines += ""
$lines += "first_image_ms は画像の内容(縮小デコードの仮の画像)を最初に描いた時点、full_image_ms はフル解像度の表示が終わった時点(spec 05 §12)。"
$lines += ""
if (-not (Test-Path $photo)) {
    $lines += "target/assets/photo_24mp.jpg が無いため、画像ありの計測は省略しました。"
    $lines += ""
}
$lines += "exe の大きさ: $($empty[0].exe_bytes) バイト"
$lines += ""
$lines | Write-Output

Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
