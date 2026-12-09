//! Direct2D / DirectWrite: factories, devices, render targets (the window's and the
//! `--ui-snapshot` WIC bitmap) and the [`Painter`] implementation (spec 05 §1.1, §2, §6.2,
//! §12).

use crate::renderer::RenderedView;
use crate::ui::{self, theme, Color, Painter, TextAlign, TextStyle};
use crate::win::wic::WicCodec;
use pettan_core::codec::{Codec, EncodeBuffer, EncodeOptions, EncodePixel, FileFormat};
use pettan_core::geom::{Point, Rect, Size};
use std::collections::HashMap;
use std::path::Path;
use std::sync::mpsc::{self, Receiver};
use std::time::Instant;
use windows::core::{Interface, Result, HSTRING};
use windows::Foundation::Numerics::{Matrix3x2, Vector2};
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, E_POINTER, HMODULE, HWND};
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGIAdapter, IDXGIDevice, IDXGIFactory2, IDXGISurface, IDXGISwapChain1, DXGI_ERROR_DEVICE_REMOVED,
    DXGI_ERROR_DEVICE_RESET, DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT, DXGI_SCALING_STRETCH,
    DXGI_SWAP_CHAIN_DESC1, DXGI_SWAP_CHAIN_FLAG, DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
    DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::Graphics::Imaging::{
    CLSID_WICImagingFactory, GUID_WICPixelFormat32bppPBGRA, IWICImagingFactory, WICBitmapCacheOnLoad, WICRect,
};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};

fn ms_since(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

/// How long [`Graphics::new`] took, for `--bench-startup` (spec 05 §12).
#[derive(Debug, Clone, Copy, Default)]
pub struct GraphicsTimes {
    pub d2d_factory_ms: f64,
    /// The DirectWrite factory and the font lookup.
    pub dwrite_ms: f64,
}

/// Device-independent resources, created at the first `WM_PAINT` (spec 05 §2 step 6).
pub struct Graphics {
    /// Multi-threaded: the hardware device is made from it on another thread while the UI
    /// thread draws with the WARP one (spec 05 §2 step 7, §6.2). Every target and geometry
    /// comes from this one factory, as Direct2D requires.
    d2d: ID2D1Factory1,
    dwrite: IDWriteFactory,
    family: HSTRING,
    /// Text formats by (pixel size, alignment); sizes change with the DPI.
    formats: HashMap<(u32, TextAlign), IDWriteTextFormat>,
}

impl Graphics {
    pub fn new() -> Result<(Graphics, GraphicsTimes)> {
        let t = Instant::now();
        // SAFETY: plain factory constructor; the returned interface owns its reference.
        let d2d: ID2D1Factory1 = unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_MULTI_THREADED, None)? };
        let d2d_factory_ms = ms_since(t);
        let t = Instant::now();
        // SAFETY: as above.
        let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        let family = if font_exists(&dwrite, theme::FONT_FAMILY) {
            theme::FONT_FAMILY
        } else {
            theme::FONT_FALLBACK
        };
        let dwrite_ms = ms_since(t);
        let g = Graphics {
            d2d,
            dwrite,
            family: HSTRING::from(family),
            formats: HashMap::new(),
        };
        Ok((
            g,
            GraphicsTimes {
                d2d_factory_ms,
                dwrite_ms,
            },
        ))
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

/// Identifies a render result: (document, generation, final stage, overview).
type ImageKey = (u32, u64, bool, bool);

/// The render results a frame draws (spec 05 §6.2): the latest one (`draw_canvas_bitmap`)
/// and the underlay of the whole canvas (`draw_canvas_underlay`).
#[derive(Debug, Clone, Copy, Default)]
pub struct CanvasImages<'a> {
    pub shown: Option<&'a RenderedView>,
    pub underlay: Option<&'a RenderedView>,
}

fn image_key(v: &RenderedView) -> ImageKey {
    (v.doc, v.generation, v.final_stage, v.overview)
}

/// How long the parts of the last frame took, for `--bench-startup` (spec 05 §12).
#[derive(Debug, Clone, Copy, Default)]
pub struct FrameTimes {
    pub upload_ms: f64,
    pub draw_ms: f64,
    pub present_ms: f64,
}

/// A render target with its device-dependent resources. Each target gets its own (spec
/// 05 §6.2: the `--ui-snapshot` target cannot share the window's).
struct Surface {
    target: ID2D1RenderTarget,
    brush: ID2D1SolidColorBrush,
    /// The uploaded render result.
    canvas: Option<(ImageKey, ID2D1Bitmap)>,
    /// The uploaded underlay.
    underlay: Option<(ImageKey, ID2D1Bitmap)>,
    /// The checkerboard's tiled brush and its square size in pixels.
    checker: Option<(u32, ID2D1BitmapBrush)>,
    times: FrameTimes,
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
                underlay: None,
                checker: None,
                times: FrameTimes::default(),
            })
        }
    }

    /// Uploads the images unless they are the bitmaps already held. A failed upload (e.g. out
    /// of memory) only leaves that bitmap out of this frame.
    fn upload(&mut self, images: CanvasImages<'_>) {
        let canvas = self.canvas.take();
        self.canvas = images.shown.and_then(|v| self.reuse_or_create(v, [&canvas]));
        let underlay = self.underlay.take();
        // A final stage covering the whole canvas is often the underlay as well.
        self.underlay = images
            .underlay
            .and_then(|v| self.reuse_or_create(v, [&underlay, &self.canvas]));
    }

    fn reuse_or_create<const N: usize>(
        &self,
        v: &RenderedView,
        held: [&Option<(ImageKey, ID2D1Bitmap)>; N],
    ) -> Option<(ImageKey, ID2D1Bitmap)> {
        let key = image_key(v);
        if let Some(found) = held.into_iter().flatten().find(|(k, _)| *k == key) {
            return Some(found.clone());
        }
        self.create_bitmap(v).ok().map(|b| (key, b))
    }

    fn create_bitmap(&self, v: &RenderedView) -> Result<ID2D1Bitmap> {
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
        unsafe {
            self.target.CreateBitmap(
                D2D_SIZE_U {
                    width: v.width,
                    height: v.height,
                },
                Some(v.pixels.as_ptr() as *const _),
                v.width * 4,
                &props,
            )
        }
    }

    /// Draws one frame with `f`. Returns `Ok(false)` when the target was lost and must be
    /// recreated (`D2DERR_RECREATE_TARGET`).
    fn draw(
        &mut self,
        g: &mut Graphics,
        images: CanvasImages<'_>,
        f: impl FnOnce(&mut dyn Painter),
    ) -> Result<bool> {
        let started = Instant::now();
        self.upload(images);
        self.times.upload_ms = ms_since(started);
        let started = Instant::now();
        // SAFETY: BeginDraw/EndDraw are paired; the painter does not outlive this call.
        let result = unsafe {
            self.target.BeginDraw();
            self.target.SetTransform(&Matrix3x2::identity());
            {
                let mut p = D2dPainter {
                    target: &self.target,
                    brush: &self.brush,
                    canvas: self.canvas.as_ref().map(|(_, b)| b),
                    underlay: self.underlay.as_ref().map(|(_, b)| b),
                    checker: &mut self.checker,
                    graphics: g,
                };
                f(&mut p);
            }
            match self.target.EndDraw(None, None) {
                Ok(()) => Ok(true),
                Err(e) if e.code() == D2DERR_RECREATE_TARGET => Ok(false),
                Err(e) => Err(e),
            }
        };
        self.times.draw_ms = ms_since(started);
        self.times.present_ms = 0.0;
        result
    }
}

/// Which Direct3D driver a [`Device`] runs on (spec 05 §6.2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceKind {
    /// The software rasteriser: quick to create (no GPU driver is loaded), used for the
    /// first frame.
    Warp,
    /// The GPU: initialising its driver can take hundreds of milliseconds (issue #5), so it
    /// is created on another thread after the first frame.
    Hardware,
}

/// A Direct3D 11 device and the Direct2D device on it.
pub struct Device {
    d3d: ID3D11Device,
    d2d: ID2D1Device,
    pub kind: DeviceKind,
}

impl Device {
    pub fn new(g: &Graphics, kind: DeviceKind) -> Result<Device> {
        create_device(&g.d2d, kind)
    }
}

fn create_device(factory: &ID2D1Factory1, kind: DeviceKind) -> Result<Device> {
    let driver = match kind {
        DeviceKind::Warp => D3D_DRIVER_TYPE_WARP,
        DeviceKind::Hardware => D3D_DRIVER_TYPE_HARDWARE,
    };
    // SAFETY: the out-pointer points to a live local; BGRA support is what Direct2D needs.
    unsafe {
        let mut d3d = None;
        D3D11CreateDevice(
            None::<&IDXGIAdapter>,
            driver,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut d3d),
            None,
            None,
        )?;
        let d3d: ID3D11Device = d3d.ok_or_else(|| windows::core::Error::from_hresult(E_POINTER))?;
        let dxgi: IDXGIDevice = d3d.cast()?;
        let d2d = factory.CreateDevice(&dxgi)?;
        Ok(Device { d3d, d2d, kind })
    }
}

/// The hardware device made on another thread, with how long that took (ms).
pub type HardwareResult = std::result::Result<(Device, f64), String>;

/// Starts creating the hardware device on its own thread (spec 05 §2 step 7). `done` is
/// called on that thread once the result is in the returned channel.
pub fn spawn_hardware_device(
    g: &Graphics,
    done: impl FnOnce() + Send + 'static,
) -> std::io::Result<Receiver<HardwareResult>> {
    let factory = g.d2d.clone();
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("gpu-device".into())
        .spawn(move || {
            let t = Instant::now();
            let r = create_device(&factory, DeviceKind::Hardware)
                .map(|d| (d, ms_since(t)))
                .map_err(|e| e.message());
            drop(factory);
            let _ = tx.send(r);
            done();
        })?;
    Ok(rx)
}

/// The window's render target: a device context drawing into a flip-model swap chain.
pub struct WindowTarget {
    dc: ID2D1DeviceContext,
    /// `None` only while being dropped.
    swap: Option<IDXGISwapChain1>,
    d3d: ID3D11Device,
    surface: Surface,
    pub kind: DeviceKind,
}

fn bind_back_buffer(dc: &ID2D1DeviceContext, swap: &IDXGISwapChain1) -> Result<()> {
    let props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT {
            format: DXGI_FORMAT_B8G8R8A8_UNORM,
            alphaMode: D2D1_ALPHA_MODE_IGNORE,
        },
        dpiX: 96.0,
        dpiY: 96.0,
        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET | D2D1_BITMAP_OPTIONS_CANNOT_DRAW,
        ..Default::default()
    };
    // SAFETY: the property struct lives across the call; the bitmap holds the buffer.
    unsafe {
        let buffer: IDXGISurface = swap.GetBuffer(0)?;
        let bitmap = dc.CreateBitmapFromDxgiSurface(&buffer, Some(&props))?;
        dc.SetTarget(&bitmap);
    }
    Ok(())
}

impl WindowTarget {
    pub fn new(device: &Device, hwnd: HWND, width: u32, height: u32) -> Result<WindowTarget> {
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: width.max(1),
            Height: height.max(1),
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_SEQUENTIAL,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            ..Default::default()
        };
        // SAFETY: COM calls on live interfaces; the description lives across the call.
        let (dc, swap) = unsafe {
            let dc = device.d2d.CreateDeviceContext(D2D1_DEVICE_CONTEXT_OPTIONS_NONE)?;
            let dxgi: IDXGIDevice = device.d3d.cast()?;
            let factory: IDXGIFactory2 = dxgi.GetAdapter()?.GetParent()?;
            let swap = factory.CreateSwapChainForHwnd(&device.d3d, hwnd, &desc, None, None)?;
            // Alt+Enter must not switch to exclusive full screen.
            let _ = factory.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
            (dc, swap)
        };
        bind_back_buffer(&dc, &swap)?;
        let surface = Surface::new(dc.cast()?)?;
        Ok(WindowTarget {
            dc,
            swap: Some(swap),
            d3d: device.d3d.clone(),
            surface,
            kind: device.kind,
        })
    }

    /// The parts of the last frame drawn with [`WindowTarget::draw`].
    pub fn frame_times(&self) -> FrameTimes {
        self.surface.times
    }

    pub fn resize(&self, width: u32, height: u32) -> Result<()> {
        // Minimised: keep the buffers, nothing is shown.
        if width == 0 || height == 0 {
            return Ok(());
        }
        let Some(swap) = &self.swap else {
            return Ok(());
        };
        // SAFETY: the target bitmap, the only reference to the back buffer, is released
        // before ResizeBuffers, as DXGI requires.
        unsafe {
            self.dc.SetTarget(None);
            swap.ResizeBuffers(0, width, height, DXGI_FORMAT_UNKNOWN, DXGI_SWAP_CHAIN_FLAG(0))?;
        }
        bind_back_buffer(&self.dc, swap)
    }

    /// Draws one frame with `f` and presents it; `images` are what `draw_canvas_bitmap` and
    /// `draw_canvas_underlay` show. Returns `Ok(false)` when the device was lost and must be
    /// recreated.
    pub fn draw(
        &mut self,
        g: &mut Graphics,
        images: CanvasImages<'_>,
        f: impl FnOnce(&mut dyn Painter),
    ) -> Result<bool> {
        if !self.surface.draw(g, images, f)? {
            return Ok(false);
        }
        let Some(swap) = &self.swap else {
            return Ok(false);
        };
        // Sync interval 1, like the HWND render target before: no frames faster than the
        // display refreshes.
        let started = Instant::now();
        // SAFETY: plain call on a live swap chain.
        let hr = unsafe { swap.Present(1, DXGI_PRESENT(0)) };
        self.surface.times.present_ms = ms_since(started);
        if hr == DXGI_ERROR_DEVICE_REMOVED || hr == DXGI_ERROR_DEVICE_RESET {
            return Ok(false);
        }
        hr.ok().map(|()| true)
    }
}

impl Drop for WindowTarget {
    fn drop(&mut self) {
        // A window has one flip-model swap chain at a time, and Direct3D destroys objects
        // lazily: really release this one before another is made for the window (switching
        // from WARP to the hardware device, or after a device loss).
        // SAFETY: plain calls on live interfaces.
        unsafe {
            self.dc.SetTarget(None);
            self.swap = None;
            if let Ok(ctx) = self.d3d.GetImmediateContext() {
                ctx.ClearState();
                ctx.Flush();
            }
        }
    }
}

/// `--ui-snapshot`: draws a frame of `width` × `height` pixels with `f` into a WIC bitmap
/// and saves it as PNG (spec 05 §12). Returns the error message on failure.
pub fn snapshot_png(
    g: &mut Graphics,
    width: u32,
    height: u32,
    images: CanvasImages<'_>,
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
            .draw(g, images, f)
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
    underlay: Option<&'a ID2D1Bitmap>,
    checker: &'a mut Option<(u32, ID2D1BitmapBrush)>,
    graphics: &'a mut Graphics,
}

impl D2dPainter<'_> {
    fn brush(&self, c: Color) -> &ID2D1SolidColorBrush {
        // SAFETY: valid colour struct.
        unsafe { self.brush.SetColor(&color_f(c)) };
        self.brush
    }

    fn path(&self, points: &[Point]) -> Option<ID2D1PathGeometry1> {
        self.figure(points, true)
    }

    fn figure(&self, points: &[Point], closed: bool) -> Option<ID2D1PathGeometry1> {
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

/// Squares larger than this are drawn one by one (a tile would be needlessly large).
const MAX_TILE_CELL: u32 = 64;

impl D2dPainter<'_> {
    /// The checkerboard brush for `cell`-pixel squares, made on first use on this target.
    fn checker_brush(&mut self, cell: u32, dark: Color, light: Color) -> Option<ID2D1BitmapBrush> {
        if let Some((c, b)) = self.checker.as_ref() {
            if *c == cell {
                return Some(b.clone());
            }
        }
        let side = 2 * cell;
        let pixels = ui::canvas::checker_tile(cell, dark, light);
        let props = D2D1_BITMAP_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
        };
        let brush_props = D2D1_BITMAP_BRUSH_PROPERTIES {
            extendModeX: D2D1_EXTEND_MODE_WRAP,
            extendModeY: D2D1_EXTEND_MODE_WRAP,
            // Pixel centres meet texel centres at whole-pixel origins (the same colours as
            // the squares); a fractional origin blends one pixel at the edges, like the
            // antialiased edges of the squares.
            interpolationMode: D2D1_BITMAP_INTERPOLATION_MODE_LINEAR,
        };
        // SAFETY: the pixel buffer holds `side` rows of `side * 4` bytes and outlives the
        // call, which copies it.
        let brush = unsafe {
            let bitmap = self
                .target
                .CreateBitmap(
                    D2D_SIZE_U {
                        width: side,
                        height: side,
                    },
                    Some(pixels.as_ptr() as *const _),
                    side * 4,
                    &props,
                )
                .ok()?;
            self.target
                .CreateBitmapBrush(&bitmap, Some(&brush_props), None)
                .ok()?
        };
        *self.checker = Some((cell, brush.clone()));
        Some(brush)
    }
}

impl Painter for D2dPainter<'_> {
    fn fill_checker(&mut self, area: Rect, origin: Point, cell: f64, dark: Color, light: Color) {
        let px = cell.round();
        let brush = (px >= 1.0 && px <= MAX_TILE_CELL as f64)
            .then(|| self.checker_brush(px as u32, dark, light))
            .flatten();
        let Some(brush) = brush else {
            ui::canvas::fill_checker_squares(self, area, origin, cell, dark, light);
            return;
        };
        // SAFETY: drawing calls between BeginDraw and EndDraw with valid arguments.
        unsafe {
            brush.SetTransform(&Matrix3x2::translation(origin.x as f32, origin.y as f32));
            self.target.FillRectangle(&rect_f(area), &brush);
        }
    }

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

    fn draw_canvas_underlay(&mut self, dest: Rect, nearest: bool) {
        let Some(bitmap) = self.underlay else { return };
        draw_bitmap(self.target, bitmap, dest, 1.0, nearest);
    }

    fn draw_canvas_bitmap(&mut self, dest: Rect, opacity: f64, nearest: bool) {
        let Some(bitmap) = self.canvas else { return };
        draw_bitmap(self.target, bitmap, dest, opacity, nearest);
    }
}

fn draw_bitmap(target: &ID2D1RenderTarget, bitmap: &ID2D1Bitmap, dest: Rect, opacity: f64, nearest: bool) {
    let mode = if nearest {
        D2D1_BITMAP_INTERPOLATION_MODE_NEAREST_NEIGHBOR
    } else {
        D2D1_BITMAP_INTERPOLATION_MODE_LINEAR
    };
    // SAFETY: a live bitmap of this target, drawn between BeginDraw and EndDraw.
    unsafe { target.DrawBitmap(bitmap, Some(&rect_f(dest)), opacity as f32, mode, None) }
}
