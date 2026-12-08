//! Document state: frame, layers and adjustments (spec 01 §4, §6).

use crate::codec::FileFormat;
use crate::geom::{normalize_angle, Affine, Point, RotRect, Size};
use crate::image::Image;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Arc;

pub type DocId = u32;
pub type LayerId = u32;

/// One open tab (spec 01 §4).
#[derive(Debug, Clone)]
pub struct Document {
    pub id: DocId,
    pub title: String,
    /// The opened file. Tabs cut out of it keep the original path.
    pub source_path: Option<PathBuf>,
    /// Made by cropping or pasting; must never be saved over `source_path` implicitly.
    pub derived: bool,
    pub state: DocState,
    pub meta: Metadata,
    /// +1 whenever `state` changes.
    pub revision: u64,
    pub saved_revision: Option<u64>,
    pub history: crate::history::History,
    /// Not rewound by undo, so layer ids are never reused.
    pub next_layer_id: LayerId,
}

impl Document {
    pub fn dirty(&self) -> bool {
        self.saved_revision != Some(self.revision)
    }

    pub fn alloc_layer_id(&mut self) -> LayerId {
        let id = self.next_layer_id;
        self.next_layer_id += 1;
        id
    }
}

/// A detected scan region in canvas coordinates (spec 01 §9.2).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Region {
    /// 1-based, in reading order.
    pub index: u32,
    #[serde(flatten)]
    pub rect: RotRect,
    pub confidence: f32,
}

/// The latest `detect_regions` result; valid only while the frame is unchanged (spec 01 §8).
#[derive(Debug, Clone, PartialEq)]
pub struct Detection {
    pub frame: Frame,
    pub regions: Vec<Region>,
}

/// The part of a document that undo/redo restores.
#[derive(Debug, Clone, PartialEq)]
pub struct DocState {
    pub frame: Frame,
    /// Bottom to top. Always contains at least one image layer.
    pub layers: Vec<Layer>,
    pub selected_layer: LayerId,
    /// The last explicit crop as a rectangle in base space (`None`: no crop since the image
    /// was opened or the frame reset). `rotate(crop)` keeps the frame inside it as well as
    /// inside the original extent, so repeated straightening does not shrink cumulatively
    /// (spec 01 §5).
    pub crop_bound: Option<RotRect>,
}

impl DocState {
    /// A fresh state showing `image` as the single layer "背景" with id `layer_id`.
    pub fn from_image(image: Arc<Image>, layer_id: LayerId) -> DocState {
        let frame = Frame::initial(image.width as f64, image.height as f64);
        DocState {
            frame,
            layers: vec![Layer {
                id: layer_id,
                name: "背景".into(),
                visible: true,
                opacity: 1.0,
                blend: BlendMode::Normal,
                kind: LayerKind::Image {
                    pixels: image,
                    transform: LayerTransform::default(),
                    adjust: Adjustments::default(),
                },
            }],
            selected_layer: layer_id,
            crop_bound: None,
        }
    }

    pub fn layer(&self, id: LayerId) -> Option<&Layer> {
        self.layers.iter().find(|l| l.id == id)
    }

    pub fn layer_mut(&mut self, id: LayerId) -> Option<&mut Layer> {
        self.layers.iter_mut().find(|l| l.id == id)
    }

    pub fn layer_index(&self, id: LayerId) -> Option<usize> {
        self.layers.iter().position(|l| l.id == id)
    }

    /// The lowest image layer (there is always one).
    pub fn bottom_image_layer(&self) -> &Layer {
        self.layers
            .iter()
            .find(|l| l.is_image())
            .expect("a document always has an image layer")
    }

    pub fn canvas_width(&self) -> u32 {
        self.frame.size.width as u32
    }

    pub fn canvas_height(&self) -> u32 {
        self.frame.size.height as u32
    }
}

/// The output canvas, as a rotated rectangle in base space (spec 01 §4.1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Frame {
    pub center: Point,
    /// Integral width/height ≥ 1, stored as f64.
    pub size: Size,
    pub angle: f64,
    pub flip_h: bool,
}

impl Frame {
    /// The frame of a freshly opened `w × h` image.
    pub fn initial(w: f64, h: f64) -> Frame {
        Frame {
            center: Point::new(w / 2.0, h / 2.0),
            size: Size::new(w, h),
            angle: 0.0,
            flip_h: false,
        }
    }

    /// σ in spec 01 §5: −1 when mirrored.
    pub fn sigma(&self) -> f64 {
        if self.flip_h {
            -1.0
        } else {
            1.0
        }
    }

    /// Canvas point → base point: `q = center + R(angle)·F·(p − s/2)`.
    pub fn canvas_to_base(&self) -> Affine {
        Affine::translate(-self.size.width / 2.0, -self.size.height / 2.0)
            .then(&Affine::scale(self.sigma(), 1.0))
            .then(&Affine::rotate(self.angle))
            .then(&Affine::translate(self.center.x, self.center.y))
    }

    /// Base point → canvas point.
    pub fn base_to_canvas(&self) -> Affine {
        Affine::translate(-self.center.x, -self.center.y)
            .then(&Affine::rotate(-self.angle))
            .then(&Affine::scale(self.sigma(), 1.0))
            .then(&Affine::translate(self.size.width / 2.0, self.size.height / 2.0))
    }

    /// Apparent rotation of the image on screen, in (-180, 180].
    pub fn apparent_angle(&self) -> f64 {
        normalize_angle(-self.sigma() * self.angle)
    }

    /// The apparent rotation without quarter turns, in [-45, 45] (spec 01 §5).
    pub fn fine_angle(&self) -> f64 {
        let a = self.apparent_angle();
        a - 90.0 * (a / 90.0).round()
    }

    /// The frame as a rotated rectangle in base space.
    pub fn as_rot_rect(&self) -> RotRect {
        RotRect {
            cx: self.center.x,
            cy: self.center.y,
            width: self.size.width,
            height: self.size.height,
            angle: self.angle,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Layer {
    pub id: LayerId,
    pub name: String,
    pub visible: bool,
    /// 0.0..=1.0
    pub opacity: f32,
    pub blend: BlendMode,
    pub kind: LayerKind,
}

impl Layer {
    pub fn is_image(&self) -> bool {
        matches!(self.kind, LayerKind::Image { .. })
    }

    pub fn adjust(&self) -> &Adjustments {
        match &self.kind {
            LayerKind::Image { adjust, .. } | LayerKind::Adjustment { adjust } => adjust,
        }
    }

    pub fn adjust_mut(&mut self) -> &mut Adjustments {
        match &mut self.kind {
            LayerKind::Image { adjust, .. } | LayerKind::Adjustment { adjust } => adjust,
        }
    }
}

#[derive(Debug, Clone)]
pub enum LayerKind {
    Image {
        pixels: Arc<Image>,
        transform: LayerTransform,
        adjust: Adjustments,
    },
    /// Adjusts the composite of every layer below it.
    Adjustment { adjust: Adjustments },
}

impl PartialEq for LayerKind {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (
                LayerKind::Image {
                    pixels: p1,
                    transform: t1,
                    adjust: a1,
                },
                LayerKind::Image {
                    pixels: p2,
                    transform: t2,
                    adjust: a2,
                },
            ) => Arc::ptr_eq(p1, p2) && t1 == t2 && a1 == a2,
            (LayerKind::Adjustment { adjust: a1 }, LayerKind::Adjustment { adjust: a2 }) => a1 == a2,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    Difference,
}

/// Placement of an image layer in base space (spec 01 §4.2).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerTransform {
    pub tx: f64,
    pub ty: f64,
    pub rotation: f64,
    pub scale_x: f64,
    pub scale_y: f64,
}

impl Default for LayerTransform {
    fn default() -> Self {
        LayerTransform {
            tx: 0.0,
            ty: 0.0,
            rotation: 0.0,
            scale_x: 1.0,
            scale_y: 1.0,
        }
    }
}

impl LayerTransform {
    pub const MIN_SCALE: f64 = 0.01;
    pub const MAX_SCALE: f64 = 100.0;

    /// Layer pixel → base point for a `w × h` layer image.
    pub fn layer_to_base(&self, w: f64, h: f64) -> Affine {
        Affine::translate(-w / 2.0, -h / 2.0)
            .then(&Affine::scale(self.scale_x, self.scale_y))
            .then(&Affine::rotate(self.rotation))
            .then(&Affine::translate(w / 2.0 + self.tx, h / 2.0 + self.ty))
    }

    /// Clamps scale magnitudes to 0.01..=100, keeping the sign (mirroring).
    pub fn clamped(mut self) -> Self {
        let clamp = |s: f64| {
            let m = s.abs().clamp(Self::MIN_SCALE, Self::MAX_SCALE);
            if s < 0.0 {
                -m
            } else {
                m
            }
        };
        self.scale_x = clamp(self.scale_x);
        self.scale_y = clamp(self.scale_y);
        self
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Metadata {
    pub dpi: (f64, f64),
    pub icc: Option<Arc<[u8]>>,
    pub source_format: Option<FileFormat>,
}

impl Default for Metadata {
    fn default() -> Self {
        Metadata {
            dpi: (96.0, 96.0),
            icc: None,
            source_format: None,
        }
    }
}

/// Non-destructive adjustment values (spec 01 §6). Ranges live in [`crate::params::PARAMS`].
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Adjustments {
    pub exposure: f32,
    pub brightness: f32,
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub black_point: f32,
    pub white_point: f32,
    pub gamma: f32,
    pub temperature: f32,
    pub tint: f32,
    pub saturation: f32,
    pub vibrance: f32,
    pub hue: f32,
    pub sharpen: f32,
    pub denoise: f32,
    pub grayscale: bool,
    pub invert: bool,
    pub binarize: Binarize,
}

impl Default for Adjustments {
    fn default() -> Self {
        Adjustments {
            exposure: 0.0,
            brightness: 0.0,
            contrast: 0.0,
            highlights: 0.0,
            shadows: 0.0,
            black_point: 0.0,
            white_point: 1.0,
            gamma: 1.0,
            temperature: 0.0,
            tint: 0.0,
            saturation: 0.0,
            vibrance: 0.0,
            hue: 0.0,
            sharpen: 0.0,
            denoise: 0.0,
            grayscale: false,
            invert: false,
            binarize: Binarize::default(),
        }
    }
}

impl Adjustments {
    /// True when every value is the default and binarisation is off.
    pub fn is_identity(&self) -> bool {
        let d = Adjustments::default();
        Adjustments {
            binarize: d.binarize.clone(),
            ..self.clone()
        } == d
            && !self.binarize.enabled
    }

    /// Whether any spatial filter (denoise, sharpen, adaptive binarize) is active.
    pub fn has_spatial(&self) -> bool {
        self.denoise > 0.0
            || self.sharpen > 0.0
            || (self.binarize.enabled && self.binarize.method == BinarizeMethod::Adaptive)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Binarize {
    pub enabled: bool,
    pub method: BinarizeMethod,
    pub threshold: f32,
    pub radius: f32,
    pub offset: f32,
    pub softness: f32,
}

impl Default for Binarize {
    fn default() -> Self {
        Binarize {
            enabled: false,
            method: BinarizeMethod::Fixed,
            threshold: 128.0,
            radius: 25.0,
            offset: 10.0,
            softness: 0.0,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BinarizeMethod {
    #[default]
    Fixed,
    Adaptive,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Point, b: Point) -> bool {
        a.dist(b) < 1e-9
    }

    #[test]
    fn frame_roundtrip() {
        for flip in [false, true] {
            let f = Frame {
                center: Point::new(120.5, 80.0),
                size: Size::new(300.0, 170.0),
                angle: 23.0,
                flip_h: flip,
            };
            let to = f.canvas_to_base();
            let back = f.base_to_canvas();
            for p in [
                Point::new(0.0, 0.0),
                Point::new(299.0, 3.5),
                Point::new(-40.0, 1000.0),
            ] {
                assert!(close(back.apply(to.apply(p)), p));
            }
            // The canvas centre maps to the frame centre.
            assert!(close(to.apply(Point::new(150.0, 85.0)), f.center));
        }
    }

    #[test]
    fn initial_frame_is_identity() {
        let f = Frame::initial(640.0, 480.0);
        let m = f.canvas_to_base();
        assert!(close(m.apply(Point::new(10.0, 20.0)), Point::new(10.0, 20.0)));
    }

    #[test]
    fn layer_transform_identity_and_centre() {
        let t = LayerTransform::default();
        let m = t.layer_to_base(100.0, 50.0);
        assert!(close(m.apply(Point::new(3.0, 4.0)), Point::new(3.0, 4.0)));
        let t = LayerTransform {
            tx: 10.0,
            ty: -5.0,
            rotation: 90.0,
            scale_x: 2.0,
            scale_y: 1.0,
        };
        let m = t.layer_to_base(100.0, 50.0);
        // The layer centre goes to (w/2 + tx, h/2 + ty).
        assert!(close(m.apply(Point::new(50.0, 25.0)), Point::new(60.0, 20.0)));
    }

    #[test]
    fn fine_angle_strips_quarter_turns() {
        let mut f = Frame::initial(10.0, 10.0);
        f.angle = -(90.0 + 1.5);
        assert!((f.fine_angle() - 1.5).abs() < 1e-12);
        f.flip_h = true;
        assert!((f.fine_angle() - -1.5).abs() < 1e-12);
    }

    #[test]
    fn identity_adjustments() {
        let mut a = Adjustments::default();
        assert!(a.is_identity());
        a.binarize.threshold = 50.0; // irrelevant while disabled
        assert!(a.is_identity());
        a.binarize.enabled = true;
        assert!(!a.is_identity());
        let a = Adjustments {
            contrast: 1.0,
            ..Default::default()
        };
        assert!(!a.is_identity());
    }
}
