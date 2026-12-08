//! The set of open tabs and the execution of commands (spec 01 §8–§9).

use crate::codec::{io_error, Codec, Decoded, EncodeBuffer, EncodeOptions, EncodePixel, FileFormat};
use crate::command::{AutoAdjustKind, Background, SkewMethod};
use crate::command::{BitDepth, Command, CommandOutput, NewLayerKind, OutputImage, Overlay, TabDirection};
use crate::detect::auto::{self, AutoValues};
use crate::detect::skew::{self, Skew};
use crate::detect::{self, DetectOptions};
use crate::error::{Error, ErrorCode, Result};
use crate::export;
use crate::geom::{Rect, RotRect};
use crate::history::{CoalesceKey, History, Origin, ParamKey};
use crate::image::{Image, PixelFormat};
use crate::model::Frame;
use crate::model::{Detection, DocId, DocState, Document, Layer, LayerId, LayerKind, Metadata, Region};
use crate::ops::{self, LayerPatch};
use crate::overlay::{self, RgbCanvas, View};
use crate::params;
use crate::render::{self, OutFormat, Quality, RenderRequest};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

/// Source of "now" for history coalescing; replaceable in tests.
pub type Clock = Arc<dyn Fn() -> Instant + Send + Sync>;

pub struct Session {
    /// Tab order.
    pub docs: Vec<Document>,
    pub active: Option<DocId>,
    pub detections: HashMap<DocId, Detection>,
    next_doc_id: DocId,
    clock: Clock,
}

impl Default for Session {
    fn default() -> Self {
        Session {
            docs: Vec::new(),
            active: None,
            detections: HashMap::new(),
            next_doc_id: 1,
            clock: Arc::new(Instant::now),
        }
    }
}

impl std::fmt::Debug for Session {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Session")
            .field("docs", &self.docs.len())
            .field("active", &self.active)
            .finish()
    }
}

// ---- JSON views (spec 01 §9.1) ----

fn summary(d: &Document) -> Value {
    json!({
        "id": d.id,
        "title": d.title,
        "width": d.state.canvas_width(),
        "height": d.state.canvas_height(),
        "dirty": d.dirty(),
    })
}

/// `Adjustments` as nested JSON with shortest f32 decimals (`binarize.*` under `binarize`).
pub fn adjustments_json(a: &crate::model::Adjustments) -> Value {
    let mut out = serde_json::Map::new();
    let mut bin = serde_json::Map::new();
    for spec in params::PARAMS {
        let v = params::get(a, spec.name)
            .expect("every table entry is readable")
            .to_json(spec);
        match spec.name.strip_prefix("binarize.") {
            Some(k) => bin.insert(k.to_string(), v),
            None => out.insert(spec.name.to_string(), v),
        };
    }
    out.insert("binarize".into(), Value::Object(bin));
    Value::Object(out)
}

pub fn layer_info(l: &Layer) -> Value {
    let mut v = json!({
        "id": l.id,
        "name": l.name,
        "kind": if l.is_image() { "image" } else { "adjustment" },
        "visible": l.visible,
        "opacity": params::f32_json(l.opacity),
        "blend": l.blend,
        "adjustments": adjustments_json(l.adjust()),
    });
    if let LayerKind::Image {
        pixels, transform: t, ..
    } = &l.kind
    {
        v["transform"] = json!({"tx": t.tx, "ty": t.ty, "rotation": t.rotation, "scale_x": t.scale_x, "scale_y": t.scale_y});
        v["width"] = json!(pixels.width);
        v["height"] = json!(pixels.height);
        v["bit_depth"] = json!(pixels.format.bit_depth());
    }
    v
}

fn layers_json(s: &DocState) -> Value {
    Value::Array(s.layers.iter().rev().map(layer_info).collect())
}

fn rect_json(r: &Rect) -> Value {
    json!({"x": r.x, "y": r.y, "width": r.width, "height": r.height})
}

fn absolute(path: &str) -> Result<PathBuf> {
    let p = PathBuf::from(path);
    if p.is_absolute() {
        Ok(p)
    } else {
        Err(Error::invalid(format!(
            "パスは絶対パスで指定してください: {path}"
        )))
    }
}

fn no_detection() -> Error {
    Error::invalid("有効な検出結果がありません。先に detect_regions を呼んでください")
}

fn not_open(id: DocId) -> Error {
    Error::not_found(format!(
        "ドキュメント {id} は開かれていません。list_documents で開いているタブを確認してください"
    ))
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

fn file_stem(name: &str) -> String {
    Path::new(name)
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| name.to_string())
}

impl Session {
    pub fn new() -> Session {
        Session::default()
    }

    pub fn set_clock(&mut self, clock: Clock) {
        self.clock = clock;
    }

    pub fn doc(&self, id: DocId) -> Option<&Document> {
        self.docs.iter().find(|d| d.id == id)
    }

    fn index_of(&self, id: DocId) -> Result<usize> {
        self.docs
            .iter()
            .position(|d| d.id == id)
            .ok_or_else(|| not_open(id))
    }

    /// The explicit document, or else the active one (spec 01 §8).
    pub fn resolve(&self, id: Option<DocId>) -> Result<DocId> {
        match id {
            Some(id) => self.index_of(id).map(|_| id),
            None => self.active.ok_or_else(|| {
                Error::not_found("開いているタブがありません。先に open_image で画像を開いてください")
            }),
        }
    }

    fn doc_mut(&mut self, id: DocId) -> Result<&mut Document> {
        let i = self.index_of(id)?;
        Ok(&mut self.docs[i])
    }

    /// The detection result, if still valid for the current frame.
    pub fn valid_detection(&self, id: DocId) -> Option<&[Region]> {
        let d = self.detections.get(&id)?;
        let doc = self.doc(id)?;
        (d.frame == doc.state.frame).then_some(d.regions.as_slice())
    }

    pub fn doc_info(&self, id: DocId) -> Result<Value> {
        let d = &self.docs[self.index_of(id)?];
        let f = &d.state.frame;
        let mut v = summary(d);
        v["path"] = json!(d.source_path.as_ref().map(|p| p.display().to_string()));
        v["dpi"] = json!([d.meta.dpi.0, d.meta.dpi.1]);
        v["frame"] = json!({"cx": f.center.x, "cy": f.center.y, "width": f.size.width, "height": f.size.height,
                            "angle": f.angle, "flip_h": f.flip_h});
        v["selected_layer_id"] = json!(d.state.selected_layer);
        v["layers"] = layers_json(&d.state);
        v["can_undo"] = json!(d.history.can_undo());
        v["can_redo"] = json!(d.history.can_redo());
        v["detection"] = match self.valid_detection(id) {
            Some(r) => serde_json::to_value(r).expect("regions serialize"),
            None => Value::Null,
        };
        Ok(v)
    }

    /// Smallest positive `n` whose title is not in use.
    fn numbered_title(&self, make: impl Fn(u32) -> String) -> String {
        (1..)
            .map(make)
            .find(|t| !self.docs.iter().any(|d| &d.title == t))
            .expect("unbounded")
    }

    fn add_doc(
        &mut self,
        at: usize,
        title: String,
        state: DocState,
        meta: Metadata,
        source: Option<PathBuf>,
        derived: bool,
    ) -> DocId {
        let id = self.next_doc_id;
        self.next_doc_id += 1;
        let next_layer_id = state.layers.iter().map(|l| l.id).max().unwrap_or(0) + 1;
        self.docs.insert(
            at,
            Document {
                id,
                title,
                source_path: source,
                derived,
                state,
                meta,
                revision: 0,
                saved_revision: if derived { None } else { Some(0) },
                history: History::default(),
                next_layer_id,
            },
        );
        id
    }

    /// Records the change in history and installs `next`. Returns whether anything changed.
    fn commit(
        &mut self,
        id: DocId,
        next: DocState,
        label: &'static str,
        key: Option<CoalesceKey>,
        origin: Origin,
    ) -> Result<bool> {
        let now = (self.clock)();
        let doc = self.doc_mut(id)?;
        if !doc.history.record(&doc.state, &next, label, key, origin, now) {
            return Ok(false);
        }
        doc.state = next;
        doc.revision += 1;
        Ok(true)
    }

    fn state(&self, id: DocId) -> Result<&DocState> {
        Ok(&self.docs[self.index_of(id)?].state)
    }

    fn layer_or_selected(&self, id: DocId, layer: Option<LayerId>) -> Result<LayerId> {
        let s = self.state(id)?;
        let l = layer.unwrap_or(s.selected_layer);
        s.layer(l)
            .map(|_| l)
            .ok_or_else(|| Error::not_found(format!("レイヤー {l} が見つかりません")))
    }

    fn size_json(&self, id: DocId) -> Result<Value> {
        let s = self.state(id)?;
        Ok(json!({"width": s.canvas_width(), "height": s.canvas_height()}))
    }

    /// Runs an immediate command. Job commands are an internal error (spec 01 §8.1).
    pub fn apply(&mut self, cmd: Command, origin: Origin) -> Result<CommandOutput> {
        cmd.validate()?;
        if cmd.is_view() {
            return Err(Error::new(
                ErrorCode::Unsupported,
                "表示を変えるコマンドはこの環境では使えません",
            ));
        }
        if cmd.is_job() {
            return Err(Error::internal("ジョブのコマンドが apply に渡されました"));
        }
        let target = cmd.document_id();
        let json = match cmd {
            Command::ListDocuments {} => json!({
                "documents": self.docs.iter().map(summary).collect::<Vec<_>>(),
                "active_document_id": self.active,
            }),
            Command::GetDocumentInfo { .. } => {
                let id = self.resolve(target)?;
                self.doc_info(id)?
            }
            Command::ActivateDocument { document_id } => {
                self.index_of(document_id)?;
                self.active = Some(document_id);
                json!({})
            }
            Command::CloseDocument { discard, .. } => {
                let id = self.resolve(target)?;
                let i = self.index_of(id)?;
                if self.docs[i].dirty() && !discard {
                    return Err(Error::new(
                        ErrorCode::UnsavedChanges,
                        format!("「{}」には保存していない変更があります。破棄して閉じるには discard: true を指定してください", self.docs[i].title),
                    ));
                }
                self.docs.remove(i);
                self.detections.remove(&id);
                if self.active == Some(id) {
                    // Right neighbour, or else the left one.
                    self.active = self
                        .docs
                        .get(i)
                        .or_else(|| i.checked_sub(1).and_then(|j| self.docs.get(j)))
                        .map(|d| d.id);
                }
                json!({})
            }
            Command::MoveDocument { index, .. } => {
                // Tab order only: not recorded, the documents themselves do not change.
                let id = self.resolve(target)?;
                let i = self.index_of(id)?;
                let to = index.clamp(0, self.docs.len() as i64 - 1) as usize;
                let doc = self.docs.remove(i);
                self.docs.insert(to, doc);
                json!({"index": to})
            }
            Command::ExtractRegions {
                regions,
                indices,
                margin,
                ..
            } => {
                let id = self.resolve(target)?;
                self.extract(id, regions, indices, margin)?
            }
            Command::Rotate { angle, mode, .. } => {
                let id = self.resolve(target)?;
                let next = ops::rotate(self.state(id)?, angle, mode)?;
                self.commit(id, next, "回転", None, origin)?;
                self.size_json(id)?
            }
            Command::NudgeAngle { delta, .. } => {
                let id = self.resolve(target)?;
                let next = ops::rotate(self.state(id)?, delta, ops::RotateMode::Keep)?;
                let key = CoalesceKey {
                    layer: 0,
                    param: ParamKey::Angle,
                };
                self.commit(id, next, "角度の調整", Some(key), origin)?;
                json!({"angle": self.state(id)?.frame.fine_angle()})
            }
            Command::Rotate90 { direction, .. } => {
                let id = self.resolve(target)?;
                let next = ops::rotate_90(self.state(id)?, direction)?;
                self.commit(id, next, "90 度回転", None, origin)?;
                self.size_json(id)?
            }
            Command::Flip { axis, .. } => {
                let id = self.resolve(target)?;
                let next = ops::flip(self.state(id)?, axis);
                self.commit(id, next, "反転", None, origin)?;
                json!({})
            }
            Command::Crop {
                rect, rotated_rect, ..
            } => {
                let id = self.resolve(target)?;
                let r = rotated_rect.unwrap_or_else(|| RotRect::from_rect(&rect.expect("validated")));
                let next = ops::crop(self.state(id)?, &r)?;
                self.commit(id, next, "切り抜き", None, origin)?;
                self.size_json(id)?
            }
            Command::ResetFrame { .. } => {
                let id = self.resolve(target)?;
                let next = ops::reset_frame(self.state(id)?)?;
                self.commit(id, next, "フレームのリセット", None, origin)?;
                self.size_json(id)?
            }
            Command::ResetAngle { .. } => {
                let id = self.resolve(target)?;
                let next = ops::reset_angle(self.state(id)?)?;
                self.commit(id, next, "角度のリセット", None, origin)?;
                json!({"angle": 0})
            }
            Command::SetAdjustments { layer_id, values, .. } => {
                let id = self.resolve(target)?;
                let l = self.layer_or_selected(id, layer_id)?;
                let (next, names) = ops::set_adjustments(self.state(id)?, l, &values)?;
                let key = (names.len() == 1).then(|| CoalesceKey {
                    layer: l,
                    param: ParamKey::Adjust(names[0]),
                });
                self.commit(id, next, "調整", key, origin)?;
                self.adjustments_out(id, l)?
            }
            Command::NudgeAdjustment {
                layer_id,
                param,
                delta,
                ..
            } => {
                let id = self.resolve(target)?;
                let l = self.layer_or_selected(id, layer_id)?;
                let spec = params::spec(&param)
                    .ok_or_else(|| Error::invalid(format!("不明な調整パラメータです: {param}")))?;
                if !delta.is_finite() {
                    return Err(Error::invalid("delta に有限の数値を指定してください"));
                }
                let (next, value) = ops::nudge_adjustment(self.state(id)?, l, spec.name, delta)?;
                let key = CoalesceKey {
                    layer: l,
                    param: ParamKey::Adjust(spec.name),
                };
                self.commit(id, next, "調整", Some(key), origin)?;
                json!({"param": spec.name, "value": value.to_json(spec)})
            }
            Command::ResetAdjustments {
                layer_id,
                params: names,
                ..
            } => {
                let id = self.resolve(target)?;
                let l = self.layer_or_selected(id, layer_id)?;
                let next = ops::reset_adjustments(self.state(id)?, l, names.as_deref())?;
                self.commit(id, next, "調整のリセット", None, origin)?;
                self.adjustments_out(id, l)?
            }
            Command::ListLayers { .. } => {
                let id = self.resolve(target)?;
                let s = self.state(id)?;
                json!({"layers": layers_json(s), "selected_layer_id": s.selected_layer})
            }
            Command::AddLayer {
                kind: NewLayerKind::Adjustment,
                path,
                name,
                index,
                ..
            } => {
                let id = self.resolve(target)?;
                if path.is_some() {
                    return Err(Error::invalid("調整レイヤーには path を指定できません"));
                }
                let name = match name {
                    Some(n) => non_empty_name(&n)?,
                    None => {
                        let s = self.state(id)?;
                        (1..)
                            .map(|n| format!("調整 {n}"))
                            .find(|t| !s.layers.iter().any(|l| &l.name == t))
                            .expect("unbounded")
                    }
                };
                let lid = self.doc_mut(id)?.alloc_layer_id();
                let next = ops::add_adjustment_layer(self.state(id)?, lid, name, index);
                self.commit(id, next, "レイヤーの追加", None, origin)?;
                json!({"layer": layer_info(self.state(id)?.layer(lid).expect("just added"))})
            }
            Command::UpdateLayer {
                layer_id,
                name,
                visible,
                opacity,
                blend,
                transform,
                index,
                ..
            } => {
                let id = self.resolve(target)?;
                let only_transform = transform.is_some()
                    && name.is_none()
                    && visible.is_none()
                    && opacity.is_none()
                    && blend.is_none()
                    && index.is_none();
                let only_opacity = opacity.is_some()
                    && name.is_none()
                    && visible.is_none()
                    && transform.is_none()
                    && blend.is_none()
                    && index.is_none();
                let key = if only_transform {
                    Some(CoalesceKey {
                        layer: layer_id,
                        param: ParamKey::LayerTransform,
                    })
                } else if only_opacity {
                    Some(CoalesceKey {
                        layer: layer_id,
                        param: ParamKey::Opacity,
                    })
                } else {
                    None
                };
                let patch = LayerPatch {
                    name,
                    visible,
                    opacity,
                    blend,
                    transform,
                    index,
                };
                let next = ops::update_layer(self.state(id)?, layer_id, &patch)?;
                self.commit(id, next, "レイヤーの変更", key, origin)?;
                json!({"layer": layer_info(self.state(id)?.layer(layer_id).expect("exists"))})
            }
            Command::DeleteLayer { layer_id, .. } => {
                let id = self.resolve(target)?;
                let next = ops::delete_layer(self.state(id)?, layer_id)?;
                self.commit(id, next, "レイヤーの削除", None, origin)?;
                json!({})
            }
            Command::SelectLayer { layer_id, .. } => {
                // Not recorded and does not advance the revision (spec 01 §9.4).
                let id = self.resolve(target)?;
                let next = ops::select_layer(self.state(id)?, layer_id)?;
                self.doc_mut(id)?.state = next;
                json!({})
            }
            Command::Undo { .. } | Command::Redo { .. } => {
                let undo = matches!(cmd, Command::Undo { .. });
                let id = self.resolve(target)?;
                let doc = self.doc_mut(id)?;
                let (state, label) = if undo {
                    doc.history.undo(&doc.state)?
                } else {
                    doc.history.redo(&doc.state)?
                };
                doc.state = state;
                doc.revision += 1;
                json!({"label": label})
            }
            Command::SwitchTab { direction } => {
                let cur = self.resolve(None)?;
                let i = self.index_of(cur)?;
                let n = self.docs.len();
                let j = match direction {
                    TabDirection::Next => (i + 1) % n,
                    TabDirection::Prev => (i + n - 1) % n,
                };
                self.active = Some(self.docs[j].id);
                json!({"active_document_id": self.active})
            }
            Command::BeginGesture { .. } => {
                let id = self.resolve(target)?;
                self.doc_mut(id)?.history.begin_gesture(origin);
                json!({})
            }
            Command::EndGesture { .. } => {
                let id = self.resolve(target)?;
                self.doc_mut(id)?.history.end_gesture();
                json!({})
            }
            Command::NewDocumentFromImage { image, dpi } => {
                let title = self.numbered_title(|n| format!("無題 {n}"));
                let meta = Metadata {
                    dpi,
                    ..Metadata::default()
                };
                let id = self.add_doc(
                    self.docs.len(),
                    title,
                    DocState::from_image(image, 1),
                    meta,
                    None,
                    true,
                );
                self.active = Some(id);
                json!({"document": self.doc_info(id)?})
            }
            Command::AddLayerFromImage { image, name, .. } => {
                let id = self.resolve(target)?;
                self.add_image_layer(id, image, name, None, origin)?
            }
            other => {
                return Err(Error::internal(format!(
                    "apply で扱えないコマンドです: {other:?}"
                )))
            }
        };
        Ok(CommandOutput::json(json))
    }

    fn adjustments_out(&self, id: DocId, l: LayerId) -> Result<Value> {
        let layer = self
            .state(id)?
            .layer(l)
            .ok_or_else(|| Error::not_found(format!("レイヤー {l} が見つかりません")))?;
        Ok(json!({"adjustments": adjustments_json(layer.adjust())}))
    }

    fn add_image_layer(
        &mut self,
        id: DocId,
        image: Arc<Image>,
        name: String,
        index: Option<i64>,
        origin: Origin,
    ) -> Result<Value> {
        let lid = self.doc_mut(id)?.alloc_layer_id();
        let next = ops::add_image_layer(self.state(id)?, lid, image, name, index);
        self.commit(id, next, "レイヤーの追加", None, origin)?;
        Ok(json!({"layer": layer_info(self.state(id)?.layer(lid).expect("just added"))}))
    }

    /// `extract_regions` (spec 01 §9.2): one new derived tab per region, right after the source.
    fn extract(
        &mut self,
        id: DocId,
        regions: Option<Vec<RotRect>>,
        indices: Option<Vec<u32>>,
        margin: f64,
    ) -> Result<Value> {
        if !margin.is_finite() {
            return Err(Error::invalid("margin に有限の数値を指定してください"));
        }
        let rects: Vec<RotRect> = match regions {
            Some(r) => r,
            None => {
                let det = self.valid_detection(id).ok_or_else(no_detection)?;
                match indices {
                    Some(ix) => ix
                        .iter()
                        .map(|i| {
                            det.iter().find(|r| r.index == *i).map(|r| r.rect).ok_or_else(|| {
                                Error::invalid(format!(
                                    "検出結果に番号 {i} の領域はありません(1〜{})",
                                    det.len()
                                ))
                            })
                        })
                        .collect::<Result<_>>()?,
                    None => det.iter().map(|r| r.rect).collect(),
                }
            }
        };
        let i = self.index_of(id)?;
        let src = &self.docs[i];
        // Compute every crop first so that a bad region leaves the session untouched.
        let states = rects
            .iter()
            .map(|r| {
                let r = RotRect {
                    width: r.width + 2.0 * margin,
                    height: r.height + 2.0 * margin,
                    ..*r
                };
                ops::crop(&src.state, &r)
            })
            .collect::<Result<Vec<_>>>()?;
        let stem = file_stem(&src.title);
        let (meta, source) = (src.meta.clone(), src.source_path.clone());
        let mut out = Vec::new();
        for (k, state) in states.into_iter().enumerate() {
            let title = self.numbered_title(|n| format!("{stem} ({n})"));
            let nid = self.add_doc(i + 1 + k, title, state, meta.clone(), source.clone(), true);
            out.push(summary(self.doc(nid).expect("just added")));
        }
        Ok(json!({"documents": out}))
    }

    /// Validates arguments and snapshots the target for a job (spec 01 §8.1).
    pub fn start_job(&mut self, cmd: Command, origin: Origin) -> Result<Job> {
        cmd.validate()?;
        if !cmd.is_job() {
            return Err(Error::internal("即時コマンドが start_job に渡されました"));
        }
        let target = cmd.document_id();
        let kind = match cmd {
            Command::OpenImage { path } => JobKind::Open {
                path: absolute(&path)?,
            },
            Command::Export {
                path,
                format,
                quality,
                bit_depth,
                overwrite,
                background,
                ..
            } => {
                let id = self.resolve(target)?;
                let path = absolute(&path)?;
                let format = match format {
                    Some(f) => FileFormat::from_export_name(&f).ok_or_else(|| {
                        Error::invalid(format!("書き出し形式は \"jpeg\"、\"png\"、\"tiff\" のどれかです: {f}"))
                    })?,
                    None => Some(FileFormat::from_path(&path)).filter(|f| f.is_exportable()).ok_or_else(|| {
                        Error::invalid("拡張子から書き出し形式を決められません。.jpg、.png、.tif のどれかにするか format を指定してください")
                    })?,
                };
                self.export_job(id, path, format, quality, bit_depth, overwrite, &background)?
            }
            Command::ExportQuick { format, quality, .. } => {
                let id = self.resolve(target)?;
                let format = FileFormat::from_export_name(&format).ok_or_else(|| {
                    Error::invalid(format!(
                        "書き出し形式は \"jpeg\"、\"png\"、\"tiff\" のどれかです: {format}"
                    ))
                })?;
                let doc = &self.docs[self.index_of(id)?];
                let src = doc.source_path.as_ref().ok_or_else(|| {
                    Error::invalid(
                        "元のファイルがないため保存先を決められません。export で path を指定してください",
                    )
                })?;
                let dir = src.parent().map(Path::to_path_buf).unwrap_or_default();
                let stem = src
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let path = (1..)
                    .map(|n| dir.join(format!("{stem}_{n}.{}", format.extension())))
                    .find(|p| !p.exists())
                    .expect("unbounded");
                self.export_job(id, path, format, quality, BitDepth::Auto, false, "#ffffff")?
            }
            Command::GetPreview {
                max_size,
                region,
                overlay,
                adjustments,
                ..
            } => {
                let id = self.resolve(target)?;
                let s = self.state(id)?;
                let canvas = Rect::new(0.0, 0.0, s.frame.size.width, s.frame.size.height);
                let region = match region {
                    None => canvas,
                    Some(r) => {
                        if ![r.x, r.y, r.width, r.height].iter().all(|v| v.is_finite()) {
                            return Err(Error::invalid("region に有限の数値を指定してください"));
                        }
                        r.intersect(&canvas)
                            .ok_or_else(|| Error::invalid("region がキャンバスと重なっていません"))?
                    }
                };
                let regions = match overlay {
                    Overlay::Regions => self.valid_detection(id).ok_or_else(no_detection)?.to_vec(),
                    _ => Vec::new(),
                };
                JobKind::Preview {
                    doc: id,
                    state: s.clone(),
                    max_size: max_size.clamp(64, 4096),
                    region,
                    overlay,
                    regions,
                    adjustments,
                }
            }
            Command::AddLayer {
                kind: NewLayerKind::Image,
                path,
                name,
                index,
                ..
            } => {
                let id = self.resolve(target)?;
                let path =
                    absolute(&path.ok_or_else(|| Error::invalid("画像レイヤーには path が必要です"))?)?;
                let name = match name {
                    Some(n) => non_empty_name(&n)?,
                    None => file_stem(&file_name(&path)),
                };
                JobKind::LayerImage {
                    doc: id,
                    path,
                    name,
                    index,
                }
            }
            Command::DetectRegions {
                background,
                min_area_ratio,
                max_regions,
                ..
            } => {
                if !(0.0..=1.0).contains(&min_area_ratio) {
                    return Err(Error::invalid(format!(
                        "min_area_ratio は 0〜1 で指定してください: {min_area_ratio}"
                    )));
                }
                if max_regions == 0 {
                    return Err(Error::invalid("max_regions は 1 以上で指定してください"));
                }
                let opts = DetectOptions {
                    background,
                    min_area_ratio,
                    max_regions: max_regions as usize,
                };
                self.detect_job(target, DetectTask::Regions(opts))?
            }
            Command::EstimateSkew { method, .. } => self.detect_job(target, DetectTask::Skew(method))?,
            Command::AutoTrim { background, .. } => self.detect_job(target, DetectTask::Trim(background))?,
            Command::AutoStraighten { method, .. } => {
                self.detect_job(target, DetectTask::Straighten(method))?
            }
            Command::AutoExtract { .. } => self.detect_job(target, DetectTask::Extract)?,
            Command::AutoAdjust { layer_id, kind, .. } => {
                let id = self.resolve(target)?;
                let layer = self.layer_or_selected(id, layer_id)?;
                self.detect_job(Some(id), DetectTask::Adjust { layer, kind })?
            }
            other => {
                return Err(Error::internal(format!(
                    "start_job で扱えないコマンドです: {other:?}"
                )))
            }
        };
        Ok(Job { origin, kind })
    }

    fn detect_job(&self, target: Option<DocId>, task: DetectTask) -> Result<JobKind> {
        let id = self.resolve(target)?;
        Ok(JobKind::Detect {
            doc: id,
            state: self.state(id)?.clone(),
            task,
        })
    }

    #[allow(clippy::too_many_arguments)]
    fn export_job(
        &self,
        id: DocId,
        path: PathBuf,
        format: FileFormat,
        quality: u32,
        bit_depth: BitDepth,
        overwrite: bool,
        background: &str,
    ) -> Result<JobKind> {
        if !(1..=100).contains(&quality) {
            return Err(Error::invalid(format!(
                "quality は 1〜100 で指定してください: {quality}"
            )));
        }
        if format == FileFormat::Jpeg && matches!(bit_depth, BitDepth::One | BitDepth::Sixteen) {
            return Err(Error::invalid(
                "JPEG は 8 bit だけで保存できます(bit_depth は \"auto\" か 8)",
            ));
        }
        let background = export::parse_color(background)?;
        if !overwrite && path.exists() {
            return Err(file_exists(&path));
        }
        let doc = &self.docs[self.index_of(id)?];
        Ok(JobKind::Export {
            doc: id,
            state: doc.state.clone(),
            meta: doc.meta.clone(),
            source: doc.source_path.clone(),
            revision: doc.revision,
            path,
            format,
            quality: quality as u8,
            bit_depth,
            overwrite,
            background,
        })
    }

    /// Applies a job's result to the current (not the snapshot) state (spec 01 §8.1).
    pub fn finish_job(&mut self, out: JobOutput) -> Result<CommandOutput> {
        match out.kind {
            OutputKind::Opened { path, decoded } => {
                let Decoded {
                    image,
                    dpi,
                    icc,
                    format,
                } = decoded;
                let meta = Metadata {
                    dpi,
                    icc: icc.map(Arc::from),
                    source_format: Some(format),
                };
                let state = DocState::from_image(Arc::new(image), 1);
                let id = self.add_doc(self.docs.len(), file_name(&path), state, meta, Some(path), false);
                self.active = Some(id);
                Ok(CommandOutput::json(json!({"document": self.doc_info(id)?})))
            }
            OutputKind::Exported { doc, revision, json } => {
                self.doc_mut(doc)?.saved_revision = Some(revision);
                Ok(CommandOutput::json(json))
            }
            OutputKind::Preview { doc, json, bytes } => {
                self.index_of(doc)?;
                Ok(CommandOutput {
                    json,
                    image: Some(OutputImage {
                        bytes,
                        mime_type: "image/jpeg",
                    }),
                })
            }
            OutputKind::LayerImage {
                doc,
                image,
                name,
                index,
            } => {
                self.index_of(doc)?;
                Ok(CommandOutput::json(
                    self.add_image_layer(doc, image, name, index, out.origin)?,
                ))
            }
            OutputKind::Detect { doc, frame, result } => self
                .finish_detect(doc, frame, result, out.origin)
                .map(CommandOutput::json),
        }
    }

    /// `finish_job` rules for detection jobs (spec 01 §8.1).
    fn finish_detect(
        &mut self,
        id: DocId,
        frame: Frame,
        result: DetectResult,
        origin: Origin,
    ) -> Result<Value> {
        let current = self.state(id)?.frame;
        let frame_bound = !matches!(result, DetectResult::Adjust { .. });
        if frame_bound && current != frame {
            return Err(Error::new(
                ErrorCode::Conflict,
                "処理中に画像の回転や切り抜きが変わったため、結果を捨てました。もう一度実行してください",
            ));
        }
        Ok(match result {
            DetectResult::Regions(regions) => {
                let v = json!({"regions": regions});
                self.detections.insert(id, Detection { frame, regions });
                v
            }
            DetectResult::Skew(sk) => skew_json(&sk),
            DetectResult::Trim(rect) => {
                let next = ops::crop_rect(self.state(id)?, &rect)?;
                self.commit(id, next, "自動トリミング", None, origin)?;
                self.size_json(id)?
            }
            DetectResult::Straighten(sk) => {
                let corr = sk.correction_angle();
                // spec 01 §9.2: apply only when confident and not negligible.
                let applied = sk.confidence >= 0.3 && corr.abs() >= 0.02;
                if applied {
                    let next = ops::rotate(self.state(id)?, corr, ops::RotateMode::Crop)?;
                    self.commit(id, next, "自動水平補正", None, origin)?;
                }
                let mut v = skew_json(&sk);
                v["applied"] = json!(applied);
                v
            }
            DetectResult::Extract(regions) => {
                let picked: Vec<u32> = regions
                    .iter()
                    .filter(|r| r.confidence >= 0.5)
                    .map(|r| r.index)
                    .collect();
                let rj = json!(regions);
                self.detections.insert(id, Detection { frame, regions });
                let docs = if picked.is_empty() {
                    json!([])
                } else {
                    self.extract(id, None, Some(picked), 0.0)?["documents"].take()
                };
                json!({"regions": rj, "documents": docs})
            }
            DetectResult::Adjust { layer, values } => {
                let mut next = self.state(id)?.clone();
                let l = next
                    .layer_mut(layer)
                    .ok_or_else(|| Error::not_found(format!("レイヤー {layer} が見つかりません")))?;
                values.apply(l.adjust_mut());
                self.commit(id, next, "自動調整", None, origin)?;
                self.adjustments_out(id, layer)?
            }
        })
    }

    /// For tests and the headless server: runs jobs inline.
    pub fn execute_blocking(
        &mut self,
        cmd: Command,
        origin: Origin,
        codec: &dyn Codec,
    ) -> Result<CommandOutput> {
        if cmd.is_job() {
            let job = self.start_job(cmd, origin)?;
            let out = job.run(codec, &AtomicBool::new(false))?;
            self.finish_job(out)
        } else {
            self.apply(cmd, origin)
        }
    }
}

fn non_empty_name(n: &str) -> Result<String> {
    let n = n.trim();
    if n.is_empty() {
        Err(Error::invalid("レイヤー名を空にはできません"))
    } else {
        Ok(n.to_string())
    }
}

fn file_exists(path: &Path) -> Error {
    Error::new(
        ErrorCode::FileExists,
        format!(
            "ファイルがすでにあります: {}。上書きするには overwrite: true を指定してください",
            path.display()
        ),
    )
}

/// A job's snapshot and arguments; runs on a worker without touching the session.
#[derive(Debug)]
pub struct Job {
    origin: Origin,
    kind: JobKind,
}

#[derive(Debug)]
enum JobKind {
    Open {
        path: PathBuf,
    },
    Export {
        doc: DocId,
        state: DocState,
        meta: Metadata,
        source: Option<PathBuf>,
        revision: u64,
        path: PathBuf,
        format: FileFormat,
        quality: u8,
        bit_depth: BitDepth,
        overwrite: bool,
        background: [u8; 3],
    },
    Preview {
        doc: DocId,
        state: DocState,
        max_size: u32,
        region: Rect,
        overlay: Overlay,
        regions: Vec<Region>,
        adjustments: bool,
    },
    LayerImage {
        doc: DocId,
        path: PathBuf,
        name: String,
        index: Option<i64>,
    },
    Detect {
        doc: DocId,
        state: DocState,
        task: DetectTask,
    },
}

#[derive(Debug, Clone, Copy)]
enum DetectTask {
    Regions(DetectOptions),
    Skew(SkewMethod),
    Trim(Background),
    Straighten(SkewMethod),
    Extract,
    Adjust { layer: LayerId, kind: AutoAdjustKind },
}

#[derive(Debug)]
enum DetectResult {
    Regions(Vec<Region>),
    Skew(Skew),
    Trim(Rect),
    Straighten(Skew),
    Extract(Vec<Region>),
    Adjust { layer: LayerId, values: AutoValues },
}

fn skew_json(s: &Skew) -> Value {
    json!({
        "skew_angle": s.skew_angle,
        "correction_angle": s.correction_angle(),
        "confidence": s.confidence,
        "method": match s.method {
            SkewMethod::Content => "content",
            _ => "edges",
        },
    })
}

/// What a finished job hands back to [`Session::finish_job`].
#[derive(Debug)]
pub struct JobOutput {
    origin: Origin,
    kind: OutputKind,
}

#[derive(Debug)]
enum OutputKind {
    Opened {
        path: PathBuf,
        decoded: Decoded,
    },
    Exported {
        doc: DocId,
        revision: u64,
        json: Value,
    },
    Preview {
        doc: DocId,
        json: Value,
        bytes: Vec<u8>,
    },
    LayerImage {
        doc: DocId,
        image: Arc<Image>,
        name: String,
        index: Option<i64>,
    },
    Detect {
        doc: DocId,
        /// Frame at job start, for the conflict check and the stored detection.
        frame: Frame,
        result: DetectResult,
    },
}

fn check_cancel(cancel: &AtomicBool) -> Result<()> {
    if cancel.load(Ordering::Relaxed) {
        Err(Error::cancelled())
    } else {
        Ok(())
    }
}

impl Job {
    /// The document this job works on (the app cancels it when the tab closes).
    pub fn document_id(&self) -> Option<DocId> {
        match &self.kind {
            JobKind::Open { .. } => None,
            JobKind::Export { doc, .. }
            | JobKind::Preview { doc, .. }
            | JobKind::LayerImage { doc, .. }
            | JobKind::Detect { doc, .. } => Some(*doc),
        }
    }

    /// The file an `open_image` job decodes (absolute). The app uses it to show a reduced
    /// preview before the job ends (spec 05 §9.4).
    pub fn open_path(&self) -> Option<&Path> {
        match &self.kind {
            JobKind::Open { path } => Some(path),
            _ => None,
        }
    }

    /// Runs on a worker thread.
    pub fn run(self, codec: &dyn Codec, cancel: &AtomicBool) -> Result<JobOutput> {
        let kind = match self.kind {
            JobKind::Open { path } => {
                let decoded = codec.decode_file(&path)?;
                check_cancel(cancel)?;
                decoded.image.ensure_mips();
                OutputKind::Opened { path, decoded }
            }
            JobKind::LayerImage {
                doc,
                path,
                name,
                index,
            } => {
                let decoded = codec.decode_file(&path)?;
                check_cancel(cancel)?;
                decoded.image.ensure_mips();
                OutputKind::LayerImage {
                    doc,
                    image: Arc::new(decoded.image),
                    name,
                    index,
                }
            }
            JobKind::Detect { doc, state, task } => {
                let frame = state.frame;
                let result = match task {
                    DetectTask::Regions(opts) => {
                        DetectResult::Regions(detect::detect_regions(&state, &opts, cancel)?)
                    }
                    DetectTask::Skew(m) => DetectResult::Skew(skew::estimate(&state, m, cancel)?),
                    DetectTask::Trim(bg) => DetectResult::Trim(auto::trim_rect(&state, bg, cancel)?),
                    DetectTask::Straighten(m) => DetectResult::Straighten(skew::estimate(&state, m, cancel)?),
                    DetectTask::Extract => DetectResult::Extract(detect::detect_regions(
                        &state,
                        &DetectOptions::default(),
                        cancel,
                    )?),
                    DetectTask::Adjust { layer, kind } => DetectResult::Adjust {
                        layer,
                        values: auto::auto_adjust(&state, layer, kind, cancel)?,
                    },
                };
                OutputKind::Detect { doc, frame, result }
            }
            JobKind::Export {
                doc,
                state,
                meta,
                source,
                revision,
                path,
                format,
                quality,
                bit_depth,
                overwrite,
                background,
            } => {
                let json = run_export(
                    &state, &meta, source, &path, format, quality, bit_depth, overwrite, background, codec,
                    cancel,
                )?;
                OutputKind::Exported { doc, revision, json }
            }
            JobKind::Preview {
                doc,
                state,
                max_size,
                region,
                overlay,
                regions,
                adjustments,
            } => {
                let (json, bytes) = run_preview(
                    doc,
                    &state,
                    max_size,
                    region,
                    overlay,
                    &regions,
                    adjustments,
                    codec,
                    cancel,
                )?;
                OutputKind::Preview { doc, json, bytes }
            }
        };
        Ok(JobOutput {
            origin: self.origin,
            kind,
        })
    }
}

/// Export steps 1–5 of spec 02 §7.
#[allow(clippy::too_many_arguments)]
fn run_export(
    state: &DocState,
    meta: &Metadata,
    source: Option<PathBuf>,
    path: &Path,
    format: FileFormat,
    quality: u8,
    bit_depth: BitDepth,
    overwrite: bool,
    background: [u8; 3],
    codec: &dyn Codec,
    cancel: &AtomicBool,
) -> Result<Value> {
    let dir = export_dir(path)?;
    if !overwrite && path.exists() {
        return Err(file_exists(path));
    }
    let has16 = state
        .layers
        .iter()
        .any(|l| l.visible && matches!(&l.kind, LayerKind::Image { pixels, .. } if pixels.format.is_16bit()));
    let wide = export::render_16bit(format, bit_depth, has16);
    let out = if wide { OutFormat::Rgba16 } else { OutFormat::Rgba8 };
    let img = render::render(state, &RenderRequest::full(state, Quality::Final, out), cancel)?;
    let buf = export::prepare(&img, format, bit_depth, background)?;
    check_cancel(cancel)?;
    let opts = EncodeOptions {
        format,
        quality,
        dpi: meta.dpi,
        icc: meta.icc.clone(),
        metadata_from: source,
    };
    let tmp = dir.join(format!(".{}.pettan-tmp", file_name(path)));
    let written = codec
        .encode_file(&buf, &opts, &tmp)
        .and_then(|n| {
            check_cancel(cancel)?;
            if !overwrite && path.exists() {
                return Err(file_exists(path));
            }
            std::fs::rename(&tmp, path).map_err(|e| io_error(path, &e))?;
            Ok(n)
        })
        .map_err(|e| for_target(e, &tmp, path));
    let bytes = match written {
        Ok(n) => n,
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    };
    Ok(json!({
        "path": path.display().to_string(),
        "width": buf.width,
        "height": buf.height,
        "bytes": bytes,
        "format": format.export_name(),
        "bit_depth": codec.stored_bit_depth(buf.pixel, format),
    }))
}

/// The folder `path` is written in, which must already exist (spec 02 §7 step 4). Folders are
/// never created: a mistyped path would otherwise scatter files in new folders.
fn export_dir(path: &Path) -> Result<&Path> {
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .ok_or_else(|| {
            Error::invalid(format!(
                "書き出し先のフォルダーが分かりません: {}",
                path.display()
            ))
        })?;
    match std::fs::metadata(dir) {
        Ok(m) if m.is_dir() => Ok(dir),
        Ok(_) => Err(Error::io(format!(
            "書き出し先のフォルダーがファイルになっています: {}。パスを確かめてください",
            dir.display()
        ))),
        Err(_) => Err(Error::io(format!(
            "書き出し先のフォルダーがありません: {}。フォルダーを作るか、パスを確かめてください",
            dir.display()
        ))),
    }
}

/// Rewrites a codec error on the temporary file `tmp` so it names the user's `target` instead:
/// the temporary name is an implementation detail (spec 02 §7 step 4).
fn for_target(e: Error, tmp: &Path, target: &Path) -> Error {
    let message = e
        .message
        .replace(&tmp.display().to_string(), &target.display().to_string());
    // `not_found` means a missing document or input file; a write that cannot find its folder
    // (removed while writing) is an I/O failure.
    let code = if e.code == ErrorCode::NotFound {
        ErrorCode::Io
    } else {
        e.code
    };
    Error::new(code, message)
}

/// Preview steps of spec 02 §9.
#[allow(clippy::too_many_arguments)]
fn run_preview(
    doc: DocId,
    state: &DocState,
    max_size: u32,
    region: Rect,
    overlay_kind: Overlay,
    regions: &[Region],
    adjustments: bool,
    codec: &dyn Codec,
    cancel: &AtomicBool,
) -> Result<(Value, Vec<u8>)> {
    let scale = (max_size as f64 / region.width.max(region.height)).min(1.0);
    let req = RenderRequest {
        region,
        scale,
        quality: Quality::Preview,
        adjustments,
        out: OutFormat::Rgba8,
    };
    let img = render::render(state, &req, cancel)?;
    let canvas = checkerboard(&img);
    let mut canvas = canvas;
    let view = View { region, scale };
    match overlay_kind {
        Overlay::None => {}
        Overlay::Grid => overlay::draw_grid(&mut canvas, &view),
        Overlay::Regions => overlay::draw_regions(&mut canvas, &view, regions),
    }
    check_cancel(cancel)?;
    let buf = EncodeBuffer {
        width: canvas.width,
        height: canvas.height,
        pixel: EncodePixel::Rgb8,
        data: canvas.data,
    };
    let opts = EncodeOptions {
        format: FileFormat::Jpeg,
        quality: 85,
        dpi: (96.0, 96.0),
        icc: None,
        metadata_from: None,
    };
    let bytes = codec.encode_memory(&buf, &opts)?;
    let json = json!({
        "document_id": doc,
        "mime_type": "image/jpeg",
        "width": buf.width,
        "height": buf.height,
        "scale": 1.0 / scale,
        "region": rect_json(&region),
        "canvas_width": state.canvas_width(),
        "canvas_height": state.canvas_height(),
    });
    Ok((json, bytes))
}

/// Composites straight RGBA8 over a 16 px checkerboard of #c8c8c8 / #f0f0f0.
fn checkerboard(img: &Image) -> RgbCanvas {
    debug_assert_eq!(img.format, PixelFormat::Rgba8);
    let (w, h) = (img.width, img.height);
    let mut data = Vec::with_capacity(w as usize * h as usize * 3);
    for (i, p) in img.data().as_chunks::<4>().0.iter().enumerate() {
        let (x, y) = (i as u32 % w, i as u32 / w);
        let bg = if (x / 16 + y / 16) % 2 == 0 { 0xc8u32 } else { 0xf0 };
        let a = p[3] as u32;
        for &c in &p[..3] {
            data.push(((c as u32 * a + bg * (255 - a) + 127) / 255) as u8);
        }
    }
    RgbCanvas {
        width: w,
        height: h,
        data,
    }
}

#[cfg(test)]
mod tests;
