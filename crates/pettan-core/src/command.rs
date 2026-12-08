//! The single command type shared by the GUI, MCP and Stream Deck (spec 01 §8–§9).

use crate::error::{Error, Result};
use crate::geom::{Rect, RotRect};
use crate::image::Image;
use crate::model::{BlendMode, DocId, LayerId};
use crate::ops::{Axis, Quarter, RotateMode, TransformPatch};
use serde::de::{self, Deserializer};
use serde::Deserialize;
use std::sync::Arc;

fn d_quality() -> u32 {
    92
}
fn d_background() -> String {
    "#ffffff".into()
}
fn d_jpeg() -> String {
    "jpeg".into()
}
fn d_max_size() -> u32 {
    1568
}
fn d_true() -> bool {
    true
}
fn d_min_area() -> f64 {
    0.005
}
fn d_max_regions() -> u32 {
    32
}

/// `export.bit_depth`: `"auto"` or `1 | 8 | 16` (spec 01 §8.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum BitDepth {
    #[default]
    Auto,
    One,
    Eight,
    Sixteen,
}

impl<'de> Deserialize<'de> for BitDepth {
    fn deserialize<D: Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        match serde_json::Value::deserialize(d)? {
            serde_json::Value::String(s) if s == "auto" => Ok(BitDepth::Auto),
            serde_json::Value::Number(n) => match n.as_u64() {
                Some(1) => Ok(BitDepth::One),
                Some(8) => Ok(BitDepth::Eight),
                Some(16) => Ok(BitDepth::Sixteen),
                _ => Err(de::Error::custom("bit_depth は \"auto\"、1、8、16 のどれかです")),
            },
            _ => Err(de::Error::custom("bit_depth は \"auto\"、1、8、16 のどれかです")),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Overlay {
    #[default]
    None,
    Grid,
    Regions,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Background {
    #[default]
    Auto,
    Light,
    Dark,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkewMethod {
    #[default]
    Auto,
    Edges,
    Content,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AutoAdjustKind {
    Levels,
    WhiteBalance,
    Threshold,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NewLayerKind {
    Image,
    Adjustment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabDirection {
    Next,
    Prev,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ZoomMode {
    Fit,
    Actual,
    In,
    Out,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tool {
    /// Pans the view; never changes the document (spec 05 §8.4). The default tool.
    Hand,
    Move,
    Crop,
    Straighten,
}

/// Every operation, whatever its entry point. JSON form: `{"type": "rotate", "angle": 3}`.
///
/// `document_id` is a field of each command that targets a document (not flattened, because
/// `flatten` cannot be combined with `deny_unknown_fields`; spec 01 §8.3).
#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    // ---- §9.1 documents ----
    OpenImage {
        path: String,
    },
    ListDocuments {},
    GetDocumentInfo {
        document_id: Option<DocId>,
    },
    ActivateDocument {
        document_id: DocId,
    },
    CloseDocument {
        document_id: Option<DocId>,
        #[serde(default)]
        discard: bool,
    },
    /// Moves a tab to `index` (0-based from the left, clamped). GUI tab dragging.
    MoveDocument {
        document_id: Option<DocId>,
        index: i64,
    },
    Export {
        document_id: Option<DocId>,
        path: String,
        format: Option<String>,
        #[serde(default = "d_quality")]
        quality: u32,
        #[serde(default)]
        bit_depth: BitDepth,
        #[serde(default)]
        overwrite: bool,
        #[serde(default = "d_background")]
        background: String,
    },
    ExportQuick {
        document_id: Option<DocId>,
        #[serde(default = "d_jpeg")]
        format: String,
        #[serde(default = "d_quality")]
        quality: u32,
    },
    GetPreview {
        document_id: Option<DocId>,
        #[serde(default = "d_max_size")]
        max_size: u32,
        region: Option<Rect>,
        #[serde(default)]
        overlay: Overlay,
        #[serde(default = "d_true")]
        adjustments: bool,
    },

    // ---- §9.2 geometry ----
    DetectRegions {
        document_id: Option<DocId>,
        #[serde(default)]
        background: Background,
        #[serde(default = "d_min_area")]
        min_area_ratio: f64,
        #[serde(default = "d_max_regions")]
        max_regions: u32,
    },
    ExtractRegions {
        document_id: Option<DocId>,
        regions: Option<Vec<RotRect>>,
        indices: Option<Vec<u32>>,
        #[serde(default)]
        margin: f64,
    },
    EstimateSkew {
        document_id: Option<DocId>,
        #[serde(default)]
        method: SkewMethod,
    },
    Rotate {
        document_id: Option<DocId>,
        angle: f64,
        #[serde(default)]
        mode: RotateMode,
    },
    NudgeAngle {
        document_id: Option<DocId>,
        delta: f64,
    },
    #[serde(rename = "rotate_90")]
    Rotate90 {
        document_id: Option<DocId>,
        direction: Quarter,
    },
    Flip {
        document_id: Option<DocId>,
        axis: Axis,
    },
    Crop {
        document_id: Option<DocId>,
        rect: Option<Rect>,
        rotated_rect: Option<RotRect>,
    },
    AutoTrim {
        document_id: Option<DocId>,
        #[serde(default)]
        background: Background,
    },
    ResetFrame {
        document_id: Option<DocId>,
    },
    ResetAngle {
        document_id: Option<DocId>,
    },
    AutoStraighten {
        document_id: Option<DocId>,
        #[serde(default)]
        method: SkewMethod,
    },
    AutoExtract {
        document_id: Option<DocId>,
    },

    // ---- §9.3 adjustments ----
    SetAdjustments {
        document_id: Option<DocId>,
        layer_id: Option<LayerId>,
        values: serde_json::Value,
    },
    NudgeAdjustment {
        document_id: Option<DocId>,
        layer_id: Option<LayerId>,
        param: String,
        delta: f32,
    },
    ResetAdjustments {
        document_id: Option<DocId>,
        layer_id: Option<LayerId>,
        params: Option<Vec<String>>,
    },
    AutoAdjust {
        document_id: Option<DocId>,
        layer_id: Option<LayerId>,
        kind: AutoAdjustKind,
    },

    // ---- §9.4 layers ----
    ListLayers {
        document_id: Option<DocId>,
    },
    AddLayer {
        document_id: Option<DocId>,
        kind: NewLayerKind,
        path: Option<String>,
        name: Option<String>,
        index: Option<i64>,
    },
    UpdateLayer {
        document_id: Option<DocId>,
        layer_id: LayerId,
        name: Option<String>,
        visible: Option<bool>,
        opacity: Option<f32>,
        blend: Option<BlendMode>,
        transform: Option<TransformPatch>,
        index: Option<i64>,
    },
    DeleteLayer {
        document_id: Option<DocId>,
        layer_id: LayerId,
    },
    SelectLayer {
        document_id: Option<DocId>,
        layer_id: LayerId,
    },

    // ---- §9.5 history and view ----
    Undo {
        document_id: Option<DocId>,
    },
    Redo {
        document_id: Option<DocId>,
    },
    SwitchTab {
        direction: TabDirection,
    },
    SetZoom {
        mode: Option<ZoomMode>,
        value: Option<f64>,
    },
    NudgeZoom {
        steps: i32,
    },
    SetCompare {
        on: bool,
    },
    SetTool {
        tool: Tool,
    },
    SetShowRegions {
        on: Option<bool>,
    },
    BeginGesture {
        document_id: Option<DocId>,
    },
    EndGesture {
        document_id: Option<DocId>,
    },

    // ---- §9.6 internal (never JSON) ----
    #[serde(skip)]
    NewDocumentFromImage {
        image: Arc<Image>,
        dpi: (f64, f64),
    },
    #[serde(skip)]
    AddLayerFromImage {
        document_id: Option<DocId>,
        image: Arc<Image>,
        name: String,
    },
}

impl Command {
    /// `detect_regions` with every argument at its default, as MCP fills them in.
    pub fn detect_regions(document_id: Option<DocId>) -> Command {
        Command::DetectRegions {
            document_id,
            background: Background::default(),
            min_area_ratio: d_min_area(),
            max_regions: d_max_regions(),
        }
    }

    /// Parses a JSON command and checks the "exactly one of" rules (spec 01 §8.3).
    pub fn from_json(v: serde_json::Value) -> Result<Command> {
        let cmd: Command = serde_json::from_value(v)
            .map_err(|e| Error::invalid(format!("コマンドの形式が正しくありません: {e}")))?;
        cmd.validate()?;
        Ok(cmd)
    }

    /// Checks argument combinations that serde cannot express.
    pub fn validate(&self) -> Result<()> {
        match self {
            Command::SetZoom { mode, value } if mode.is_some() == value.is_some() => Err(Error::invalid(
                "set_zoom には mode と value のどちらか一方だけを指定してください",
            )),
            Command::Crop {
                rect, rotated_rect, ..
            } if rect.is_some() == rotated_rect.is_some() => Err(Error::invalid(
                "crop には rect と rotated_rect のどちらか一方だけを指定してください",
            )),
            Command::ExtractRegions {
                regions: Some(_),
                indices: Some(_),
                ..
            } => Err(Error::invalid(
                "extract_regions の regions と indices は同時に指定できません",
            )),
            _ => Ok(()),
        }
    }

    /// Whether this command runs as a job on a worker (spec 01 §8.1).
    pub fn is_job(&self) -> bool {
        matches!(
            self,
            Command::OpenImage { .. }
                | Command::Export { .. }
                | Command::ExportQuick { .. }
                | Command::GetPreview { .. }
                | Command::DetectRegions { .. }
                | Command::EstimateSkew { .. }
                | Command::AutoTrim { .. }
                | Command::AutoStraighten { .. }
                | Command::AutoExtract { .. }
                | Command::AutoAdjust { .. }
                | Command::AddLayer {
                    kind: NewLayerKind::Image,
                    ..
                }
        )
    }

    /// View commands change the app's view state, not the session (spec 01 §9.5).
    pub fn is_view(&self) -> bool {
        matches!(
            self,
            Command::SetZoom { .. }
                | Command::NudgeZoom { .. }
                | Command::SetCompare { .. }
                | Command::SetTool { .. }
                | Command::SetShowRegions { .. }
        )
    }

    /// The explicit target document, if the command names one.
    pub fn document_id(&self) -> Option<DocId> {
        use Command::*;
        match self {
            GetDocumentInfo { document_id }
            | CloseDocument { document_id, .. }
            | MoveDocument { document_id, .. }
            | Export { document_id, .. }
            | ExportQuick { document_id, .. }
            | GetPreview { document_id, .. }
            | DetectRegions { document_id, .. }
            | ExtractRegions { document_id, .. }
            | EstimateSkew { document_id, .. }
            | Rotate { document_id, .. }
            | NudgeAngle { document_id, .. }
            | Rotate90 { document_id, .. }
            | Flip { document_id, .. }
            | Crop { document_id, .. }
            | AutoTrim { document_id, .. }
            | ResetFrame { document_id }
            | ResetAngle { document_id }
            | AutoStraighten { document_id, .. }
            | AutoExtract { document_id }
            | SetAdjustments { document_id, .. }
            | NudgeAdjustment { document_id, .. }
            | ResetAdjustments { document_id, .. }
            | AutoAdjust { document_id, .. }
            | ListLayers { document_id }
            | AddLayer { document_id, .. }
            | UpdateLayer { document_id, .. }
            | DeleteLayer { document_id, .. }
            | SelectLayer { document_id, .. }
            | Undo { document_id }
            | Redo { document_id }
            | BeginGesture { document_id }
            | EndGesture { document_id }
            | AddLayerFromImage { document_id, .. } => *document_id,
            ActivateDocument { document_id } => Some(*document_id),
            _ => None,
        }
    }
}

/// Result of a command (spec 01 §8.2).
#[derive(Debug, Clone, PartialEq)]
pub struct CommandOutput {
    /// Always a JSON object.
    pub json: serde_json::Value,
    /// Only for `get_preview`.
    pub image: Option<OutputImage>,
}

impl CommandOutput {
    pub fn json(json: serde_json::Value) -> CommandOutput {
        CommandOutput { json, image: None }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct OutputImage {
    pub bytes: Vec<u8>,
    pub mime_type: &'static str,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_and_validates() {
        let c = Command::from_json(json!({"type": "rotate", "angle": 3})).unwrap();
        assert!(matches!(
            c,
            Command::Rotate {
                mode: RotateMode::Expand,
                ..
            }
        ));
        let c = Command::from_json(json!({"type": "rotate_90", "direction": "180"})).unwrap();
        assert!(matches!(
            c,
            Command::Rotate90 {
                direction: Quarter::Half,
                ..
            }
        ));
        let c = Command::from_json(json!({"type": "export", "path": "/a.png", "bit_depth": 16})).unwrap();
        assert!(matches!(
            c,
            Command::Export {
                bit_depth: BitDepth::Sixteen,
                quality: 92,
                ..
            }
        ));
        assert!(Command::from_json(json!({"type": "export", "path": "/a.png", "bit_depth": 4})).is_err());
        assert!(Command::from_json(json!({"type": "rotate", "angle": 3, "bogus": 1})).is_err());
        assert!(Command::from_json(json!({"type": "set_zoom"})).is_err());
        assert!(Command::from_json(json!({"type": "set_zoom", "mode": "fit", "value": 2})).is_err());
        assert!(Command::from_json(json!({"type": "set_zoom", "value": 2})).is_ok());
        assert!(Command::from_json(json!({"type": "crop"})).is_err());
        assert!(
            Command::from_json(json!({"type": "extract_regions", "regions": [], "indices": []})).is_err()
        );
        assert!(
            Command::from_json(json!({"type": "new_document_from_image"})).is_err(),
            "internal only"
        );
        assert!(Command::from_json(json!({"type": "list_documents"})).is_ok());
        assert!(matches!(
            Command::from_json(json!({"type": "set_tool", "tool": "hand"})).unwrap(),
            Command::SetTool { tool: Tool::Hand }
        ));
        assert!(Command::from_json(json!({"type": "set_tool", "tool": "pan"})).is_err());
    }

    #[test]
    fn job_classification() {
        let add = |kind| Command::from_json(json!({"type": "add_layer", "kind": kind})).unwrap();
        assert!(add("image").is_job());
        assert!(!add("adjustment").is_job());
        assert!(Command::from_json(json!({"type": "get_preview"}))
            .unwrap()
            .is_job());
        assert!(!Command::from_json(json!({"type": "flip", "axis": "vertical"}))
            .unwrap()
            .is_job());
    }
}
