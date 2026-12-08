# 02. 画像処理 (`pettan-core::render`, `codec`)

プレビュー、書き出し、MCP の `get_preview`、検出の前処理は、すべてここで定める 1 つのレンダラーを通る。

## 1. レンダラーの入出力

```rust
pub struct RenderRequest {
    pub region: Rect,          // キャンバス空間で描く範囲
    pub scale: f64,            // 出力 px / キャンバス px。0 < scale <= 1
    pub quality: Quality,      // Preview | Final
    pub adjustments: bool,     // false なら全レイヤーの調整を無効にし、調整レイヤーを飛ばす
    pub out: OutFormat,        // Rgba8 | Rgba16 | Bgra8Premul
}

pub fn render(state: &DocState, req: &RenderRequest, cancel: &AtomicBool) -> Result<Image, Error>;
```

- 出力の大きさは `(ceil(region.width · scale), ceil(region.height · scale))`、それぞれ 1 以上。
- 出力ピクセル `(i, j)` の中心は、キャンバスの点 `(region.x + (i + 0.5)/scale, region.y + (j + 0.5)/scale)` に対応する。
- `region` はキャンバスの外にはみ出してよい。レンダラーはフレームで切り取らない: キャンバスの外でも、レイヤーの画素があればそれを描き、
  無ければ透明(RGBA すべて 0)。書き出しなどはキャンバスの範囲だけを `region` にする。切り抜きツールと水平化ツールの表示(05 §6.3)はこれを使ってキャンバスの外を見せる。
- `Bgra8Premul` は Direct2D に渡すための形式(`Image` ではなく `Vec<u8>` を返す別関数 `render_bgra` として実装してよい)。
- `cancel` が真になったら `Cancelled` を返す。バンド(§2)の開始ごとに確認する。
- 拡大表示(ズーム > 100%)は呼び出し側が `scale = 1` の結果を引き伸ばす。レンダラーは拡大しない。

## 2. 処理の単位(バンド)

出力を 128 行ずつの帯(バンド)に分け、`rayon` で並列に処理する。各バンドは独立に、
下のレイヤーから順に全工程を行う。空間フィルタ(シャープ、ノイズ除去、局所 2 値化)のために、
バンドは上下左右に余白 `pad` を付けて計算し、最後に余白を捨てる。

```
pad = ceil(バンド内で使う空間フィルタの半径 [出力 px] の**合計**) + 2
      # 可視の全レイヤーについて、有効なノイズ除去・シャープ・局所 2 値化の半径を足し合わせる
      # (フィルタは連鎖するので、最大値ではなく合計が必要)
```

空間フィルタは、近傍の画素を**アルファで重み付け**して読む(アルファ 0 の画素は寄与しない。
窓の平均は `Σ(値·α) / Σα`)。透明部分の未定義な色が縁に混ざるのを防ぐ。

作業バッファは f32 の RGBA(乗算済みアルファ)、値域は名目 0..1(途中で範囲外に出てよい。§4 の各段で丸める箇所を明記)。

## 3. レイヤーの合成

バンドごとに次を行う。`acc` は合成結果(初期値は透明)。

```
for layer in 下から上:
    if !layer.visible or layer.opacity == 0: continue
    match layer.kind:
        Image:
            buf = resample(layer)                     # §3.1
            if req.adjustments: buf = adjust(buf, layer.adjust)   # §4
            acc = blend(acc, buf, layer.blend, layer.opacity)     # §3.2
        Adjustment:
            if !req.adjustments: continue
            adj = adjust(acc, layer.adjust)
            acc = lerp(acc, adj, layer.opacity)       # blend は無視する(常に Normal)。アルファは変えない
```

### 3.1 再サンプリング

出力ピクセルの中心 → キャンバスの点 → ベース空間(01 §4.1)→ レイヤー空間(01 §4.2 の逆写像)と写し、
レイヤー画像を補間して読む。写像は全体でアフィンなので、バンドごとに 2×3 行列を 1 つ作って使う。

- **縮小率**: `s` = 出力 1px がレイヤー何 px に当たるかの逆数(= `scale × sqrt(|scale_x · scale_y|)`)。
- **ミップの選択**: `level = clamp(floor(log2(1 / s)), 0, 最大レベル)`。`s >= 1` なら 0。
- **補間**:
  - `Preview`: 選んだミップでバイリニア。
  - `Final`: 選んだミップで Catmull-Rom のバイキュービック(4×4 タップ)。アルファを 0..1 に、乗算済みの色を 0..アルファ に丸める(バイキュービックの行き過ぎ対策)。
- **境界**: 画像の外は透明として読む。色は乗算済みアルファで補間する(縁が自然にぼける)。
- **画素が 1 対 1 に対応する場合**: 写像が整数の平行移動、90 度単位の回転、反転の組み合わせで、
  出力ピクセルの中心がレイヤーのピクセルの中心にちょうど重なる場合、`Final` の結果は元の画素と
  **ビット単位で一致**しなければならない(テストで確認する)。座標計算を f64 で行い、01 §5 のとおり
  90 度の倍数で厳密な `sin`/`cos` を使えば補間の重みが 0 と 1 になり自然に満たされるが、
  この場合を検出して補間を省く近道を入れてもよい(推奨)。
- **透明な画素**: アルファ 0 の画素の出力は常に `(0, 0, 0, 0)` とする(元画像がアルファ 0 で色を持っていても捨てる)。
- 画素値の正規化: 8 bit は `v / 255`、16 bit は `v / 65535`。`Gray*` は `r = g = b = v`、アルファ 1。

### 3.2 ブレンド

`cb` = 下(acc)、`cs` = 上(buf)、いずれもストレートアルファに戻した色。`αb`、`αs` はアルファ、`αs' = αs · opacity`。

```
B(cb, cs) =
  Normal:      cs
  Multiply:    cb · cs
  Screen:      cb + cs − cb · cs
  Overlay:     cb <= 0.5 ? 2·cb·cs : 1 − 2·(1 − cb)·(1 − cs)
  Darken:      min(cb, cs)
  Lighten:     max(cb, cs)
  Difference:  |cb − cs|

混合色   cm = (1 − αb) · cs + αb · B(cb, cs)
出力α    αo = αs' + αb · (1 − αs')
出力色   co = (αs' · cm + (1 − αs') · αb · cb) / αo        (αo = 0 のときは 0)
```

ブレンドの計算は sRGB の符号化値のまま行う(リニアに変換しない)。色は 0..1 に丸めてから計算する。

## 4. 調整パイプライン

`adjust(buf, a)` は、乗算済みアルファを解いた色 `(r, g, b)` に対して、以下を**この順序で**適用し、
最後にアルファを掛け直す。アルファ 0 の画素は飛ばす。`a.is_identity()` なら何もしない。
各段は、その段のパラメータが既定値なら飛ばす。どの段も入出力が 0..1 に収まるので、飛ばしても結果は変わらない。

輝度は常に `Y(r, g, b) = 0.2126 r + 0.7152 g + 0.0722 b`(符号化値に対して計算)。

sRGB の変換:

```
to_linear(v)  = v <= 0.04045   ? v / 12.92          : ((v + 0.055) / 1.055)^2.4
to_encoded(l) = l <= 0.0031308 ? l · 12.92          : 1.055 · l^(1/2.4) − 0.055
```

### 段 1: ノイズ除去(空間)

`denoise > 0` のとき。バイラテラルフィルタ。

```
半径      r = max(1, round(2 · scale_px))      # scale_px = req.scale。出力 px
空間 σ    σs = r / 2
色差 σ    σr = 0.02 + 0.10 · denoise / 100
重み      w = exp(−d² / (2σs²)) · exp(−‖Δrgb‖² / (2σr²))
```

`r · 2 + 1` 四方の窓で、中心画素との RGB のユークリッド距離を色差に使う。
`2 · scale_px < 0.5`(十分に縮小されている)なら飛ばす。

### 段 2: 露出・色温度・色かぶり(リニア光)

`exposure`、`temperature`、`tint` のどれかが 0 でないとき。

```
t = temperature / 100;  g = tint / 100
gr = 2^(0.4 t);  gb = 2^(−0.4 t);  gg = 2^(−0.4 g)
n  = 0.2126 gr + 0.7152 gg + 0.0722 gb
k  = 2^exposure / n
(r, g, b) = clamp01( to_encoded( to_linear(clamp01(r, g, b)) · (gr, gg, gb) · k ) )
```

### 段 3: レベル

```
v = clamp01( (v − black_point) / (white_point − black_point) )
v = v^(1 / gamma)
```

### 段 4: 明るさ

```
v = clamp01(v)^(2^(−brightness / 100))
```

黒と白は動かさず、中間調を持ち上げる/下げる。

### 段 5: コントラスト

```
k = 2^(2 · contrast / 100)            # −100 → 0.25、+100 → 4
v = clamp01( 0.5 + (v − 0.5) · k )
```

### 段 6: ハイライト・シャドウ

```
L  = clamp01(Y(r, g, b))
ws = L · (1 − L)³ / 0.10546875        # L = 0.25 で 1
wh = (1 − L) · L³ / 0.10546875        # L = 0.75 で 1
d  = 0.25 · (shadows · ws + highlights · wh) / 100
(r, g, b) = clamp01( (r, g, b) + d )
```

### 段 7: 自然な彩度・彩度

```
L = Y(r, g, b)
m = max(r, g, b) − min(r, g, b)
f = (1 + saturation / 100) · (1 + (vibrance / 100) · (1 − m))
(r, g, b) = clamp01( L + ((r, g, b) − L) · max(f, 0) )
```

### 段 8: 色相

RGB の灰色軸まわりに `h = hue` 度回す。`c = cos h`、`s = sin h`。

```
M = c · I  +  ((1 − c) / 3) · J  +  (s / √3) · K

I = 単位行列、 J = 全要素 1 の 3×3 行列、
K = |  0  −1   1 |
    |  1   0  −1 |
    | −1   1   0 |

(r, g, b) = clamp01( M · (r, g, b) )
```

### 段 9: グレースケール・反転

```
grayscale:  r = g = b = Y(r, g, b)
invert:     v = 1 − v
```

### 段 10: シャープ(空間)

`sharpen > 0` のとき。アンシャープマスク。

```
σ      = 1.0 · scale_px                  # 出力 px。σ < 0.3 なら飛ばす
amount = 1.5 · sharpen / 100
blur   = ガウスぼかし(σ)(分離型、半径 ceil(3σ))
v      = clamp01( v + amount · (v − blur) )
```

### 段 11: 2 値化

`binarize.enabled` のとき。`L = Y(r, g, b)`(0..1)。

```
Fixed:     T = threshold / 255
Adaptive:  T = mean(L, 半径 radius · scale_px の正方形窓) − offset / 255
           # 窓の平均は積分画像か分離型の箱型フィルタで求める。窓の半径は最小 1px
w = softness / 100 · 0.2
out = (w == 0) ? (L >= T ? 1 : 0) : smoothstep(T − w/2, T + w/2, L)
r = g = b = out
```

`smoothstep(a, b, x) = t²(3 − 2t)`、`t = clamp01((x − a) / (b − a))`。

**縮小表示での扱い**: `Preview` かつ `scale <= 0.5` かつ 2 値化が有効なレイヤーがある場合、
そのバンドは 2 倍の解像度(`2 · scale`)で全工程を計算してから 2×2 平均で縮める
(細い線が消えたりモアレが出るのを抑える)。`scale > 0.5` のときと `Final` は、指定の `scale` でそのまま計算する。

### 4.1 実装上の注意

- まず数式どおりに素直に実装し、テストを通す。そのあとで、段 3〜5 と 9(チャンネルごとの点演算)を
  1D LUT にまとめる、段 2 の `to_linear`/`to_encoded` を LUT にする、といった最適化を行ってよい。
  最適化後の結果は、素直な実装との差が 8 bit 換算で 1 以内でなければならない
  (素直な実装を `#[cfg(test)]` の参照実装として残し、ランダム入力で比較するテストを置く)。
- 調整レイヤーに空間フィルタ(段 1、10、局所 2 値化)がある場合も同じ手順で `acc` に適用する。

## 5. 出力への変換

バンドの結果(乗算済み f32)を出力形式に変換する。

- `Rgba8` / `Rgba16`: アルファを解き、`round(clamp01(v) · 255)` または `· 65535`。
- `Bgra8Premul`: 乗算済みのまま 8 bit に丸め、B, G, R, A の順に並べる。

ディザリングはしない。

## 6. 性能の目安

8 コア程度の CPU で、調整が数個有効な 1 レイヤーのドキュメントに対して:

| 場面 | 目安 |
|------|------|
| プレビュー 1920×1080、`Preview` | 16 ms 以内 |
| プレビュー 3840×2160、`Preview` | 50 ms 以内 |
| 書き出し 3500 万画素、`Final` | 1.5 秒以内 |

届かない場合は §4.1 の LUT 化を先に行う。`criterion` のベンチを `crates/pettan-core/benches/render.rs` に置く。

## 7. 書き出し

`export` ジョブは次を行う。

1. `render(state, region = キャンバス全体, scale = 1, Final, adjustments = true)`。
   出力は、形式が PNG/TIFF で、`bit_depth = 16` か、`bit_depth = auto` かつ可視の画像レイヤーに 16 bit のものがあるなら `Rgba16`、
   それ以外は `Rgba8`(`bit_depth = 8` なら 16 bit のレイヤーがあっても 8 bit でレンダリングする)。
2. 画素を走査して性質を調べる: `opaque`(全画素のアルファが最大)、`gray`(全画素で R = G = B)、
   `bilevel`(`gray` かつ全画素が 0 か最大値)。
3. 保存する画素形式を決める。

| 形式 | `bit_depth` | 保存形式 |
|------|-------------|----------|
| JPEG | `auto` / 8 | `background` と合成して不透明にし、`gray` ならグレー 8 bit、そうでなければ RGB 8 bit |
| JPEG | 1 / 16 | `invalid_argument` |
| PNG / TIFF | `auto` | `bilevel` かつ `opaque` → 1 bit。`gray` かつ `opaque` → グレー(8 または 16)。`opaque` → RGB。それ以外 → RGBA |
| PNG / TIFF | 1 | `opaque` でなければ `background` と合成。輝度 0.5 以上を白として 1 bit にする |
| PNG / TIFF | 8 / 16 | 指定の深度で、`auto` と同じ規則(1 bit にはしない) |

4. 画素を保存形式に詰め直して `EncodeBuffer` を作り(変換はコアが行う)、`Codec::encode_file` で書く。一時ファイル(同じフォルダの `.{name}.pettan-tmp`)に書いてから改名する。
   `overwrite = false` で既存ファイルがあれば、レンダリングの前に `file_exists` を返す。
   - **書き出し先のフォルダーは作らない**。レンダリングの前に、`path` の親フォルダーが存在してフォルダーであることを確かめ、
     無ければ `io`「書き出し先のフォルダーがありません: {フォルダー}。フォルダーを作るか、パスを確かめてください」、
     ファイルなら `io`「書き出し先のフォルダーがファイルになっています: {フォルダー}。パスを確かめてください」を返す
     (`overwrite` によらない)。打ち間違えたパスに黙ってフォルダーを作ると、書き出したファイルを見失うため。
     コードは `io`(`invalid_argument` はパスの書き方の誤りに使う。`not_found` はドキュメントや開くファイルが無いときに使う)。
   - 一時ファイルの名前は利用者に見せない。書き込みと改名で起きたエラーは、メッセージの一時ファイルのパスを `path` に置き換え、
     `not_found` は `io` にして返す。失敗したら一時ファイルを消す。
5. DPI と ICC プロファイルを付ける。TIFF の圧縮は 1 bit なら CCITT G4、それ以外は LZW。JPEG の品質は `quality`(1..=100)。

EXIF の引き継ぎは Windows 実装側の責務([05-app-shell.md](05-app-shell.md) §9)。

## 8. コーデック

```rust
pub enum FileFormat { Jpeg, Png, Tiff, Bmp, Webp, Heif, Raw, Other }

pub struct Decoded {
    pub image: Image,
    pub dpi: (f64, f64),
    pub icc: Option<Vec<u8>>,
    pub format: FileFormat,
}

pub struct EncodeOptions {
    pub format: FileFormat,            // Jpeg | Png | Tiff
    pub quality: u8,                   // JPEG のみ
    pub dpi: (f64, f64),
    pub icc: Option<Arc<[u8]>>,
    pub metadata_from: Option<PathBuf>,   // EXIF を引き継ぐ元ファイル(対応する実装のみ使う)
}

pub enum EncodePixel { Bilevel, Gray8, Gray16, Rgb8, Rgb16, Rgba8, Rgba16 }

/// エンコーダーに渡す画素。コアが保存形式に変換済み(アルファの除去、背景との合成、グレー化)。
pub struct EncodeBuffer {
    pub width: u32, pub height: u32,
    pub pixel: EncodePixel,
    pub data: Vec<u8>,     // 行優先、パディングなし。Bilevel は 1 画素 1 バイト(0 か 255)で渡し、1 bit への詰め込みはコーデックが行う
}

pub trait Codec: Send + Sync {
    fn decode_file(&self, path: &Path) -> Result<Decoded, Error>;
    fn encode_file(&self, buf: &EncodeBuffer, opts: &EncodeOptions, path: &Path) -> Result<u64, Error>;  // 書いたバイト数
    fn encode_memory(&self, buf: &EncodeBuffer, opts: &EncodeOptions) -> Result<Vec<u8>, Error>;
}
```

- `decode_file` は EXIF の向きを適用済みの画像を返す。
- 実装は 2 つ。
  - `ImageCrateCodec`(`pettan-core`、feature `image-codec`): `image` クレートによる実装。
    テストとヘッドレスサーバー用。JPEG/PNG/TIFF の読み書きができれば十分で、ICC と EXIF は無視してよい。
    1 bit の書き出しは 8 bit グレーで代用してよい(応答の `bit_depth` には実際に書いた深度を入れる)。
  - `WicCodec`(`pettan-app`): [05-app-shell.md](05-app-shell.md) §9。
- `encode_memory` は `get_preview` が使う(JPEG、品質 85、`Rgb8`)。

## 9. プレビュー画像(`get_preview`)

1. `region` 省略時はキャンバス全体。指定時はキャンバスとの共通部分に切り詰める(空なら `invalid_argument`)。
2. `scale = min(1, max_size / max(region.width, region.height))`。
3. `render(Preview 品質, out = Rgba8, adjustments = 引数)`。
4. 透明部分を市松模様(16 px 角、`#c8c8c8` と `#f0f0f0`)と合成する。
5. `overlay` を描き込む(`overlay.rs`)。
6. JPEG に符号化する。応答の `scale` は `1 / レンダリングの scale`(プレビュー 1px = キャンバス何 px)。

### 9.1 グリッド (`overlay = "grid"`)

- 間隔: キャンバス px で `1, 2, 5 × 10^n` の系列のうち、`region の長辺 / 間隔 <= 16` を満たす最小のもの。
- 線: キャンバス座標が間隔の倍数の位置に、幅 1px の線。色は `#00c8ff`、不透明度 70%。
  各線の両脇 1px を黒・不透明度 30% で縁取る(明暗どちらの背景でも見えるように)。
- ラベル: 各線のキャンバス座標(整数)を、縦線は上端、横線は左端に描く。
  5×7 のビットマップ数字フォント(`overlay.rs` に埋め込む。`0`〜`9` と `-`)を 2 倍に拡大し、
  黒の 1px 縁取り付きの白で描く。
  ラベルは左(上)から順に描き、直前に描いたラベルの端から 6px 以内に始まるものは描かない(線は描く)。

### 9.2 検出枠 (`overlay = "regions"`)

- 有効な検出結果の各領域を、幅 3px の線(`#ff3060`、外側に 1px の白縁)で描く。回転矩形の 4 辺を線分として描く。
- 矩形の中心に `index` を、同じビットマップフォントの 4 倍で描く(白文字、黒縁、背景に `#ff3060` の塗り)。
- 有効な検出結果がなければ `invalid_argument`。

線分の描画はアンチエイリアス付きで実装する(距離に基づく被覆率でよい)。

## 10. テスト

`crates/pettan-core/tests/` と各モジュールの単体テストで、少なくとも次を確認する。

| 対象 | 確認内容 |
|------|----------|
| フレーム写像 | 写像と逆写像の往復が `1e-9` 以内。`rotate(θ)` → `rotate(−θ)` で元に戻る(`keep`)。反転と回転の合成が 01 §5 の表どおり |
| 等倍レンダリング | 無編集のドキュメントの `Final` が元画像とビット一致(8 bit、16 bit、グレー、RGBA)。RGBA はアルファ 0 の画素を除いて比べ、アルファ 0 の画素は出力が全 0 であること |
| 90 度回転 | `rotate_90` を 4 回で元画像とビット一致。1 回の結果が画素の並べ替えと一致 |
| 切り抜き | 軸平行の整数矩形の `crop` が、元画像の部分配列とビット一致 |
| 回転の精度 | なめらかなテクスチャ(03 §6)を `rotate(θ, expand)` して `Final` でレンダリングし、その結果を**新しい画像として**別のドキュメントにして `rotate(−θ, expand)` でレンダリングする。元画像と重なる中央部(各辺 20% を除く)の平均絶対誤差が 8 bit 換算で 2 以内(θ = 3、17、45 度) |
| `crop` モードの大きさ | 内接矩形の 4 隅が、元の画像の外形 `E` と `crop_bound` の内側にある(透明画素を含まない)。`+θ` → `−θ` で元の大きさに戻る。小さな回転を `N` 回行った大きさが、合計の角度で 1 回回した大きさと等しい(01 §5) |
| 各調整 | 既定値で恒等。代表値での出力を数式から手計算した期待値と比較(各段 3 点以上) |
| LUT 最適化 | 参照実装との差が 1 以内(ランダム画像 × ランダムなパラメータ 100 組) |
| ブレンド | 各モードの代表値。不透明度 0 で下のまま、Normal・不透明度 1・不透明画像で上のまま |
| 2 値化 | 固定: しきい値の前後で 0/1。局所: 照明むらのある合成画像で文字が残る。なめらかさ 0 で出力が 0 と最大値のみ |
| 書き出し | 往復(PNG で書いて読み直すと一致)。`bit_depth` の表のとおりの形式になる。既存ファイルを上書きしない |
| プレビュー | 大きさと `scale` が規則どおり。グリッドのラベル位置がキャンバス座標と一致 |
| バンド境界 | 空間フィルタを有効にして、バンド分割あり/なし(全体を 1 バンド)で結果が一致 |
