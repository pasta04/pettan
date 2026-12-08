# pettan

MCP サーバーを内蔵した Windows 向けの画像編集ソフトです。
スキャンした画像から原稿を切り抜き、傾きを直す作業を、Claude に任せられるようにすることを目的にしています。

- 回転、トリミング、レイヤー、明るさ・コントラストなどの写真調整、しきい値による 2 値化
- 複数のファイルをタブで開く
- Stream Deck プラグインでの操作
- すばやい起動
- ペンやブラシはありません。編集内容やワークスペースは保存しません(書き出した画像だけが残ります)。

設計は [docs/DESIGN.md](docs/DESIGN.md)、実装の仕様は [docs/spec/](docs/spec/README.md) にあります。

## 動作環境

- Windows 10(1809 以降)または Windows 11、x64
- Stream Deck プラグインを使う場合は Stream Deck 7.1 以降

## 導入

1. [Releases](https://github.com/pasta04/pettan/releases) から `pettan-<版>-windows-x64.zip` を取り、好きなフォルダに展開します。
   中身は `pettan.exe`(本体)と `pettan-mcp.exe`(MCP クライアントとの橋渡し)です。インストーラーはありません。
2. `pettan.exe` を起動します。画像をウィンドウにドラッグ&ドロップするか、`Ctrl+O` で開きます。

### SmartScreen の警告について

pettan の実行ファイルにはコード署名をしていません。初めて起動するときに
「Windows によって PC が保護されました」と表示されることがあります。
[詳細情報] を押してから [実行] を押すと起動できます。
心配な場合は、Releases にある `SHA256SUMS.txt` とファイルのハッシュ値
(PowerShell で `Get-FileHash pettan.exe`)が一致することを確かめてください。

### RAW、HEIC などを開くには

画像の読み込みには Windows の WIC を使います。次の形式は、Microsoft Store の拡張機能(無料)を入れると開けるようになります。
入っていない形式を開こうとすると、pettan が必要な拡張機能を案内します。

| 形式 | 拡張機能 |
|------|----------|
| RAW(`.arw` `.dng` `.cr2` `.cr3` `.nef` `.raf` `.orf` `.rw2` `.pef` など) | Raw Image Extension |
| HEIC / HEIF | HEIF Image Extensions(および HEVC Video Extensions) |
| AVIF | AV1 Video Extension |
| WebP(古い Windows 10) | WebP Image Extensions |

## Claude から使う(MCP)

MCP クライアントには `pettan-mcp.exe` を登録します。Claude が初めて pettan のツールを使うときに、
pettan が起動していなければ自動で起動し、起動中ならそのウィンドウにつながります
(Claude Desktop や Claude Code を起動しただけでは、pettan は起動しません)。Claude が行った操作は画面に表示され、`Ctrl+Z` で取り消せます。

**Claude Code**

```powershell
claude mcp add pettan -- "C:\Tools\pettan\pettan-mcp.exe"
```

**Claude Desktop**

Claude Desktop の設定画面にある「ローカル MCP サーバーの設定を編集する」ボタンを押すと、
設定ファイル `claude_desktop_config.json` のあるフォルダがエクスプローラーで開きます。
そのフォルダの `claude_desktop_config.json` をメモ帳などで開き、次を書き足します。

- ボタンの場所の例(2026 年 12 月時点の Windows 版): [設定] → [デスクトップアプリ] → [拡張機能] の [管理] →
  [ローカル MCP サーバー] の [設定を編集]。Claude Desktop の画面は変わることがあるので、見つからないときは
  設定画面の中で「MCP」や「設定を編集」を探してください。
- ファイルの場所は配布形態によって違うので(Microsoft Store 版は `%APPDATA%\Claude\` ではありません)、
  パスを探して直接開くのではなく、このボタンから開いてください。

```json
{
  "mcpServers": {
    "pettan": { "command": "C:\\Tools\\pettan\\pettan-mcp.exe" }
  }
}
```

パスは展開したフォルダに合わせてください。
Claude Desktop は、書き換えたあとタスクトレイのアイコンからも終了して、起動し直すと反映されます。

### 頼み方の例

- 「`C:\scan\001.png` を開いて、写っている写真を 1 枚ずつ切り出して、傾きを直して `C:\scan\out` に JPEG で書き出して」
- 「この書類の傾きを直して、余白を切って、白黒にして PNG で書き出して」

原稿の自動検出は、スキャナーで読み取った画像(一様な背景)向けです。机の上などをカメラで撮った写真では、
背景の模様や遠近のゆがみのため検出できません。その場合は、切り出す範囲を Claude に座標で指定させるか、
切り抜きツールで手動で切り出してください。

Claude は `get_preview` で縮小画像を見ながら作業します。主なツール:

| ツール | 内容 |
|--------|------|
| `open_image`、`list_documents`、`close_document` | 開く、一覧、閉じる |
| `detect_regions`、`extract_regions` | 原稿の検出と、傾きを補正した切り出し(切り出した原稿は新しいタブになります) |
| `estimate_skew`、`rotate`、`rotate_90`、`flip`、`crop`、`auto_trim` | 傾きの推定、回転、反転、切り抜き |
| `set_adjustments`、`auto_adjust`、`reset_adjustments` | 写真調整、2 値化 |
| `add_layer`、`update_layer`、`delete_layer` など | レイヤー |
| `get_preview` | 編集結果の縮小画像(検出枠やグリッドを重ねられます) |
| `export` | 画像ファイルへの書き出し(既存のファイルは、明示したときだけ上書きします) |
| `undo`、`redo` | 取り消し、やり直し |

全ツールの説明は [docs/spec/04-ipc-mcp.md](docs/spec/04-ipc-mcp.md) にあります。

## Stream Deck

1. Releases の `com.pasta04.pettan.streamDeckPlugin` をダブルクリックして入れます。
2. Stream Deck のアクション一覧に「pettan」が増えます。調整値の増減、回転、元に戻す、タブの切り替え、
   自動切り出し、書き出しなどをキーに、調整値や角度、ズームを Stream Deck + のダイヤルに割り当てられます。
3. pettan が起動していない間はキーが暗くなります。`launch` アクションに `pettan.exe` の場所を設定すると、キーから起動できます。

## キーボードとマウス

| 操作 | キー |
|------|------|
| 開く | `Ctrl+O` |
| 書き出し…(保存ダイアログ) | `Ctrl+S`、`Ctrl+Shift+S` |
| クイック書き出し(元のファイルの隣に `名前_1.jpg` などで保存) | `Ctrl+E` |
| タブを閉じる | `Ctrl+W` |
| 次 / 前のタブ | `Ctrl+Tab` / `Ctrl+Shift+Tab` |
| n 番目のタブ | `Ctrl+1`〜`Ctrl+9` |
| 元に戻す / やり直す | `Ctrl+Z` / `Ctrl+Y`、`Ctrl+Shift+Z` |
| コピー(編集結果を画像として) | `Ctrl+C` |
| 貼り付け(新しいタブ / 新しいレイヤー) | `Ctrl+V` / `Ctrl+Shift+V` |
| 全体表示 / 100% | `0` / `1` |
| 拡大 / 縮小 | `+` / `-`、ホイール(カーソルの位置を中心に) |
| パン | `Space` + ドラッグ、中ボタンでドラッグ、`Shift+ホイール`(横)、`Alt+ホイール`(縦) |
| 右 / 左に 90 度 | `R` / `Shift+R` |
| 左右 / 上下反転 | `F` / `Shift+F` |
| 補正前を表示 | `\` を押している間 |
| 検出枠の表示の切り替え(まだ検出していなければ検出してから表示) | `D` |
| 自動切り出し / 自動水平化 | `Ctrl+D` / `Ctrl+L` |
| ツール(手のひら / 移動 / 切り抜き / 水平化) | `H` / `V` / `C` / `S` |
| 確定 / 取り消し(ツールの中で) | `Enter` / `Esc` |

ファイルをドラッグ&ドロップすると新しいタブで開きます。`Shift` を押しながら落とすと、今のタブにレイヤーとして足します。

## 開発

```bash
scripts/check.sh               # 整形、lint、テスト、プラグインのビルド
cargo run -p pettan-headless   # ヘッドレス MCP サーバー(stdio、Linux でも動きます)
```

Windows の実行ファイルは Windows(または GitHub Actions)でビルドします。手引きは [CLAUDE.md](CLAUDE.md) にあります。

### リリース

1. `Cargo.toml`(`workspace.package.version`)と `streamdeck/` の版(`package.json`、`manifest.json`)を上げる PR を出してマージします。
2. GitHub の Actions → **Release** → **Run workflow** で、版(semver。`v` は付けない。例: `0.1.0`、`0.2.0-rc.1`)と
   ブランチ(既定は `main`)を指定して起動します。ビルドとテストが通ると、そのブランチの先頭のコミットにタグ `v<版>` を作り、
   リリースに exe の zip、Stream Deck プラグイン、`SHA256SUMS.txt` を添付します。ハイフン付きの版はプレリリースになります。
3. タグを push しても同じようにリリースされます(`git tag v0.1.0 && git push origin v0.1.0`)。

## ライセンス

[LICENSE](LICENSE) を参照してください。
