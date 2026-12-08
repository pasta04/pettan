# 06. Stream Deck プラグイン (`streamdeck/`)

> **確認済み(T6-1)**: SDK に関する記述(マニフェストの項目名、クラス名、CLI のコマンド)は、
> `@elgato/cli` 1.10.6 のひな形(`npx @elgato/cli create` が使うもの)と、`@elgato/streamdeck` 3.0.7 に同梱の
> 公式ドキュメント(`node_modules/@elgato/streamdeck/docs/`)に合わせてある。SDK を上げるときは、同梱の
> `docs/upgrading/` を読んでこの文書を直す。
> アクションの一覧、設定項目、本体との通信(§3)、表示の規則(§5)は pettan 側の仕様であり、変えない。

## 1. 構成

```
streamdeck/
├─ package.json            # scripts: build, watch, lint, typecheck, test, icons, validate, pack
├─ tsconfig.json
├─ rollup.config.mjs       # src/plugin.ts → com.pasta04.pettan.sdPlugin/bin/plugin.js
├─ eslint.config.mjs、vitest.config.mjs
├─ scripts/icons.mjs       # src/icons.ts から imgs/ のファイルを書き出す(§5.3)
├─ src/
│  ├─ plugin.ts            # アクションの登録、接続の開始
│  ├─ pettan-client.ts     # パイプ接続、JSON-RPC、再接続、状態の購読(§3)
│  ├─ protocol.ts          # State、Command などコントロール API の型(04 §5)
│  ├─ params.ts            # params.generated.json の読み込みと表示名(§4.3)
│  ├─ render.ts            # キー画像(SVG)の生成(§5)
│  ├─ icons.ts             # 線画アイコンの定義(§5.3)
│  └─ actions/             # アクションごとに 1 ファイル(共通部分は base.ts、adjust-common.ts)
├─ test/                   # vitest(§7)
└─ com.pasta04.pettan.sdPlugin/
   ├─ manifest.json
   ├─ imgs/                # アイコン(SVG。プラグインのアイコンだけ PNG も)
   └─ ui/                  # プロパティインスペクター(HTML。同梱の sdpi-components v4 を使う)
```

- 言語: TypeScript(strict)。ランタイムは Stream Deck 同梱の Node.js 24(Stream Deck 7.1 以降が同梱する)。
- 依存: `@elgato/streamdeck`(3.x)のみ(実行時)。開発時: `@elgato/cli`、`rollup` とそのプラグイン
  (ひな形のものに加えて JSON を読むための `@rollup/plugin-json`)、`typescript`、`vitest`、`eslint`(`typescript-eslint`)。
  `vitest` 5 が Node.js 22.12 以降を要するので、開発と CI の Node.js も 24 にそろえる。
- プラグイン UUID: `com.pasta04.pettan`。対応 OS: Windows 10 以降のみ。Stream Deck 7.1 以降
  (SDK 3.x の設定イベントの扱いが 7.1 の機能を前提にするため。`docs/upgrading/v3.mdx`)。
- バージョンは `manifest.json` の `Version`(4 桁、`0.1.0.0`)。先頭 3 桁を `Cargo.toml` のワークスペースの版と一致させる。

## 2. マニフェストの要点

```jsonc
{
  "UUID": "com.pasta04.pettan",
  "Name": "pettan",
  "Author": "pasta04",
  "Description": "pettan 画像編集ソフトを操作する",
  "Category": "pettan",
  "Version": "0.1.0.0",
  "SDKVersion": 3,
  "CodePath": "bin/plugin.js",
  "Nodejs": { "Version": "24", "Debug": "enabled" },
  "Software": { "MinimumVersion": "7.1" },
  "OS": [{ "Platform": "windows", "MinimumVersion": "10" }],
  "Icon": "imgs/plugin/icon",              // PNG が必須(256 × 256 と @2x の 512 × 512)
  "CategoryIcon": "imgs/plugin/category",  // SVG 可(単色の白、透明の背景)
  "Actions": [ /* §4 */ ]
}
```

キーのアクションは `"Controllers": ["Keypad"]`、ダイヤルは `["Encoder"]`、両対応は両方を書く。
ダイヤルは `"Encoder": { "layout": "$B1" }`(`tab-dial` は `"$A1"`)と `TriggerDescription` を書く。
キー画像に値を描くアクション(`adjust`、`adjust-set`、`adjust-reset`、`zoom`)は、利用者のタイトルと重ならないよう
`States[0].ShowTitle` を `false` にする。設定項目のないアクション(`close`、`zoom-dial`、`tab-dial`)には
プロパティインスペクターを置かない。

## 3. 本体との通信 (`pettan-client.ts`)

04 §1、§5 のコントロール API を使う。

```ts
export class PettanClient extends EventEmitter {
  state: State | null;          // 未接続なら null
  connected: boolean;
  start(): void;                // 接続を開始し、切れたら再接続し続ける
  execute(command: Command): Promise<unknown>;   // 未接続なら reject
  // イベント: "state"(State | null)、"connected"、"disconnected"
}
```

- パイプ名: 04 §1.1 の規則(`\\\\.\\pipe\\` + `{name}`。ユーザー名は `os.userInfo().username`。`PETTAN_PIPE` があればそれを `{name}` にする)。
- 接続: `net.connect(pipeName)`。接続したらハンドシェイク `{"pettan":1,"role":"control","client":"streamdeck/<版>"}` を送り、
  `ok` を確認してから `subscribe` を呼ぶ。
- 受信: `\n` で行に分け、JSON として解釈する。`id` があれば保留中の要求を解決し、`method == "state"` なら `state` を更新してイベントを出す。
- 再接続: 切断または接続失敗から 2 秒後に再試行する(本体が起動していない間は静かに繰り返す。ログは最初の 1 回だけ)。
  ハンドシェイクの応答が 10 秒来なければ切って再試行する。
- 切断したら、保留中の要求をすべて失敗させ、`state` を `null` にしてイベントを出す。
- **プラグインは本体を起動しない**(キーを押しただけでアプリが立ち上がるのは意図しない動作になりうるため)。
  例外は「pettan を起動」アクション(§4)。
- 要求のタイムアウトは 10 秒(`export_quick` と自動系は 120 秒)。

## 4. アクション

UUID は `com.pasta04.pettan.<下の名前>`。設定はプロパティインスペクターで行い、アクションごとに保存される。

### 4.1 キー

| 名前 | 表示名 | 設定 | 押したときのコマンド |
|------|--------|------|----------------------|
| `adjust` | 調整値の増減 | `param`、`step`(符号付き) | `nudge_adjustment {param, delta: step}` |
| `adjust-set` | 調整値を設定 | `param`、`value` | `set_adjustments {values: {param: value}}` |
| `adjust-reset` | 調整値のリセット | `param`(「すべて」も可) | `reset_adjustments {params: [param]}` または引数なし |
| `toggle` | 切り替え | `param`: `grayscale` / `invert` / `binarize.enabled` / `binarize.method` | `nudge_adjustment {param, delta: 1}` |
| `rotate` | 回転 | `angle`: `-90` / `90` / `180` / 任意の値 | ±90・180 は `rotate_90`、それ以外は `nudge_angle {delta: angle}` |
| `flip` | 反転 | `axis` | `flip {axis}` |
| `auto` | 自動処理 | `kind`: `straighten` / `extract` / `trim` / `levels` / `white_balance` / `threshold` | `auto_straighten` / `auto_extract` / `auto_trim` / `auto_adjust {kind}` |
| `history` | 元に戻す / やり直す | `direction`: `undo` / `redo` | `undo` / `redo` |
| `tab` | タブ切り替え | `direction`: `next` / `prev` | `switch_tab {direction}` |
| `close` | タブを閉じる | — | `close_document {}`(未保存なら本体が失敗を返す → 警告表示) |
| `zoom` | ズーム | `mode`: `fit` / `actual` / `in` / `out` | `set_zoom {mode}` |
| `compare` | 補正前を表示 | `behavior`: `hold`(押している間)/ `toggle` | `set_compare {on}`。`hold` は keyDown で真、keyUp で偽 |
| `tool` | ツール切り替え | `tool`: `hand` / `move` / `crop` / `straighten`(既定 `move`) | `set_tool {tool}` |
| `export` | クイック書き出し | `format`、`quality` | `export_quick {format, quality}` |
| `launch` | pettan を起動 | `path`(pettan.exe の場所) | `child_process.spawn(path, {detached: true})`。起動済みなら何もしない |

- `set_adjustments` と `reset_adjustments` に渡すとき、ドット付きの名前(`binarize.threshold`)は入れ子のオブジェクト
  (`{binarize: {threshold: …}}`)に直す。`nudge_adjustment` と `reset_adjustments.params` はドット付きの文字列のまま渡す。
- `adjust` を**長押し**している間は、400 ms 後から 80 ms ごとに繰り返す。
- 成功時: `auto`、`export` は `showOk()`。失敗時は全アクションで `showAlert()`。未接続時に押されたら `showAlert()`
  (`tab-dial` は目盛りの数にかかわらず 1 回)。`compare(hold)` の keyUp は、未接続なら何もしない。
- `launch` は、接続中なら起動済みとみなして何もしない。`path` が空、または起動に失敗したら `showAlert()`。
- `export` の `quality` は 1〜100 に丸めてから送る(本体は範囲外を丸めずにエラーにするため)。

### 4.2 ダイヤル(Stream Deck +)

| 名前 | 表示名 | 設定 | 回転 | 押し込み | タッチ |
|------|--------|------|------|----------|--------|
| `adjust-dial` | 調整ダイヤル | `param`、`step`(1 目盛りあたり、表示値。既定は §4.3 の刻み。`param` を変えたら既定に置き換える) | `nudge_adjustment {param, delta: ticks × step}` | そのパラメータをリセット | 同じ(リセット) |
| `angle-dial` | 角度ダイヤル | `step`(既定 0.1 度) | `nudge_angle {delta: ticks × step}` | `reset_angle`(微小角を 0 に戻す) | `auto_straighten` |
| `zoom-dial` | ズームダイヤル | — | `nudge_zoom {steps: ticks}` | `set_zoom {mode: "fit"}` | `set_zoom {mode: "actual"}` |
| `tab-dial` | タブダイヤル | — | `switch_tab`(`ticks` の回数だけ) | — | — |

- 回転イベントは 1 回に複数目盛り(`ticks`)を持ちうる。まとめて 1 コマンドにする(`tab-dial` だけは `|ticks|` 回 `switch_tab` を送る)。
- 短時間に多数の回転が来る場合は、前の要求の応答を待たずに送ってよい(本体側で順に処理され、アンドゥは 1 件にまとまる)。

### 4.3 パラメータの表 (`params.ts`)

定義は 01 §6.1 のパラメータ表(Rust 側)が唯一の元で、`cargo run -p pettan-core --example dump_params` が出力する
`streamdeck/src/params.generated.json` をリポジトリに含めて読み込む。CI で再生成して差分がないことを確認する([07-build-ci.md](07-build-ci.md) §3)。
TypeScript 側が持つのは表示名だけ。

| `param` | 表示名 |
|---------|--------|
| `exposure` | 露出 |
| `brightness` | 明るさ |
| `contrast` | コントラスト |
| `highlights` | ハイライト |
| `shadows` | シャドウ |
| `black_point` | 黒点 |
| `white_point` | 白点 |
| `gamma` | ガンマ |
| `temperature` | 色温度 |
| `tint` | 色かぶり補正 |
| `saturation` | 彩度 |
| `vibrance` | 自然な彩度 |
| `hue` | 色相 |
| `sharpen` | シャープ |
| `denoise` | ノイズ除去 |
| `grayscale` | グレースケール |
| `invert` | 階調反転 |
| `binarize.enabled` | 2 値化 |
| `binarize.method` | 2 値化 方式 |
| `binarize.threshold` | しきい値 |
| `binarize.radius` | 2 値化 半径 |
| `binarize.offset` | 2 値化 オフセット |
| `binarize.softness` | 2 値化 なめらかさ |

- **刻み**: ダイヤルの 1 目盛りの既定は表の `step`。`adjust` キーの既定は `step × 5`。
  設定画面とキーの表示は、内部値に `display_scale` を掛けた表示値で行い(黒点・白点は 0〜255)、送るときに内部値へ戻す。
- **書式**: 表示値を `digits` 桁で表示する。GUI のパネル(05 §7.4)と同じ見え方になる。
- 数値でないパラメータ(`kind` が `bool` / `enum`)は `toggle` アクションだけが選べる。

## 5. 表示

`PettanClient` の `state` イベントを受けて、表示中の全アクションを更新する(`onWillAppear` で登録、`onWillDisappear` で解除)。

### 5.1 キー

キー画像は SVG を文字列で組み立て、`setImage("data:image/svg+xml;charset=utf8,…")` で設定する(144 × 144)。

| 状態 | 表示 |
|------|------|
| 未接続、またはタブが無い | アイコンを 35% の不透明度で描く。タイトルなし(`launch` は例外で、常に通常の不透明度) |
| `adjust` / `adjust-set` / `adjust-reset` | アイコン(小)+ パラメータの現在値(大きな数字)。既定値でなければ数字をアクセント色 `#4c9aff` に。`adjust-reset` の「すべて」は値を持たないので固定のアイコン |
| `toggle`、`compare(toggle)`、`tool` | 有効なときアクセント色の背景(`binarize.method` は `adaptive` のとき有効とみなす) |
| `history` | `can_undo` / `can_redo` が偽なら 35% |
| `zoom` | `mode` が `fit`/`actual` のとき、現在の倍率(%)を小さく表示 |
| その他 | 固定のアイコン |

- 値の書式は §4.3 の桁。正の値には `+` を付けない。「既定値でない」は、この書式で表した文字列どうしで比べる。
- 向きを持つアクション(`rotate` の負の角度、`history` の `redo`、`tab` の `prev`、`zoom` の `in` / `out`)は、
  設定に応じたアイコンの変種を使う(§5.3)。
- `tool` は、設定で選んだツールのアイコン(`tool-hand`、`tool-move`、`tool-crop`、`tool-straighten`)を描く。
  何が起きるキーなのか絵で分かるようにするため(#23)。アクション一覧のアイコン(`imgs/actions/tool/`)は固定のまま。
- 同じ内容の `setImage` を繰り返さない(直前に設定した文字列と比べる)。

### 5.2 ダイヤル(タッチ画面)

組み込みのレイアウト `$B1`(タイトル、値、バー)を使い、`setFeedback` で更新する。

| アクション | title | value | indicator(バー、0〜100) |
|------------|-------|-------|--------------------------|
| `adjust-dial` | パラメータの表示名 | 現在値 | `(値 − 最小) / (最大 − 最小) × 100` |
| `angle-dial` | 角度 | `-1.30°`(`state.active.angle`) | `(角度 + 45) / 90 × 100` |
| `zoom-dial` | ズーム | `25%` | `log2(zoom / 0.01) / log2(3200) × 100` |
| `tab-dial` | タブ | タイトル(長ければ省略。全角を 2、半角を 1 と数えて 12 を超えたら `…`) | バーなし(レイアウト `$A1`) |

未接続のとき、またはタブが無いときは、value を `—` にし、アイコン・タイトル・値・バーを不透明度 0.4 で描く(キーの 35% に合わせる。
レイアウトの `opacity` は小数 1 桁しか取れないため)。`setFeedback` は送らなかった項目の不透明度を前の値のまま残すので、
接続中も各項目に不透明度 1 を明示して送る。
アイコン(レイアウトの `icon`)には不透明度だけを送り、絵は Stream Deck がアクションに表示しているものをそのまま使う。
アイコンが明るいままだと、ほかが暗くても全体が明るく見え、つながっていないことが分からないため(#15)。

### 5.3 アイコン

`imgs/actions/<名前>/icon.svg`(アクション一覧用、単色の白い線画、20 × 20 基準)と `key.svg`(キー用、72 × 72 基準)。
線画は単純な図形で自作する(外部の素材を使わない)。プラグインのアイコンは「ぺ」の字を角丸の四角に置いたもの。

- 図形の定義は `src/icons.ts` の 1 か所に置き、キー画像の生成(§5.1)と `imgs/` のファイルの両方がそれを使う。
  `npm run icons`(`scripts/icons.mjs`)が `imgs/` を書き出し、テストがファイルと定義の一致を確かめる。
- 設定で選ぶ変種(§5.1)は `imgs/` にファイルを持たず、キー画像の生成だけで使う。
- `tool` の変種は、pettan のツールバーのアイコン(05 §7.3、`ui/toolbar.rs` の `icon`。24 × 24 の格子)と同じ図形を、
  20 × 20 に縮めて描く(線の太さは 1.5 のまま)。本体とキーで同じ絵にそろえるため。
- プラグインのアイコンは PNG が必須なので、同じスクリプトが `imgs/plugin/icon.png`(256)と `icon@2x.png`(512)も作る。
  図形が単純なので、SVG のレンダラーに頼らずスクリプト内の小さなラスタライザで描く(出力は決定的)。
- カテゴリのアイコン(`imgs/plugin/category.svg`)は、同じ「ぺ」を白い線の角丸四角に置いた単色のもの。

## 6. プロパティインスペクター

`ui/<名前>.html`。`sdpi-components`(CDN ではなく `ui/` に同梱する)を使い、設定項目を §4 の表のとおり並べる。

- `sdpi-components` は v4(`https://sdpi-components.dev/releases/v4/sdpi-components.js`、MIT。ライセンス文を
  `ui/sdpi-components.LICENSE.txt` に置く)。
- `param` は `<sdpi-select>`。選択肢は §4.3 の表(`toggle` は 4 項目、`adjust-reset` は先頭に「すべて」= `all`)。
  HTML に直接書き、テストで表と一致することを確かめる。
- `step`、`value`、`angle`、`quality` は `<sdpi-textfield>` か `<sdpi-range>`。
- `adjust` の `step` の既定は §4.3 のとおり(表示値で `step × 5 × display_scale`)。`param` を変えたら既定の刻みに置き換える
  (プラグイン側が `onDidReceiveSettings` で前の `param` と比べて `setSettings` する)。`adjust-dial` も同様。
- `launch` の `path` は `<sdpi-file>`、`export` の `quality` は `<sdpi-range>`(1〜100)。
- テキストで入力する数値は、全角の数字と符号も受け付ける。解釈できなければ既定値を使う。
- 設定の既定値はアクション側(`onWillAppear`)でも補う(設定が空でも動くように)。

## 7. テスト

| 対象 | 方法 |
|------|------|
| `pettan-client` | テスト内で `net.createServer` を名前付きパイプ(Windows)または Unix ソケット(Linux。パス名を差し替え)で立て、ハンドシェイク、`execute` の往復、`state` 通知、切断後の再接続を確認する |
| `params` | `params.generated.json` と表示名の表のキーが一致する |
| `render` | 代表的な状態について SVG 文字列のスナップショット |
| アクション | `PettanClient` をモックにして、イベント → 送るコマンドの対応を確認する(長押しの繰り返しは偽のタイマーで) |
| プラグインのファイル | マニフェストのアクションと登録するクラスの UUID、参照先のファイルの有無、版の一致(§1)、`imgs/` と `src/icons.ts` の一致 |

- Vite の変換器(oxc)は標準のデコレーターを変換できないので、テストだけ旧来のデコレーターとして変換する
  (`vitest.config.mjs`)。SDK の `@action` はどちらでも同じ動作になる(`manifestId` を設定するサブクラスを返す)。

実機での確認は人が行う([08-implementation-plan.md](08-implementation-plan.md) §4)。
