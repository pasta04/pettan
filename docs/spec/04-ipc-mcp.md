# 04. IPC と MCP

## 1. 名前付きパイプ

### 1.1 名前とアクセス制御

```
\\.\pipe\{name}
{name} = "pettan-" + ユーザー名(GetUserNameW)を小文字にし、[a-z0-9] 以外を '_' に置き換えたもの
```

環境変数 `PETTAN_PIPE` があれば、その値を `{name}` として使う(`[a-z0-9_-]` のみ、64 文字以内。それ以外は無視する)。
テストで複数のインスタンスを分離するためのもの。単一インスタンス用のミューテックス名も同じ `{name}` から作る(`Local\{name}`)。
`pettan.exe`、`pettan-mcp.exe`、Stream Deck プラグインが同じ規則で名前を決める。

- サーバー(`pettan.exe`)は `CreateNamedPipeW` に次を指定する。
  - `PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED`、最初のインスタンスには `FILE_FLAG_FIRST_PIPE_INSTANCE` も付ける。
  - `PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS`
  - インスタンス数 `PIPE_UNLIMITED_INSTANCES`、バッファ 64 KiB。
  - 最初のインスタンスは起動手順 2(05 §2。ミューテックスの直後、ウィンドウより前)で作る。
    その作成が `ERROR_ACCESS_DENIED` で失敗した場合(同じユーザーが別のログオンセッションで起動済み)は、
    二次インスタンスとして振る舞う(05 §2.2)。
  - セキュリティ記述子: **現在のユーザーの SID にのみ** `GENERIC_READ | GENERIC_WRITE` を許す DACL
    (SDDL `D:P(A;;GRGW;;;{SID})` を `ConvertStringSecurityDescriptorToSecurityDescriptorW` で変換する)。
- Rust 製のクライアント(`pettan-mcp.exe`、2 個目の `pettan.exe`)は、接続後に
  `GetNamedPipeServerProcessId` → `OpenProcessToken` → `GetTokenInformation(TokenUser)` で
  **サーバーが自分と同じユーザーのプロセスであること**を確認し、違えば切断してエラーにする
  (他のユーザーが同じ名前のパイプを先に作って待ち受ける攻撃への対策)。
- Stream Deck プラグイン(Node.js)はこの確認を行わない(コマンドを送るだけで、応答を権限のある処理に使わないため)。

### 1.2 同時読み書き

Windows の同期ハンドルは、読み込み待ちの間は同じハンドルへの書き込みもブロックする。
通知を送るために**必ず `FILE_FLAG_OVERLAPPED` で開き**、読み書きとも OVERLAPPED 構造体とイベントを使う
(サーバー側、Rust 製クライアント側とも)。接続ごとに「読むスレッド」と「書くスレッド」を 1 本ずつ持ち、
書き込みはチャネル経由で書くスレッドに集める。

### 1.3 フレーミング

- UTF-8、1 メッセージ 1 行(`\n` 区切り。`\r\n` も受け付ける)。JSON の中に生の改行を含めない。
- 1 行の上限は 64 MiB。超えたら接続を切る。
- 空行は無視する。

### 1.4 ハンドシェイク

接続後、クライアントが最初の 1 行を送る。

```json
{"pettan": 1, "role": "mcp"}
{"pettan": 1, "role": "control", "client": "streamdeck/0.1.0"}
{"pettan": 1, "role": "open", "paths": ["C:\\scan\\a.jpg"], "activate": true}
```

サーバーの応答:

```json
{"pettan": 1, "ok": true, "version": "0.1.0"}
{"pettan": 1, "ok": false, "error": "unsupported protocol version"}
```

- `pettan` はパイプのプロトコル番号。サーバーが知らない番号なら `ok: false` を返して切る。
  番号はほかの検査より先に見る(新しい版のクライアントには、この理由を返す)。
- そのほかの不正な最初の行(JSON でない、`role` が 3 種のどれでもない、知らないフィールド、`role` が `open` 以外なのに
  `paths` / `activate` がある)も、`error` に日本語の理由を入れた `ok: false` を返して切る。
- 最初の行より前の空行は無視する(§1.3)。
- 5 秒以内に最初の行が来なければ切る。
- `role: "open"`: `paths`(絶対パス)をそれぞれ `open_image` として実行する(結果は待たない)。
  `activate: true` ならウィンドウを前面に出す(最小化されていれば元に戻す)。応答を返したらサーバーから切る。
  Windows は他プロセスの要求で前面に出ることを制限するので、クライアントは送信前に
  `AllowSetForegroundWindow(サーバーの PID)` を呼ぶ(PID は `GetNamedPipeServerProcessId`)。
  開けなかったファイルのエラーは、GUI のトーストで見せる。
  `paths` が空なら前面に出すだけ。
- `role: "mcp"`: 以降は MCP の JSON-RPC(§3)。
- `role: "control"`: 以降はコントロール API(§5)。

### 1.5 サーバーのスレッド構成

```
受付スレッド: CreateNamedPipe → ConnectNamedPipe(OVERLAPPED)→ 接続ごとに接続スレッドを起こし、次のインスタンスを作る
接続スレッド(読む側): 行を読む → 解釈 → UI スレッドへ Request を送る → 応答を書くスレッドへ渡す
書くスレッド: チャネルから行を受け取って書く
```

UI スレッドとのやりとりは [05-app-shell.md](05-app-shell.md) §4。**読むスレッドは UI スレッドの応答を待たない**。
要求を送ったらすぐ次の行を読みに戻る(MCP では 1 接続で複数の要求が並行しうる)。
応答は、要求に付けたクロージャ(`Request.reply`)が UI スレッド上で文字列に整形し、書くスレッドのチャネルに入れる。
したがって応答は完了した順に書かれる(JSON-RPC の `id` で対応づける)。
クロージャが必要とする接続の状態(合意したプロトコル版)は、値をコピーして持たせる。

アプリ終了時は、全接続を閉じてから終了する(クライアントは EOF を受け取る)。

## 2. `pettan-mcp.exe`(stdio ブリッジ)

コンソールサブシステムの小さな実行ファイル。依存は `windows` クレートと、MCP の処理のための `pettan-core`(と `serde_json`)。
パイプのハンドシェイクの JSON は固定の文字列で、応答は `"ok":true` を含むかだけを見る。

**最初のツール呼び出しまでは pettan につながない**(#21)。MCP クライアント(Claude Desktop、Claude Code)は、
起動したときに登録されたサーバーをすべて起動し、すぐ `initialize` と `tools/list` を送る。そこで pettan につなぐと、
クライアントを起動するたびに pettan.exe が起動してウィンドウが開いてしまう。そのためブリッジは、
pettan 本体と同じ MCP の処理(`pettan_core::mcp::McpConnection`、§3)を自分で動かし、ドキュメントを使わない要求には自分で答える。

```
1. stdin から 1 行ずつ読み、McpConnection で処理する(crates/pettan-mcp/src/deferred.rs)。
   - 応答があればそのまま stdout へ書く(initialize、ping、tools/list、未知のメソッド、
     initialize 前の要求、知らないツールや引数の誤りの tools/call)。通知は何もしない。
   - 受け付けた initialize の行は覚えておく(手順 5 で使う)。
   - 実行が必要な tools/call(McpAction::Call)が来たら、手順 2 へ。
   - pettan につながる前に stdin が EOF になったら、終了コード 0(pettan は起動しない)。
2. パイプに接続を試みる(CreateFileW、FILE_FLAG_OVERLAPPED)。
   ERROR_FILE_NOT_FOUND なら、自分と同じフォルダの pettan.exe を引数なしで起動し(下記)、
   100 ms 間隔で最大 10 秒、接続を再試行する。ERROR_PIPE_BUSY なら WaitNamedPipeW で待って再試行。
3. サーバーの所有者を確認する(§1.1)。
4. ハンドシェイク {"pettan":1,"role":"mcp"} を送り、応答の ok を確認する。
5. 覚えておいた initialize の行をそのまま送り、応答を 1 行読んで捨てる(クライアントは手順 1 で応答を受け取っている。
   result が無ければ失敗)。続けて {"jsonrpc":"2.0","method":"notifications/initialized"} を送る。
   本体の McpConnection はこれで、クライアントと同じプロトコルの版で初期化される。
6. 手順 1 で受け取った tools/call の行をパイプへ書き、以降は中継する。
   スレッド A: stdin から 1 行読む → パイプへ書く。stdin が EOF になったらパイプを閉じて終了コード 0。
   スレッド B: パイプから 1 行読む → stdout へ書いてフラッシュ。パイプが切れたら終了コード 0。
```

- 手順 2〜5 に失敗したときは、その tools/call に、エラーコード `io`・メッセージ「pettan に接続できませんでした: (理由)」の
  ツールの結果(`isError: true`、§3.3)を返し、手順 1 に戻る(次の tools/call でまた試す)。理由は stderr にも書く。
  起動に失敗したことを、モデルが読んで利用者に伝えられるようにするため(以前はブリッジが終了コード 1 で終わり、
  クライアントにはサーバーの起動失敗としか見えなかった)。
- pettan がすでに起動していても、つなぐのは最初の tools/call のとき(手順を 1 つにするため。答えは同じ)。
- ツールの一覧と `instructions` は本体と同じコードから作るので、ブリッジと本体で食い違わない。
- 比べた案:
  - pettan.exe をウィンドウを出さずに起動し、最初の要求でウィンドウを出す案。プロセスは常駐したままで、
    利用者が使わないときに誰が終了させるか、二次インスタンスやコントロール接続(Stream Deck)から見えるのに画面が無い状態をどう扱うかが増える。
  - ツールの一覧を生成したファイルとしてブリッジに埋め込み、JSON の解釈だけを自前で書く案。本体との一致を別に確かめる必要がある。
  - `pettan-core` を使う案は、ブリッジの実行ファイルが大きくなる(Linux での試算で約 300 KB → 約 800 KB。MCP とコマンドの型の処理だけで、
    画像処理はリンクされない)。ブリッジは MCP クライアントが 1 回起動するだけなので、起動時間への影響は無視できる。`pettan.exe` は変わらない。

- `pettan.exe` の起動: `CreateProcessW` に **`bInheritHandles = FALSE`** を指定する(stdio のハンドルを引き継がせると、
  ブリッジが終了しても MCP クライアントが EOF を受け取れない)。フラグは `DETACHED_PROCESS | CREATE_BREAKAWAY_FROM_JOB`
  (MCP クライアントがブリッジをジョブオブジェクトに入れていても、アプリが巻き添えで終了しないように)。
  `ERROR_ACCESS_DENIED` で失敗したら `CREATE_BREAKAWAY_FROM_JOB` を外してやり直す。
- stdout には MCP のメッセージ以外を書かない。診断は stderr に書く。
- `pettan.exe` の場所は環境変数 `PETTAN_EXE` で上書きできる(開発・テスト用)。
- パイプ名は環境変数 `PETTAN_PIPE` で変えられる(§1.1)。起動する `pettan.exe` にも同じ環境変数が引き継がれる。

## 3. MCP サーバー

プロトコル処理は `pettan-core::mcp` に置き、入出力(パイプ)と実行(UI スレッド)は呼び出し側が与える。

```rust
pub struct McpConnection { /* 初期化済みか、合意したプロトコル版 */ }

pub enum McpAction {
    Reply(String),                              // そのまま 1 行で返す
    Call { id: serde_json::Value, command: Command },   // 実行して format_call_result に結果を渡す
    None,                                       // 通知など、応答不要
}

impl McpConnection {
    pub fn new() -> Self;
    pub fn handle_line(&mut self, line: &str) -> McpAction;
    pub fn protocol_version(&self) -> ProtocolVersion;      // Copy。応答の整形に使う
}

/// 接続の状態に依存しない(別スレッドから呼べる)。
pub fn format_call_result(version: ProtocolVersion, id: serde_json::Value, result: Result<CommandOutput, Error>) -> String;
```

### 3.1 対応するメソッド

| メソッド | 動作 |
|----------|------|
| `initialize` | 下の応答を返す |
| `notifications/initialized` | 何もしない |
| `ping` | `{}` を返す |
| `tools/list` | §4 のツール定義を返す(ページ分割なし) |
| `tools/call` | 引数を `Command` に変換して実行する |
| `notifications/cancelled` | 該当する実行中ジョブがあれば取り消す(実装は任意。無視してもよい) |
| その他の要求 | エラー `-32601`(Method not found) |
| その他の通知 | 無視する |

- JSON として解釈できない行: `{"jsonrpc":"2.0","id":null,"error":{"code":-32700,"message":"Parse error"}}`。
- `initialize` より前に `tools/*` が来たら `-32002`(Server not initialized)。
- バッチ(配列)には対応しない(`-32600`)。

### 3.2 `initialize`

対応するプロトコル版: `2025-11-25`、`2025-06-18`、`2025-03-26`、`2024-11-05`(要確認: 実装時点の最新版を先頭に足す)。
クライアントが要求した版が対応リストにあればその版を、なければリストの先頭を `protocolVersion` として返す。

```json
{
  "protocolVersion": "<合意した版>",
  "capabilities": { "tools": {} },
  "serverInfo": { "name": "pettan", "version": "<アプリの版>" },
  "instructions": "<下の文章>"
}
```

`instructions`(この文面をそのまま使う):

```
pettan は画像編集ソフトです。ツールで行った編集は GUI に即座に反映され、利用者は元に戻せます。

座標: 単位はドキュメントの現在のキャンバスのピクセル。原点は左上、x は右、y は下。
角度: 度。時計回りが正。回転矩形は {cx, cy, width, height, angle}。
document_id を省略すると、アクティブなタブが対象になります。

スキャン画像から原稿を切り出す手順:
1. open_image で開く
2. detect_regions で原稿を検出する
3. get_preview(overlay: "regions") で検出結果を目で確認する
4. 問題なければ extract_regions。検出が不正確な領域は、get_preview(overlay: "grid") で座標を読み取り、
   regions に回転矩形を指定して extract_regions する
5. 切り出した各ドキュメントを get_preview で確認し、必要なら rotate / crop / set_adjustments で直す
6. export で保存する

検出は、スキャナーの台のような一様な背景を前提にしています。机の上などをカメラで撮った写真(模様のある背景、
遠近のゆがみ)では検出できません。その場合は get_preview(overlay: "grid") で座標を読み取り、regions を指定してください。

get_preview の画像は縮小されています。応答の scale を掛けるとキャンバス座標になります
(キャンバス x = region.x + プレビュー x × scale)。細部は region を指定して拡大して確認してください。
```

### 3.3 `tools/call` の結果

成功時:

```json
{
  "content": [ { "type": "text", "text": "<結果の JSON を文字列化したもの>" } ],
  "structuredContent": { <結果の JSON> },
  "isError": false
}
```

- `structuredContent` は、合意したプロトコル版が `2025-06-18` 以降のときだけ付ける(失敗時も同じ)。
- `get_preview` は `content` の先頭に画像(`CommandOutput.image`)を置く。`text` と `structuredContent` は
  `CommandOutput.json`(画像を含まない)で、他のツールと同じ規則で付ける。

```json
{
  "content": [
    { "type": "image", "data": "<base64>", "mimeType": "image/jpeg" },
    { "type": "text", "text": "{\"document_id\":1,\"width\":1568,\"height\":1109,\"scale\":4.47,...}" }
  ],
  "isError": false
}
```

失敗時(`Error` が返った場合)は JSON-RPC のエラーではなく、ツールの結果として返す。

```json
{
  "content": [ { "type": "text", "text": "<message>" } ],
  "structuredContent": { "error": { "code": "<code>", "message": "<message>" } },
  "isError": true
}
```

- 存在しないツール名: JSON-RPC エラー `-32602`、メッセージ `Unknown tool: <name>`。
- 引数がスキーマに合わない(型違い、必須の欠落、未知のフィールド、`arguments` がオブジェクトでない): ツールの結果として `invalid_argument` を返す
  (モデルがメッセージを読んで直せるように)。メッセージは `"<ツール名> の引数が正しくありません: …"` で始める。
  `arguments` の省略と `null` は `{}` と同じ。`arguments` に `type` があれば、別のコマンドに化けないよう `invalid_argument` にする。
- 公開しないコマンド(§4 の末尾)の名前も「存在しないツール名」として扱う。

## 4. MCP ツール

ツールは 01 §9 のコマンドと 1 対 1 に対応し、**ツール名はコマンドの `type` と同じ**、引数も同じ
(`type` フィールドを除く)。したがって `tools/call` の変換は
`arguments` に `"type": <ツール名>` を足して `Command` として逆シリアライズするだけでよい。

公開するツール(26 個)と、`description` に書く文面:

| ツール | description |
|--------|-------------|
| `list_documents` | 開いているドキュメント(タブ)の一覧を返す。 |
| `open_image` | 画像ファイルを新しいタブで開き、アクティブにする。path は絶対パス。 |
| `get_document_info` | ドキュメントの大きさ、DPI、レイヤー、調整値、検出結果を返す。 |
| `activate_document` | 指定したドキュメントのタブを前面に出す。 |
| `close_document` | ドキュメントを閉じる。未保存の変更がある場合は discard: true が必要。 |
| `export` | 現在の編集結果を画像ファイルに書き出す。形式は拡張子(jpg / png / tif)から決まる。既存ファイルは overwrite: true のときだけ上書きする。書き出し先のフォルダーは作らないので、既にあるフォルダーを指定する。 |
| `get_preview` | 現在の編集結果を縮小した画像で返す。overlay: "grid" で座標の目盛りを、"regions" で直近の検出結果の枠と番号を重ねる。region でキャンバスの一部を拡大できる。応答の scale はプレビュー 1px がキャンバス何 px に当たるか。 |
| `detect_regions` | スキャン画像の中の原稿(写真や書類)を検出し、傾きを含む矩形の一覧を返す。画像は変更しない。結果は get_preview(overlay: "regions") で確認できる。 |
| `extract_regions` | 回転矩形ごとに、傾きを補正して切り抜いた新しいドキュメントを作る。元のドキュメントは変更しない。regions も indices も省略すると、直近の detect_regions の全領域を使う。 |
| `estimate_skew` | 画像の傾きを推定する。correction_angle を rotate に渡すと水平になる。method: "edges" は原稿の縁、"content" は文字列や罫線から求める。 |
| `rotate` | 画像を時計回りに angle 度回す。mode: "expand" は全体が収まるようにキャンバスを広げる、"crop" は余白が出ない最大の範囲に切る、"keep" は大きさを変えない。 |
| `rotate_90` | 90 度単位で回す。 |
| `flip` | 左右または上下に反転する。 |
| `crop` | キャンバスを切り抜く。rect(軸平行)か rotated_rect(傾き付き。切り抜きと同時に傾きを補正する)のどちらかを指定する。 |
| `auto_trim` | 周囲の均一な余白を取り除く。 |
| `reset_frame` | 回転と切り抜きをすべて取り消し、元の画像全体に戻す。 |
| `set_adjustments` | 明るさ、コントラストなどの調整値を設定する。values に指定した項目だけが変わる。 |
| `reset_adjustments` | 調整値を既定値に戻す。params を省略すると全項目。 |
| `auto_adjust` | 調整値を自動で設定する。kind: "levels"(黒点と白点)、"white_balance"(紙の白を基準に色かぶりを取る)、"threshold"(2 値化のしきい値)。 |
| `list_layers` | レイヤーの一覧を返す(上から下の順)。 |
| `add_layer` | レイヤーを追加する。kind: "image" は path の画像を重ねる、"adjustment" は下のレイヤー全体に調整を掛けるレイヤー。 |
| `update_layer` | レイヤーの名前、表示、不透明度、合成モード、位置・回転・拡縮、順序を変える。transform の値は、回転や切り抜きを行う前の元画像の座標系(ベース空間)で表す。現在の値は list_layers で読める。 |
| `delete_layer` | レイヤーを削除する。 |
| `select_layer` | 調整の対象になるレイヤーを選ぶ。 |
| `undo` | 直前の編集を取り消す。 |
| `redo` | 取り消した編集をやり直す。 |

公開しないコマンド: `export_quick`、`nudge_*`、`auto_straighten`、`auto_extract`、`switch_tab`、`move_document`、表示コマンド
(Stream Deck と GUI 用。MCP からは個別のツールの組み合わせで同じことができる)。

### 4.1 `inputSchema`

- 各ツールの `inputSchema` は JSON Schema(`type: "object"`、`additionalProperties: false`)。
  01 §9 の引数表から起こす。`list_documents` と `open_image`(対象のドキュメントを持たないコマンド。01 §9)を除く全ツールに
  `document_id`(`integer`)を含める。`activate_document` では必須、他では省略可。
- 最上位に `oneOf` / `anyOf` / `allOf` を使わない(受け付けない MCP クライアントがある)。
  「どちらか一方」(`crop` の `rect` / `rotated_rect`、`extract_regions` の `regions` / `indices`)は `description` に書き、
  検査は `Command::validate` に任せる。
- 各プロパティに `description` を付ける。既定値、範囲、単位、列挙値の意味を書く。
- スキーマは `pettan-core::mcp::tools` に Rust のコードとして定義する(`serde_json::json!`)。
  スキーマと `Command` の逆シリアライズがずれないよう、**全ツールについて「スキーマに合う最小の引数と全引数指定の例」を
  `Command` に変換できること**を確認するテストを置く。
- `set_adjustments.values` のスキーマには、01 §6 の全パラメータを範囲付きで列挙する。

`outputSchema` は付けない。

### 4.2 画像を返すツールの大きさ

`get_preview` の JPEG は品質 85。`max_size` の既定 1568 は、Claude が画像を縮小せずに受け取れる長辺の目安。
base64 後の大きさは通常 200〜600 KB になる。

## 5. コントロール API(`role: "control"`)

Stream Deck プラグイン用。JSON-RPC 2.0。

### 5.1 メソッド

| メソッド | params | 結果 |
|----------|--------|------|
| `execute` | `{ command: Command }` | `CommandOutput` の JSON |
| `subscribe` | `{}` | 現在の `State`。以降、変化のたびに通知 `state` が届く |
| `unsubscribe` | `{}` | `{}` |

- `execute` は 01 §9 の全コマンドを受け付ける(表示コマンドを含む。§9.6 の内部コマンドは除く)。
- `get_preview` の結果には、画像を base64 にした `image_base64` フィールドを足して返す。
- エラーは JSON-RPC のエラーとして返す: `code = -32000`、`message = Error.message`、`data = { "code": "<ErrorCode>" }`。
- `id` の無い要求(JSON-RPC の通知)は実行するが応答しない。`execute` 以外の解釈エラー(`params` の形が違う、
  未知のメソッド)は JSON-RPC のエラー(`-32602`、`-32601`)、行が JSON でなければ `-32700`。
  `subscribe` / `unsubscribe` の `params` は省略、`null`、`{}` のどれか。
- `export_quick` で `source_path` が無い場合、アプリは保存ダイアログを出し、利用者が選んだパスで書き出す
  (取り消されたら `cancelled`)。

### 5.2 状態通知

```json
{"jsonrpc": "2.0", "method": "state", "params": { <State> }}
```

```
State = {
  document_count: int,
  active: null | {
    document_id, title, dirty,
    width, height,
    angle,                    // fine_angle(01 §5)。-45..45
    zoom,                     // 1.0 = 100%
    can_undo, can_redo,
    selected_layer_id,
    adjustments: Adjustments, // 選択中のレイヤーの値
    compare: bool,
    tool: "hand" | "move" | "crop" | "straighten"
  }
}
```

- 状態が変わったら通知するが、**33 ms に 1 回まで**に間引く(間引き中の変化は最後の状態だけ送る)。
- 前回送った内容と同じなら送らない。
- `subscribe` していない接続には送らない。

## 6. テスト

| 対象 | 方法 |
|------|------|
| `McpConnection` | 行を与えて応答を確認する単体テスト: 初期化の版合意、`tools/list` の件数と名前、未知メソッド、解釈エラー、未初期化での呼び出し |
| ツールの変換 | §4.1 のスキーマ整合テスト。全ツールを `execute_blocking` で 1 回ずつ呼ぶ |
| 一連の流れ | ヘッドレスサーバー([07-build-ci.md](07-build-ci.md) §4)を子プロセスで起動し、stdio で `initialize` → `open_image` → `detect_regions` → `get_preview` → `extract_regions` → `export` を行い、書き出されたファイルを検証する(Linux の CI で動く) |
| パイプ | Windows の CI で `pettan.exe` を起動し、`pettan-mcp.exe` 経由で同じ流れを行う([08-implementation-plan.md](08-implementation-plan.md) §3) |
