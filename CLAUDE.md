# pettan — 実装者向けの手引き

MCP サーバーを内蔵した Windows 向け画像編集ソフト。全体像は `docs/DESIGN.md`、実装の詳細は `docs/spec/`。

## 最初に読むもの

1. `docs/spec/README.md`(仕様の読み方と共通の約束)
2. `docs/spec/08-implementation-plan.md`(次にやるタスクと受け入れ条件)
3. そのタスクが参照している仕様の節

## 原則

- **仕様が正**。仕様と違う実装が必要になったら、同じ PR で仕様書を直し、PR の説明に書く。推測で穴を埋めない。
- **入口は 1 つ**。GUI、MCP、Stream Deck のどれから来た操作も、同じ `Command` を `App::dispatch` に通す。
  機能を足すときは、まずコマンドを足す。入口ごとに別の実装を書かない。
- **コアは OS 非依存**。画像処理、検出、コマンド、MCP のプロトコル処理は `pettan-core` に置き、Linux でテストする。
  `pettan-core` は `unsafe` 禁止。`unsafe` は `pettan-app/src/win/` と `pettan-mcp` に閉じ込める。
- **描画と計算を分ける**。UI の配置、当たり判定、状態の更新は Win32 / Direct2D の型に依存させない
  (`docs/spec/05-app-shell.md` §1.1)。将来ほかの OS に移すときに流用するため。
- **起動を遅くしない**。`docs/spec/05-app-shell.md` §2 の起動手順にある処理以外を、最初のフレームより前に置かない。
  依存クレートを足す前に、起動時間と exe の大きさへの影響を考える。非同期ランタイム、HTTP、GUI フレームワークは入れない。
- **保存しない**。設定ファイル、履歴、ワークスペースは作らない(例外は異常終了時の `crash.log` だけ)。
- **上書きしない**。利用者のファイルを書き換える経路は `export` だけで、既存ファイルは明示の指定があるときだけ上書きする。

## コマンド

```bash
scripts/check.sh                 # 整形、lint(Linux と Windows ターゲット)、テスト、プラグインのビルド
cargo test -p pettan-core        # コアのテスト
cargo run -p pettan-headless     # ヘッドレス MCP サーバー(stdio)。自分でツールを呼んで確かめるのに使う
cargo clippy --target x86_64-pc-windows-msvc --workspace --all-targets -- -D warnings   # Windows のコードの型チェック
```

Windows の実行ファイルは Linux では作れない。実行時の確認は CI(e2e テストと UI スナップショット)で行う。
方法は `docs/spec/08-implementation-plan.md` §3。

## 書き方

- 識別子とコードのコメントは英語。UI の文言、エラーメッセージ、ドキュメントは日本語。コミットメッセージは英語。
- コメントは「なぜ」を書く。仕様の節を参照するときは `// spec 02 §4 stage 6` のように書く。
- 公開する型名・関数名・JSON のフィールド名は仕様のとおりにする。
- エラーは `pettan_core::Error` で返す。パニックさせない。メッセージは、読んだ人が次に何をすればよいか分かるように書く。
- 数値(既定値、範囲、しきい値)を変えたら、仕様書と `streamdeck/src/params.generated.json` も合わせる。
- テストは決定的にする(乱数の種を固定、時刻は差し替え可能に)。テストを無効化して CI を通さない。

## PR

- 1 タスク 1 PR。題名にタスク番号(`T2-3: …`)。
- 説明に書くこと: やったこと、仕様の変更(あれば)、確認したこと、**確認できなかったこと**、人に頼みたい確認(あれば手順つき)。
- UI を変えた PR では、CI の成果物 `ui-snapshots` の画像を自分で見てから、レビューを依頼する。
