# 01. コアモデル (`pettan-core`)

`pettan-core` は OS に依存しない純 Rust のライブラリで、`unsafe` を使わない。
ここに書く型はすべて `pettan_core` の公開 API とする。

## 1. モジュール構成

```
crates/pettan-core/src/
├─ lib.rs
├─ geom.rs        # Point, Size, Rect, RotRect, 行列、回転
├─ image.rs       # Image, PixelFormat, ミップ
├─ model.rs       # Document, Frame, Layer, Adjustments, Metadata
├─ ops.rs         # Document → Document の純関数(回転、切り抜きなど)
├─ history.rs     # アンドゥ履歴
├─ render/        # 02-imaging.md
├─ detect/        # 03-detection.md
├─ codec.rs       # Codec トレイト、image クレートによる実装(feature "image-codec")
├─ export.rs      # 書き出しの保存形式の決定と画素の詰め直し(02 §7)
├─ command.rs     # Command, CommandOutput
├─ session.rs     # Session(タブの集合と状態)、コマンドの実行
├─ error.rs       # Error, ErrorCode
├─ overlay.rs     # グリッドと検出枠の描き込み、ビットマップ数字フォント
└─ mcp/           # 04-ipc-mcp.md(プロトコル処理とツール定義。入出力は持たない)
```

## 2. 幾何

```rust
pub struct Point { pub x: f64, pub y: f64 }
pub struct Size  { pub width: f64, pub height: f64 }
pub struct Rect  { pub x: f64, pub y: f64, pub width: f64, pub height: f64 }   // 軸平行
pub struct RotRect { pub cx: f64, pub cy: f64, pub width: f64, pub height: f64, pub angle: f64 }
```

### 2.1 座標系

- 原点は左上、x は右、y は下。単位はピクセル。
- ピクセル `(i, j)` は領域 `[i, i+1) × [j, j+1)` を占め、中心は `(i + 0.5, j + 0.5)`。
- 角度は度。**画面上で時計回りが正**。y が下向きなので、回転行列は次のとおり。

```
R(a) = | cos a   -sin a |
       | sin a    cos a |
```

`R(a)` を `(1, 0)` に掛けると `(cos a, sin a)`、つまり右下を向く(時計回り)。

- `RotRect` は中心 `(cx, cy)`、回転前の大きさ `width × height` の矩形を、中心まわりに `angle` だけ時計回りに回したもの。
  正規化: `angle` は `(-45, 45]` に収め、収まらない場合は 90 度単位で回して `width` と `height` を入れ替える。
  (検出結果の出力に使う。入力として受け取る `RotRect` は正規化を要求しない。)

### 2.2 3 つの空間

| 空間 | 意味 |
|------|------|
| レイヤー空間 | 各画像レイヤーのピクセル座標 |
| ベース空間 | ドキュメントの基準座標。最初に開いた画像のピクセル座標と一致する |
| キャンバス空間 | 出力画像のピクセル座標。MCP・UI・Stream Deck が扱う座標は、下の例外を除いてこれ |

**例外**: `LayerTransform`(§4.2)だけはベース空間で表す。フレームを回転・切り抜きしても
レイヤー同士の位置関係が変わらないようにするため。`update_layer` の説明文にもそう書く。

## 3. 画像

```rust
pub enum PixelFormat { Gray8, Gray16, Rgba8, Rgba16 }

pub struct Image {
    pub width: u32,
    pub height: u32,
    pub format: PixelFormat,
    data: Vec<u8>,                       // 行優先、パディングなし。16 bit はネイティブエンディアン
    mips: OnceLock<Vec<Image>>,          // レベル 1 以降。初回に必要になったとき作る
}
```

- アルファは**ストレート**(乗算済みでない)で保持する。`Gray*` はアルファを持たない(不透明)。
- RGB(アルファなし)の入力は、読み込み時にアルファ最大値の `Rgba*` に変換する。
- 幅・高さの上限は各 65535、かつ画素数 4 億以下。超える画像は `unsupported_format` で拒否する。
- ミップ: レベル `n` はレベル `n-1` を 2×2 の箱型平均で縮小したもの(奇数の端は 1 画素を複製して平均)。
  長辺が 256 以下になったら打ち切る。色画像はアルファを掛けてから平均し、割り戻す。
- `Image` は生成後に変更しない。共有は `Arc<Image>`。
- ミップは、画像を作るジョブ(`open_image`、`add_layer`)が**デコード直後にジョブの中で作っておく**
  (`Image::ensure_mips()`)。レンダラーは作成済みを前提にしてよい。`OnceLock` による遅延生成は、
  テストなどでジョブを通さずに作った画像のための保険。
- **キャンバスの上限**も同じ(各辺 65535、4 億画素)。これを超えるフレームを作る操作は `invalid_argument`(§5)。

## 4. ドキュメント

```rust
pub type DocId = u32;      // セッション内で 1 から連番。再利用しない
pub type LayerId = u32;    // ドキュメント内で一意。1 から連番。再利用しない(切り抜きで複製したドキュメントは同じ番号を引き継ぐ)

#[derive(Clone)]
pub struct Document {
    pub id: DocId,
    pub title: String,
    pub source_path: Option<PathBuf>,   // 開いたファイル。切り抜きで作ったタブは元のパスを引き継ぐ
    pub derived: bool,                  // 切り抜きや貼り付けで作られた(source_path に上書き保存させない)
    pub state: DocState,
    pub meta: Metadata,
    pub revision: u64,                  // state が変わるたびに +1
    pub saved_revision: Option<u64>,    // 最後に書き出したときの revision
    pub history: History,
    pub next_layer_id: LayerId,         // アンドゥで巻き戻さない(番号を再利用しないため)
}

#[derive(Clone, PartialEq)]
pub struct DocState {                   // アンドゥの対象になる部分
    pub frame: Frame,
    pub layers: Vec<Layer>,             // 下から上の順。画像レイヤーを必ず 1 枚以上含む
    pub selected_layer: LayerId,
    pub crop_bound: Option<RotRect>,    // 切り抜きの枠(ベース空間)。§5。開いた直後と reset_frame の後は None
}

#[derive(Clone, PartialEq)]
pub struct Frame {
    pub center: Point,      // ベース空間
    pub size: Size,         // キャンバスの大きさ。幅・高さは 1 以上の整数値(f64 で保持)
    pub angle: f64,         // 度。フレーム矩形のベース空間での回転
    pub flip_h: bool,
}

#[derive(Clone, PartialEq)]
pub struct Layer {
    pub id: LayerId,
    pub name: String,
    pub visible: bool,
    pub opacity: f32,                   // 0.0..=1.0
    pub blend: BlendMode,
    pub kind: LayerKind,
}

#[derive(Clone, PartialEq)]
pub enum LayerKind {
    Image { pixels: Arc<Image>, transform: LayerTransform, adjust: Adjustments },
    Adjustment { adjust: Adjustments },
}

pub enum BlendMode { Normal, Multiply, Screen, Overlay, Darken, Lighten, Difference }

#[derive(Clone, PartialEq)]
pub struct LayerTransform {
    pub tx: f64, pub ty: f64,           // 既定 0
    pub rotation: f64,                  // 度。既定 0
    pub scale_x: f64, pub scale_y: f64, // 既定 1。負で反転。絶対値は 0.01..=100
}

#[derive(Clone)]
pub struct Metadata {
    pub dpi: (f64, f64),                // 不明なら (96, 96)
    pub icc: Option<Arc<[u8]>>,         // 埋め込みプロファイル
    pub source_format: Option<FileFormat>,
}
```

- `dirty` は `saved_revision != Some(revision)` で求める。開いた直後は `saved_revision = Some(0)`、`revision = 0`。
  切り抜き・貼り付けで作ったドキュメントは `saved_revision = None`(最初から未保存)。
- `Arc<Image>` の `PartialEq` は `Arc::ptr_eq` で実装する。
- レイヤー名の既定: 最初の画像は「背景」、追加した画像はファイル名(拡張子なし)、調整レイヤーは「調整 n」。

### 4.1 フレームの写像

キャンバスの点 `p` をベース空間の点 `q` に写す。`s = frame.size`、`F = diag(flip_h ? -1 : 1, 1)`。

```
q = frame.center + R(frame.angle) · F · (p − s/2)
```

逆写像は `p = s/2 + F · R(−frame.angle) · (q − frame.center)`。
開いた直後のフレームは `center = (W/2, H/2)`、`size = (W, H)`、`angle = 0`、`flip_h = false`(`W × H` は画像の大きさ)。

### 4.2 レイヤーの写像

レイヤーのピクセル座標 `(x, y)` をベース空間に写す。`w × h` はレイヤー画像の大きさ。

```
q = (w/2 + tx, h/2 + ty) + R(rotation) · diag(scale_x, scale_y) · ((x, y) − (w/2, h/2))
```

既定値では恒等写像になる。

`add_layer` で追加する画像レイヤーの初期値は、**現在のキャンバス上で、中央に、傾きも反転もなく見える**ように決める:
`rotation = frame.angle`、`scale_x = frame.flip_h ? -1 : 1`、`scale_y = 1`、
`(tx, ty) = frame.center − (w/2, h/2)`。

## 5. 操作 (`ops.rs`)

すべて `fn(&DocState, 引数) -> Result<DocState, Error>` の純関数。以下、`f` は現在のフレーム、
`σ = f.flip_h ? -1 : 1` とする。

| 操作 | 新しいフレーム |
|------|----------------|
| `rotate(θ, mode)` | `angle' = f.angle − σ·θ`。`center` は不変。`size'` は下の表 |
| `rotate_90(cw)` | `rotate(90, expand)` と同じ(大きさは幅と高さの入れ替えになる) |
| `rotate_90(ccw)` | `rotate(−90, expand)` |
| `rotate_90(180)` | `rotate(180, expand)` |
| `flip(horizontal)` | `flip_h` を反転 |
| `flip(vertical)` | `flip_h` を反転し、`angle' = f.angle + 180` |
| `crop(r: RotRect)` | `center' = f.map(r.cx, r.cy)`、`size' = (round(r.width), round(r.height))`、`angle' = f.angle + σ·r.angle`。`crop_bound` を新しいフレームの矩形(ベース空間)にする |
| `reset_frame()` | 元の画像の外形 `E`(下記)に合わせる: `center = (E.cx, E.cy)`、`size = (round(E.width), round(E.height))`、`angle = E.angle`、`flip_h = false`。`crop_bound = None` |
| `reset_angle()` | `rotate(−fine_angle, keep)`(下記) |

`θ` は「画像を画面上で時計回りに `θ` 度回す」という意味。`angle'` は `(-180, 180]` に正規化する。
90 度の倍数との差が `1e-9` 未満なら、`sin`/`cos` に丸めた厳密値(0, ±1)を使い、大きさも整数に保つ。

`rotate` の `mode` と新しい大きさ(`w × h` は現在の大きさ、`c = |cos θ|`、`n = |sin θ|`):

| mode | 大きさ |
|------|--------|
| `keep` | 変えない |
| `expand` | `(w·c + h·n, w·n + h·c)` を四捨五入。回転後の全体が収まる |
| `crop` | 回転後のフレームの向きで、元の画像の外形 `E` と切り抜きの枠 `crop_bound` の**両方**に収まる最大面積の矩形(下の手順)。余白が出ない |

**元の画像の外形** `E`(`RotRect`、ベース空間): 最下層の画像レイヤー(画素 `w × h`、変形 `t`)が置かれている範囲。
`E = { cx: w/2 + t.tx, cy: h/2 + t.ty, width: w·|t.scale_x|, height: h·|t.scale_y|, angle: t.rotation }`。
`reset_frame` が戻す範囲と同じ(ただし大きさを丸めない)。上のレイヤーは考えない(最下層が背景なので、その中なら余白が出ない)。
`ops::original_extent(&DocState) -> RotRect` で求める。

**切り抜きの枠** `crop_bound`: 最後の `crop`(`extract_regions`、`auto_trim`、切り抜きツールを含む)で作ったフレームの矩形。
`rotate`、`flip`、レイヤーの操作では変えない。`reset_frame` で `None` に戻す。利用者が切り抜いた範囲を、水平化で広げないためにある。

`crop` の大きさ(`ops::straighten_size`): 中心は現在のフレームの中心 `p = f.center` のまま変えない。新しい角度 `angle'` の矩形の
半分の幅・高さを `(u, v)` とし、制約する矩形 `K`(`E` と、あれば `crop_bound`)ごとに次の 2 つの制約を置く。

```
φ = angle' − K.angle;  c = |cos φ|;  n = |sin φ|
(dx, dy) = R(−K.angle) · (p − (K.cx, K.cy))          # 中心のずれを K の軸で測る
u·c + v·n <= K.width/2  − |dx|
u·n + v·c <= K.height/2 − |dy|
```

この制約(すべて `a·u + b·v <= r` の形、`a, b >= 0`)の下で `u·v` を最大にする。最適解は、ある 1 本の制約の上で
`u = r/(2a)`、`v = r/(2b)` となる点か、2 本の制約の交点のどちらかなので、それらの候補のうち全制約を満たして `u·v` が最大のものを取る。
大きさは `(floor(2u), floor(2v))`(浮動小数の誤差に `1e-9` を足してから切り捨てる)、それぞれ 1 以上。
いずれかの `r` が 0 以下(中心が `E` か `crop_bound` の外)なら `invalid_argument`。

この大きさは中心・新しい角度・`E`・`crop_bound` だけで決まり、**現在の大きさに依存しない**。そのため、水平化(05 §8.3)や
`auto_straighten` を繰り返しても縮みが積み重ならず、`+3°` の後に `−3°` で元の大きさに戻り、小さな回転を `N` 回行った結果は
合計の角度で 1 回回した結果と同じになる。`crop_bound` が無く中心が `E` の中心にあるとき(開いた直後の画像)、
結果は「`E` を回転した画像に内接する最大の軸平行矩形」になる。

**微小角** `fine_angle`: 画像の見かけの回転角 `a = −σ·f.angle` から 90 度単位の回転を除いたもの。
`fine_angle = a − 90·round(a / 90)`、範囲は `[-45, 45]`。ステータスバー、状態通知、角度ダイヤルが使う。

**大きさの検査**(`crop`、`rotate(expand)`、`extract_regions`): 新しいキャンバスの幅・高さは各 1 以上 65535 以下、
画素数 4 億以下。外れたら `invalid_argument`。範囲がキャンバスの外に出ることは許す(外側は透明になる)。

レイヤーの操作(`add_layer`、`update_layer`、`delete_layer`、順序変更)と調整値の変更も `ops.rs` に置く。
最後の 1 枚の**画像レイヤー**は削除できない(`invalid_argument`)。`update_layer.index` と `add_layer.index` は範囲内に丸める。
削除したレイヤーが選択中だった場合、1 つ下(なければ 1 つ上)を選択する。

## 6. 調整値

```rust
#[derive(Clone, PartialEq)]
pub struct Adjustments {
    pub exposure: f32,      // -5.0..=5.0   既定 0    (EV)
    pub brightness: f32,    // -100..=100   既定 0
    pub contrast: f32,      // -100..=100   既定 0
    pub highlights: f32,    // -100..=100   既定 0
    pub shadows: f32,       // -100..=100   既定 0
    pub black_point: f32,   // 0.0..=1.0    既定 0
    pub white_point: f32,   // 0.0..=1.0    既定 1
    pub gamma: f32,         // 0.1..=10.0   既定 1
    pub temperature: f32,   // -100..=100   既定 0    (正で暖色)
    pub tint: f32,          // -100..=100   既定 0    (正でマゼンタ)
    pub saturation: f32,    // -100..=100   既定 0
    pub vibrance: f32,      // -100..=100   既定 0
    pub hue: f32,           // -180..=180   既定 0
    pub sharpen: f32,       // 0..=100      既定 0
    pub denoise: f32,       // 0..=100      既定 0
    pub grayscale: bool,    // 既定 false
    pub invert: bool,       // 既定 false
    pub binarize: Binarize,
}

#[derive(Clone, PartialEq)]
pub struct Binarize {
    pub enabled: bool,          // 既定 false
    pub method: BinarizeMethod, // Fixed | Adaptive   既定 Fixed
    pub threshold: f32,         // 0..=255   既定 128
    pub radius: f32,            // 2..=200   既定 25   (キャンバス px。Adaptive のみ)
    pub offset: f32,            // -64..=64  既定 10   (Adaptive のみ)
    pub softness: f32,          // 0..=100   既定 0
}
```

- 値の設定時、範囲外は**範囲内に丸める**(エラーにしない)。NaN と無限大は `invalid_argument`。
- `white_point − black_point` は `1/255` 以上を保つ。破る設定は、**そのコマンドで変えた側**を相手に合わせて丸める。
  1 つのコマンドで両方を変えた場合は `white_point` を `black_point + 1/255` に上げ、1 を超えるなら `black_point` を下げる。
- パラメータ名(文字列)は上のフィールド名。2 値化は `binarize.enabled` のようにドットでつなぐ。
  この名前を MCP、コントロール API、Stream Deck の設定で共通に使う。
- `Adjustments::is_identity()` は、全項目が既定値(2 値化は `enabled = false`)のとき真。

数式は [02-imaging.md](02-imaging.md) §4。

### 6.1 パラメータ表

パラメータの名前・範囲・既定値・刻みは、次の表を唯一の定義とする。GUI のスライダー、`nudge_adjustment` の丸め、
Stream Deck([06-streamdeck.md](06-streamdeck.md) §4.3)がこれを使う。

```rust
pub enum ParamKind { Number, Bool, Enum(&'static [&'static str]) }
pub struct ParamSpec {
    pub name: &'static str,      // "contrast"、"binarize.threshold" など
    pub kind: ParamKind,
    pub min: f32, pub max: f32, pub default: f32,   // Bool は 0/1、Enum は添字
    pub step: f32,               // 1 段階の変化量(内部値)。ホイール、ダイヤルの 1 目盛り
    pub display_scale: f32,      // 表示値 = 内部値 × display_scale
    pub digits: u8,              // 表示の小数桁
}
pub const PARAMS: &[ParamSpec] = &[ /* 下の表 */ ];
```

| name | 範囲 | 既定 | step | display_scale | digits |
|------|------|------|------|---------------|--------|
| `exposure` | −5〜5 | 0 | 0.05 | 1 | 2 |
| `black_point` | 0〜1 | 0 | 1/255 | 255 | 0 |
| `white_point` | 0〜1 | 1 | 1/255 | 255 | 0 |
| `gamma` | 0.1〜10 | 1 | 0.01 | 1 | 2 |
| `binarize.threshold` | 0〜255 | 128 | 1 | 1 | 0 |
| `binarize.radius` | 2〜200 | 25 | 1 | 1 | 0 |
| `binarize.offset` | −64〜64 | 10 | 1 | 1 | 0 |
| その他の数値 | §6 の範囲 | §6 の既定 | 1 | 1 | 0 |
| `grayscale`、`invert`、`binarize.enabled` | Bool | false | — | — | — |
| `binarize.method` | Enum `["fixed", "adaptive"]` | `fixed` | — | — | — |

`cargo run -p pettan-core --example dump_params` は、この表を JSON 配列
(`[{name, kind, min, max, default, step, display_scale, digits, values?}]`)で標準出力に書く。

## 7. 履歴

```rust
#[derive(Clone)]
pub struct History {
    undo: Vec<Entry>,       // 古い順
    redo: Vec<Entry>,
    last_coalesce: Option<(CoalesceKey, Instant)>,
    gesture: Option<Gesture>,
}
struct Entry { state: DocState, label: &'static str }
struct Gesture { origin: Origin, pushed: bool }   // pushed: ジェスチャー開始前の状態を積んだか
```

- `DocState` を変える操作の直前の状態を `undo` に積み、`redo` を空にする。上限は 200 件(超えたら古い順に捨てる)。
- 変更前後の `DocState` が等しい場合は積まない(`revision` も進めない)。
- **まとめ(コアレス)**: 連続する小さな変更を 1 件にまとめる。
  - キーは `CoalesceKey { layer: LayerId, param: ParamKey }`(`ParamKey` は調整パラメータ名 `Adjust(name)`、または `Angle`、`LayerTransform`、`Opacity`)。
  - 直前の変更と同じキーで、かつ 800 ms 以内なら、新しいエントリを積まずに状態だけ更新する(時刻は直前の変更で更新するので、
    800 ms 以内の間隔で続く限りまとまり続ける)。`record` は時刻を引数で受け取り、テストで差し替えられるようにする。
  - UI のドラッグは `begin_gesture` 〜 `end_gesture` コマンド(§9.5)で囲み、その間は同じドキュメントへの変更を
    キーや時間に関係なく 1 件にまとめる。ジェスチャー中に**別の入口**(`origin` が違う)から同じドキュメントを変更する
    コマンドが来たら、その前にジェスチャーを終了扱いにする(以降のドラッグの変更は新しい 1 件になる)。
  - まとめの対象になるコマンドは `set_adjustments`(1 パラメータだけを変える場合)、`nudge_adjustment`、`nudge_angle`、
    `update_layer`(`transform` または `opacity` だけを変える場合)。
- `undo` / `redo` は現在の状態を反対側に積んで入れ替える。空のときは `invalid_argument`(メッセージ「元に戻す操作がありません」)。
- 履歴はタブごと。切り抜きで作ったタブは空の履歴から始まる。
- `Angle` のまとめキーの `layer` は 0 とする(フレームはレイヤーに属さない)。
- エントリの `label`(`undo`・`redo` の結果、UI の「元に戻す: …」)は次のとおり。

| コマンド | label |
|----------|-------|
| `rotate` | 回転 |
| `nudge_angle` | 角度の調整 |
| `rotate_90` | 90 度回転 |
| `flip` | 反転 |
| `crop` | 切り抜き |
| `reset_frame` | フレームのリセット |
| `reset_angle` | 角度のリセット |
| `set_adjustments`、`nudge_adjustment` | 調整 |
| `reset_adjustments` | 調整のリセット |
| `add_layer`、`AddLayerFromImage` | レイヤーの追加 |
| `update_layer` | レイヤーの変更 |
| `delete_layer` | レイヤーの削除 |
| `auto_trim` | 自動トリミング |
| `auto_straighten` | 自動水平補正 |
| `auto_adjust` | 自動調整 |

## 8. セッション

```rust
pub struct Session {
    pub docs: Vec<Document>,                 // タブの並び順
    pub active: Option<DocId>,
    pub detections: HashMap<DocId, Detection>,
    next_doc_id: DocId,
}

pub struct Detection { pub frame: Frame, pub regions: Vec<Region> }   // frame は検出時のフレーム
```

- `document_id` を省略したコマンドは `active` を対象にする。開いているタブがなければ `not_found`。
- `detections[doc]` は直近の `detect_regions` の結果。**保存した `frame` と現在のフレームが等しいときだけ有効**とする
  (調整値やレイヤーの変更では無効にしない)。
- タイトル: 開いたファイルはファイル名。切り抜きは `"{元のタイトルから拡張子を除いたもの} ({n})"`、
  貼り付けは `"無題 {n}"`。どちらも `n` は、開いているタブのタイトルと重複しない最小の正の整数。
- アクティブなタブを閉じたら、右隣(無ければ左隣)をアクティブにする。タブが無くなれば `active = None`。

### 8.1 コマンドの実行モデル

コマンドには、状態をすぐ書き換えるだけの**即時コマンド**と、重い計算を伴う**ジョブコマンド**がある。
`Document` の複製は安い(画素は `Arc` 共有)ので、ジョブはスナップショットを受け取ってワーカーで走る。

```rust
impl Session {
    /// 即時コマンドを実行する。ジョブコマンドを渡すと Error(internal)。
    /// origin は要求の入口(05 §4)。履歴のジェスチャー(§7)が使う。
    pub fn apply(&mut self, cmd: Command, origin: Origin) -> Result<CommandOutput, Error>;

    /// ジョブコマンドの準備。引数の検査とスナップショットの取得を行う。origin はジョブが持ち、finish_job で使う。
    pub fn start_job(&mut self, cmd: Command, origin: Origin) -> Result<Job, Error>;

    /// ジョブの結果を状態に反映し、応答を作る。
    pub fn finish_job(&mut self, out: JobOutput) -> Result<CommandOutput, Error>;

    /// テストとヘッドレス用: 種別を判定し、ジョブならその場で実行する。
    pub fn execute_blocking(&mut self, cmd: Command, origin: Origin, codec: &dyn Codec) -> Result<CommandOutput, Error>;

    /// 履歴のまとめに使う時計を差し替える(テスト用。既定は Instant::now)。
    pub fn set_clock(&mut self, clock: Arc<dyn Fn() -> Instant + Send + Sync>);
}

pub struct Job { /* コマンドと Document のスナップショットを持つ。Send */ }
impl Job {
    /// ワーカースレッドで呼ぶ。Session には触らない。
    pub fn run(self, codec: &dyn Codec, cancel: &AtomicBool) -> Result<JobOutput, Error>;
}

impl Command { pub fn is_job(&self) -> bool; }
```

- 同じドキュメントに対するジョブの同時実行は許す。順序は `finish_job` が呼ばれた順。

**`start_job` で決めること**: 対象のドキュメントとレイヤー(`layer_id` 省略時の選択中レイヤーを含む)は
`start_job` の時点で確定し、ID としてジョブに持たせる。

**`finish_job` の規則**: 結果は常に**その時点の最新の状態**に対して適用する(スナップショットで上書きしない)。

| 状況 | 動作 |
|------|------|
| ドキュメントが閉じられていた | `not_found` |
| 対象レイヤーが削除されていた | `not_found` |
| `detect_regions`、`estimate_skew`、`auto_trim`、`auto_straighten`、`auto_extract` で、開始時とフレームが変わっていた | `conflict`(検出結果は保存しない) |
| `auto_adjust` | 計算した項目だけを現在の調整値に書き込む: `levels` → `black_point`・`white_point`、`white_balance` → `temperature`・`tint`、`threshold` → `binarize.enabled`・`binarize.threshold` |
| `auto_trim`、`auto_straighten` | 現在の `DocState` に `ops::crop` / `ops::rotate` を適用する |
| `add_layer(image)` | 現在のレイヤー列に挿入する。`index` は範囲内に丸める。初期変形は現在のフレームから決める(§4.2) |
| `export` | `saved_revision` をジョブ開始時の `revision` にする |

### 8.2 `CommandOutput`

```rust
pub struct CommandOutput {
    pub json: serde_json::Value,          // §9 の「結果」。常に JSON オブジェクト
    pub image: Option<OutputImage>,       // get_preview のときだけ
}
pub struct OutputImage { pub bytes: Vec<u8>, pub mime_type: &'static str }
```

`get_preview` の `json` は §9.1 の `Preview` から `image` を除いたもの。画像は `image` に入れる。

### 8.3 JSON の受け取り方の注意

- `document_id` は各コマンドのフィールドとして個別に定義する(`#[serde(flatten)]` は `deny_unknown_fields` と併用できない)。
- `export.bit_depth` は文字列 `"auto"` または整数 `1 | 8 | 16`(専用の列挙型に `Deserialize` を手書きする)。
- `set_zoom` は `mode` と `value` のどちらか一方だけを受け付ける。両方または両方なしは `invalid_argument`。
- `crop` の `rect` / `rotated_rect`、`extract_regions` の `regions` / `indices` も同様に排他を検査する。
- 画像そのものを引数に持つコマンド(§9.6)は JSON にできないので `#[serde(skip)]` とし、アプリ内部からだけ作る。

## 9. コマンド一覧

`Command` は `#[serde(tag = "type", rename_all = "snake_case")]` の列挙型。
`document_id?` はドキュメントを対象にするコマンドに共通で省略可能(省略時はアクティブなタブ)なので、表では省く。
対象を持たない `open_image`、`list_documents`、`switch_tab` と「表示」コマンドには `document_id` はない(指定すると未知のフィールドとして `invalid_argument`)。
「種別」は 即 = 即時、J = ジョブ。「履歴」は アンドゥ履歴に積むか。

### 9.1 ドキュメント

| type | 引数 | 種別 | 履歴 | 結果 |
|------|------|------|------|------|
| `open_image` | `path` | J | — | `{document: DocInfo}`。開いたタブをアクティブにする |
| `list_documents` | — | 即 | — | `{documents: [DocSummary], active_document_id: int \| null}` |
| `get_document_info` | — | 即 | — | `DocInfo` |
| `activate_document` | `document_id`(必須) | 即 | — | `{}` |
| `close_document` | `discard? = false` | 即 | — | `{}`。未保存で `discard` が偽なら `unsaved_changes` |
| `move_document` | `index`(必須) | 即 | — | `{index}`。タブの並び順を変える(0 が左端。範囲外は端に丸める)。未保存の印は付けない |
| `export` | `path`, `format?`, `quality? = 92`, `bit_depth? = "auto"`, `overwrite? = false`, `background? = "#ffffff"` | J | — | `{path, width, height, bytes, format, bit_depth}` |
| `export_quick` | `format? = "jpeg"`, `quality? = 92` | J | — | `export` と同じ |
| `get_preview` | `max_size? = 1568`, `region?: Rect`, `overlay? = "none"`, `adjustments? = true` | J | — | `Preview`(下記) |

- `path` は絶対パスのみ受け付ける(相対パスは `invalid_argument`)。
- `export.format`: `"jpeg" | "png" | "tiff"`。省略時は拡張子から決める(`.jpg`/`.jpeg`、`.png`、`.tif`/`.tiff`)。決まらなければ `invalid_argument`。
- `export.bit_depth`: `"auto" | 1 | 8 | 16`。規則は [02-imaging.md](02-imaging.md) §7。
- `export.quality`: 1..=100。範囲外は `invalid_argument`(調整値と違って丸めない。保存の品質を黙って変えないため)。
- `export.background`: `#rrggbb`。アルファを持てない形式(JPEG)で透明部分を埋める色。
- `export` が成功したら `saved_revision` をジョブ開始時の `revision` にする。
- `export_quick` の保存先: `source_path` の親フォルダに `"{拡張子なしファイル名}_{n}.{ext}"`。
  `n` は 1 から始めて存在しない最初の番号。`source_path` がなければ `invalid_argument`
  (GUI から呼ばれた場合、アプリは代わりに保存ダイアログを出す)。上書きは決してしない。
- `get_preview.max_size`: 64..=4096 に丸める。`overlay`: `"none" | "grid" | "regions"`。
  `adjustments = false` は調整をすべて無効にした状態(補正前)を返す。

```
DocSummary = { id, title, width, height, dirty }
DocInfo = DocSummary + {
  path: string | null, dpi: [x, y],
  frame: { cx, cy, width, height, angle, flip_h },      // ベース空間。参考情報
  selected_layer_id,
  layers: [LayerInfo],                                   // 上から下の順(UI の表示順)
  can_undo, can_redo,
  detection: [Region] | null                             // 有効な検出結果があれば
}
LayerInfo = { id, name, kind: "image" | "adjustment", visible, opacity, blend,
              transform?: { tx, ty, rotation, scale_x, scale_y },   // image のみ
              width?, height?, bit_depth?,                          // image のみ
              adjustments: Adjustments }
Preview = { document_id, image: <画像バイト列。CommandOutput.image に入る>, mime_type: "image/jpeg",
            width, height,            // プレビュー画像の大きさ
            scale,                    // プレビュー 1px がキャンバス何 px に当たるか(>= 1)
            region: Rect,             // プレビューが写しているキャンバス上の範囲
            canvas_width, canvas_height }
```

`width`・`height`(`DocSummary`)はキャンバスの大きさ。`layers` の JSON 上の順序は上から下だが、
`UpdateLayer.index` は下から数えた 0 始まりの位置とする(§9.4)。

### 9.2 幾何

| type | 引数 | 種別 | 履歴 | 結果 |
|------|------|------|------|------|
| `detect_regions` | `background? = "auto"`, `min_area_ratio? = 0.005`, `max_regions? = 32` | J | — | `{regions: [Region]}` |
| `extract_regions` | `regions?: [RotRect]`, `indices?: [int]`, `margin? = 0` | 即 | — | `{documents: [DocSummary]}` |
| `estimate_skew` | `method? = "auto"` | J | — | `{skew_angle, correction_angle, confidence, method}` |
| `rotate` | `angle`, `mode? = "expand"` | 即 | ○ | `{width, height}` |
| `nudge_angle` | `delta` | 即 | ○(まとめ) | `{angle}` |
| `rotate_90` | `direction`: `"cw" \| "ccw" \| "180"` | 即 | ○ | `{width, height}` |
| `flip` | `axis`: `"horizontal" \| "vertical"` | 即 | ○ | `{}` |
| `crop` | `rect?: Rect`, `rotated_rect?: RotRect`(どちらか一方が必須) | 即 | ○ | `{width, height}` |
| `auto_trim` | `background? = "auto"` | J | ○ | `{width, height}` |
| `reset_frame` | — | 即 | ○ | `{width, height}` |
| `reset_angle` | — | 即 | ○ | `{angle}` |
| `auto_straighten` | `method? = "auto"` | J | ○ | `estimate_skew` の結果 + `{applied: bool}` |
| `auto_extract` | — | J | — | `{regions: [Region], documents: [DocSummary]}` |

```
Region = { index, cx, cy, width, height, angle, confidence }   // index は 1 始まり。キャンバス座標
```

- `extract_regions`: `regions` と `indices` は同時に指定できない。両方省略なら有効な検出結果の全領域。
  `indices` は `Region.index`。有効な検出結果がないのに `indices` を使うか両方省略したら `invalid_argument`
  (メッセージで `detect_regions` を先に呼ぶよう案内する)。
  `margin` はキャンバス px で、正なら各辺を外側に広げ、負なら内側に縮める(`width' = width + 2·margin`)。
  各領域について、元ドキュメントの `DocState` を複製し `ops::crop` を適用した**新しいドキュメント**を作る。
  画素は共有するので即時に終わる。メタデータは引き継ぎ、`derived = true`、履歴は空、検出結果は引き継がない。
  新しいタブは元のタブの直後に順に挿入する。アクティブなタブは変えない。
- `nudge_angle`: `rotate(delta, keep)` と同じ結果。微小な回転を連続して行うためのもので、
  大きさを変えない。結果の `angle` は適用後の `fine_angle`(§5)。
- `reset_angle`: `fine_angle` を 0 に戻す(90 度単位の回転と切り抜きは保つ)。結果は `{angle: 0}`。
- `detect_regions`: `min_area_ratio` は 0..=1、`max_regions` は 1 以上。外れたら `invalid_argument`。
- `auto_straighten`: `estimate_skew` を行い、`confidence >= 0.3` かつ `|correction_angle| >= 0.02` なら
  `rotate(correction_angle, crop)` を適用して `applied = true`。そうでなければ何もしない。
  `crop` の大きさは現在の大きさではなく元の画像の外形から決まる(§5)ので、繰り返しても縮みは積み重ならない。
- `auto_extract`: `detect_regions` → `confidence >= 0.5` の領域だけを `extract_regions`。1 つも無ければ
  `documents` は空(エラーにしない)。

### 9.3 調整

| type | 引数 | 種別 | 履歴 | 結果 |
|------|------|------|------|------|
| `set_adjustments` | `layer_id?`, `values: {部分指定}` | 即 | ○ | `{adjustments: Adjustments}` |
| `nudge_adjustment` | `layer_id?`, `param`, `delta` | 即 | ○(まとめ) | `{param, value}` |
| `reset_adjustments` | `layer_id?`, `params?: [string]` | 即 | ○ | `{adjustments: Adjustments}` |
| `auto_adjust` | `layer_id?`, `kind`: `"levels" \| "white_balance" \| "threshold"` | J | ○ | `{adjustments: Adjustments}` |

- `layer_id` 省略時は `selected_layer`。
- `values` は `Adjustments` と同じ形の部分オブジェクト(`{"contrast": 20, "binarize": {"enabled": true}}`)。
- `nudge_adjustment`: 数値パラメータは `value += delta` して範囲に丸める。真偽値パラメータは `delta` の符号に関係なく反転する。
  `binarize.method` は 2 値を交互に切り替える。
- `reset_adjustments`: `params` 省略で全項目を既定値に戻す。
- `auto_adjust(threshold)` は `binarize.enabled = true` にしたうえでしきい値を設定する。

### 9.4 レイヤー

| type | 引数 | 種別 | 履歴 | 結果 |
|------|------|------|------|------|
| `list_layers` | — | 即 | — | `{layers: [LayerInfo], selected_layer_id}` |
| `add_layer` | `kind`: `"image" \| "adjustment"`, `path?`, `name?`, `index?` | J(image) / 即(adjustment) | ○ | `{layer: LayerInfo}` |
| `update_layer` | `layer_id`, `name?`, `visible?`, `opacity?`, `blend?`, `transform?: {部分指定}`, `index?` | 即 | ○ | `{layer: LayerInfo}` |
| `delete_layer` | `layer_id` | 即 | ○ | `{}` |
| `select_layer` | `layer_id` | 即 | — | `{}` |

- `add_layer(image)` は `path` 必須。`index` は下から数えた挿入位置(0 が最下層)。省略時は最上層。追加したレイヤーを選択する。
- `select_layer` は `DocState.selected_layer` を変えるが、履歴には積まず `revision` も進めない
  (アンドゥで選択が戻ることは許容する)。

### 9.5 履歴・表示

| type | 引数 | 種別 | 結果 |
|------|------|------|------|
| `undo` / `redo` | — | 即 | `{label}` |
| `switch_tab` | `direction`: `"next" \| "prev"` | 即 | `{active_document_id}` |
| `set_zoom` | `mode`: `"fit" \| "actual" \| "in" \| "out"`, または `value: number` | 表示 | `{zoom}` |
| `nudge_zoom` | `steps: int` | 表示 | `{zoom}` |
| `set_compare` | `on: bool` | 表示 | `{}` |
| `set_tool` | `tool`: `"hand" \| "move" \| "crop" \| "straighten"` | 表示 | `{}` |
| `set_show_regions` | `on?: bool`(省略で切り替え) | 表示 | `{on}` |
| `begin_gesture` / `end_gesture` | — | 即 | `{}` |

「表示」コマンドは `Session` の状態ではなくアプリのビュー状態を変える。`Session::apply` に渡すと
`unsupported`(ヘッドレスでは使えない)。アプリ側が `Session` に渡す前に横取りして処理する([05-app-shell.md](05-app-shell.md) §5)。

### 9.6 内部コマンド(JSON にしない)

GUI の貼り付けのように、画素を直接渡す操作のためのコマンド。`App` の中でだけ作る。MCP とコントロール API からは使えない。

| コマンド | 引数 | 種別 | 動作 |
|----------|------|------|------|
| `NewDocumentFromImage` | `image: Arc<Image>`, `dpi` | 即 | 「無題 n」のタブを作ってアクティブにする(`derived = true`) |
| `AddLayerFromImage` | `image: Arc<Image>`, `name` | 即(履歴 ○) | アクティブなドキュメントに画像レイヤーを足す |

呼び出し側が、渡す前に `Image::ensure_mips()` を済ませる(ワーカーで行う)。

## 10. エラー

```rust
pub struct Error { pub code: ErrorCode, pub message: String }

pub enum ErrorCode {
    NotFound,            // ドキュメント、レイヤー、ファイルが無い
    InvalidArgument,
    Io,                  // 読み書きの失敗(書き出し先のフォルダーが無いときも)
    UnsupportedFormat,   // 開けない形式、大きすぎる画像
    CodecMissing,        // WIC 拡張機能が必要(メッセージに名前と入手先)
    UnsavedChanges,
    FileExists,          // overwrite = false で既存ファイル
    Conflict,            // ジョブ中に状態が変わった
    Cancelled,
    Unsupported,         // この環境では使えないコマンド
    Internal,
}
```

- JSON では `code` を `snake_case` の文字列にする。
- `message` は日本語で、利用者(人と Claude の両方)が次に何をすればよいか分かる内容にする。
- パニックは使わない。配列の添字や `unwrap` は、不変条件で保証される場合のみ。
