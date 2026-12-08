//! MCP tool definitions (spec 04 §4). Tool names equal the `type` of the command they run, and
//! the arguments are the command's fields, so a call is converted by adding `"type"`.
//!
//! Schemas avoid top-level `oneOf` / `anyOf` / `allOf`: some MCP clients reject them in
//! `inputSchema`. "Exactly one of" rules are stated in descriptions and checked by
//! `Command::validate`.

use crate::command::Command;
use crate::error::{Error, Result};
use crate::params::{self, ParamKind, PARAMS};
use serde_json::{json, Map, Value};

/// Names of the exposed tools, in `tools/list` order (spec 04 §4: 26 tools).
pub const TOOL_NAMES: [&str; 26] = [
    "list_documents",
    "open_image",
    "get_document_info",
    "activate_document",
    "close_document",
    "export",
    "get_preview",
    "detect_regions",
    "extract_regions",
    "estimate_skew",
    "rotate",
    "rotate_90",
    "flip",
    "crop",
    "auto_trim",
    "reset_frame",
    "set_adjustments",
    "reset_adjustments",
    "auto_adjust",
    "list_layers",
    "add_layer",
    "update_layer",
    "delete_layer",
    "select_layer",
    "undo",
    "redo",
];

pub fn is_tool(name: &str) -> bool {
    TOOL_NAMES.contains(&name)
}

/// Converts `tools/call` arguments into a command (spec 04 §4). Any mismatch with the schema is
/// `invalid_argument` with a message the model can act on.
pub fn to_command(name: &str, arguments: Option<&Value>) -> Result<Command> {
    if !is_tool(name) {
        return Err(Error::invalid(format!("不明なツールです: {name}")));
    }
    parse_arguments(name, arguments).map_err(|e| {
        // Command::from_json's generic prefix adds nothing once the tool is named.
        let detail = e
            .message
            .strip_prefix("コマンドの形式が正しくありません: ")
            .unwrap_or(&e.message);
        Error::new(e.code, format!("{name} の引数が正しくありません: {detail}"))
    })
}

fn parse_arguments(name: &str, arguments: Option<&Value>) -> Result<Command> {
    let mut args = match arguments {
        None | Some(Value::Null) => Map::new(),
        Some(Value::Object(m)) => m.clone(),
        Some(_) => return Err(Error::invalid("arguments にはオブジェクトを指定してください")),
    };
    // `type` is not an argument; letting it through would silently run another command.
    if args.contains_key("type") {
        return Err(Error::invalid(
            "type という引数はありません。ツールの inputSchema にある引数だけを指定してください",
        ));
    }
    args.insert("type".into(), Value::String(name.into()));
    Command::from_json(Value::Object(args))
}

/// The `tools` array of `tools/list`.
pub fn list() -> Vec<Value> {
    TOOL_NAMES
        .iter()
        .map(|name| {
            let (description, schema) = definition(name);
            json!({"name": name, "description": description, "inputSchema": schema})
        })
        .collect()
}

// ---- schema building blocks ----

fn object(props: Vec<(&str, Value)>, required: &[&str]) -> Value {
    let mut map = Map::new();
    for (k, v) in props {
        map.insert(k.to_string(), v);
    }
    let mut schema = json!({
        "type": "object",
        "properties": Value::Object(map),
        "additionalProperties": false,
    });
    if !required.is_empty() {
        schema["required"] = json!(required);
    }
    schema
}

fn number(description: &str) -> Value {
    json!({"type": "number", "description": description})
}

fn integer(description: &str) -> Value {
    json!({"type": "integer", "description": description})
}

fn string(description: &str) -> Value {
    json!({"type": "string", "description": description})
}

fn boolean(description: &str, default: bool) -> Value {
    json!({"type": "boolean", "description": description, "default": default})
}

fn enumeration(values: &[&str], default: Option<&str>, description: &str) -> Value {
    let mut v = json!({"type": "string", "enum": values, "description": description});
    if let Some(d) = default {
        v["default"] = json!(d);
    }
    v
}

fn document_id() -> (&'static str, Value) {
    (
        "document_id",
        json!({
            "type": "integer",
            "minimum": 0,
            "description": "対象のドキュメントの ID(list_documents で分かる)。省略するとアクティブなタブ。",
        }),
    )
}

fn layer_id_optional() -> (&'static str, Value) {
    (
        "layer_id",
        json!({
            "type": "integer",
            "minimum": 0,
            "description": "対象のレイヤーの ID(list_layers で分かる)。省略すると選択中のレイヤー。",
        }),
    )
}

fn layer_id_required() -> (&'static str, Value) {
    (
        "layer_id",
        json!({
            "type": "integer",
            "minimum": 0,
            "description": "対象のレイヤーの ID(list_layers で分かる)。",
        }),
    )
}

fn rect(description: &str) -> Value {
    let mut s = object(
        vec![
            ("x", number("左端の x(キャンバス px)")),
            ("y", number("上端の y(キャンバス px)")),
            ("width", number("幅(キャンバス px)")),
            ("height", number("高さ(キャンバス px)")),
        ],
        &["x", "y", "width", "height"],
    );
    s["description"] = json!(description);
    s
}

fn rot_rect(description: &str) -> Value {
    let mut s = object(
        vec![
            ("cx", number("中心の x(キャンバス px)")),
            ("cy", number("中心の y(キャンバス px)")),
            ("width", number("傾きを戻したときの幅(px)")),
            ("height", number("傾きを戻したときの高さ(px)")),
            ("angle", number("矩形の傾き(度、時計回りが正)")),
        ],
        &["cx", "cy", "width", "height", "angle"],
    );
    s["description"] = json!(description);
    s
}

fn background() -> Value {
    enumeration(
        &["auto", "light", "dark"],
        Some("auto"),
        "スキャナーの背景の明るさ。auto は自動判定、light は白っぽい背景、dark は黒っぽい背景。",
    )
}

fn skew_method() -> Value {
    enumeration(
        &["auto", "edges", "content"],
        Some("auto"),
        "推定の方法。edges は原稿の縁、content は文字列や罫線、auto は両方を試して確からしい方。",
    )
}

/// Japanese label of an adjustment parameter, for schema descriptions.
fn param_label(name: &str) -> &'static str {
    match name {
        "exposure" => "露出(EV)",
        "brightness" => "明るさ",
        "contrast" => "コントラスト",
        "highlights" => "ハイライト(明るい部分の明るさ)",
        "shadows" => "シャドウ(暗い部分の明るさ)",
        "black_point" => "黒点。入力のこの値以下を黒にする(0〜1。1/255 刻みが目安)",
        "white_point" => "白点。入力のこの値以上を白にする(0〜1。black_point より 1/255 以上大きく保たれる)",
        "gamma" => "ガンマ(1 より大きいと中間調が明るくなる)",
        "temperature" => "色温度(正で暖色、負で寒色)",
        "tint" => "色かぶり補正(正でマゼンタ、負でグリーン)",
        "saturation" => "彩度",
        "vibrance" => "自然な彩度(彩度の低い色ほど強く効く)",
        "hue" => "色相の回転(度)",
        "sharpen" => "シャープ",
        "denoise" => "ノイズ除去",
        "grayscale" => "グレースケールにする",
        "invert" => "階調を反転する",
        "binarize.enabled" => "2 値化(白黒)する",
        "binarize.method" => "2 値化の方法。fixed は threshold で固定、adaptive は周囲の平均の明るさとの比較",
        "binarize.threshold" => "2 値化のしきい値(0〜255。fixed のとき)",
        "binarize.radius" => "周囲の平均を取る半径(キャンバス px。adaptive のとき)",
        "binarize.offset" => "周囲の平均からのずれ(adaptive のとき。大きいほど白が増える)",
        "binarize.softness" => "白と黒の境目のぼかし",
        _ => "調整パラメータ",
    }
}

fn param_schema(spec: &params::ParamSpec) -> Value {
    let label = param_label(spec.name);
    match spec.kind {
        ParamKind::Number => json!({
            "type": "number",
            "minimum": params::f32_json(spec.min),
            "maximum": params::f32_json(spec.max),
            "default": params::f32_json(spec.default),
            "description": format!(
                "{label}。範囲 {}〜{}(範囲外は丸める)、既定 {}。",
                spec.min, spec.max, spec.default
            ),
        }),
        ParamKind::Bool => boolean(&format!("{label}。既定 false。"), false),
        ParamKind::Enum(values) => enumeration(
            values,
            values.get(spec.default as usize).copied(),
            &format!("{label}。"),
        ),
    }
}

/// `set_adjustments.values`: every parameter of spec 01 §6 with its range; `binarize.*` nested.
fn adjustment_values() -> Value {
    let mut top = Vec::new();
    let mut bin = Vec::new();
    for spec in PARAMS {
        match spec.name.strip_prefix("binarize.") {
            Some(sub) => bin.push((sub, param_schema(spec))),
            None => top.push((spec.name, param_schema(spec))),
        }
    }
    let mut b = object(bin, &[]);
    b["description"] = json!("2 値化の設定。指定した項目だけが変わる。");
    top.push(("binarize", b));
    let mut v = object(top, &[]);
    v["description"] = json!(
        "変える調整値だけを指定する部分オブジェクト。例: {\"contrast\": 20, \"binarize\": {\"enabled\": true}}。"
    );
    v
}

/// Description and `inputSchema` of each tool (spec 04 §4, §4.1).
fn definition(name: &str) -> (&'static str, Value) {
    let doc = document_id;
    match name {
        "list_documents" => (
            "開いているドキュメント(タブ)の一覧を返す。",
            object(vec![], &[]),
        ),
        "open_image" => (
            "画像ファイルを新しいタブで開き、アクティブにする。path は絶対パス。",
            object(
                vec![("path", string("開く画像ファイルの絶対パス(JPEG、PNG、TIFF など)。"))],
                &["path"],
            ),
        ),
        "get_document_info" => (
            "ドキュメントの大きさ、DPI、レイヤー、調整値、検出結果を返す。",
            object(vec![doc()], &[]),
        ),
        "activate_document" => (
            "指定したドキュメントのタブを前面に出す。",
            object(
                vec![(
                    "document_id",
                    json!({
                        "type": "integer",
                        "minimum": 0,
                        "description": "前面に出すドキュメントの ID(list_documents で分かる)。",
                    }),
                )],
                &["document_id"],
            ),
        ),
        "close_document" => (
            "ドキュメントを閉じる。未保存の変更がある場合は discard: true が必要。",
            object(
                vec![
                    doc(),
                    (
                        "discard",
                        boolean("true なら未保存の変更を破棄して閉じる。既定 false。", false),
                    ),
                ],
                &[],
            ),
        ),
        "export" => (
            "現在の編集結果を画像ファイルに書き出す。形式は拡張子(jpg / png / tif)から決まる。既存ファイルは overwrite: true のときだけ上書きする。書き出し先のフォルダーは作らないので、既にあるフォルダーを指定する。",
            object(
                vec![
                    doc(),
                    ("path", string("書き出し先の絶対パス。拡張子は .jpg / .jpeg / .png / .tif / .tiff。")),
                    (
                        "format",
                        enumeration(
                            &["jpeg", "png", "tiff"],
                            None,
                            "保存形式。省略すると path の拡張子から決める。",
                        ),
                    ),
                    (
                        "quality",
                        json!({
                            "type": "integer", "minimum": 1, "maximum": 100, "default": 92,
                            "description": "JPEG の品質(1〜100)。既定 92。範囲外はエラー。",
                        }),
                    ),
                    (
                        "bit_depth",
                        json!({
                            "enum": ["auto", 1, 8, 16], "default": "auto",
                            "description": "1 チャンネルあたりのビット数。\"auto\" は内容から決める(白黒だけなら 1 bit、16 bit の画像を含めば 16 bit)。1 は白黒 2 値(PNG / TIFF)、16 は PNG / TIFF のみ。JPEG は auto か 8。",
                        }),
                    ),
                    (
                        "overwrite",
                        boolean("true なら既存のファイルを上書きする。既定 false(既存ならエラー)。", false),
                    ),
                    (
                        "background",
                        json!({
                            "type": "string", "pattern": "^#[0-9a-fA-F]{6}$", "default": "#ffffff",
                            "description": "透明な部分を埋める色(#rrggbb)。アルファを持てない JPEG で使う。既定 \"#ffffff\"。",
                        }),
                    ),
                ],
                &["path"],
            ),
        ),
        "get_preview" => (
            "現在の編集結果を縮小した画像で返す。overlay: \"grid\" で座標の目盛りを、\"regions\" で直近の検出結果の枠と番号を重ねる。region でキャンバスの一部を拡大できる。応答の scale はプレビュー 1px がキャンバス何 px に当たるか。",
            object(
                vec![
                    doc(),
                    (
                        "max_size",
                        json!({
                            "type": "integer", "minimum": 64, "maximum": 4096, "default": 1568,
                            "description": "プレビュー画像の長辺の上限(px)。64〜4096 に丸める。既定 1568。",
                        }),
                    ),
                    ("region", rect("写すキャンバス上の範囲。省略するとキャンバス全体。細部を拡大して見るときに使う。")),
                    (
                        "overlay",
                        enumeration(
                            &["none", "grid", "regions"],
                            Some("none"),
                            "重ねる情報。none はなし、grid はキャンバス座標の目盛り、regions は直近の detect_regions の枠と番号。",
                        ),
                    ),
                    (
                        "adjustments",
                        boolean("false なら調整をすべて無効にした状態(補正前)を返す。既定 true。", true),
                    ),
                ],
                &[],
            ),
        ),
        "detect_regions" => (
            "スキャン画像の中の原稿(写真や書類)を検出し、傾きを含む矩形の一覧を返す。画像は変更しない。結果は get_preview(overlay: \"regions\") で確認できる。",
            object(
                vec![
                    doc(),
                    ("background", background()),
                    (
                        "min_area_ratio",
                        json!({
                            "type": "number", "minimum": 0, "maximum": 1, "default": 0.005,
                            "description": "原稿とみなす最小の面積(キャンバスの面積に対する比)。既定 0.005。",
                        }),
                    ),
                    (
                        "max_regions",
                        json!({
                            "type": "integer", "minimum": 1, "default": 32,
                            "description": "返す領域の最大数(面積の大きい順)。既定 32。",
                        }),
                    ),
                ],
                &[],
            ),
        ),
        "extract_regions" => (
            "回転矩形ごとに、傾きを補正して切り抜いた新しいドキュメントを作る。元のドキュメントは変更しない。regions も indices も省略すると、直近の detect_regions の全領域を使う。",
            object(
                vec![
                    doc(),
                    (
                        "regions",
                        json!({
                            "type": "array",
                            "items": rot_rect("切り出す範囲(キャンバス座標の回転矩形)。"),
                            "description": "切り出す回転矩形の一覧。indices と同時には指定できない。",
                        }),
                    ),
                    (
                        "indices",
                        json!({
                            "type": "array",
                            "items": {"type": "integer", "minimum": 1, "description": "detect_regions の結果の index(1 始まり)。"},
                            "description": "直近の detect_regions の結果から使う領域の index。regions と同時には指定できない。",
                        }),
                    ),
                    (
                        "margin",
                        json!({
                            "type": "number", "default": 0,
                            "description": "各辺を広げる幅(キャンバス px)。負なら内側に縮める。既定 0。",
                        }),
                    ),
                ],
                &[],
            ),
        ),
        "estimate_skew" => (
            "画像の傾きを推定する。correction_angle を rotate に渡すと水平になる。method: \"edges\" は原稿の縁、\"content\" は文字列や罫線から求める。",
            object(vec![doc(), ("method", skew_method())], &[]),
        ),
        "rotate" => (
            "画像を時計回りに angle 度回す。mode: \"expand\" は全体が収まるようにキャンバスを広げる、\"crop\" は余白が出ない最大の範囲に切る、\"keep\" は大きさを変えない。",
            object(
                vec![
                    doc(),
                    ("angle", number("回す角度(度、時計回りが正)。")),
                    (
                        "mode",
                        enumeration(
                            &["expand", "crop", "keep"],
                            Some("expand"),
                            "回した後のキャンバスの大きさ。expand は全体が収まるように広げる、crop は余白が出ない最大の範囲に切る、keep は変えない。",
                        ),
                    ),
                ],
                &["angle"],
            ),
        ),
        "rotate_90" => (
            "90 度単位で回す。",
            object(
                vec![
                    doc(),
                    (
                        "direction",
                        enumeration(
                            &["cw", "ccw", "180"],
                            None,
                            "cw は時計回りに 90 度、ccw は反時計回りに 90 度、180 は 180 度。",
                        ),
                    ),
                ],
                &["direction"],
            ),
        ),
        "flip" => (
            "左右または上下に反転する。",
            object(
                vec![
                    doc(),
                    (
                        "axis",
                        enumeration(&["horizontal", "vertical"], None, "horizontal は左右、vertical は上下の反転。"),
                    ),
                ],
                &["axis"],
            ),
        ),
        "crop" => (
            "キャンバスを切り抜く。rect(軸平行)か rotated_rect(傾き付き。切り抜きと同時に傾きを補正する)のどちらかを指定する。",
            object(
                vec![
                    doc(),
                    ("rect", rect("軸平行の切り抜き範囲(キャンバス座標)。rotated_rect と同時には指定できない。")),
                    (
                        "rotated_rect",
                        rot_rect("傾き付きの切り抜き範囲(キャンバス座標)。切り抜いた結果は傾きが補正される。rect と同時には指定できない。"),
                    ),
                ],
                &[],
            ),
        ),
        "auto_trim" => (
            "周囲の均一な余白を取り除く。",
            object(vec![doc(), ("background", background())], &[]),
        ),
        "reset_frame" => (
            "回転と切り抜きをすべて取り消し、元の画像全体に戻す。",
            object(vec![doc()], &[]),
        ),
        "set_adjustments" => (
            "明るさ、コントラストなどの調整値を設定する。values に指定した項目だけが変わる。",
            object(vec![doc(), layer_id_optional(), ("values", adjustment_values())], &["values"]),
        ),
        "reset_adjustments" => (
            "調整値を既定値に戻す。params を省略すると全項目。",
            object(
                vec![
                    doc(),
                    layer_id_optional(),
                    (
                        "params",
                        json!({
                            "type": "array",
                            "items": {
                                "type": "string",
                                "enum": PARAMS.iter().map(|p| p.name).collect::<Vec<_>>(),
                                "description": "パラメータ名。2 値化の項目は binarize.threshold のようにドットでつなぐ。",
                            },
                            "description": "既定値に戻すパラメータの名前。省略すると全項目。",
                        }),
                    ),
                ],
                &[],
            ),
        ),
        "auto_adjust" => (
            "調整値を自動で設定する。kind: \"levels\"(黒点と白点)、\"white_balance\"(紙の白を基準に色かぶりを取る)、\"threshold\"(2 値化のしきい値)。",
            object(
                vec![
                    doc(),
                    layer_id_optional(),
                    (
                        "kind",
                        enumeration(
                            &["levels", "white_balance", "threshold"],
                            None,
                            "levels は black_point と white_point、white_balance は temperature と tint、threshold は 2 値化を有効にしてしきい値を設定する。",
                        ),
                    ),
                ],
                &["kind"],
            ),
        ),
        "list_layers" => (
            "レイヤーの一覧を返す(上から下の順)。",
            object(vec![doc()], &[]),
        ),
        "add_layer" => (
            "レイヤーを追加する。kind: \"image\" は path の画像を重ねる、\"adjustment\" は下のレイヤー全体に調整を掛けるレイヤー。",
            object(
                vec![
                    doc(),
                    (
                        "kind",
                        enumeration(
                            &["image", "adjustment"],
                            None,
                            "image は画像ファイルを重ねるレイヤー(path が必要)、adjustment は下のレイヤー全体に調整を掛けるレイヤー。",
                        ),
                    ),
                    ("path", string("kind が image のときに重ねる画像ファイルの絶対パス。")),
                    ("name", string("レイヤー名。省略すると、画像はファイル名、調整レイヤーは「調整 n」。")),
                    (
                        "index",
                        integer("挿入する位置。下から数えた 0 始まり(0 が最下層)。範囲外は丸める。省略すると最上層。"),
                    ),
                ],
                &["kind"],
            ),
        ),
        "update_layer" => (
            "レイヤーの名前、表示、不透明度、合成モード、位置・回転・拡縮、順序を変える。transform の値は、回転や切り抜きを行う前の元画像の座標系(ベース空間)で表す。現在の値は list_layers で読める。",
            object(
                vec![
                    doc(),
                    layer_id_required(),
                    ("name", string("新しいレイヤー名(空にはできない)。")),
                    ("visible", json!({"type": "boolean", "description": "表示するか。"})),
                    (
                        "opacity",
                        json!({
                            "type": "number", "minimum": 0, "maximum": 1,
                            "description": "不透明度(0〜1。範囲外は丸める)。",
                        }),
                    ),
                    (
                        "blend",
                        enumeration(
                            &["normal", "multiply", "screen", "overlay", "darken", "lighten", "difference"],
                            None,
                            "合成モード。normal(通常)、multiply(乗算)、screen(スクリーン)、overlay(オーバーレイ)、darken(比較・暗)、lighten(比較・明)、difference(差の絶対値)。",
                        ),
                    ),
                    (
                        "transform",
                        {
                            let mut t = object(
                                vec![
                                    ("tx", number("x 方向の移動量(ベース空間の px)。")),
                                    ("ty", number("y 方向の移動量(ベース空間の px)。")),
                                    ("rotation", number("回転(度、時計回りが正)。")),
                                    ("scale_x", number("横の倍率(負で左右反転)。")),
                                    ("scale_y", number("縦の倍率(負で上下反転)。")),
                                ],
                                &[],
                            );
                            t["description"] =
                                json!("画像レイヤーの配置。指定した項目だけが変わる。調整レイヤーには指定できない。");
                            t
                        },
                    ),
                    (
                        "index",
                        integer("新しい位置。下から数えた 0 始まり(0 が最下層)。範囲外は丸める。"),
                    ),
                ],
                &["layer_id"],
            ),
        ),
        "delete_layer" => (
            "レイヤーを削除する。",
            object(vec![doc(), layer_id_required()], &["layer_id"]),
        ),
        "select_layer" => (
            "調整の対象になるレイヤーを選ぶ。",
            object(vec![doc(), layer_id_required()], &["layer_id"]),
        ),
        "undo" => ("直前の編集を取り消す。", object(vec![doc()], &[])),
        "redo" => ("取り消した編集をやり直す。", object(vec![doc()], &[])),
        // Unreachable for names in TOOL_NAMES (checked by tests); an empty schema keeps it total.
        _ => ("", object(vec![], &[])),
    }
}
