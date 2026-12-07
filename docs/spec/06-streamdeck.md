# 06. Stream Deck プラグイン (`streamdeck/`)

> **要確認**: この文書の SDK に関する記述(マニフェストの項目名、クラス名、CLI のコマンド)は、
> Stream Deck SDK(Node.js 版、`@elgato/streamdeck`)の理解に基づく。実装の最初に
> `npx @elgato/cli create` でひな形を作り、**ひな形と公式ドキュメント(docs.elgato.com)を正として**この文書との差を直す。
> アクションの一覧、設定項目、本体との通信(§3)、表示の規則(§5)は pettan 側の仕様であり、変えない。

## 1. 構成

```
streamdeck/
├─ package.json            # scripts: build, watch, lint, typecheck, test, validate, pack
├─ tsconfig.json
├─ rollup.config.mjs       # src/plugin.ts → com.pasta04.pettan.sdPlugin/bin/plugin.js
├─ src/
│  ├─ plugin.ts            # アクションの登録、接続の開始
│  ├─ pettan-client.ts     # パイプ接続、JSON-RPC、再接続、状態の購読(§3)
│  ├─ params.ts            # params.generated.json の読み込みと表示名(§4.3)
│  ├─ render.ts            # キー画像(SVG)の生成(§5)
│  └─ actions/             # アクションごとに 1 ファイル
├─ test/                   # vitest。pettan-client と params、render の単体テスト
└─ com.pasta04.pettan.sdPlugin/
   ├─ manifest.json
   ├─ imgs/                # アイコン(SVG)
   ├─ layouts/             # ダイヤル用のレイアウト(必要なら)
   └─ ui/                  # プロパティインスペクター(HTML。sdpi-components を使う)
```

- 言語: TypeScript(strict)。ランタイムは Stream Deck 同梱の Node.js 20。
- 依存: `@elgato/streamdeck` のみ(実行時)。開発時: `@elgato/cli`、`rollup`、`typescript`、`vitest`、`eslint`。
- プラグイン UUID: `com.pasta04.pettan`。対応 OS: Windows 10 以降のみ。Stream Deck 6.5 以降。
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
  "SDKVersion": 2,
  "CodePath": "bin/plugin.js",
  "Nodejs": { "Version": "20", "Debug": "enabled" },
  "Software": { "MinimumVersion": "6.5" },
  "OS": [{ "Platform": "windows", "MinimumVersion": "10" }],
  "Icon": "imgs/plugin/icon",              // 要確認: プラグインとカテゴリのアイコンは PNG が必要な場合がある(validate の結果に従う)
  "CategoryIcon": "imgs/plugin/category",
  "Actions": [ /* §4 */ ]
}
```

キーのアクションは `"Controllers": ["Keypad"]`、ダイヤルは `["Encoder"]`、両対応は両方を書く。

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
| `tool` | ツール切り替え | `tool`: `move` / `crop` / `straighten` | `set_tool {tool}` |
| `export` | クイック書き出し | `format`、`quality` | `export_quick {format, quality}` |
| `launch` | pettan を起動 | `path`(pettan.exe の場所) | `child_process.spawn(path, {detached: true})`。起動済みなら何もしない |

- `set_adjustments` と `reset_adjustments` に渡すとき、ドット付きの名前(`binarize.threshold`)は入れ子のオブジェクト
  (`{binarize: {threshold: …}}`)に直す。`nudge_adjustment` と `reset_adjustments.params` はドット付きの文字列のまま渡す。
- `adjust` を**長押し**している間は、400 ms 後から 80 ms ごとに繰り返す。
- 成功時: `auto`、`export` は `showOk()`。失敗時は全アクションで `showAlert()`。未接続時に押されたら `showAlert()`。

### 4.2 ダイヤル(Stream Deck +)

| 名前 | 表示名 | 設定 | 回転 | 押し込み | タッチ |
|------|--------|------|------|----------|--------|
| `adjust-dial` | 調整ダイヤル | `param`、`step`(1 目盛りあたり。既定は §4.3 の刻み) | `nudge_adjustment {param, delta: ticks × step}` | そのパラメータをリセット | 同じ(リセット) |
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
| 未接続、またはタブが無い | アイコンを 35% の不透明度で描く。タイトルなし |
| `adjust` / `adjust-set` / `adjust-reset` | アイコン(小)+ パラメータの現在値(大きな数字)。既定値でなければ数字をアクセント色 `#4c9aff` に |
| `toggle`、`compare(toggle)`、`tool` | 有効なときアクセント色の背景 |
| `history` | `can_undo` / `can_redo` が偽なら 35% |
| `zoom` | `mode` が `fit`/`actual` のとき、現在の倍率(%)を小さく表示 |
| その他 | 固定のアイコン |

- 値の書式は §4.3 の桁。正の値には `+` を付けない。
- 同じ内容の `setImage` を繰り返さない(直前に設定した文字列と比べる)。

### 5.2 ダイヤル(タッチ画面)

組み込みのレイアウト `$B1`(タイトル、値、バー)を使い、`setFeedback` で更新する。

| アクション | title | value | indicator(バー、0〜100) |
|------------|-------|-------|--------------------------|
| `adjust-dial` | パラメータの表示名 | 現在値 | `(値 − 最小) / (最大 − 最小) × 100` |
| `angle-dial` | 角度 | `-1.30°`(`state.active.angle`) | `(角度 + 45) / 90 × 100` |
| `zoom-dial` | ズーム | `25%` | `log2(zoom / 0.01) / log2(3200) × 100` |
| `tab-dial` | タブ | タイトル(長ければ省略) | バーなし(レイアウト `$A1`) |

未接続のときは value を `—` にする。

### 5.3 アイコン

`imgs/actions/<名前>/icon.svg`(アクション一覧用、単色の白い線画、20 × 20 基準)と `key.svg`(キー用、72 × 72 基準)。
線画は単純な図形で自作する(外部の素材を使わない)。プラグインのアイコンは「ぺ」の字を角丸の四角に置いたもの。

## 6. プロパティインスペクター

`ui/<名前>.html`。`sdpi-components`(CDN ではなく `ui/` に同梱する)を使い、設定項目を §4 の表のとおり並べる。

- `param` は `<sdpi-select>`。選択肢は §4.3 の表(`toggle` は 4 項目)。
- `step`、`value`、`angle`、`quality` は `<sdpi-textfield>` か `<sdpi-range>`。
- `adjust` の `step` の既定は §4.3 のとおり(表示値で `step × 5 × display_scale`)。`param` を変えたら既定の刻みに置き換える。
- 設定の既定値はアクション側(`onWillAppear`)でも補う(設定が空でも動くように)。

## 7. テスト

| 対象 | 方法 |
|------|------|
| `pettan-client` | テスト内で `net.createServer` を名前付きパイプ(Windows)または Unix ソケット(Linux。パス名を差し替え)で立て、ハンドシェイク、`execute` の往復、`state` 通知、切断後の再接続を確認する |
| `params` | `params.generated.json` と表示名の表のキーが一致する |
| `render` | 代表的な状態について SVG 文字列のスナップショット |
| アクション | `PettanClient` をモックにして、イベント → 送るコマンドの対応を確認する(長押しの繰り返しは偽のタイマーで) |

実機での確認は人が行う([08-implementation-plan.md](08-implementation-plan.md) §4)。
