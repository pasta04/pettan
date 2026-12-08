//! Direct2D / DirectWrite: factories, the window's render target and the [`Painter`]
//! implementation (spec 05 §1.1, §6.2).

use crate::ui::{theme, Color, Painter, TextAlign, TextStyle};
use pettan_core::geom::{Point, Rect, Size};
use std::collections::HashMap;
use windows::core::{Result, HSTRING};
use windows::Foundation::Numerics::{Matrix3x2, Vector2};
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

/// Device-independent resources, created at the first `WM_PAINT` (spec 05 §2 step 6).
pub struct Graphics {
    d2d: ID2D1Factory,
    dwrite: IDWriteFactory,
    family: HSTRING,
    /// Text formats by (pixel size, alignment); sizes change with the DPI.
    formats: HashMap<(u32, TextAlign), IDWriteTextFormat>,
}

impl Graphics {
    pub fn new() -> Result<Graphics> {
        // SAFETY: plain factory constructors; the returned interfaces own their references.
        let (d2d, dwrite) = unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dwrite: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            (d2d, dwrite)
        };
        let family = if font_exists(&dwrite, theme::FONT_FAMILY) {
            theme::FONT_FAMILY
        } else {
            theme::FONT_FALLBACK
        };
        Ok(Graphics {
            d2d,
            dwrite,
            family: HSTRING::from(family),
            formats: HashMap::new(),
        })
    }

    fn format(&mut self, style: TextStyle) -> Result<IDWriteTextFormat> {
        let size = style.size.max(1.0).round() as u32;
        if let Some(f) = self.formats.get(&(size, style.align)) {
            return Ok(f.clone());
        }
        // SAFETY: arguments are valid for the duration of the calls.
        let f = unsafe {
            let f = self.dwrite.CreateTextFormat(
                &self.family,
                None,
                DWRITE_FONT_WEIGHT_NORMAL,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size as f32,
                &HSTRING::from("ja-jp"),
            )?;
            f.SetTextAlignment(match style.align {
                TextAlign::Leading => DWRITE_TEXT_ALIGNMENT_LEADING,
                TextAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                TextAlign::Trailing => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            f
        };
        self.formats.insert((size, style.align), f.clone());
        Ok(f)
    }
}

fn font_exists(dwrite: &IDWriteFactory, family: &str) -> bool {
    // SAFETY: out-pointers point to live locals.
    unsafe {
        let mut coll = None;
        if dwrite.GetSystemFontCollection(&mut coll, false).is_err() {
            return false;
        }
        let Some(coll) = coll else { return false };
        let (mut index, mut exists) = (0u32, windows::core::BOOL(0));
        coll.FindFamilyName(&HSTRING::from(family), &mut index, &mut exists)
            .is_ok()
            && exists.as_bool()
    }
}

/// The window's render target and its device-dependent resources.
pub struct WindowTarget {
    target: ID2D1HwndRenderTarget,
    brush: ID2D1SolidColorBrush,
}

impl WindowTarget {
    pub fn new(g: &Graphics, hwnd: HWND, width: u32, height: u32) -> Result<WindowTarget> {
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            ..Default::default()
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd,
            pixelSize: D2D_SIZE_U { width, height },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        // SAFETY: the property structs live across the calls.
        unsafe {
            let target = g.d2d.CreateHwndRenderTarget(&props, &hwnd_props)?;
            // One Direct2D unit = one physical pixel; DIP scaling is ours (spec 05 §6.2).
            target.SetDpi(96.0, 96.0);
            let brush = target.CreateSolidColorBrush(&color_f(theme::TEXT), None)?;
            Ok(WindowTarget { target, brush })
        }
    }

    pub fn resize(&self, width: u32, height: u32) -> Result<()> {
        // SAFETY: valid size struct.
        unsafe { self.target.Resize(&D2D_SIZE_U { width, height }) }
    }

    /// Draws one frame with `f`. Returns `Ok(false)` when the target was lost and must be
    /// recreated (`D2DERR_RECREATE_TARGET`).
    pub fn draw(&self, g: &mut Graphics, f: impl FnOnce(&mut dyn Painter)) -> Result<bool> {
        // SAFETY: BeginDraw/EndDraw are paired; the painter does not outlive this call.
        unsafe {
            self.target.BeginDraw();
            self.target.SetTransform(&Matrix3x2::identity());
            {
                let mut p = D2dPainter {
                    target: &self.target,
                    brush: &self.brush,
                    graphics: g,
                };
                f(&mut p);
            }
            match self.target.EndDraw(None, None) {
                Ok(()) => Ok(true),
                Err(e) if e.code() == D2DERR_RECREATE_TARGET => Ok(false),
                Err(e) => Err(e),
            }
        }
    }
}

fn color_f(c: Color) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c.r as f32 / 255.0,
        g: c.g as f32 / 255.0,
        b: c.b as f32 / 255.0,
        a: c.a as f32 / 255.0,
    }
}

fn rect_f(r: Rect) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.x as f32,
        top: r.y as f32,
        right: r.right() as f32,
        bottom: r.bottom() as f32,
    }
}

fn point(p: Point) -> Vector2 {
    Vector2 {
        x: p.x as f32,
        y: p.y as f32,
    }
}

/// [`Painter`] over any `ID2D1RenderTarget` (the window's, or a WIC bitmap's for
/// `--ui-snapshot` in T4-3).
pub struct D2dPainter<'a> {
    target: &'a ID2D1RenderTarget,
    brush: &'a ID2D1SolidColorBrush,
    graphics: &'a mut Graphics,
}

impl D2dPainter<'_> {
    fn brush(&self, c: Color) -> &ID2D1SolidColorBrush {
        // SAFETY: valid colour struct.
        unsafe { self.brush.SetColor(&color_f(c)) };
        self.brush
    }

    fn path(&self, points: &[Point]) -> Option<ID2D1PathGeometry> {
        let (first, rest) = points.split_first()?;
        // SAFETY: the sink is closed before the geometry is used.
        unsafe {
            let geo = self.graphics.d2d.CreatePathGeometry().ok()?;
            let sink = geo.Open().ok()?;
            sink.BeginFigure(point(*first), D2D1_FIGURE_BEGIN_FILLED);
            let rest: Vec<Vector2> = rest.iter().map(|&p| point(p)).collect();
            sink.AddLines(&rest);
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close().ok()?;
            Some(geo)
        }
    }
}

impl Painter for D2dPainter<'_> {
    fn fill_rect(&mut self, r: Rect, color: Color) {
        // SAFETY: drawing calls between BeginDraw and EndDraw with valid arguments.
        unsafe { self.target.FillRectangle(&rect_f(r), self.brush(color)) }
    }

    fn stroke_rect(&mut self, r: Rect, color: Color, width: f64) {
        // SAFETY: as above.
        unsafe {
            self.target
                .DrawRectangle(&rect_f(r), self.brush(color), width as f32, None)
        }
    }

    fn fill_rounded_rect(&mut self, r: Rect, radius: f64, color: Color) {
        let rr = D2D1_ROUNDED_RECT {
            rect: rect_f(r),
            radiusX: radius as f32,
            radiusY: radius as f32,
        };
        // SAFETY: as above.
        unsafe { self.target.FillRoundedRectangle(&rr, self.brush(color)) }
    }

    fn line(&mut self, a: Point, b: Point, color: Color, width: f64) {
        // SAFETY: as above.
        unsafe {
            self.target
                .DrawLine(point(a), point(b), self.brush(color), width as f32, None)
        }
    }

    fn polygon(&mut self, points: &[Point], fill: Option<Color>, stroke: Option<(Color, f64)>) {
        let Some(geo) = self.path(points) else { return };
        // SAFETY: as above.
        unsafe {
            if let Some(c) = fill {
                self.target.FillGeometry(&geo, self.brush(c), None);
            }
            if let Some((c, w)) = stroke {
                self.target.DrawGeometry(&geo, self.brush(c), w as f32, None);
            }
        }
    }

    fn text(&mut self, s: &str, r: Rect, style: TextStyle, color: Color) {
        if s.is_empty() || r.is_empty() {
            return;
        }
        let Ok(format) = self.graphics.format(style) else {
            return;
        };
        let wide: Vec<u16> = s.encode_utf16().collect();
        // SAFETY: as above.
        unsafe {
            self.target.DrawText(
                &wide,
                &format,
                &rect_f(r),
                self.brush(color),
                D2D1_DRAW_TEXT_OPTIONS_CLIP,
                DWRITE_MEASURING_MODE_NATURAL,
            )
        }
    }

    fn measure_text(&mut self, s: &str, style: TextStyle) -> Size {
        let Ok(format) = self.graphics.format(style) else {
            return Size::new(0.0, 0.0);
        };
        let wide: Vec<u16> = s.encode_utf16().collect();
        // SAFETY: the metrics out-pointer points to a live local.
        unsafe {
            let Ok(layout) = self
                .graphics
                .dwrite
                .CreateTextLayout(&wide, &format, f32::MAX, f32::MAX)
            else {
                return Size::new(0.0, 0.0);
            };
            let mut m = DWRITE_TEXT_METRICS::default();
            if layout.GetMetrics(&mut m).is_err() {
                return Size::new(0.0, 0.0);
            }
            Size::new(m.widthIncludingTrailingWhitespace as f64, m.height as f64)
        }
    }

    fn push_clip(&mut self, r: Rect) {
        // SAFETY: as above; every push is paired with a pop by the caller.
        unsafe {
            self.target
                .PushAxisAlignedClip(&rect_f(r), D2D1_ANTIALIAS_MODE_ALIASED)
        }
    }

    fn pop_clip(&mut self) {
        // SAFETY: as above.
        unsafe { self.target.PopAxisAlignedClip() }
    }

    fn draw_canvas_bitmap(&mut self, _dest: Rect, _opacity: f64, _nearest: bool) {
        // The render thread and its bitmap come with T4-3 (spec 05 §6).
    }
}
