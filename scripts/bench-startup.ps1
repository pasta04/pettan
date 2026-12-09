# Startup benchmark (spec 07 §5, 05 §12). Runs `pettan.exe --bench-startup` 10 times without
# a file and, if it exists, 10 times with target/assets/photo_24mp.jpg, then prints the
# medians as a Markdown table (CI appends it to the job summary). No pass/fail: the runner's
# speed varies from run to run.
#
# Usage:
#   ./scripts/bench-startup.ps1                 in the repository, after building (CI)
#   ./bench-startup.ps1                         in the CI artifact pettan-windows-x64, which holds
#                                               pettan.exe and assets/ next to this script
#   ./bench-startup.ps1 -Exe <path>\pettan.exe  another build (e.g. a release) with the same photo
#   ./bench-startup.ps1 -WindowSize 1800x1000   every run with this client area
#   ./bench-startup.ps1 -OpenBeforeShow         open the photo before ShowWindow (a measuring-only
#                                               order, spec 05 §12; ignored by builds before it)
param(
    [string] $Exe,
    [string] $Photo,
    # Client area for every run (--window-size, e.g. 1800x1000): compares machines at the
    # same size. Default: the window's usual size (80% of the work area).
    [string] $WindowSize,
    [switch] $OpenBeforeShow
)
$ErrorActionPreference = "Stop"

# The artifact puts everything next to the script; the repository uses target/.
$kit = Test-Path (Join-Path $PSScriptRoot "pettan.exe")
$root = if ($kit) { $PSScriptRoot } else { Split-Path -Parent $PSScriptRoot }
$exe = if ($Exe) { $Exe } elseif ($kit) { Join-Path $root "pettan.exe" } else { Join-Path $root "target/release/pettan.exe" }
$photo = if ($Photo) { $Photo } elseif ($kit) { Join-Path $root "assets/photo_24mp.jpg" } else { Join-Path $root "target/assets/photo_24mp.jpg" }
$runs = 10
if ($OpenBeforeShow) { $env:PETTAN_BENCH_OPEN_BEFORE_SHOW = "1" } else { Remove-Item Env:PETTAN_BENCH_OPEN_BEFORE_SHOW -ErrorAction SilentlyContinue }
$tmp = Join-Path ([System.IO.Path]::GetTempPath()) "pettan-bench-$PID"
New-Item -ItemType Directory -Force $tmp | Out-Null

if (-not (Test-Path $exe)) { throw "$exe がありません。-Exe で pettan.exe を指定するか、先に cargo build --release -p pettan-app を実行してください" }

function Invoke-Bench([string[]] $files) {
    $results = @()
    for ($i = 0; $i -lt $runs; $i++) {
        $out = Join-Path $tmp "run-$i.json"
        Remove-Item $out -ErrorAction SilentlyContinue
        $argList = @("`"--bench-startup=$out`"")
        if ($WindowSize) { $argList += "--window-size=$WindowSize" }
        $argList += ($files | ForEach-Object { "`"$_`"" })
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

# Points in time since process start, then durations of the parts of the first frame and of
# the GPU device creation (spec 05 §12).
$timeKeys = @("main_ms", "instance_ms", "window_created_ms", "window_shown_ms", "first_frame_ms", "preview_ms", "first_image_ms", "full_image_ms", "gpu_frame_ms")
$partKeys = @("d2d_factory_ms", "dwrite_ms", "device_ms", "target_ms", "first_draw_ms", "image_upload_ms", "image_draw_ms", "image_present_ms", "gpu_device_ms")
# Points from the window to the first image: ShowWindow, the preview decode on a worker and the
# frame that draws it (spec 05 §12).
$pathKeys = @("window_created_ms", "app_ready_ms", "window_shown_ms", "worker_start_ms", "worker_com_ms", "preview_factory_ms", "preview_header_ms", "preview_decoded_ms", "preview_done_ms", "preview_ms", "image_paint_ms", "first_image_ms")

# Each line is parenthesized: the comma operator binds tighter than `+`, so without them the two
# strings become one array that is then joined into a single line (#24).
function Format-Header([string[]] $keys) {
    return @(
        ("| 条件 | " + ($keys -join " | ") + " |"),
        ("|------|" + (($keys | ForEach-Object { "---:" }) -join "|") + "|")
    )
}

function Format-Row([string] $label, $results, [string[]] $keys) {
    $cells = foreach ($k in $keys) { Get-Median ($results | ForEach-Object { $_.$k }) }
    return "| $label | " + ($cells -join " | ") + " |"
}

$sets = @(@{ Label = "ファイルなし"; Results = (Invoke-Bench @()) })
if (Test-Path $photo) {
    $sets += @{ Label = "photo_24mp.jpg"; Results = (Invoke-Bench @($photo)) }
}
$empty = $sets[0].Results

$lines = @("## 起動時間(中央値、各 $runs 回、ミリ秒)", "")
if ($OpenBeforeShow) {
    $lines += "-OpenBeforeShow: 画像を ShowWindow の前に開いた(計測用の順序。spec 05 §12)。"
    $lines += ""
}
$lines += Format-Header $timeKeys
foreach ($s in $sets) { $lines += Format-Row $s.Label $s.Results $timeKeys }
$lines += ""
$lines += "window_created_ms はウィンドウを作り終えた(表示する前の)時点、preview_ms は縮小デコードの仮の画像が UI に届いた時点。"
$lines += "first_image_ms は画像の内容(縮小デコードの仮の画像)を最初に描いた時点、full_image_ms はフル解像度の表示が終わった時点、"
$lines += "gpu_frame_ms は GPU のデバイスで最初に描いた時点(spec 05 §12)。最初のフレームは WARP で描く。"
$lines += ""
$lines += "### 内訳(所要時間の中央値、ミリ秒)"
$lines += ""
$lines += Format-Header $partKeys
foreach ($s in $sets) { $lines += Format-Row $s.Label $s.Results $partKeys }
$lines += ""
$lines += "d2d_factory_ms から first_draw_ms までが最初のフレーム(手順 6)の内訳、image_upload_ms・image_draw_ms・image_present_ms は"
$lines += "first_image_ms のフレームのビットマップの作成・描画・Present、gpu_device_ms は別スレッドでの GPU のデバイスの作成(手順 7)。"
$lines += ""
$lines += "### 最初の画像までの時点(中央値、ミリ秒)"
$lines += ""
$lines += Format-Header $pathKeys
foreach ($s in $sets) { $lines += Format-Row $s.Label $s.Results $pathKeys }
$lines += ""
$lines += "app_ready_ms は ShowWindow の直前。worker_start_ms から preview_done_ms まではワーカーでの縮小デコード"
$lines += "(スレッドの開始、COM の初期化、WIC のファクトリ、ファイルとヘッダー、縮小した画素、変換と向き)。"
$lines += "image_paint_ms は first_image_ms のフレームを描き始めた時点。"
$lines += ""
$lines += "### ShowWindow の中で処理したメッセージ(各回の合計の中央値、ミリ秒)"
$lines += ""
# Per run, the time of each (message, depth); a message missing from a run counts as 0.
$msgKeys = @()
foreach ($s in $sets) {
    foreach ($r in $s.Results) {
        foreach ($m in @($r.show_messages)) {
            if ($null -eq $m) { continue }
            $k = "$($m.msg) ($($m.depth))"
            if ($msgKeys -notcontains $k) { $msgKeys += $k }
        }
    }
}
$lines += ("| メッセージ(深さ) | " + (($sets | ForEach-Object { $_.Label }) -join " | ") + " |")
$lines += ("|------|" + (($sets | ForEach-Object { "---:" }) -join "|") + "|")
foreach ($k in $msgKeys) {
    $cells = foreach ($s in $sets) {
        Get-Median ($s.Results | ForEach-Object {
            $sum = 0.0
            foreach ($m in @($_.show_messages)) { if ($null -ne $m -and "$($m.msg) ($($m.depth))" -eq $k) { $sum += $m.ms } }
            $sum
        })
    }
    $lines += "| $k | " + ($cells -join " | ") + " |"
}
$lines += ""
$lines += "深さ 0 は ShowWindow が直接送ったもの、1 以上はその処理の中で送られたもの(時間は内側を含む)。0.1 ms 未満は記録しない。"
$lines += "window_shown_ms − app_ready_ms と深さ 0 の合計の差は、ウィンドウプロシージャの外(OS の中)で過ごした時間。"
$lines += ""
if (-not (Test-Path $photo)) {
    $lines += "$photo が無いため、画像ありの計測は省略しました。"
    $lines += ""
}
$lines += "クライアント領域: $($empty[0].client_width)×$($empty[0].client_height) px(各フレームで描く大きさ)"
$lines += "exe の大きさ: $($empty[0].exe_bytes) バイト"
$lines += ""
$lines | Write-Output

Remove-Item -Recurse -Force $tmp -ErrorAction SilentlyContinue
Remove-Item Env:PETTAN_BENCH_OPEN_BEFORE_SHOW -ErrorAction SilentlyContinue
