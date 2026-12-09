//! `WicCodec`: the Windows Imaging Component implementation of `pettan_core::Codec`
//! (spec 05 §9). Runs on worker threads (COM MTA); one `IWICImagingFactory` per thread.
//! Format decisions and pixel packing are in the OS-independent `crate::wic`.

use crate::bench;
use crate::jobs::{PreviewDecoder, PreviewImage};
use crate::wic::{
    carries_exif, codec_hint, codec_missing_message, decode_target, encode_layout, extension,
    extension_list_contains, pack, preview_request, sanitize_dpi, tiff_compression, Orientation, SourceKind,
    TiffCompression, WicLayout,
};
use pettan_core::codec::{io_error, Codec, Decoded, EncodeBuffer, EncodeOptions, FileFormat};
use pettan_core::image::{check_dimensions, Image, PixelFormat};
use pettan_core::{Error, ErrorCode, Result};
use std::cell::RefCell;
use std::path::Path;
use windows::core::{Interface, GUID, HSTRING, PWSTR};
use windows::Win32::Foundation::{GENERIC_READ, GENERIC_WRITE, HGLOBAL, WINCODEC_ERR_COMPONENTNOTFOUND};
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::StructuredStorage::{
    CreateStreamOnHGlobal, IPropertyBag2, PropVariantClear, PROPBAG2, PROPVARIANT,
};
use windows::Win32::System::Com::{
    CoCreateInstance, IStream, CLSCTX_INPROC_SERVER, STATFLAG_NONAME, STATSTG, STREAM_SEEK_SET,
};
use windows::Win32::System::Variant::{VARENUM, VARIANT, VT_R4, VT_UI1, VT_UI2};

/// See the module documentation. Holds no COM objects itself, so it is `Send + Sync`.
#[derive(Debug, Default, Clone, Copy)]
pub struct WicCodec;

thread_local! {
    static FACTORY: RefCell<Option<IWICImagingFactory>> = const { RefCell::new(None) };
}

/// Rows per `CopyPixels` call for large images (spec 05 §9.1 step 4).
const BAND_ROWS: u32 = 1024;

const ORIENTATION: &str = "System.Photo.Orientation";

fn factory() -> Result<IWICImagingFactory> {
    FACTORY.with(|cell| {
        if let Some(f) = cell.borrow().as_ref() {
            return Ok(f.clone());
        }
        // Workers initialise COM themselves; this covers any other thread (e.g. tests).
        crate::win::sys::com_init_mta();
        // SAFETY: standard in-process COM activation.
        let f: IWICImagingFactory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER) }
                .map_err(|e| Error::internal(format!("WIC を初期化できませんでした: {}", e.message())))?;
        *cell.borrow_mut() = Some(f.clone());
        Ok(f)
    })
}

/// Win32 errors (facility 7) are I/O problems; anything else is the codec's complaint.
fn is_win32(e: &windows::core::Error) -> bool {
    (e.code().0 as u32 >> 16) & 0x1fff == 7
}

fn read_error(path: &Path, e: &windows::core::Error) -> Error {
    if is_win32(e) {
        Error::io(format!(
            "ファイルを読み込めません: {}: {}",
            path.display(),
            e.message()
        ))
    } else {
        Error::unsupported_format(format!(
            "画像を読み込めません。ファイルが壊れているか、対応していない形式です: {}({})",
            path.display(),
            e.message()
        ))
    }
}

fn write_error(e: &windows::core::Error) -> Error {
    Error::io(format!("画像を書き出せませんでした: {}", e.message()))
}

fn pixel_guid(f: PixelFormat) -> GUID {
    match f {
        PixelFormat::Gray8 => GUID_WICPixelFormat8bppGray,
        PixelFormat::Gray16 => GUID_WICPixelFormat16bppGray,
        PixelFormat::Rgba8 => GUID_WICPixelFormat32bppRGBA,
        PixelFormat::Rgba16 => GUID_WICPixelFormat64bppRGBA,
    }
}

fn layout_guid(l: WicLayout) -> GUID {
    match l {
        WicLayout::BlackWhite => GUID_WICPixelFormatBlackWhite,
        WicLayout::Gray8 => GUID_WICPixelFormat8bppGray,
        WicLayout::Gray16 => GUID_WICPixelFormat16bppGray,
        WicLayout::Bgr24 => GUID_WICPixelFormat24bppBGR,
        WicLayout::Rgb24 => GUID_WICPixelFormat24bppRGB,
        WicLayout::Rgb48 => GUID_WICPixelFormat48bppRGB,
        WicLayout::Bgra32 => GUID_WICPixelFormat32bppBGRA,
        WicLayout::Rgba64 => GUID_WICPixelFormat64bppRGBA,
    }
}

fn container_guid(f: FileFormat) -> Result<GUID> {
    match f {
        FileFormat::Jpeg => Ok(GUID_ContainerFormatJpeg),
        FileFormat::Png => Ok(GUID_ContainerFormatPng),
        FileFormat::Tiff => Ok(GUID_ContainerFormatTiff),
        other => Err(Error::invalid(format!(
            "この形式では書き出せません: {}",
            other.export_name()
        ))),
    }
}

fn container_format(g: GUID) -> Option<FileFormat> {
    Some(match g {
        g if g == GUID_ContainerFormatJpeg => FileFormat::Jpeg,
        g if g == GUID_ContainerFormatPng => FileFormat::Png,
        g if g == GUID_ContainerFormatTiff => FileFormat::Tiff,
        g if g == GUID_ContainerFormatBmp => FileFormat::Bmp,
        g if g == GUID_ContainerFormatWebp => FileFormat::Webp,
        g if g == GUID_ContainerFormatHeif => FileFormat::Heif,
        g if g == GUID_ContainerFormatRaw || g == GUID_ContainerFormatAdng => FileFormat::Raw,
        _ => return None,
    })
}

/// Classifies a source pixel format for the conversion table of spec 05 §9.1.
fn source_kind(f: &IWICImagingFactory, g: GUID) -> SourceKind {
    let gray8 = [
        GUID_WICPixelFormatBlackWhite,
        GUID_WICPixelFormat2bppGray,
        GUID_WICPixelFormat4bppGray,
        GUID_WICPixelFormat8bppGray,
    ];
    let gray16 = [
        GUID_WICPixelFormat16bppGray,
        GUID_WICPixelFormat16bppGrayFixedPoint,
        GUID_WICPixelFormat16bppGrayHalf,
        GUID_WICPixelFormat32bppGrayFloat,
        GUID_WICPixelFormat32bppGrayFixedPoint,
    ];
    if gray8.contains(&g) {
        return SourceKind::Gray { bits: 8 };
    }
    if gray16.contains(&g) {
        return SourceKind::Gray { bits: 16 };
    }
    // SAFETY: plain queries on a component-info object.
    let bits_per_channel = unsafe {
        f.CreateComponentInfo(&g)
            .and_then(|info| info.cast::<IWICPixelFormatInfo>())
            .and_then(|info| Ok((info.GetBitsPerPixel()?, info.GetChannelCount()?)))
            .map(|(bpp, ch)| bpp / ch.max(1))
            .unwrap_or(8)
    };
    SourceKind::Color { bits_per_channel }
}

/// Whether any registered decoder lists `ext` among its file extensions (spec 05 §9.1).
fn decoder_registered_for(f: &IWICImagingFactory, ext: &str) -> bool {
    decoder_extension_lists(f)
        .iter()
        .any(|list| extension_list_contains(list, ext))
}

/// The file extension lists (".jpg,.jpeg,…") of every registered decoder, for the "画像ファイル"
/// filter of the open dialog (spec 05 §7.6). Empty when WIC is unavailable.
pub fn decoder_extensions() -> Vec<String> {
    factory().map(|f| decoder_extension_lists(&f)).unwrap_or_default()
}

fn decoder_extension_lists(f: &IWICImagingFactory) -> Vec<String> {
    let mut out = Vec::new();
    // SAFETY: enumeration with buffers sized from the first call of each query.
    unsafe {
        let Ok(en) = f.CreateComponentEnumerator(WICDecoder.0 as u32, WICComponentEnumerateDefault.0 as u32)
        else {
            return out;
        };
        loop {
            let mut item = [None];
            let mut fetched = 0u32;
            if en.Next(&mut item, Some(&mut fetched)).is_err() || fetched == 0 {
                return out;
            }
            let Some(info) = item[0]
                .take()
                .and_then(|u| u.cast::<IWICBitmapDecoderInfo>().ok())
            else {
                continue;
            };
            // Size query with a NULL buffer: the slice wrapper would pass a dangling pointer.
            let codec_info: &IWICBitmapCodecInfo = &info;
            let mut len = 0u32;
            let hr = (Interface::vtable(codec_info).GetFileExtensions)(
                Interface::as_raw(codec_info),
                0,
                PWSTR::null(),
                &mut len,
            );
            if hr.is_err() || len == 0 {
                continue;
            }
            let mut buf = vec![0u16; len as usize];
            if info.GetFileExtensions(&mut buf, &mut len).is_err() {
                continue;
            }
            let list = String::from_utf16_lossy(&buf[..(len as usize).min(buf.len())]);
            out.push(list.trim_end_matches('\0').to_string());
        }
    }
}

/// `System.Photo.Orientation` of the frame, or 1 (spec 05 §9.1 step 3).
fn read_orientation(frame: &IWICBitmapFrameDecode) -> u16 {
    // SAFETY: the PROPVARIANT is cleared after reading.
    unsafe {
        let Ok(reader) = frame.GetMetadataQueryReader() else {
            return 1;
        };
        let mut pv = PROPVARIANT::default();
        if reader
            .GetMetadataByName(&HSTRING::from(ORIENTATION), &mut pv)
            .is_err()
        {
            return 1;
        }
        let inner = &pv.Anonymous.Anonymous;
        let v = if inner.vt == VT_UI2 {
            inner.Anonymous.uiVal
        } else {
            1
        };
        let _ = PropVariantClear(&mut pv);
        v
    }
}

/// The first ICC profile of the frame (spec 05 §9.1 step 5).
fn read_icc(f: &IWICImagingFactory, frame: &IWICBitmapFrameDecode) -> Option<Vec<u8>> {
    // SAFETY: arrays and buffers are sized from the counts WIC reports.
    unsafe {
        // Count query with a NULL array (the slice wrapper would pass a dangling pointer).
        let mut count = 0u32;
        (Interface::vtable(frame).GetColorContexts)(
            Interface::as_raw(frame),
            0,
            std::ptr::null_mut(),
            &mut count,
        )
        .ok()
        .ok()?;
        if count == 0 {
            return None;
        }
        let mut contexts: Vec<Option<IWICColorContext>> = Vec::with_capacity(count as usize);
        for _ in 0..count {
            contexts.push(Some(f.CreateColorContext().ok()?));
        }
        frame.GetColorContexts(&mut contexts, &mut count).ok()?;
        for c in contexts.iter().take(count as usize).flatten() {
            if c.GetType().ok()? != WICColorContextProfile {
                continue;
            }
            let mut len = 0u32;
            (Interface::vtable(c).GetProfileBytes)(Interface::as_raw(c), 0, std::ptr::null_mut(), &mut len)
                .ok()
                .ok()?;
            if len == 0 {
                continue;
            }
            let mut bytes = vec![0u8; len as usize];
            c.GetProfileBytes(&mut bytes, &mut len).ok()?;
            bytes.truncate(len as usize);
            return Some(bytes);
        }
        None
    }
}

fn transform_options(o: Orientation) -> WICBitmapTransformOptions {
    // `Orientation` means "rotate clockwise, then flip". With both bits set, WIC's
    // FlipRotator flips first, and flip-then-rotate-270 equals rotate-90-then-flip
    // (EXIF 5, transpose; likewise 7), so the quarter turns swap when flipping.
    // Seen on the Windows CI: EXIF 5 came out transverse before this.
    let rotate = match (o.rotate, o.flip_horizontal) {
        (90, false) | (270, true) => WICBitmapTransformRotate90,
        (180, _) => WICBitmapTransformRotate180,
        (270, false) | (90, true) => WICBitmapTransformRotate270,
        _ => WICBitmapTransformRotate0,
    };
    let flip = if o.flip_horizontal {
        WICBitmapTransformFlipHorizontal.0
    } else {
        0
    };
    WICBitmapTransformOptions(rotate.0 | flip)
}

fn open_decoder(f: &IWICImagingFactory, path: &Path) -> windows::core::Result<IWICBitmapDecoder> {
    // SAFETY: the path string outlives the call.
    unsafe {
        f.CreateDecoderFromFilename(
            &HSTRING::from(path.as_os_str()),
            None,
            GENERIC_READ,
            WICDecodeMetadataCacheOnDemand,
        )
    }
}

impl WicCodec {
    fn decode(&self, path: &Path) -> Result<Decoded> {
        let meta = std::fs::metadata(path).map_err(|e| io_error(path, &e))?;
        if meta.is_dir() {
            return Err(Error::invalid(format!(
                "フォルダは開けません。画像ファイルを指定してください: {}",
                path.display()
            )));
        }
        let f = factory()?;
        let decoder = match open_decoder(&f, path) {
            Ok(d) => d,
            Err(e) if e.code() == WINCODEC_ERR_COMPONENTNOTFOUND => {
                // codec_missing only when no decoder at all claims the extension; otherwise the
                // file is broken (spec 05 §9.1 step 1).
                return Err(match codec_hint(path) {
                    Some(hint) if !decoder_registered_for(&f, &extension(path)) => {
                        Error::new(ErrorCode::CodecMissing, codec_missing_message(hint))
                    }
                    Some(_) => Error::unsupported_format(format!(
                        "画像を読み込めません。ファイルが壊れている可能性があります: {}",
                        path.display()
                    )),
                    None => {
                        Error::unsupported_format(format!("この形式の画像は開けません: {}", path.display()))
                    }
                });
            }
            Err(e) => return Err(read_error(path, &e)),
        };
        // SAFETY: COM calls on objects owned by this function; buffers are sized from the
        // reported image size and stride.
        unsafe {
            let format = decoder
                .GetContainerFormat()
                .ok()
                .and_then(container_format)
                .unwrap_or_else(|| FileFormat::from_path(path));
            let frame = decoder.GetFrame(0).map_err(|e| read_error(path, &e))?;
            let src_format = frame.GetPixelFormat().map_err(|e| read_error(path, &e))?;
            let target = decode_target(source_kind(&f, src_format));
            let conv = f.CreateFormatConverter().map_err(|e| read_error(path, &e))?;
            conv.Initialize(
                &frame,
                &pixel_guid(target),
                WICBitmapDitherTypeNone,
                None,
                0.0,
                WICBitmapPaletteTypeCustom,
            )
            .map_err(|e| read_error(path, &e))?;

            let orientation = Orientation::from_exif(read_orientation(&frame));
            let source: IWICBitmapSource = if orientation.is_identity() {
                conv.cast().map_err(|e| read_error(path, &e))?
            } else {
                let rot = f.CreateBitmapFlipRotator().map_err(|e| read_error(path, &e))?;
                rot.Initialize(&conv, transform_options(orientation))
                    .map_err(|e| read_error(path, &e))?;
                rot.cast().map_err(|e| read_error(path, &e))?
            };

            let (mut w, mut h) = (0u32, 0u32);
            source.GetSize(&mut w, &mut h).map_err(|e| read_error(path, &e))?;
            check_dimensions(w as u64, h as u64).map_err(|e| Error::unsupported_format(e.message))?;
            let stride = w as usize * target.bytes_per_pixel();
            let mut data = vec![0u8; stride * h as usize];
            // A rotating flip-rotator re-reads its whole source for every call, so rotated
            // images are copied in one go; others in bands (spec 05 §9.1 step 4).
            let band = if orientation.is_identity() { BAND_ROWS } else { h };
            let mut y = 0u32;
            while y < h {
                let n = band.min(h - y);
                let rect = WICRect {
                    X: 0,
                    Y: y as i32,
                    Width: w as i32,
                    Height: n as i32,
                };
                let start = y as usize * stride;
                let end = start + n as usize * stride;
                source
                    .CopyPixels(&rect, stride as u32, &mut data[start..end])
                    .map_err(|e| read_error(path, &e))?;
                y += n;
            }

            let (mut dx, mut dy) = (0.0, 0.0);
            let dpi = match frame.GetResolution(&mut dx, &mut dy) {
                Ok(()) => (sanitize_dpi(dx), sanitize_dpi(dy)),
                Err(_) => (96.0, 96.0),
            };
            let dpi = if orientation.swaps_axes() {
                (dpi.1, dpi.0)
            } else {
                dpi
            };
            let icc = read_icc(&f, &frame);
            Ok(Decoded {
                image: Image::new(w, h, target, data)?,
                dpi,
                icc,
                format,
            })
        }
    }

    fn encode_to(
        &self,
        f: &IWICImagingFactory,
        buf: &EncodeBuffer,
        opts: &EncodeOptions,
        stream: &IStream,
    ) -> Result<()> {
        let expected = buf.width as usize * buf.height as usize * buf.pixel.bytes_per_pixel();
        if buf.data.len() != expected {
            return Err(Error::internal("エンコード用のバッファの大きさが合いません"));
        }
        let layout = encode_layout(buf.pixel, opts.format);
        let wanted = layout_guid(layout);
        // SAFETY: COM calls on objects owned by this function; the pixel buffer outlives
        // WritePixels / the bitmap that wraps it.
        unsafe {
            let encoder = f
                .CreateEncoder(&container_guid(opts.format)?, std::ptr::null())
                .map_err(|e| write_error(&e))?;
            encoder
                .Initialize(stream, WICBitmapEncoderNoCache)
                .map_err(|e| write_error(&e))?;
            let mut frame = None;
            let mut bag = None;
            encoder
                .CreateNewFrame(&mut frame, &mut bag)
                .map_err(|e| write_error(&e))?;
            let frame = frame.ok_or_else(|| Error::internal("WIC がフレームを返しませんでした"))?;
            if let Some(bag) = &bag {
                write_options(bag, buf, opts);
            }
            frame.Initialize(bag.as_ref()).map_err(|e| write_error(&e))?;

            // Kept alive until Commit: the copied metadata blocks may refer to it.
            let _exif_source = match &opts.metadata_from {
                Some(src) if carries_exif(src, opts.format) => copy_exif(f, src, &frame).ok(),
                _ => None,
            };

            frame
                .SetSize(buf.width, buf.height)
                .map_err(|e| write_error(&e))?;
            let mut actual = wanted;
            frame.SetPixelFormat(&mut actual).map_err(|e| write_error(&e))?;
            // DPI and ICC are best effort (spec 05 §9.2).
            let _ = frame.SetResolution(opts.dpi.0, opts.dpi.1);
            if let Some(icc) = &opts.icc {
                if let Ok(ctx) = f.CreateColorContext() {
                    if ctx.InitializeFromMemory(icc).is_ok() {
                        let _ = frame.SetColorContexts(&[Some(ctx)]);
                    }
                }
            }

            let (data, stride) = pack(buf, layout);
            if actual == wanted {
                frame
                    .WritePixels(buf.height, stride as u32, &data)
                    .map_err(|e| write_error(&e))?;
            } else {
                // The encoder wants another layout: convert (spec 05 §9.2).
                let bitmap = f
                    .CreateBitmapFromMemory(buf.width, buf.height, &wanted, stride as u32, &data)
                    .map_err(|e| write_error(&e))?;
                let conv = f.CreateFormatConverter().map_err(|e| write_error(&e))?;
                conv.Initialize(
                    &bitmap,
                    &actual,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
                .map_err(|e| write_error(&e))?;
                frame
                    .WriteSource(&conv, std::ptr::null())
                    .map_err(|e| write_error(&e))?;
            }
            frame.Commit().map_err(|e| write_error(&e))?;
            encoder.Commit().map_err(|e| write_error(&e))?;
        }
        Ok(())
    }
}

/// JPEG quality and TIFF compression through the encoder's property bag (spec 05 §9.2).
fn write_options(bag: &IPropertyBag2, buf: &EncodeBuffer, opts: &EncodeOptions) {
    let (name, vt, value) = match opts.format {
        FileFormat::Jpeg => (
            "ImageQuality",
            VT_R4,
            Value::F32(opts.quality.clamp(1, 100) as f32 / 100.0),
        ),
        FileFormat::Tiff => {
            let method = match tiff_compression(buf.pixel) {
                TiffCompression::Ccitt4 => WICTiffCompressionCCITT4,
                TiffCompression::Lzw => WICTiffCompressionLZW,
            };
            ("TiffCompressionMethod", VT_UI1, Value::U8(method.0 as u8))
        }
        _ => return,
    };
    let mut wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
    let prop = PROPBAG2 {
        pstrName: PWSTR(wide.as_mut_ptr()),
        ..Default::default()
    };
    let var = variant(vt, value);
    // SAFETY: `wide` and `var` outlive the call. Failure keeps the encoder's default.
    let _ = unsafe { bag.Write(1, &prop, &var) };
}

enum Value {
    F32(f32),
    U8(u8),
}

fn variant(vt: VARENUM, value: Value) -> VARIANT {
    let mut v = VARIANT::default();
    // SAFETY: writes the tag and the matching union member of a zeroed VARIANT; neither
    // type owns memory, so no VariantClear is needed.
    unsafe {
        let inner = &mut *v.Anonymous.Anonymous;
        inner.vt = vt;
        match value {
            Value::F32(x) => inner.Anonymous.fltVal = x,
            Value::U8(x) => inner.Anonymous.bVal = x,
        }
    }
    v
}

/// Copies the source JPEG's metadata blocks into `frame` and resets the orientation to 1,
/// since the pixels are written upright (spec 05 §9.2). Returns the source decoder, which
/// must stay alive until the frame is committed.
fn copy_exif(
    f: &IWICImagingFactory,
    src: &Path,
    frame: &IWICBitmapFrameEncode,
) -> windows::core::Result<IWICBitmapDecoder> {
    let dec = open_decoder(f, src)?;
    // SAFETY: COM calls on live objects; the PROPVARIANT holds a plain integer.
    unsafe {
        let src_frame = dec.GetFrame(0)?;
        let reader: IWICMetadataBlockReader = src_frame.cast()?;
        let writer: IWICMetadataBlockWriter = frame.cast()?;
        writer.InitializeFromBlockReader(&reader)?;
        let mut pv = PROPVARIANT::default();
        {
            let inner = &mut *pv.Anonymous.Anonymous;
            inner.vt = VT_UI2;
            inner.Anonymous.uiVal = 1;
        }
        frame
            .GetMetadataQueryWriter()?
            .SetMetadataByName(&HSTRING::from(ORIENTATION), &pv)?;
    }
    Ok(dec)
}

/// Bits per pixel of a WIC pixel format.
fn bits_per_pixel(f: &IWICImagingFactory, g: GUID) -> Option<u32> {
    // SAFETY: plain queries on a component-info object.
    unsafe {
        f.CreateComponentInfo(&g)
            .and_then(|info| info.cast::<IWICPixelFormatInfo>())
            .and_then(|info| info.GetBitsPerPixel())
            .ok()
            .filter(|&b| b > 0)
    }
}

/// The reduced decode of spec 05 §9.4: `IWICBitmapSourceTransform` scales while decoding
/// (JPEG: 1/2, 1/4, 1/8), so a 24 MP photo comes out at screen size in a fraction of the
/// time of the full decode. Decoders without the interface, or that cannot reduce this
/// image, give no preview; neither does anything that fails (the full decode reports it).
fn decode_preview(path: &Path, fit: (u32, u32)) -> Option<PreviewImage> {
    // `--bench-startup` points (spec 05 §12); only the first decode sets them.
    let mark = |m: &std::sync::OnceLock<f64>| {
        let _ = m.set(crate::win::sys::ms_since_process_start());
    };
    let f = factory().ok()?;
    mark(&bench::PREVIEW_FACTORY_MS);
    let decoder = open_decoder(&f, path).ok()?;
    // SAFETY: COM calls on objects owned by this function; buffers are sized from the size
    // and stride passed with them.
    unsafe {
        let frame = decoder.GetFrame(0).ok()?;
        let transform: IWICBitmapSourceTransform = frame.cast().ok()?;
        let (mut w, mut h) = (0u32, 0u32);
        frame.GetSize(&mut w, &mut h).ok()?;
        let orientation = Orientation::from_exif(read_orientation(&frame));
        let (mut pw, mut ph) = preview_request((w, h), orientation, fit)?;
        transform.GetClosestSize(&mut pw, &mut ph).ok()?;
        mark(&bench::PREVIEW_HEADER_MS);
        if pw == 0 || ph == 0 || pw >= w || ph >= h {
            return None;
        }
        let mut format = frame.GetPixelFormat().ok()?;
        transform.GetClosestPixelFormat(&mut format).ok()?;
        let stride = (pw as usize * bits_per_pixel(&f, format)? as usize).div_ceil(32) * 4;
        let mut scaled = vec![0u8; stride * ph as usize];
        transform
            .CopyPixels(
                std::ptr::null(),
                pw,
                ph,
                &format,
                WICBitmapTransformRotate0,
                stride as u32,
                &mut scaled,
            )
            .ok()?;
        mark(&bench::PREVIEW_DECODED_MS);
        let bitmap = f
            .CreateBitmapFromMemory(pw, ph, &format, stride as u32, &scaled)
            .ok()?;
        // Straight to what the display uploads (spec 05 §6.1: premultiplied BGRA).
        let conv = f.CreateFormatConverter().ok()?;
        conv.Initialize(
            &bitmap,
            &GUID_WICPixelFormat32bppPBGRA,
            WICBitmapDitherTypeNone,
            None,
            0.0,
            WICBitmapPaletteTypeCustom,
        )
        .ok()?;
        // Oriented like the full decode (spec 05 §9.1 step 3), so it can stand in for it.
        let source: IWICBitmapSource = if orientation.is_identity() {
            conv.cast().ok()?
        } else {
            let rot = f.CreateBitmapFlipRotator().ok()?;
            rot.Initialize(&conv, transform_options(orientation)).ok()?;
            rot.cast().ok()?
        };
        let (mut ow, mut oh) = (0u32, 0u32);
        source.GetSize(&mut ow, &mut oh).ok()?;
        let mut pixels = vec![0u8; ow as usize * oh as usize * 4];
        source.CopyPixels(std::ptr::null(), ow * 4, &mut pixels).ok()?;
        mark(&bench::PREVIEW_DONE_MS);
        let (full_width, full_height) = if orientation.swaps_axes() { (h, w) } else { (w, h) };
        Some(PreviewImage {
            width: ow,
            height: oh,
            pixels,
            full_width,
            full_height,
        })
    }
}

impl PreviewDecoder for WicCodec {
    fn decode_preview(&self, path: &Path, fit: (u32, u32)) -> Option<PreviewImage> {
        decode_preview(path, fit)
    }
}

impl Codec for WicCodec {
    fn decode_file(&self, path: &Path) -> Result<Decoded> {
        self.decode(path)
    }

    fn encode_file(&self, buf: &EncodeBuffer, opts: &EncodeOptions, path: &Path) -> Result<u64> {
        let f = factory()?;
        {
            // SAFETY: the path string outlives the call.
            let stream = unsafe {
                let s = f.CreateStream().map_err(|e| write_error(&e))?;
                s.InitializeFromFilename(&HSTRING::from(path.as_os_str()), GENERIC_WRITE.0)
                    .map_err(|e| {
                        Error::io(format!(
                            "ファイルを作成できません: {}: {}",
                            path.display(),
                            e.message()
                        ))
                    })?;
                s
            };
            let stream: IStream = stream.cast().map_err(|e| write_error(&e))?;
            self.encode_to(&f, buf, opts, &stream)?;
            // The stream (and the file handle) is released here, before the caller renames.
        }
        Ok(std::fs::metadata(path).map_err(|e| io_error(path, &e))?.len())
    }

    fn encode_memory(&self, buf: &EncodeBuffer, opts: &EncodeOptions) -> Result<Vec<u8>> {
        let f = factory()?;
        // SAFETY: the stream owns its HGLOBAL; reads go into a buffer of the stream's size.
        unsafe {
            let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true).map_err(|e| write_error(&e))?;
            self.encode_to(&f, buf, opts, &stream)?;
            let mut stat = STATSTG::default();
            stream
                .Stat(&mut stat, STATFLAG_NONAME)
                .map_err(|e| write_error(&e))?;
            let len =
                usize::try_from(stat.cbSize).map_err(|_| Error::internal("エンコード結果が大きすぎます"))?;
            stream
                .Seek(0, STREAM_SEEK_SET, None)
                .map_err(|e| write_error(&e))?;
            let mut out = vec![0u8; len];
            let mut read = 0u32;
            stream
                .Read(out.as_mut_ptr().cast(), len as u32, Some(&mut read))
                .ok()
                .map_err(|e| write_error(&e))?;
            out.truncate(read as usize);
            Ok(out)
        }
    }
}

#[cfg(test)]
mod tests;
