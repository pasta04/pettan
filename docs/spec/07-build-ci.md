# 07. ビルドと CI

## 1. ワークスペース

```
pettan/
├─ Cargo.toml                # [workspace]、共通の版・プロファイル・lint
├─ Cargo.lock                # コミットする
├─ rust-toolchain.toml       # channel = "stable"、components = ["rustfmt", "clippy"]
├─ rustfmt.toml              # max_width = 110
├─ .gitignore                # /target、node_modules、streamdeck/**/bin、*.streamDeckPlugin、/dist
├─ .gitattributes            # * text=auto eol=lf、*.png binary
├─ CLAUDE.md
├─ LICENSE                   # MIT
├─ crates/
│  ├─ pettan-core/
│  ├─ pettan-headless/       # 開発・テスト用のヘッドレス MCP サーバー(§4)。リリースに含めない
│  ├─ pettan-app/            # → pettan.exe
│  └─ pettan-mcp/            # → pettan-mcp.exe
├─ tests/e2e/                # Windows 用の結合テスト(crate 名 pettan-e2e)
├─ streamdeck/
├─ scripts/                  # CI から呼ぶ補助スクリプト(PowerShell / bash)
└─ docs/
```

ルートの `Cargo.toml`:

```toml
[workspace]
resolver = "2"
members = ["crates/*", "tests/e2e"]
default-members = ["crates/pettan-core", "crates/pettan-headless"]

[workspace.package]
version = "0.1.0"
edition = "2021"
license = "MIT"
repository = "https://github.com/pasta04/pettan"

[workspace.lints.rust]
unsafe_op_in_unsafe_fn = "deny"

[workspace.lints.clippy]
all = "warn"

[profile.release]
opt-level = 3
lto = "fat"
codegen-units = 1
panic = "abort"
strip = true

[profile.dev.package."*"]
opt-level = 2          # 依存クレートは最適化する(デバッグビルドでも画像処理が遅すぎないように)

[profile.dev.package.pettan-core]
opt-level = 2
```

- `default-members` を OS 非依存のクレートにしておくことで、Linux で素の `cargo test` がそのまま通る。
- `pettan-core` は `#![forbid(unsafe_code)]`。
- `pettan-e2e` は、テスト対象の `pettan.exe` を見つけて止めるため(08 §3.1 の `GetNamedPipeServerProcessId` と `TerminateProcess`)
  に限って `unsafe` を使う(`tests/e2e/src/lib.rs` の 2 関数)。製品のコードではないので、05 §1 の「`unsafe` は `pettan-app` の `win/` と `pettan-mcp` だけ」の例外とする。
- `pettan-app`、`pettan-mcp`、`pettan-e2e` は、中身全体を `#[cfg(windows)]` で囲み、Windows 以外では空の `main`
  (「Windows 専用」と表示して終了)にする。これで Linux でもワークスペース全体のビルドが壊れない。
  ただし OS に依存しない部分(`pettan-app` の配置・状態計算、`pettan-mcp` のパイプ名の規則と行の中継、つなぐ前の応答)は
  `#[cfg(windows)]` の外に置き、Linux でもテストする。
- `windows` クレートは `[target.'cfg(windows)'.dependencies]` に書く。`pettan-app` の `build.rs` は
  Windows 上でビルドし、かつ `CARGO_CFG_WINDOWS` が設定されているときだけ、リソース(マニフェスト、アイコン、
  バージョン情報)を `embed-resource` で埋め込む。`.rc` とマニフェストは `build.rs` が `OUT_DIR` に書き出し、版は
  `CARGO_PKG_VERSION` から取る。`rc.exe` は Windows SDK にしか無いので、Linux からの型チェック(clippy)では埋め込まない。
  アイコン `crates/pettan-app/res/pettan.ico` は Stream Deck プラグインのアイコンと同じ絵で、
  `streamdeck/scripts/icons.mjs`(`npm run icons`)が生成する。
- MSVC の CRT を静的リンクする: `.cargo/config.toml` に

```toml
[target.x86_64-pc-windows-msvc]
rustflags = ["-C", "target-feature=+crt-static"]
```

## 2. 依存クレート

版は導入時点の最新安定版を使い、`Cargo.lock` で固定する。ここに無いクレートを足すときは、PR の説明に理由を書く。

| クレート | 使う場所 | 用途 |
|----------|----------|------|
| `serde`、`serde_json` | core、app、headless、e2e | コマンドと MCP の JSON |
| `rayon` | core | バンドの並列処理 |
| `thiserror` | core | エラー型(任意) |
| `base64` | core | MCP の画像 |
| `image`(`default-features = false`、`jpeg`・`png`・`tiff`) | core(feature `image-codec`) | テストとヘッドレス用のコーデック |
| (依存なし) | core(feature `synth`) | 合成スキャン画像の生成(03 §6)。テスト、ヘッドレス、e2e が使う |
| `windows` | app、mcp、e2e | Win32 / COM。必要な feature だけ有効にする |
| `embed-resource` | app(Windows ホストの build-dependencies) | マニフェスト、アイコン、バージョン情報の埋め込み(`rc.exe` を使う) |
| `criterion` | core(dev) | ベンチ |

使わないもの: 非同期ランタイム(`tokio` など)、HTTP、GUI フレームワーク、ログフレームワーク。

`windows` クレートの feature は、少なくとも次から始めて必要に応じて足す:
`Win32_Foundation`、`Win32_Graphics_Direct2D`、`Win32_Graphics_Direct2D_Common`、`Win32_Graphics_DirectWrite`、
`Win32_Graphics_Dxgi_Common`、`Win32_Graphics_Imaging`、`Win32_Graphics_Gdi`、`Win32_Graphics_Dwm`、
`Win32_UI_WindowsAndMessaging`、`Win32_UI_HiDpi`、`Win32_UI_Input_KeyboardAndMouse`、`Win32_UI_Shell`、
`Win32_UI_Shell_Common`、`Win32_UI_Controls`、`Win32_System_Com`、`Win32_System_Com_StructuredStorage`、
`Win32_System_LibraryLoader`、`Win32_System_Pipes`、`Win32_System_Threading`、`Win32_System_IO`、
`Win32_System_Memory`、`Win32_System_DataExchange`、`Win32_System_Ole`、`Win32_Storage_FileSystem`、`Win32_Security`、
`Win32_Security_Authorization`。
ほかに、Direct2D の座標型(`Vector2`、`Matrix3x2`)に `Foundation_Numerics`、`VARIANT` / `PROPVARIANT` に `Win32_System_Variant`、
`GetUserNameW` に `Win32_System_WindowsProgramming`、`GetSystemTimePreciseAsFileTime` に `Win32_System_SystemInformation`、
ウィンドウの D3D11 デバイスとスワップチェーン(05 §6.2)に `Win32_Graphics_Direct3D`、`Win32_Graphics_Direct3D11`、`Win32_Graphics_Dxgi` が要る。

`pettan-app` の `dev-dependencies` で `pettan-core` の feature `image-codec` を有効にする。`App::dispatch` の Linux での単体テストが、
ジョブを `ImageCrateCodec` で実行するため(`WicCodec` は Windows でしか動かない)。

## 3. Linux での確認(実装者向け)

実装は Linux のコンテナで行うことが多い。Windows のコードは実行できないが、**型チェックと lint は Linux で通せる**
(この仕様を書いた時点で、`windows` クレート 0.101 と Direct2D・WIC・パイプの feature で確認済み)。

```bash
rustup target add x86_64-pc-windows-msvc
cargo check  --target x86_64-pc-windows-msvc --workspace --all-targets
cargo clippy --target x86_64-pc-windows-msvc --workspace --all-targets -- -D warnings
```

リンクはできない(MSVC のリンカーとライブラリが無い)ので、実行ファイルの生成と実行は CI の Windows ランナーで行う。
Linux での確認手順をまとめたスクリプト `scripts/check.sh` を置く。

```bash
#!/usr/bin/env bash
set -euo pipefail
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings                       # Linux(core、headless)
cargo test --workspace                                                       # 全クレート(Windows 専用のものは Linux では空)
cargo clippy --target x86_64-pc-windows-msvc --workspace --all-targets -- -D warnings
cargo run -q -p pettan-core --example dump_params > streamdeck/src/params.generated.json
git diff --exit-code streamdeck/src/params.generated.json
(cd streamdeck && npm ci && npm run lint && npm run typecheck && npm test && npm run build && npm run validate)
./.github/scripts/test-resolve-release.sh
```

(`streamdeck/` が存在しない段階では、その行を条件付きで飛ばす。)

## 4. ヘッドレスサーバー (`pettan-headless`)

`pettan-core` の `Session` と `McpConnection` を stdio につないだだけの MCP サーバー。コーデックは `ImageCrateCodec`。

- 目的: (1) Linux で MCP の一連の流れを結合テストする。(2) 実装者(Claude)が自分でツールを呼んで動作を確かめる。
- stdin から 1 行読む → `handle_line` → `Call` なら `execute_blocking` → 応答を stdout に 1 行書く。単一スレッドでよい。
- 表示コマンドは `unsupported` を返す。
- リリースには含めない。

結合テスト `crates/pettan-headless/tests/mcp_flow.rs` は、合成したスキャン画像を一時フォルダに書き、
サーバーを子プロセスとして起動して 04 §6 の流れを行う。

## 5. CI (`.github/workflows/ci.yml`)

```yaml
name: CI
on:
  push:
    branches: [main]
  pull_request:

concurrency:
  group: ci-${{ github.ref }}
  cancel-in-progress: true

permissions:
  contents: read

env:
  CARGO_TERM_COLOR: always

jobs:
  core:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
        with:
          components: rustfmt, clippy
          targets: x86_64-pc-windows-msvc
      - uses: Swatinem/rust-cache@v2
      - run: cargo fmt --all --check
      - run: cargo clippy --workspace --all-targets -- -D warnings
      - run: cargo test --workspace
      - run: cargo clippy --target x86_64-pc-windows-msvc --workspace --all-targets -- -D warnings
      - name: params.generated.json is up to date
        run: |
          cargo run -q -p pettan-core --example dump_params > streamdeck/src/params.generated.json
          git diff --exit-code streamdeck/src/params.generated.json
      - name: Release script
        run: ./.github/scripts/test-resolve-release.sh   # §6 の判定のテスト

  windows:
    runs-on: windows-latest
    steps:
      - uses: actions/checkout@v4
      - uses: dtolnay/rust-toolchain@stable
      - uses: Swatinem/rust-cache@v2
      - run: cargo build --release -p pettan-app -p pettan-mcp -p pettan-headless
      - name: Generate test assets
        shell: pwsh
        run: ./scripts/make-assets.ps1      # pettan-headless --make-asset で target/assets/ に作る
      - run: cargo test --release -p pettan-app -p pettan-mcp
      - name: End-to-end
        run: cargo test --release -p pettan-e2e -- --test-threads=1
      - name: Startup benchmark
        shell: pwsh
        run: ./scripts/bench-startup.ps1 >> $env:GITHUB_STEP_SUMMARY
      - name: UI snapshots
        shell: pwsh
        run: ./scripts/ui-snapshots.ps1
      - name: Verification kit       # 下記「確認用の成果物」
        shell: pwsh
        run: …                       # dist/verify/ に exe、bench-startup.ps1、README、assets/ を集める
      - uses: actions/upload-artifact@v4
        with:
          name: pettan-windows-x64
          path: dist/verify/
      - uses: actions/upload-artifact@v4
        if: always()
        with:
          name: ui-snapshots
          path: dist/snapshots/

  streamdeck:
    runs-on: ubuntu-latest
    defaults:
      run:
        working-directory: streamdeck
    steps:
      - uses: actions/checkout@v4
      - uses: actions/setup-node@v4
        with:
          node-version: 24
          cache: npm
          cache-dependency-path: streamdeck/package-lock.json
      - run: npm ci
      - run: npm run lint
      - run: npm run typecheck
      - run: npm test
      - run: npm run build
      - run: npm run validate        # streamdeck validate com.pasta04.pettan.sdPlugin --no-update-check
```

- Node.js は 24(プラグインの実行環境と同じ。`vitest` 5 が 22.12 以降を要する。06 §1)。
- `validate` と `pack` には `--no-update-check` を付け、CLI に同梱の検証ルールを使う(ビルドが外部の更新に左右されないように)。

- まだ存在しない部分に対応するジョブ・ステップは、その部分を実装する PR で足す
  (最初から全部を書いて失敗させない)。
- `scripts/bench-startup.ps1`: `pettan.exe --bench-startup=…` を、ファイルなしと `target/assets/photo_24mp.jpg` 指定で各 10 回実行し、
  中央値を Markdown の表で出力する。**合否の判定はしない**(ランナーの性能が一定でないため)。表は 4 つ。
  1. 05 §12 の JSON の主な時刻(`main_ms` から `gpu_frame_ms` まで)。
  2. 所要時間(最初のフレームの内訳、`first_image_ms` のフレームの内訳、GPU のデバイスの作成)。
  3. 最初の画像までの時点(ウィンドウの作成から、ワーカーの縮小デコードの各段階を経て `first_image_ms` まで)。
  4. `show_messages` を「メッセージ(深さ)」ごとに 1 回の合計にし、その中央値(その回に無ければ 0)。列は条件(ファイルなし、画像あり)。
  あわせて、クライアント領域の大きさと exe の大きさを出す。
  `-WindowSize <W>x<H>` を付けると、各回を `--window-size` 付きで起動する(機械の画面の大きさに左右されずに比べるため。
  最初の画像のフレームを描く時間は、クライアント領域の大きさにほぼ比例する)。
  `-OpenAfterShow` を付けると、05 §12 の `PETTAN_BENCH_OPEN_AFTER_SHOW=1` で起動する(画像を `ShowWindow` の後に開く、以前の順序を測る)。
  `photo_24mp.jpg` が無ければ(`make-assets.ps1` ができる前)画像ありの計測は省き、その旨を出力する。
  1 回が 60 秒を超えるか、終了コードが 0 でなければ失敗にする(起動が止まったことに気づくため)。
  CI のステップは、出力に表の区切り行(`|------|---:|…`)がそれぞれ 1 行として 4 つあることを確かめる(表が崩れたら失敗にする)。
- **確認用の成果物**: 人が実機で確かめるとき(08 §4)にビルドしなくて済むよう、CI が次を成果物にする。
  - `pettan-windows-x64`: `pettan.exe`、`pettan-mcp.exe`、`bench-startup.ps1`、`README.md`、`assets/`(`make-assets.ps1` で作ったテスト画像)。
    exe はリリースのプロファイル(最適化あり)でビルドしたもの。起動時間を測るので、デバッグビルドは使わない(数倍遅く、比べられない)。
    `bench-startup.ps1` は、自分と同じフォルダに `pettan.exe` があればそれと `assets/photo_24mp.jpg` を使う。
    `-Exe` で別の `pettan.exe`(Releases の版など)を指定すると、同じ写真で前後を比べられる。
  - `pettan-streamdeck`: その時点のプラグイン(`npm run pack` の `.streamDeckPlugin`)。ダブルクリックで Stream Deck に入れられる。
  - 保存期間は GitHub Actions の既定(90 日)。PR の画面の Checks → 該当の実行 → Artifacts から取得する。
- `scripts/ui-snapshots.ps1`: `tests/snapshots/*.jsonl` の各スクリプトについて
  `pettan.exe --window-size=1400x900 --script=… --ui-snapshot=dist/snapshots/<名前>.png <画像>` を実行する。
  終了コードが 0 でなければ失敗。画像の比較はしない(人や実装者が成果物を見て確認する)。
  各スクリプトに渡す画像(`target/assets/` のファイル名)はスクリプト内の表に書く。表に無いスクリプトがあれば失敗にする。
  スクリプト中の `${ASSETS}` は `target/assets` の絶対パス(区切りは `/`)に置き換えてから渡す(2 枚目以降の画像をスクリプトで開くため。
  コマンドラインの複数の画像は並行してデコードされ、タブの順序が決まらない)。1 回が 120 秒を超えたら失敗にする。
- **テスト用の画像はリポジトリに置かず、生成する**。`pettan-headless --make-asset <種類> <出力パス>` が
  `pettan_core::synth` を使って作る。種類: `photo_24mp`(6000×4000 の JPEG)、`scan_3items`(原稿 3 枚の合成スキャン、PNG)、
  `scan_text`(傾いた文書、PNG)、`gray16`(16 bit グレーの TIFF)。`scripts/make-assets.ps1` が全種類を `target/assets/` に作る。
  出力パスの拡張子は種類の形式に合わせる(違えばエラー)。成功したら、作った画像の説明を JSON 1 行で標準出力に書く
  (`{kind, path, width, height, format, bit_depth, bytes, seed, items?}`。`items` は合成スキャンの各原稿の
  `{index, kind, seed, cx, cy, width, height, angle}` で、テストが正解として使う)。既存のファイルは上書きする(開発用の道具のため)。
- e2e テストは、実行ファイルを環境変数 `PETTAN_BIN_DIR`(既定: ワークスペースの `target/release`。
  `CARGO_MANIFEST_DIR` からの相対で求める)から、画像を `target/assets/` から探す。無ければ分かりやすいメッセージで失敗する。

## 6. リリース (`.github/workflows/release.yml`)

次の 2 つの経路で、ビルドとテストをして GitHub リリースに添付する。

- `v*` 形式のタグを push する。タグがすでにあり、それが指すコミットを出す。
- Actions の画面から手動で起動する(`workflow_dispatch`)。入力は**版**(semver。`v` は付けない。例 `0.1.0`、`0.2.0-rc.1`)と
  **ブランチ**(既定 `main`)。起動した時点のブランチの先頭のコミットを出し、ビルドとテストが通った後に、そのコミットへ
  タグ `v<版>` を作る(`gh release create --target`)。途中でブランチが進んでも、全ジョブが同じコミットをビルドする。

どちらも最初の `prepare` ジョブ(`.github/scripts/resolve-release.sh`)で、タグとコミットを決める。

- 版は Semantic Versioning 2.0.0 に従う(ビルドメタデータ `+…` は使わない)。手動のときは、版に `v` が付いている、
  ブランチが無い、タグ `v<版>` がすでにある、のいずれかなら、理由を書いて失敗する。
- 版とリポジトリの版の一致は、`build-windows` の `check-version.ps1` が確かめる(版を上げる PR を先にマージしておく)。
- 判定のテスト `.github/scripts/test-resolve-release.sh`(`gh` を差し替えて実行)は CI の `core` ジョブと `scripts/check.sh` で動かす。

```yaml
name: Release
# Two ways in (spec 07 §6):
# - push a tag vX.Y.Z[-pre] (the tag already exists and names the commit);
# - run the workflow by hand with a version and a branch: the tag vX.Y.Z[-pre] is created on
#   the branch's commit at the time of the run, once the build and tests pass.
on:
  push:
    tags: ["v*"]
  workflow_dispatch:
    inputs:
      version:
        description: "版(semver、v は付けない。例: 0.1.0、0.2.0-rc.1)"
        required: true
        type: string
      ref:
        description: "リリースするブランチ"
        required: true
        default: main
        type: string

permissions:
  contents: write

concurrency:
  group: release-${{ inputs.version || github.ref_name }}
  cancel-in-progress: false

env:
  CARGO_TERM_COLOR: always

jobs:
  prepare:
    runs-on: ubuntu-latest
    outputs:
      tag: ${{ steps.resolve.outputs.tag }}
      sha: ${{ steps.resolve.outputs.sha }}
    steps:
      - uses: actions/checkout@v4
        with:
          sparse-checkout: .github/scripts
      - name: Resolve version and commit
        id: resolve
        env:
          GH_TOKEN: ${{ github.token }}
          REPO: ${{ github.repository }}
          EVENT: ${{ github.event_name }}
          INPUT_VERSION: ${{ inputs.version }}
          INPUT_REF: ${{ inputs.ref }}
          PUSHED_TAG: ${{ github.ref_name }}
          PUSHED_SHA: ${{ github.sha }}
        run: ./.github/scripts/resolve-release.sh

  build-windows:
    needs: prepare
    runs-on: windows-latest
    steps:
      - uses: actions/checkout@v4
        with:
          ref: ${{ needs.prepare.outputs.sha }}
      - uses: dtolnay/rust-toolchain@stable
      - uses: Swatinem/rust-cache@v2
      - name: Check versions
        shell: pwsh
        run: ./scripts/check-version.ps1 "${{ needs.prepare.outputs.tag }}"
      - run: cargo build --release -p pettan-app -p pettan-mcp -p pettan-headless
      - name: Generate test assets
        shell: pwsh
        run: ./scripts/make-assets.ps1
      - run: cargo test --release -p pettan-e2e -- --test-threads=1
      - name: Package
        shell: pwsh
        run: |
          $v = "${{ needs.prepare.outputs.tag }}".TrimStart("v")
          $dir = "dist/pettan-$v-windows-x64"
          New-Item -ItemType Directory -Force $dir | Out-Null
          Copy-Item target/release/pettan.exe, target/release/pettan-mcp.exe, README.md, LICENSE $dir
          Compress-Archive -Path "$dir/*" -DestinationPath "$dir.zip"
      - uses: actions/upload-artifact@v4
        with:
          name: windows
          path: dist/*.zip

  build-streamdeck:
    needs: prepare
    runs-on: ubuntu-latest
    defaults:
      run:
        working-directory: streamdeck
    steps:
      - uses: actions/checkout@v4
        with:
          ref: ${{ needs.prepare.outputs.sha }}
      - uses: actions/setup-node@v4
        with:
          node-version: 24
      - run: npm ci
      - run: npm run build
      - run: npm run pack            # streamdeck pack com.pasta04.pettan.sdPlugin --output ../dist
      - uses: actions/upload-artifact@v4
        with:
          name: streamdeck
          path: dist/*.streamDeckPlugin

  release:
    needs: [prepare, build-windows, build-streamdeck]
    runs-on: ubuntu-latest
    steps:
      - uses: actions/download-artifact@v4
        with:
          path: dist
          merge-multiple: true
      - name: Checksums
        run: cd dist && sha256sum * > SHA256SUMS.txt
      - name: Create release
        env:
          GH_TOKEN: ${{ github.token }}
          TAG: ${{ needs.prepare.outputs.tag }}
          SHA: ${{ needs.prepare.outputs.sha }}
        # --target creates the tag on SHA when it does not exist yet (manual runs);
        # for a pushed tag it is ignored.
        run: |
          prerelease=()
          if [[ "$TAG" == *-* ]]; then prerelease=(--prerelease); fi
          gh release create "$TAG" dist/* \
            --repo "${{ github.repository }}" \
            --target "$SHA" \
            --title "$TAG" \
            --generate-notes \
            "${prerelease[@]}"
```

- `scripts/check-version.ps1 <タグ>`: タグ(`v` を除く)が、ルート `Cargo.toml` の `workspace.package.version` と一致し、
  `streamdeck/` があれば `manifest.json` の `Version` の先頭 3 桁および `package.json` の `version` とも一致することを確認する。
  ハイフン付きのタグ(`v0.1.0-rc.1`)は、ハイフンより前の部分で比べ、プレリリースとして公開する。
- Stream Deck プラグインが未実装の段階では `build-streamdeck` ジョブを置かず、`release` の `needs` からも外す。
- 添付されるもの: `pettan-<版>-windows-x64.zip`、`com.pasta04.pettan.streamDeckPlugin`、`SHA256SUMS.txt`。
- 外部のシークレットは使わない。コード署名はしない(SmartScreen の警告が出ることを README に書く)。

リリースの手順(README に書く):

```
1. Cargo.toml と streamdeck の版を上げる PR を出してマージする
2. Actions → Release → Run workflow で、版(例 0.1.0)とブランチ(main)を指定して起動する
   (またはタグを push する: git tag v0.1.0 && git push origin v0.1.0)
```
