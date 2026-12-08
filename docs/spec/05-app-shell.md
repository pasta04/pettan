# 05. アプリ本体 (`pettan-app` → `pettan.exe`)

Win32 のウィンドウ、Direct2D による描画、WIC コーデック、パイプサーバーを担う。
`unsafe` はこのクレートと `pettan-mcp` に限り、`win/` 以下の薄いラッパーに閉じ込める。

## 1. モジュール構成

```
crates/pettan-app/
├─ build.rs                 # マニフェストの埋め込み(embed-manifest)
└─ src/
   ├─ main.rs               # 起動手順(§2)。中身はライブラリ(lib.rs)の関数を呼ぶだけ
   ├─ lib.rs                # 以下のモジュール。win/ 以外は OS 非依存で、Linux で単体テストする
   ├─ args.rs               # コマンドライン
   ├─ instance.rs           # ミューテックス名とパイプ名(04 §1.1、§12 の -test-{pid})
   ├─ app.rs                # App: Session、ビュー状態、コマンドの振り分け(§4、§5)
   ├─ app/render.rs         # 描画要求の送信と結果の受け取り、フレームに描く内容(§6、§7)
   ├─ app/input.rs          # マウスとキーボードの入力への反応(§7.2、§7.5)
   ├─ app/panel.rs          # 右パネルの状態(開閉、スクロール、ドラッグ、数値欄の編集)と操作(§7.4)
   ├─ app/actions.rs        # メニューとショートカットの操作、閉じるときの確認、書き出し、コピーと貼り付け(§7.5、§7.6)
   ├─ app/move_tool.rs      # 移動ツールのドラッグと矢印キー(§8.1)
   ├─ clipboard.rs          # DIB(CF_DIBV5 / CF_DIB)と Image の相互変換(§7.6)
   ├─ view.rs               # ViewState / AppView、ズームの計算、キャンバスと画面の座標変換(§5、§6.2)
   ├─ jobs.rs               # ワーカープールとジョブの完了通知(§4)
   ├─ bench.rs              # --bench-startup の出力(§12)
   ├─ script.rs             # --script の実行(§12)
   ├─ renderer.rs           # レンダースレッド(§6)
   ├─ ipc/                  # パイプサーバー(04)
   ├─ wic.rs                # WicCodec の OS 非依存な部分(変換先の決定、画素の詰め直し、向き、コーデックの案内。§9)
   ├─ win/                  # Win32 / COM の薄いラッパー(ウィンドウ、D2D、DWrite、WicCodec 本体 win/wic.rs、ダイアログ、クリップボード、パイプ)
   └─ ui/
      ├─ mod.rs             # レイアウト、入力の振り分け、描画の入口(§7)
      ├─ theme.rs           # 色と寸法
      ├─ input.rs           # OS 非依存の入力イベントと、ウィンドウに頼む処理(Effect)
      ├─ actions.rs         # 操作(Action)の一覧とショートカットの対応表(§7.5)
      ├─ menu.rs            # メインメニューとコンテキストメニューの中身(§7.6)
      ├─ widgets.rs         # ボタン、スライダー、数値欄、チェック、リスト行
      ├─ panel.rs           # 右パネルの行、配置、当たり判定、描画(§7.4)
      ├─ tabbar.rs, toolbar.rs, canvas.rs, panel_adjust.rs, panel_layers.rs, panel_export.rs, statusbar.rs
      └─ move_tool.rs, ...  # ツールの当たり判定と計算、ハンドルの描画(§8)
```

### 1.1 描画と計算を分ける

将来 macOS 版などを作る場合、このクレートは書き直しになるが、UI の設計と計算は流用したい。そのために次を守る。

- `ui/` のうち、**配置の計算(各部品の矩形)、当たり判定、入力に対する状態の更新、ツールの座標計算**は、
  `windows` クレートの型に依存しない純粋な Rust の関数・型として書く(`pettan_core::geom` の型を使う)。
  これらは Linux でも単体テストできる。
- Direct2D / DirectWrite / Win32 を呼ぶのは、(1) 計算済みの矩形や文字列を受け取って描く関数、
  (2) Win32 のメッセージを OS 非依存の入力イベント型に変換する箇所、(3) `win/` 以下、に限る。
- 描画は、次のような小さなトレイトを通して行う(`ID2D1RenderTarget` に対する実装を `win/` に置く)。
  `ui/` の各部品はこのトレイトだけを使って描く。

```rust
pub trait Painter {
    fn fill_rect(&mut self, r: Rect, color: Color);
    fn stroke_rect(&mut self, r: Rect, color: Color, width: f64);
    fn fill_rounded_rect(&mut self, r: Rect, radius: f64, color: Color);
    fn line(&mut self, a: Point, b: Point, color: Color, width: f64);
    fn polygon(&mut self, points: &[Point], fill: Option<Color>, stroke: Option<(Color, f64)>);
    fn text(&mut self, s: &str, r: Rect, style: TextStyle, color: Color);
    fn measure_text(&mut self, s: &str, style: TextStyle) -> Size;
    fn push_clip(&mut self, r: Rect);
    fn pop_clip(&mut self);
    fn draw_canvas_bitmap(&mut self, dest: Rect, opacity: f64, nearest: bool);   // 最新のレンダリング結果
}
```

  メソッドは必要に応じて足してよいが、Direct2D の型を引数や戻り値に出さない。

## 2. 起動手順

`#![windows_subsystem = "windows"]`。次の順序を守る。**最初のフレームより前に、ここに書いていない処理を入れない。**

```
t0  プロセス開始
 1. コマンドラインを解釈する(§2.1)。
 2. 名前付きミューテックス "Local\pettan-{user}" を作る(CreateMutexW)。
    ERROR_ALREADY_EXISTS なら二次インスタンス → §2.2 を行って終了。
    取れたら、パイプの最初のインスタンスを作る(04 §1.1 の CreateNamedPipeW を 1 回。スレッドは起こさない)。
    ERROR_ACCESS_DENIED なら(同じユーザーが別のログオンセッションで起動済み)二次インスタンス → §2.2。
    それ以外の失敗ではパイプなしで起動を続ける(編集はできるが、MCP とコントロール API は使えない)。
    ウィンドウを出す前に作るのは、二次インスタンスになるべきプロセスがウィンドウを一瞬出してしまわないため。
    受付は手順 7 まで始めないが、クライアントはこの時点から接続でき、ハンドシェイクの応答を待つ。
 3. ウィンドウクラスを登録し、ウィンドウを作って表示する(ShowWindow)。           ← t1 window_shown
    背景ブラシはテーマの背景色(描画前に白く光らないように)。
    DwmSetWindowAttribute(DWMWA_USE_IMMERSIVE_DARK_MODE) でタイトルバーを暗くする。
 4. コマンドラインにファイルがあれば、デコードのジョブをワーカーに投げる(§4。ここで初めてスレッドプールを作る)。
 5. メッセージループに入る。
 6. 最初の WM_PAINT で D2D ファクトリ、レンダーターゲット、DWrite ファクトリ、テキスト形式を作り、UI を描く。  ← t2 first_frame
 7. 最初のフレームの後(WM_APP_AFTER_FIRST_FRAME を自分に PostMessage して処理する):
    - CoInitializeEx(COINIT_APARTMENTTHREADED)(ダイアログ用。WIC はワーカー側で別に初期化する)
    - パイプサーバーの受付スレッドを起こす(手順 2 で作った最初のインスタンスを渡す)
    - DragAcceptFiles
 8. デコード完了 → タブを作り、最初のレンダリング結果を表示する。                    ← t3 first_image
```

- レンダースレッドと `rayon` のプールは、最初に必要になったとき(最初の画像のデコードやレンダリング)に作る。
- ウィンドウの初期位置と大きさ: 主モニターの作業領域の 80%、中央。保存・復元はしない。
- マニフェスト(`build.rs` で埋め込む): DPI 認識 `PerMonitorV2`、Common Controls v6、`longPathAware`、対応 OS に Windows 10/11。

### 2.1 コマンドライン

```
pettan.exe [オプション] [ファイル...]

--bench-startup=<path>   起動の各時点の時刻を JSON で <path> に書いて終了する(§12)
--script=<path>          起動後に JSONL のコマンド列を順に実行する(§12)
--ui-snapshot=<path>     スクリプト実行後、ウィンドウの内容を PNG で <path> に保存して終了する(§12)
--window-size=<W>x<H>    ウィンドウのクライアント領域の大きさ(物理 px)を指定する(テスト用)
```

ファイルは相対パスなら現在のフォルダから絶対パスにする。パイプ名とミューテックス名は 04 §1.1 の `{name}` から作る(`PETTAN_PIPE` で変えられる)。

### 2.2 二次インスタンス

0. (パイプの最初のインスタンスを作れなかった場合もここに来る。04 §1.1)
1. パイプに接続する。`ERROR_FILE_NOT_FOUND` なら 50 ms 間隔で最大 5 秒再試行する(一次インスタンスがまだパイプを作っていない場合)。
2. サーバーの所有者を確認する(04 §1.1)。
3. `AllowSetForegroundWindow(サーバーの PID)` を呼んでから、`{"pettan":1,"role":"open","paths":[...],"activate":true}` を送り、応答を待って終了する(終了コード 0)。
   応答は最大 5 秒待つ。
4. 接続できない、所有者が違う、応答が無い・`ok: false` のときは、メッセージボックスでエラーを出し、終了コード 1。

ウィンドウも D2D も初期化しない。

## 3. スレッド

| スレッド | 役割 |
|----------|------|
| UI | メッセージループ。`App`(`Session` とビュー状態)の唯一の所有者。描画 |
| レンダー | 最新のレンダリング要求を 1 つだけ保持して処理する。内部で `rayon` を使う |
| ワーカープール | ジョブ(デコード、書き出し、検出、プレビュー生成)。2 本の専用スレッド。各スレッドで `CoInitializeEx(MULTITHREADED)` |
| IPC 受付 + 接続ごと 2 本 | 04 §1.5 |

UI スレッド以外から `App` に触らない。UI スレッドへは次のメッセージで知らせる。

| メッセージ | 意味 |
|------------|------|
| `WM_APP + 1` (`WM_APP_REQUEST`) | IPC からの要求がキューにある |
| `WM_APP + 2` (`WM_APP_JOB_DONE`) | ジョブが完了した |
| `WM_APP + 3` (`WM_APP_RENDER_DONE`) | レンダリング結果がある |
| `WM_APP + 4` (`WM_APP_AFTER_FIRST_FRAME`) | §2 の手順 7 |

データは `std::sync::mpsc` のチャネルで渡し、メッセージは「キューを見よ」という合図だけにする。
受け取ったらチャネルが空になるまで取り出す。

## 4. 要求とジョブ

```rust
pub struct Request {
    pub command: Command,
    pub origin: Origin,                                     // Ui | Mcp | Control | Open | Script
    pub reply: Option<Box<dyn FnOnce(Result<CommandOutput, Error>) + Send>>,
}
```

UI 操作も IPC も、すべて `App::dispatch(Request)` を通る。

```
dispatch(req):
    表示コマンド(set_zoom など)→ ビュー状態を変えて即応答
    即時コマンド → session.apply(cmd, req.origin) → 応答 → after_change()
    ジョブコマンド → job = session.start_job(cmd, req.origin)?
                   → ワーカーへ (job, req.reply) を送る
ワーカー: out = job.run(&WicCodec, &cancel) → UI へ (out, reply) を送り WM_APP_JOB_DONE
UI: result = session.finish_job(out) → reply(result) → after_change()

after_change():
    変更のあったドキュメントがアクティブなら再レンダリングを要求する
    UI を再描画する(InvalidateRect)
    購読中のコントロール接続に状態通知を送る(04 §5.2)
```

状態通知は、`after_change` の中ではなく、UI スレッドが各メッセージ(`WM_APP_*`、タイマー、入力、`WM_PAINT` など)を
処理し終えた共通の末尾で、現在の `State` を作って送る(前回と同じなら送らない)。表示状態の変化やジョブの完了を含め、
状態を変えうるすべての経路を 1 か所で拾うため。間引きで待たせた分は、UI スレッドのタイマーで残り時間の後に送る。

- 実行中のジョブの数を数え、1 つ以上あればステータスバーに進行表示を出す(§7.7)。
- タブを閉じるとき、そのドキュメントのジョブの `cancel` を立てる。
- `origin = Ui`・`Open`・`Script` のエラーはトースト(§7.8)で見せる。`Mcp` / `Control` のエラーは応答で返すだけで、画面には出さない。

### 4.1 モーダルダイアログと再入

ファイルダイアログや `TaskDialog` は内部でメッセージループを回すので、開いている間にも
`WM_APP_REQUEST` や `WM_APP_JOB_DONE` が届く。`App` への再入を防ぐため、次を守る。

- ダイアログは `dispatch` の中から開かない。`dispatch` は「ダイアログが必要」という結果(`Deferred`)を返し、
  呼び出し元が `App` の借用を手放してからダイアログを開き、利用者の選択を新しい `Request` として `dispatch` に渡す。
  元の要求の `reply` は、その新しい要求に引き継ぐ(取り消されたら `cancelled` を返す)。
- ダイアログを開いている間(`modal_depth > 0`)は、`WM_APP_*` のハンドラーはキューから取り出さない。
  閉じた直後に、自分宛てに `WM_APP_REQUEST` と `WM_APP_JOB_DONE` を 1 回ずつ投げて、たまった分を処理する。
- `WM_APP_RENDER_DONE` と `WM_PAINT` はダイアログ中も処理してよい(`App` の表示用の部分だけに触る)。
- `open_image` のジョブ中は、タブバーに「読み込み中…」の仮タブを出す(§7.2)。

## 5. ビュー状態

`Session` に入らない、アプリ固有の状態。アンドゥの対象外。

```rust
pub struct ViewState {                 // ドキュメントごと
    pub zoom: f64,                     // 画面の物理 px / キャンバス px。0.01..=32
    pub center: Point,                 // ビューポート中央に来るキャンバス座標
    pub fit: bool,                     // 真の間はウィンドウの大きさに追従して全体表示
}
pub struct AppView {
    pub tool: Tool,                    // Move | Crop | Straighten
    pub compare: bool,                 // 真の間は adjustments = false でレンダリング
    pub show_regions: bool,            // 検出枠を表示する(検出結果があれば自動で真)
    pub views: HashMap<DocId, ViewState>,
}
```

- 新しいタブは `fit = true`。全体表示の倍率は「キャンバスがビューポートに 16 DIP の余白付きで収まる最大の倍率」、ただし 1.0 を超えない。
- 利用者がズームやパンを行ったら `fit = false`。`set_zoom(fit)` で再び真。
- ズームの段階(`in` / `out` / `nudge_zoom`): 現在値を 1.25 倍または 1/1.25 倍し、100% をまたぐときは 100% で止める。
- `set_zoom(value)` は `0.01..=32` に丸める。有限の正の数でなければ `invalid_argument`。
  `set_zoom` と `nudge_zoom` はアクティブなタブの倍率を変えるので、タブが無ければ `not_found`
  (`set_compare`・`set_tool`・`set_show_regions` はタブが無くても成功する)。
- フレームが変わったとき(回転・切り抜き・アンドゥ)は、`fit` が真ならそのまま追従、偽なら `center` をキャンバス中央に置き直す。

## 6. レンダリングと表示

### 6.1 レンダースレッド

UI スレッドは、表示内容が変わるたびに要求を送る。

```rust
pub struct ViewRender {
    pub doc: DocId, pub generation: u64,
    pub state: DocState,          // スナップショット
    pub region: Rect,             // 見えているキャンバス範囲(キャンバスとの共通部分)。整数の画素境界まで外側に広げる
    pub scale: f64,               // min(zoom, 1)
    pub adjustments: bool,
    pub interactive: bool,        // マウスでパン中(粗い段階を scale / 4 にする)
}
```

- 要求は、表示に関わるもの(アクティブなドキュメント、その `revision`、`region`、`scale`、`adjustments`)が変わったときだけ送る。
  キャンバスがビューポートの外に出て `region` が空になったら送らない。
- レンダースレッドは**最新の要求だけ**を処理する。処理中に新しい要求が来たら、`cancel` を立てて中断し、新しい方に移る。
- **2 段階**: まず `scale / 4`(操作中)または `scale / 2` の粗い品質で出し、続けて本来の `scale` で出す。
  粗い方は、出力が 30 万画素未満になる場合は省く。品質はどちらも `Preview`、出力は `Bgra8Premul`。
- 結果 `(doc, generation, region, 実際の scale, 画素)` を UI に送る。`region` は出力の大きさを切り上げた分だけ要求より広い
  (`出力の幅 / scale`)。UI は `generation` が最新と違えば捨てる。描画に失敗した(取り消し以外)ときも、その `generation` の失敗を送る
  (UI はエラーのトーストを出し、§12 の「落ち着く」の判定で待たない)。

### 6.2 表示

UI は「最後に届いたレンダリング結果」を `ID2D1Bitmap` として 1 枚持ち、**その結果が写しているキャンバス範囲**を、
現在のビュー変換で画面に描く。パンやズームの直後は古い結果が引き伸ばされたり一部欠けたりして見えるが、
すぐに新しい結果が届いて置き換わる。この方式により、入力への追従は常に 1 フレームで済む。

- キャンバスの原点(キャンバス座標 (0, 0))の画面位置は整数の画素に丸める。描画、当たり判定、ステータスバーの座標は同じ変換を使う。
- 補間: `zoom >= 4` は最近傍(画素が四角く見える)、それ以外は線形。
- キャンバスの範囲には、ビットマップの下に市松模様(8 DIP 角、`#3a3a3a` と `#444444`)を描く。透明部分がそこに透ける。
- キャンバスの外はテーマの背景色。
- レンダーターゲットは `ID2D1HwndRenderTarget`。`D2DERR_RECREATE_TARGET` を受けたらターゲットとビットマップを作り直す。
- **座標は物理ピクセルで統一する**。レンダーターゲットを作ったら `SetDpi(96.0, 96.0)` を呼び、Direct2D の単位を 1 px にする。
  DIP から px への換算(§7)は自前で行う(Direct2D にも拡大させると二重になる)。
- ブラシやビットマップなどのデバイス依存リソースは、レンダーターゲットごとに作る
  (`--ui-snapshot` の `IWICBitmap` ターゲットには、ウィンドウ用のリソースを使い回せない)。
- `WM_SIZE` で `Resize` し、`fit` なら倍率を計算し直して再レンダリングを要求する。
- 描画はすべて `ID2D1RenderTarget` に対して行う(`--ui-snapshot` で `IWICBitmap` のレンダーターゲットに同じ描画をするため)。

## 7. UI

寸法は DIP(96 DPI での px)。実際の px は `GetDpiForWindow / 96` を掛ける。`WM_DPICHANGED` で作り直す。
文字は「Yu Gothic UI」12 DIP(無ければ「Segoe UI」)。表示言語は日本語のみ。

### 7.1 レイアウト

```
┌────────────────────────────────────────────────────────────┐
│≡│ タブバー                                          高さ 34 │
├──┬───────────────────────────────────────────┬─────────────┤
│  │                                           │ 右パネル     │
│ツ│              キャンバス                     │ 幅 288      │
│ー│                                           │ (縦スクロール)│
│ル│                                           │             │
│44│                                           │             │
├──┴───────────────────────────────────────────┴─────────────┤
│ ステータスバー                                      高さ 24 │
└────────────────────────────────────────────────────────────┘
```

ウィンドウの最小の大きさは 800 × 500 DIP。

色(`theme.rs`):

| 用途 | 色 |
|------|-----|
| 背景(キャンバスの外) | `#1e1e1e` |
| パネル、バー | `#2b2b2b` |
| 境界線 | `#3c3c3c` |
| 文字 | `#e6e6e6` |
| 弱い文字 | `#9a9a9a` |
| アクセント(選択、スライダーの値) | `#4c9aff` |
| ホバー | `#383838` |
| 警告 | `#ff6b6b` |

### 7.2 タブバー

- 左端に「≡」ボタン(幅 34)。押すとメインメニュー(§7.6)。
- タブ: 幅は内容に合わせて 80〜220 DIP。タイトル、未保存なら先頭に「●」、右端に閉じるボタン「×」。
  アクティブなタブは背景 `#1e1e1e` と下線(アクセント色、2 DIP)。
- タブが収まらないときは、アクティブなタブが見えるように横スクロールする(ホイールで移動)。
- 操作: クリックで切り替え、中クリックまたは「×」で閉じる、ドラッグで並べ替え(4 DIP 動かしてから。
  内部コマンド `move_document`、01 §9.1)、右クリックでメニュー(閉じる / 他を閉じる / すべて閉じる / 書き出し…)。
  複数のタブを閉じるときは、未保存のタブごとに §7.6 の確認を出す。
- 右端に「+」ボタン(開くダイアログ)。
- 読み込み中の仮タブ: ファイル名 +「読み込み中…」。閉じるボタンで取り消せる。

### 7.3 ツールバー(左)

上から 3 つのボタン(36 × 36、アイコンは Direct2D のパスで描く)。選択中はアクセント色の背景。

| ツール | キー | アイコン |
|--------|------|----------|
| 移動 | `V` | 十字の矢印 |
| 切り抜き | `C` | 切り抜き枠(L 字 2 つ) |
| 水平化 | `S` | 斜めの線と水平線 |

その下に区切りを置き、ワンクリックの操作ボタン: 左 90 度、右 90 度、左右反転、上下反転、自動切り出し(`auto_extract`)、自動水平化(`auto_straighten`)。
各ボタンにツールチップ(名前とショートカット)を出す。

### 7.4 右パネル

3 つの折りたたみ可能な節。見出しクリックで開閉。初期状態はすべて開。

**調整**(選択中のレイヤーの `Adjustments`)

```
[自動レベル] [自動 WB] [すべてリセット]
光      露出 / 明るさ / コントラスト / ハイライト / シャドウ
レベル   黒点 / 白点 / ガンマ
色      色温度 / 色かぶり補正 / 彩度 / 自然な彩度 / 色相
ディテール シャープ / ノイズ除去
その他   □ グレースケール  □ 階調反転
2 値化   □ 有効  方式 [固定 | 局所]  しきい値 [自動]  (局所のとき: 半径 / オフセット)  なめらかさ
```

スライダー 1 行の構成: ラベル(幅 96)、つまみ付きのバー、数値欄(幅 48)。高さ 26。

- ドラッグ: `begin_gesture` コマンド → 値を変えるたびに `set_adjustments` → 離したら `end_gesture` コマンド(01 §7、§9.5)。
- ダブルクリック: 既定値に戻す。ホイール: 1 段階(下の「刻み」)。`Shift` + ドラッグ: 1/10 の速さ。
- 数値欄: クリックで編集(自前の 1 行入力。数字、`-`、`.`、BackSpace、Enter で確定、Esc で取り消し)。
  編集を始めると全体を選択した状態になり、打った文字で置き換える。編集中にほかの場所を押すと確定する。
  範囲外の値は範囲に丸める。
- 既定値でない項目は、ラベルをアクセント色で描く。

範囲・刻み・表示桁は 01 §6.1 のパラメータ表から取る(下の表はその写し。食い違ったら 01 が正)。

| 項目 | 表示範囲 | 刻み | 表示桁 |
|------|----------|------|--------|
| 露出 | −5〜5 | 0.05 | 2 |
| 黒点・白点 | 0〜255(内部値 × 255) | 1 | 0 |
| ガンマ | 0.1〜10(スライダーは対数) | 0.01 | 2 |
| 色相 | −180〜180 | 1 | 0 |
| しきい値 | 0〜255 | 1 | 0 |
| 半径 | 2〜200 | 1 | 0 |
| オフセット | −64〜64 | 1 | 0 |
| その他 | 01 §6 の範囲 | 1 | 0 |

**レイヤー**

- 一覧(上が前面)。1 行 32 DIP: 表示チェック、種類のアイコン(画像 / 調整)、名前。選択行はアクセント色の背景。
- クリックで選択(`select_layer`)、名前のダブルクリックで改名、ドラッグで順序変更(`update_layer.index`)。
- 一覧の下: 不透明度スライダー(0〜100、表示桁 0)、合成モード(クリックでポップアップメニュー)、
  ボタン [画像を追加…] [調整レイヤーを追加] [削除]。最後の画像レイヤーは削除できない(ボタンを無効にする)。
- 改名は数値欄と同じ 1 行入力(文字の制限なし)。空のまま確定したら元の名前のまま。
- 右クリックメニュー: 改名 / 削除。

**書き出し**

- 形式 [JPEG | PNG | TIFF]、品質スライダー(JPEG のみ。既定 92)、[書き出し…] ボタン、[クイック書き出し] ボタン。
- ここで選んだ形式と品質は、アプリが終了するまで保持する(保存はしない)。

### 7.5 キーボードとマウス

| 操作 | キー |
|------|------|
| 開く | `Ctrl+O` |
| 書き出し…(保存ダイアログ) | `Ctrl+S`、`Ctrl+Shift+S` |
| クイック書き出し | `Ctrl+E` |
| タブを閉じる | `Ctrl+W` |
| 次 / 前のタブ | `Ctrl+Tab` / `Ctrl+Shift+Tab` |
| n 番目のタブ | `Ctrl+1`〜`Ctrl+9` |
| 元に戻す / やり直す | `Ctrl+Z` / `Ctrl+Y`、`Ctrl+Shift+Z` |
| コピー(編集結果を画像として) | `Ctrl+C` |
| 貼り付け(新規タブ) | `Ctrl+V` |
| 貼り付け(新規レイヤー) | `Ctrl+Shift+V` |
| 全体表示 / 100% | `0` / `1` |
| 拡大 / 縮小 | `+` / `-`、ホイール |
| パン | `Space` + ドラッグ、中ボタンドラッグ、`Shift+ホイール`(横)、`Alt+ホイール`(縦) |
| 右 / 左に 90 度 | `R` / `Shift+R` |
| 左右 / 上下反転 | `H` / `Shift+H` |
| 補正前を表示 | `\` を押している間 |
| 検出枠の表示切り替え(`set_show_regions`) | `D` |
| 自動切り出し / 自動水平化 | `Ctrl+D` / `Ctrl+L` |
| ツール | `V` / `C` / `S` |
| 確定 / 取り消し(ツール内) | `Enter` / `Esc` |

- ホイールは**カーソル位置を中心にズーム**する(カーソル下のキャンバス座標が動かないように `center` を調整する)。
- 数値欄の編集中は、文字キーのショートカットを無効にする。
- ファイルのドラッグ&ドロップ(`WM_DROPFILES`): それぞれ新規タブで開く。`Shift` を押しながら落とすと、アクティブなタブにレイヤーとして追加する。

### 7.6 メニューとダイアログ

- メインメニューとコンテキストメニューは `TrackPopupMenu`(OS 標準のポップアップ)。§7.5 の全操作を、ショートカット表記付きで並べる。
  節: ファイル / 編集 / 画像 / 表示。末尾に「バージョン情報」。
- 開く: `IFileOpenDialog`、複数選択可。フィルタは「画像ファイル」(WIC のデコーダーを列挙して拡張子を集める。初回に列挙)と「すべてのファイル」。
- 書き出し: `IFileSaveDialog`。ファイルの種類は JPEG / PNG / TIFF、初期値は右パネルの形式。
  初期ファイル名は、`derived` なドキュメントはタイトル、そうでなければ元のファイル名に `_edit` を付けたもの。
  既存ファイルの上書き確認はダイアログが行うので、`overwrite = true` で `export` を呼ぶ。
- ダイアログの開き方は §4.1 に従う。
- 未保存のタブを閉じるとき: `TaskDialog` で「"{タイトル}" への変更を書き出しますか?」[書き出す] [破棄] [キャンセル]。
  [書き出す] は保存ダイアログを開き、書き出しが終わってからタブを閉じる(ダイアログを取り消したら閉じない)。
  ウィンドウを閉じるときに未保存のタブが複数あれば、「未保存のタブが n 個あります。破棄して終了しますか?」[終了] [キャンセル] の 1 回だけ。
  1 個だけなら、そのタブについて上の確認を出し、[書き出す] なら書き出しが終わってから終了する。
- クイック書き出しは、元のファイルが無いドキュメント(貼り付けたものなど)では保存ダイアログを開く。
- コピー: 編集結果を `Final` 品質・`Rgba8` でレンダリングし、`CF_DIBV5`(32 bit、BGRA)としてクリップボードに置く。1 億画素を超える場合はエラーのトースト。
- 貼り付け: `CF_DIBV5` → `CF_DIB` → `CF_HDROP`(ファイル)の順に探す。画素データは `Image` に変換し(ミップの作成まで含めてワーカーで行う)、
  内部コマンド `NewDocumentFromImage` / `AddLayerFromImage`(01 §9.6)で渡す。ファイルの場合は `open_image` / `add_layer`。
  レイヤーとして貼り付けたときの名前は「貼り付け」。32 bit でアルファがすべて 0 の DIB は不透明として扱う(アルファを使わないアプリが多いため)。

### 7.7 ステータスバー

左から、区切り線で分けて表示する。

```
4960 × 7016 px │ 600 dpi │ 25% │ x: 1234  y: 567 │ 角度 -1.30° │ (右寄せ)検出 3 件 │ 処理中…
```

- 座標はカーソル下のキャンバス座標(整数)。キャンバス外なら空欄。
- 切り抜きツールの操作中は、座標の代わりに選択範囲の「幅 × 高さ、角度」を出す。
- 「処理中…」はジョブ実行中のみ。

### 7.8 トースト

キャンバスの下端中央に、角丸の帯でメッセージを 5 秒表示する(クリックで消える)。エラーは左端に警告色の帯。
同時に 1 つだけ(新しいもので置き換える)。

### 7.9 検出枠の表示

`show_regions` が真で有効な検出結果があるとき、キャンバス上に 02 §9.2 と同じ見た目(色、番号)で枠を描く。
枠の中をダブルクリックすると、その領域だけを `extract_regions(indices: [n])` する。

## 8. ツール

### 8.1 移動

- キャンバス上のドラッグ: 選択中の画像レイヤーを平行移動する(`update_layer.transform.tx, ty`。ジェスチャーでまとめる)。
  調整レイヤーが選択されているときは何もしない。最下層のレイヤーも動かせる。
- 選択中の画像レイヤーの外周に枠と 8 個のハンドルを描く。角のハンドルで拡縮(`Shift` で縦横比固定を解除。既定は固定)、
  辺のハンドルでその方向だけ拡縮する。どちらも反対側のハンドルを固定する。
  枠の外側のドラッグで回転(`Shift` で 15 度刻み)。
- 矢印キーで 1 px、`Shift` + 矢印で 10 px 移動。

### 8.2 切り抜き

- ツールを選ぶと、キャンバス全体を初期範囲とする切り抜き枠を表示する。枠の外は 50% の黒で暗くし、枠の中に三分割線を描く。
- 枠は `RotRect`(キャンバス座標)として持つ。
  - 辺・角のハンドルのドラッグ: 大きさを変える(反対側の辺・角は固定。`Shift` で縦横比固定、`Alt` で中心基準)。
  - 枠の中のドラッグ: 移動。
  - 枠の外のドラッグ: 中心まわりに回転(`Shift` で 1 度刻み)。回転中は細かい格子(枠内を 9×9)を描く。
- 枠の外の何もない場所をドラッグし始めた場合(枠が初期状態のとき)は、新しい矩形を引く。
- `Enter` または枠内のダブルクリックで `crop(rotated_rect)` を実行し、移動ツールには戻さず枠を新しいキャンバス全体に戻す。
- `Esc` で枠を初期状態に戻す。ツールを切り替えると枠は捨てる。

### 8.3 水平化

- キャンバス上をドラッグして線を引く(引いている間、線と角度を表示する)。
- 離したら、線の角度 `a`(度、x 軸から時計回り)に対して、最も近い水平・垂直からのずれ `δ` を求める:
  `δ = a − 90 · round(a / 90)`(`−45 <= δ <= 45`)。`rotate(−δ, crop)` を実行する。
- 線の長さが 10 px(画面)未満なら何もしない。

## 9. WIC コーデック (`wic.rs`)

`pettan_core::Codec` の実装。ワーカースレッドで呼ばれる(COM は MTA)。`IWICImagingFactory` はスレッドごとに 1 つ作って使い回す。

### 9.1 デコード

1. `CreateDecoderFromFilename`(`WICDecodeMetadataCacheOnDemand`)→ フレーム 0。
   失敗時: `WINCODEC_ERR_COMPONENTNOTFOUND` などデコーダーが見つからない場合、拡張子が §9.3 の表にあり、かつ
   **その拡張子を扱うデコーダーが 1 つも登録されていない**(`IWICBitmapDecoderInfo::GetFileExtensions` を列挙して調べる)ときだけ
   `codec_missing` を返す。登録されているのに開けない場合は、壊れたファイルとして `unsupported_format`。
   それ以外は `unsupported_format` または `io`。
2. 元の画素形式から変換先を決め、`IWICFormatConverter` で変換する。

| 元の形式 | 変換先 | `PixelFormat` |
|----------|--------|---------------|
| 8 bit 以下のグレー、白黒 2 値 | `GUID_WICPixelFormat8bppGray` | `Gray8` |
| 16 bit グレー | `GUID_WICPixelFormat16bppGray` | `Gray16` |
| 1 チャンネルあたり 8 bit を超えるカラー | `GUID_WICPixelFormat64bppRGBA` | `Rgba16` |
| それ以外(パレットを含む) | `GUID_WICPixelFormat32bppRGBA` | `Rgba8` |

3. 向きを読む。フレームの `IWICMetadataQueryReader` に写真メタデータのポリシー名 `System.Photo.Orientation` で問い合わせる
   (形式ごとのパスを自前で持たない)。取得できなければ 1。1 以外なら `IWICBitmapFlipRotator` で向きを適用する。
   回転と左右反転を両方指定すると WIC は反転を先に行うので、EXIF 5 と 7 では 90 度と 270 度を入れ替えて渡す。
   RAW と HEIC のデコーダーは向きを適用済みの画像を返すことがあるので、二重に回らないか T4-5 で実ファイルを使って確かめる。
4. `CopyPixels` で `Image` のバッファに読む(大きな画像は 1024 行ずつ)。
   ただし向きを適用する場合は 1 回で読む(回転する `IWICBitmapFlipRotator` は呼び出しのたびに元画像全体を読むため)。
5. DPI は `GetResolution`(有限で 1〜100000 の範囲にない値は 96)。向きが 90 度・270 度の回転を含むときは縦横の DPI を入れ替える。
   ICC は `GetColorContexts` で最初のプロファイルのバイト列。
- フォルダを指定されたら `invalid_argument`。存在しないファイルは `not_found`(`std::fs` で先に確かめる)。
- 個数・長さを問い合わせる呼び出し(`GetColorContexts`、`GetProfileBytes`、`GetFileExtensions`)は、
  バッファに NULL を渡す(`windows` クレートのスライス版の関数は空のスライスでも NULL でないポインタを渡すので、vtable を直接呼ぶ)。

### 9.2 エンコード

- `EncodePixel` → WIC の形式: `Bilevel` → `BlackWhite`、`Gray8/16` → `8bppGray/16bppGray`、
  `Rgb8` → `24bppBGR`(JPEG、PNG)または `24bppRGB`(TIFF)、`Rgb16` → `48bppRGB`、`Rgba8` → `32bppBGRA`、`Rgba16` → `64bppRGBA`。
  エンコーダーが `SetPixelFormat` で別の形式を返した場合は `IWICFormatConverter` で合わせる。
- オプション(`IPropertyBag2`): JPEG は `ImageQuality`(0.0〜1.0)、TIFF は `TiffCompressionMethod`
  (1 bit は `WICTiffCompressionCCITT4`、他は `WICTiffCompressionLZW`)。
- `SetResolution` で DPI、`SetColorContexts` で ICC を設定する(失敗しても続行する)。
- **EXIF の引き継ぎ**: `metadata_from` があり、元も出力も JPEG の場合だけ行う。
  元ファイルのフレームの `IWICMetadataBlockReader` を、出力フレームの `IWICMetadataBlockWriter::InitializeFromBlockReader` に渡し、
  そのうえで向きを 1 に書き換える(`System.Photo.Orientation`)。失敗しても書き出しは続行する。
  TIFF は画像の構造を表すタグが同じ場所にあり、丸ごと写すと壊れるので引き継がない。
- `EncodeBuffer` の `Bilevel`(1 画素 1 バイト)は、ここで 1 bit に詰める。
- `encode_memory` は `IStream`(`CreateStreamOnHGlobal`)に書く。

(要確認: GUID 名、プロパティ名、メタデータのパスは WIC のドキュメントで確かめる。)

### 9.3 コーデックが無い場合の案内

| 拡張子 | メッセージに含める名前 | Store の ID |
|--------|------------------------|-------------|
| `.arw .dng .cr2 .cr3 .nef .raf .orf .rw2 .pef` ほか RAW | Raw Image Extension | `9NCTDW2W1BH8` |
| `.heic .heif` | HEIF Image Extensions(および HEVC Video Extensions) | `9PMMSR1CGPWG` |
| `.avif` | AV1 Video Extension | `9MVZQVXJBQ9V` |
| `.webp`(古い Windows 10) | WebP Image Extensions | `9PG2DK419DRG` |

メッセージ例: 「この形式を開くには Microsoft Store の "Raw Image Extension" が必要です。 ms-windows-store://pdp/?ProductId=9NCTDW2W1BH8」
GUI ではトーストではなく `TaskDialog` を出し、[ストアを開く] ボタンで `ShellExecuteW` する。
(要確認: Store の ID は実装時に確かめる。)

### 9.4 段階的な表示

初版では行わない(デコード完了までは「読み込み中…」のタブを出す)。
[08-implementation-plan.md](08-implementation-plan.md) の仕上げの段階で、次を加える: JPEG は `IWICBitmapSourceTransform` による縮小デコード、
RAW は `GetPreview` / `GetThumbnail` で、先に仮の画像を表示する。

## 10. パイプサーバー

04 §1 のとおり。接続スレッドは `Request { origin: Mcp | Control, reply: Some(..) }` を UI スレッドのチャネルに送り、`PostMessageW(WM_APP_REQUEST)` する。

## 11. エラーと異常終了

- パニックは `panic = "abort"`。パニックフックで、メッセージを `%LOCALAPPDATA%\pettan\crash.log` に追記してから終了する
  (このファイルが唯一の永続データ。10 MB を超えたら切り詰める)。
- デバッグビルドでは `OutputDebugStringW` にログを出す。リリースビルドではログを出さない。

## 12. テスト用の入口

GUI を人が見なくても検証できるように、次を用意する。CI で使う([08-implementation-plan.md](08-implementation-plan.md) §3)。

- **`--bench-startup=<path>`**: §2 の `t1`・`t2`・`t3`(ファイル指定があれば)を、プロセス開始からのミリ秒で記録して終了する。
  プロセス開始時刻は `GetProcessTimes` の作成時刻を使う。値は小数第 1 位に丸め、`first_image_ms` はファイル指定が無ければ省く。
  ファイル指定があるときは、起動時の `open_image` がすべて終わった(失敗を含む)後の最初のフレームを `t3` とする。
  JSON を書いたら `WM_CLOSE` で終了する(終了コード 0。書けなければ 1)。

```json
{"window_shown_ms": 21.4, "first_frame_ms": 38.9, "first_image_ms": 131.0, "exe_bytes": 2310144}
```

- **`--script=<path>`**: 1 行 1 コマンドの JSONL(`Command` の JSON)。起動時のファイルを開き終えた後、1 行ずつ `dispatch` し、
  各コマンドの完了を待ってから次へ進む。失敗したら、その行番号とエラーを stderr 相当(`<path>.err`)に書いて終了コード 2。
  `origin` は `Script`。空行は読み飛ばす。`.err` の形式は `{行番号} 行目: {message} ({code})`。
  スクリプトはウィンドウを作る前に全行を解釈し、読めない行があればその時点で `.err` を書いて終了コード 2。
  `--ui-snapshot` が無ければ、スクリプトを終えた後もウィンドウはそのまま動き続ける。
- **`--ui-snapshot=<path>`**: スクリプト完了後、落ち着くのを待ち(最初のフレームを描き終え、実行中のジョブが無く、
  最新のレンダリング要求の最終段階の結果が届くまで)、
  ウィンドウと同じ大きさの `IWICBitmap` に対するレンダーターゲットへ UI 全体を描いて PNG に保存し、終了コード 0 で終わる。
  保存できなければ理由を `<path>.err` に書いて終了コード 1。
- これらのフラグがあるときは、ミューテックスとパイプ名に `-test-{pid}` を付け、既存のインスタンスと干渉しないようにする
  (`PETTAN_PIPE` が指定されていればそちらを優先する)。
