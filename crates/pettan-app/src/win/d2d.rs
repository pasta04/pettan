//! Direct2D / DirectWrite: factories, render targets (the window's and the `--ui-snapshot`
//! WIC bitmap) and the [`Painter`] implementation (spec 05 §1.1, §6.2, §12).

use crate::renderer::RenderedView;
use crate::ui::{theme, Color, Painter, TextAlign, TextStyle};
use crate::win::wic::WicCodec;
use pettan_core::codec::{Codec, EncodeBuffer, EncodeOptions, EncodePixel, FileFormat};
use pettan_core::geom::{Point, Rect, Size};
use std::collections::HashMap;
use std::path::Path;
use windows::core::{Interface, Result, HSTRING};
use windows::Foundation::Numerics::{Matrix3x2, Vector2};
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapCacheOnLoad, WICRect,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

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

fn target_properties() -> D2D1_RENDER_TARGET_PROPERTIES {
    D2D1_RENDER_TARGET_PROPERTIES {
        r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        ..Default::default()
    }
}

/// Identifies a render result: (document, generation, final stage).
type ImageKey = (u32, u64, bool);

/// A render target with its device-dependent resources. Each target gets its own (spec
/// 05 §6.2: the `--ui-snapshot` target cannot share the window's).
struct Surface {
    target: ID2D1RenderTarget,
    brush: ID2D1SolidColorBrush,
    /// The uploaded render result.
    canvas: Option<(ImageKey, ID2D1Bitmap)>,
}

impl Surface {
    fn new(target: ID2D1RenderTarget) -> Result<Surface> {
        // SAFETY: plain calls on a live render target.
        unsafe {
            // One Direct2D unit = one physical pixel; DIP scaling is ours (spec 05 §6.2).
            target.SetDpi(96.0, 96.0);
            let brush = target.CreateSolidColorBrush(&color_f(theme::TEXT), None)?;
            Ok(Surface {
                target,
                brush,
                canvas: None,
            })
        }
    }

    /// Uploads `image` unless it is the bitmap already held.
    fn upload(&mut self, image: Option<&RenderedView>) -> Result<()> {
        let Some(v) = image else {
            self.canvas = None;
            return Ok(());
        };
        let key = (v.doc, v.generation, v.final_stage);
        if self.canvas.as_ref().is_some_and(|(k, _)| *k == key) {
            return Ok(());
        }
        self.canvas = None;
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        // SAFETY: the buffer holds `height` rows of `width * 4` bytes and outlives the call,
        // which copies it.
        let bitmap = unsafe {
            self.target.CreateBitmap(
                D2D_SIZE_U {
                    width: v.width,
                    height: v.height,
                },
                Some(v.pixels.as_ptr() as *const _),
                v.width * 4,
                &props,
            )?
        };
        self.canvas = Some((key, bitmap));
        Ok(())
    }

    /// Draws one frame with `f`. Returns `Ok(false)` when the target was lost and must be
    /// recreated (`D2DERR_RECREATE_TARGET`).
    fn draw(
        &mut self,
        g: &mut Graphics,
        image: Option<&RenderedView>,
        f: impl FnOnce(&mut dyn Painter),
    ) -> Result<bool> {
        // A failed upload (e.g. out of memory) only leaves the canvas empty for this frame.
        let _ = self.upload(image);
        // SAFETY: BeginDraw/EndDraw are paired; the painter does not outlive this call.
        unsafe {
            self.target.BeginDraw();
            self.target.SetTransform(&Matrix3x2::identity());
            {
                let mut p = D2dPainter {
                    target: &self.target,
                    brush: &self.brush,
                    canvas: self.canvas.as_ref().map(|(_, b)| b),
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

/// The window's render target.
pub struct WindowTarget {
    hwnd_target: ID2D1HwndRenderTarget,
    surface: Surface,
}

impl WindowTarget {
    pub fn new(g: &Graphics, hwnd: HWND, width: u32, height: u32) -> Result<WindowTarget> {
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd,
            pixelSize: D2D_SIZE_U { width, height },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        // SAFETY: the property structs live across the call.
        let hwnd_target = unsafe { g.d2d.CreateHwndRenderTarget(&target_properties(), &hwnd_props)? };
        let surface = Surface::new(hwnd_target.cast()?)?;
        Ok(WindowTarget { hwnd_target, surface })
    }

    pub fn resize(&self, width: u32, height: u32) -> Result<()> {
        // SAFETY: valid size struct.
        unsafe { self.hwnd_target.Resize(&D2D_SIZE_U { width, height }) }
    }

    /// Draws one frame with `f`; `image` is what `draw_canvas_bitmap` shows. Returns
    /// `Ok(false)` when the target was lost and must be recreated.
    pub fn draw(
        &mut self,
        g: &mut Graphics,
        image: Option<&RenderedView>,
        f: impl FnOnce(&mut dyn Painter),
    ) -> Result<bool> {
        self.surface.draw(g, image, f)
    }
}

/// `--ui-snapshot`: draws a frame of `width` × `height` pixels with `f` into a WIC bitmap
/// and saves it as PNG (spec 05 §12). Returns the error message on failure.
pub fn snapshot_png(
    g: &mut Graphics,
    width: u32,
    height: u32,
    image: Option<&RenderedView>,
    f: impl FnOnce(&mut dyn Painter),
    path: &Path,
) -> std::result::Result<(), String> {
    let fail = |what: &str, e: windows::core::Error| format!("{what}: {}", e.message());
    let (w, h) = (width.max(1), height.max(1));
    crate::win::sys::com_init_sta();
    // SAFETY: COM objects owned by this block; the buffer is sized for the whole bitmap.
    let pixels = unsafe {
        let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)
            .map_err(|e| fail("WIC を初期化できませんでした", e))?;
        let bitmap = wic
            .CreateBitmap(w, h, &GUID_WICPixelFormat32bppPBGRA, WICBitmapCacheOnLoad)
            .map_err(|e| fail("スナップショット用の画像を作れませんでした", e))?;
        let target = g
            .d2d
            .CreateWicBitmapRenderTarget(&bitmap, &target_properties())
            .map_err(|e| fail("スナップショット用の描画先を作れませんでした", e))?;
        let mut surface = Surface::new(target).map_err(|e| fail("描画の準備に失敗しました", e))?;
        let drawn = surface
            .draw(g, image, f)
            .map_err(|e| fail("スナップショットの描画に失敗しました", e))?;
        if !drawn {
            return Err("スナップショットの描画先が失われました".into());
        }
        drop(surface);
        let mut buf = vec![0u8; w as usize * h as usize * 4];
        let rect = WICRect {
            X: 0,
            Y: 0,
            Width: w as i32,
            Height: h as i32,
        };
        bitmap
            .CopyPixels(&rect, w * 4, &mut buf)
            .map_err(|e| fail("スナップショットの画素を読めませんでした", e))?;
        buf
    };
    let buf = EncodeBuffer {
        width: w,
        height: h,
        pixel: EncodePixel::Rgb8,
        data: pbgra_to_rgb(&pixels),
    };
    let opts = EncodeOptions {
        format: FileFormat::Png,
        quality: 100,
        dpi: (96.0, 96.0),
        icc: None,
        metadata_from: None,
    };
    WicCodec
        .encode_file(&buf, &opts, path)
        .map(|_| ())
        .map_err(|e| e.message)
}

/// Premultiplied BGRA → RGB. The frame is opaque, so un-premultiplying is only a guard.
fn pbgra_to_rgb(pixels: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity(pixels.len() / 4 * 3);
    for px in pixels.as_chunks::<4>().0 {
        let a = px[3] as u32;
        let un = |c: u8| {
            (c as u32 * 255 + a / 2)
                .checked_div(a)
                .map_or(0, |v| v.min(255) as u8)
        };
        rgb.extend_from_slice(&[un(px[2]), un(px[1]), un(px[0])]);
    }
    rgb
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
/// `--ui-snapshot`).
pub struct D2dPainter<'a> {
    target: &'a ID2D1RenderTarget,
    brush: &'a ID2D1SolidColorBrush,
    canvas: Option<&'a ID2D1Bitmap>,
    graphics: &'a mut Graphics,
}

impl D2dPainter<'_> {
    fn brush(&self, c: Color) -> &ID2D1SolidColorBrush {
        // SAFETY: valid colour struct.
        unsafe { self.brush.SetColor(&color_f(c)) };
        self.brush
    }

    fn path(&self, points: &[Point]) -> Option<ID2D1PathGeometry> {
        self.figure(points, true)
    }

    fn figure(&self, points: &[Point], closed: bool) -> Option<ID2D1PathGeometry> {
        let (first, rest) = points.split_first()?;
        // SAFETY: the sink is closed before the geometry is used.
        unsafe {
            let geo = self.graphics.d2d.CreatePathGeometry().ok()?;
            let sink = geo.Open().ok()?;
            sink.BeginFigure(point(*first), D2D1_FIGURE_BEGIN_FILLED);
            let rest: Vec<Vector2> = rest.iter().map(|&p| point(p)).collect();
            sink.AddLines(&rest);
            sink.EndFigure(if closed {
                D2D1_FIGURE_END_CLOSED
            } else {
                D2D1_FIGURE_END_OPEN
            });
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

    fn polyline(&mut self, points: &[Point], color: Color, width: f64) {
        let Some(geo) = self.figure(points, false) else {
            return;
        };
        // SAFETY: as above.
        unsafe {
            self.target
                .DrawGeometry(&geo, self.brush(color), width as f32, None)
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
            // Centred or trailing formats in an f32::MAX-wide box give a degenerate width
            // (seen on the region labels): measure as leading text, the width is the same.
            let _ = layout.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING);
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

    fn draw_canvas_bitmap(&mut self, dest: Rect, opacity: f64, nearest: bool) {
        let Some(bitmap) = self.canvas else { return };
        let mode = if nearest {
            D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR
        } else {
            D2D1_BITMAP_INTERPOLATION_MODE_LINEAR
        };
        // SAFETY: as above.
        unsafe {
            self.target
                .DrawBitmap(bitmap, Some(&rect_f(dest)), opacity as f32, mode, None)
        }
    }
}
