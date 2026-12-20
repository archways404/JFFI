use super::{archive, delimited, playback};
use crate::{
    engine::{Engine, Result},
    indexed_path::{IndexedPath, checked_path},
};
use encoding_rs::{DecoderResult, UTF_8, UTF_16BE, UTF_16LE};
use gpui::{RenderImage, SharedString};
use hayro::hayro_syntax::{LoadPdfError, Pdf, PdfData};
use image::{AnimationDecoder, Frame, ImageDecoder, ImageReader, RgbaImage};
use std::{io::Cursor, path::PathBuf, sync::Arc};

mod file_preview;
mod thumbnail;

pub(super) type Picture = Arc<RenderImage>;

pub(super) struct TextInfo {
    pub partial: bool,
    pub table: Option<std::result::Result<Arc<delimited::Table>, &'static str>>,
}

pub(super) enum Content {
    Text(SharedString, TextInfo),
    Image(Picture),
    Stream(PathBuf, playback::Kind),
    #[cfg(target_os = "macos")]
    Document(PathBuf, super::macos::Layout),
    Archive(Box<archive::Archive>),
    Pdf {
        data: PdfData,
        page: usize,
        total: usize,
        ratio: f32,
        image: Picture,
    },
}

fn resolve(engine: &Engine, root: i64, id: i64, media: bool) -> Result<PathBuf> {
    let mut args = vec![root.to_string(), id.to_string()];
    if media {
        args.push("--media-only".into());
    }
    let file: Option<IndexedPath> = engine.run("resolve-file", args)?;
    checked_path(file.ok_or("File unavailable")?)
}

pub(super) fn media_path(
    engine: &Engine,
    root: i64,
    id: i64,
    live: Option<PathBuf>,
) -> Option<PathBuf> {
    let path = if root == 0 {
        live?
    } else {
        resolve(engine, root, id, true).ok()?
    };
    #[cfg(any(windows, target_os = "macos"))]
    if needs_download(&path.symlink_metadata().ok()?) {
        return None;
    }
    Some(path)
}

// Inspecting a placeholder must not download its contents.
#[cfg(windows)]
pub(super) fn needs_download(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    needs_recall(metadata.file_attributes())
}

#[cfg(windows)]
fn needs_recall(attributes: u32) -> bool {
    use windows::Win32::Storage::FileSystem::{
        FILE_ATTRIBUTE_OFFLINE, FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS, FILE_ATTRIBUTE_RECALL_ON_OPEN,
    };
    let unavailable = FILE_ATTRIBUTE_OFFLINE
        | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
        | FILE_ATTRIBUTE_RECALL_ON_OPEN;
    attributes & unavailable.0 != 0
}

#[cfg(target_os = "macos")]
pub(super) fn needs_download(metadata: &std::fs::Metadata) -> bool {
    use std::os::macos::fs::MetadataExt;
    const SF_DATALESS: u32 = 0x4000_0000;
    metadata.st_flags() & SF_DATALESS != 0
}

const PDF_THUMB_LIMIT: u64 = 8 * 1024 * 1024;

pub(super) fn thumb(path: PathBuf, large: bool) -> Option<Picture> {
    let metadata = path.symlink_metadata().ok()?;
    if !metadata.is_file() {
        return None;
    }
    #[cfg(any(windows, target_os = "macos"))]
    if needs_download(&metadata) {
        return None;
    }
    if path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("pdf"))
    {
        if !large || metadata.len() > PDF_THUMB_LIMIT {
            return None;
        }
        // Render just the first page at thumbnail resolution. Bound the read
        // itself too, since the document may grow after the metadata check.
        use std::io::Read;
        let mut bytes = vec![];
        std::fs::File::open(path)
            .ok()?
            .take(PDF_THUMB_LIMIT + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() as u64 > PDF_THUMB_LIMIT || !bytes.starts_with(b"%PDF-") {
            return None;
        }
        return match render_page(bytes.into(), 0, Raster::Fit(240., 180.)).ok()? {
            Content::Pdf { image, .. } => Some(image),
            _ => None,
        };
    }
    // Shell thumbnail providers require an STA. GPUI pool threads may already use MTA.
    #[cfg(windows)]
    let bytes = std::thread::Builder::new()
        .spawn(move || {
            if large {
                thumbnail::large(&path)
            } else {
                thumbnail::generate(&path)
            }
        })
        .ok()?
        .join()
        .ok()??;
    #[cfg(not(windows))]
    let bytes = {
        let _ = large;
        thumbnail::generate(&path)?
    };
    picture(&bytes).ok()
}

pub(super) fn load(engine: &Engine, root: i64, id: i64, live: Option<PathBuf>) -> Result<Content> {
    let path = match live {
        Some(path) => path,
        None => resolve(engine, root, id, false)?,
    };
    load_path(&path)
}

fn load_path(path: &std::path::Path) -> Result<Content> {
    if path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
    {
        return archive::load(path).map(Box::new).map(Content::Archive);
    }
    // Path-based readers must apply the same file and cloud checks as
    // buffered ones. Never read a movie into the text or image buffer.
    let metadata = path
        .symlink_metadata()
        .map_err(|e| format!("Couldn’t read this file. {e}"))?;
    if !metadata.is_file() {
        return Err("Only regular files can be previewed.".into());
    }
    #[cfg(any(windows, target_os = "macos"))]
    if needs_download(&metadata) {
        return Err("Make this file available offline to preview it.".into());
    }
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    if let Some(kind) = playback::Kind::from_extension(&extension) {
        return Ok(Content::Stream(path.to_owned(), kind));
    }
    #[cfg(target_os = "macos")]
    if let Some(layout) = super::macos::Layout::for_extension(&extension) {
        return Ok(Content::Document(path.to_owned(), layout));
    }
    parse(file_preview::read(path)?, delimited::delimiter(path))
}

fn parse(mut bytes: Vec<u8>, delimiter: Option<u8>) -> Result<Content> {
    let end = bytes
        .iter()
        .position(|&b| b == b'\n')
        .ok_or("Invalid preview")?;
    let body = &bytes[end + 1..];
    match &bytes[..end] {
        b"application/pdf" => {
            bytes.drain(..=end);
            pdf(bytes.into(), 0)
        }
        b"text/plain;partial=0" | b"text/plain;partial=1" => {
            let partial = bytes[end - 1] == b'1';
            let value = decode(body, partial)?;
            let table = delimiter
                .filter(|_| !value.is_empty())
                .map(|sep| delimited::Table::parse(&value, sep, partial).map(Arc::new));
            Ok(Content::Text(value.into(), TextInfo { partial, table }))
        }
        #[cfg(windows)]
        b"image/avif" => avif(body)
            .map(Content::Image)
            .ok_or_else(|| "This image requires an AVIF codec.".into()),
        header if header.starts_with(b"image/") => picture(body).map(Content::Image),
        _ => Err("Unsupported preview format.".into()),
    }
}

fn decode(bytes: &[u8], partial: bool) -> Result<String> {
    const UNSUPPORTED: &str =
        "This file type can't be previewed. Use Open file to view it in its default app.";
    let encoding = match bytes {
        [0xfe, 0xff, ..] => UTF_16BE,
        [0xff, 0xfe, ..] => UTF_16LE,
        _ => UTF_8,
    };
    let mut decoder = encoding.new_decoder_with_bom_removal();
    let mut text = String::with_capacity(
        decoder
            .max_utf8_buffer_length_without_replacement(bytes.len())
            .ok_or(UNSUPPORTED)?,
    );
    let (result, _) = decoder.decode_to_string_without_replacement(bytes, &mut text, !partial);
    if result != DecoderResult::InputEmpty
        || text.bytes().any(|b| matches!(b, 0..=8 | 11 | 14..=31))
    {
        return Err(UNSUPPORTED.into());
    }
    Ok(text.replace("\r\n", "\n").replace('\r', "\n"))
}

fn bgra(mut frame: Frame) -> Frame {
    for pixel in frame.buffer_mut().pixels_mut() {
        pixel.0.swap(0, 2);
    }
    frame
}

const PIXELS: u64 = 32_000_000;
// A very thin panorama can meet the area budget but exceed the atlas edge.
const IMAGE_EDGE: u32 = 16_384;
const IMAGE_ERROR: &str = "This image couldn't be displayed.";
const TOO_LARGE: &str = "This image is too large to preview.";

pub(super) fn frame_limit(w: u32, h: u32) -> Option<usize> {
    if !(1..=IMAGE_EDGE).contains(&w) || !(1..=IMAGE_EDGE).contains(&h) {
        return None;
    }
    let count = PIXELS / (u64::from(w) * u64::from(h));
    (count != 0).then_some(count.min(1000) as usize)
}

fn animation<'a>(mut decoder: impl ImageDecoder + AnimationDecoder<'a>) -> Result<Vec<Frame>> {
    let (w, h) = decoder.dimensions();
    let count = frame_limit(w, h).ok_or(TOO_LARGE)?;
    // GIF can declare a subframe larger than its canvas. Bound the decoder's
    // own frame buffers as well as the composited frames retained by GPUI.
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(w);
    limits.max_image_height = Some(h);
    limits.max_alloc = Some(u64::from(w) * u64::from(h) * 4 * 3);
    decoder.set_limits(limits).map_err(|_| IMAGE_ERROR)?;
    decoder
        .into_frames()
        .take(count)
        .map(|frame| {
            let frame = frame.map_err(|_| IMAGE_ERROR)?;
            if frame.buffer().dimensions() != (w, h) {
                return Err(IMAGE_ERROR.into());
            }
            Ok(bgra(frame))
        })
        .collect()
}

fn still(mut decoder: impl ImageDecoder) -> Result<Vec<Frame>> {
    let (w, h) = decoder.dimensions();
    frame_limit(w, h).ok_or(TOO_LARGE)?;
    // Allow up to 16 bits per channel before conversion to BGRA8.
    if decoder.total_bytes() > PIXELS * 8 {
        return Err(TOO_LARGE.into());
    }
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = image::DynamicImage::from_decoder(decoder).map_err(|_| IMAGE_ERROR)?;
    image.apply_orientation(orientation);
    Ok(vec![bgra(Frame::new(image.into_rgba8()))])
}

fn picture(bytes: &[u8]) -> Result<Picture> {
    let reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|_| IMAGE_ERROR)?;
    let frames = match reader.format() {
        Some(image::ImageFormat::Gif) => animation(
            image::codecs::gif::GifDecoder::new(Cursor::new(bytes)).map_err(|_| IMAGE_ERROR)?,
        )?,
        Some(image::ImageFormat::WebP) => {
            let webp = image::codecs::webp::WebPDecoder::new(Cursor::new(bytes))
                .map_err(|_| IMAGE_ERROR)?;
            if webp.has_animation() {
                animation(webp)?
            } else {
                still(webp)?
            }
        }
        _ => still(reader.into_decoder().map_err(|_| IMAGE_ERROR)?)?,
    };
    if frames.is_empty() {
        return Err(IMAGE_ERROR.into());
    }
    Ok(Arc::new(RenderImage::new(frames)))
}

pub(super) fn pdf(data: PdfData, page: usize) -> Result<Content> {
    render_page(data, page, Raster::Fit(1800., 2200.))
}

// A zoomed page may be much wider than the screen. Limit its BGRA buffer
// to 32 MiB, and bound either axis even for unusually long or wide pages.
const PDF_PIXELS: u32 = 8 * 1024 * 1024;
const PDF_EDGE: u32 = 4096;

pub(super) fn detail_width(display: f32, ratio: f32, current: i32) -> Option<u32> {
    if !(display.is_finite() && display > 0. && ratio.is_finite() && ratio > 0.) {
        return None;
    }
    // height = width / ratio, so pixel count = width² / ratio.
    let width = display
        .ceil()
        .min(PDF_EDGE as f32)
        .min(PDF_EDGE as f32 * ratio)
        .min((PDF_PIXELS as f32 * ratio).sqrt())
        .floor();
    // Require at least one pixel on each axis and more than a 12.5%
    // gain in linear resolution to justify another whole-page decode.
    (width >= 1. && width / ratio >= 1. && width > current as f32 * 1.125).then_some(width as u32)
}

pub(super) fn pdf_detail(data: PdfData, page: usize, width: u32) -> Result<Content> {
    render_page(data, page, Raster::Detail(width))
}

enum Raster {
    Fit(f32, f32),
    Detail(u32),
}

fn render_page(data: PdfData, page: usize, raster: Raster) -> Result<Content> {
    let doc = Pdf::new(data.clone()).map_err(|e| match e {
        LoadPdfError::Decryption(_) => "This PDF is password protected.",
        _ => "This PDF couldn't be read.",
    })?;
    let pages = doc.pages();
    let current = pages.get(page).ok_or("Missing PDF page.")?;
    let (w, h) = current.render_dimensions();
    if !(w.is_finite() && h.is_finite() && w > 0. && h > 0.) {
        return Err("Invalid PDF page size.".into());
    }
    let scale = match raster {
        Raster::Fit(width, height) => 2f32.min(width / w).min(height / h),
        Raster::Detail(width) => width as f32 / w,
    };
    // Check Hayro's actual, truncated allocation dimensions before rendering.
    let (width, height) = ((w * scale) as u32, (h * scale) as u32);
    if !(1..=PDF_EDGE).contains(&width)
        || !(1..=PDF_EDGE).contains(&height)
        || width * height > PDF_PIXELS
    {
        return Err("Invalid PDF raster size.".into());
    }
    let settings = hayro::PixmapSettings {
        x_scale: scale,
        y_scale: scale,
        bg_color: hayro::vello_cpu::color::palette::css::WHITE,
    };
    let pixmap = hayro::render(
        current,
        &hayro::RenderCache::new(),
        &Default::default(),
        &Default::default(),
        &settings,
    );
    let buffer = RgbaImage::from_raw(
        pixmap.width().into(),
        pixmap.height().into(),
        pixmap.take_rgba8(hayro::vello_cpu::peniko::ImageAlphaType::AlphaPremultiplied),
    )
    .ok_or("Cannot render PDF page.")?;
    let image = Arc::new(RenderImage::new([bgra(Frame::new(buffer))]));
    Ok(Content::Pdf {
        data,
        page,
        total: pages.len(),
        ratio: w / h,
        image,
    })
}

#[cfg(windows)]
fn wic_frame<T>(
    bytes: &[u8],
    read: impl FnOnce(&windows::Win32::Graphics::Imaging::IWICBitmapFrameDecode, u32, u32) -> Option<T>,
) -> Option<T> {
    use windows::Win32::{Graphics::Imaging::*, System::Com::*};
    // Keep the source slice alive until the frame and its stream are released.
    unsafe {
        let initialized = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        let image = (|| {
            let factory: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
            let stream = factory.CreateStream().ok()?;
            stream.InitializeFromMemory(bytes).ok()?;
            let decoder = factory
                .CreateDecoderFromStream(&stream, std::ptr::null(), WICDecodeMetadataCacheOnDemand)
                .ok()?;
            let frame = decoder.GetFrame(0).ok()?;
            let (mut w, mut h) = (0, 0);
            frame.GetSize(&mut w, &mut h).ok()?;
            if w == 0 || h == 0 {
                return None;
            }
            read(&frame, w, h)
        })();
        if initialized {
            CoUninitialize();
        }
        image
    }
}

#[cfg(windows)]
pub(super) fn wic_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    wic_frame(bytes, |_, w, h| Some((w, h)))
}

#[cfg(windows)]
fn avif(bytes: &[u8]) -> Option<Picture> {
    use windows::Win32::Graphics::Imaging::*;
    wic_frame(bytes, |frame, w, h| unsafe {
        frame_limit(w, h)?;
        let bitmap = WICConvertBitmapSource(&GUID_WICPixelFormat32bppBGRA, frame).ok()?;
        let mut buffer = RgbaImage::new(w, h);
        bitmap
            .CopyPixels(std::ptr::null(), w * 4, &mut buffer)
            .ok()?;
        Some(Arc::new(RenderImage::new([Frame::new(buffer)])))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn large_movies_and_audio_are_opened_by_path_without_buffering() {
        let dir = tempfile::tempdir().unwrap();
        for (name, expected) in [
            ("Portrait.MoV", playback::Kind::Video),
            ("Movie #2.MP4", playback::Kind::Video),
            ("Interview.m4a", playback::Kind::Audio),
            ("Sample.WAV", playback::Kind::Audio),
        ] {
            let path = dir.path().join(name);
            assert!(load_path(&path).is_err());
            std::fs::File::create(&path)
                .unwrap()
                .set_len(1 << 30)
                .unwrap();
            assert!(matches!(load_path(&path), Ok(Content::Stream(p, kind))
                if p == path && kind == expected));
        }
        let text = dir.path().join("Movie.mp4.txt");
        std::fs::write(&text, b"example").unwrap();
        assert!(matches!(load_path(&text), Ok(Content::Text(_, _))));
    }

    #[test]
    fn native_previews_reject_non_regular_files() {
        let dir = tempfile::tempdir().unwrap();
        let folder = dir.path().join("folder.mov");
        std::fs::create_dir(&folder).unwrap();
        assert!(load_path(&folder).is_err());
        #[cfg(unix)]
        {
            let original = dir.path().join("original");
            std::fs::write(&original, b"example").unwrap();
            for name in ["movie.mp4", "audio.wav", "letter.docx"] {
                let link = dir.path().join(name);
                std::os::unix::fs::symlink(&original, &link).unwrap();
                assert!(load_path(&link).is_err());
            }
        }
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn mac_documents_go_to_quick_look_while_pdf_keeps_page_controls() {
        let dir = tempfile::tempdir().unwrap();
        for name in [
            "Notes.DoCx",
            "Letter.rtf",
            "Deck.key",
            "Budget.xlsx",
            "Shot.HEIC",
        ] {
            let path = dir.path().join(name);
            std::fs::write(&path, b"sample").unwrap();
            assert!(matches!(load_path(&path), Ok(Content::Document(p, _)) if p == path));
        }
        let path = dir.path().join("Book.pdf");
        std::fs::write(&path, b"%PDF-1.4\ninvalid").unwrap();
        assert!(load_path(&path).is_err());
    }

    #[cfg(windows)]
    #[test]
    fn archive_and_thumbnail_reads_skip_each_cloud_recall_flag() {
        use windows::Win32::Storage::FileSystem::*;
        assert!(!needs_recall(FILE_ATTRIBUTE_ARCHIVE.0));
        for flag in [
            FILE_ATTRIBUTE_OFFLINE,
            FILE_ATTRIBUTE_RECALL_ON_OPEN,
            FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS,
        ] {
            assert!(needs_recall((FILE_ATTRIBUTE_ARCHIVE | flag).0));
        }
    }

    #[test]
    fn zip_dispatch_is_case_insensitive_read_only_and_keeps_text_previews() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("files.ZiP");
        let mut writer = rawzip::ZipArchiveWriter::new(Vec::new());
        writer.new_dir("nested/").create().unwrap();
        let bytes = writer.finish().unwrap();
        std::fs::write(&path, &bytes).unwrap();
        assert!(matches!(load_path(&path), Ok(Content::Archive(_))));
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
        std::fs::write(&path, b"incomplete").unwrap();
        assert!(load_path(&path).err().unwrap().contains("ZIP"));
        let text = dir.path().join("files.zip.txt");
        std::fs::write(&text, b"example").unwrap();
        assert!(
            matches!(load_path(&text), Ok(Content::Text(s, info)) if s == "example" && !info.partial && info.table.is_none())
        );
    }

    #[test]
    fn text_decoding_respects_boms_and_partial_characters() {
        assert_eq!(decode(b"\xef\xbb\xbfabc\r\n", false).unwrap(), "abc\n");
        assert_eq!(decode(b"\xff\xfeA\0", false).unwrap(), "A");
        assert_eq!(decode(b"\xfe\xff\0A", false).unwrap(), "A");
        assert_eq!(decode(b"ab\xe2\x82", true).unwrap(), "ab");
        assert_eq!(decode(b"\xff\xfeA\0B", true).unwrap(), "A");
        assert!(decode(b"ab\xe2\x82", false).is_err());
        assert!(decode(b"a\0b", true).is_err());
        assert!(decode(b"\xffb", true).is_err());
    }

    #[test]
    fn reader_marks_large_text_and_empty_files() {
        let file = tempfile::NamedTempFile::new().unwrap();
        assert!(
            matches!(load_path(file.path()), Ok(Content::Text(s, info)) if s.is_empty() && !info.partial)
        );
        std::fs::write(file.path(), vec![b'a'; 256 * 1024 + 1]).unwrap();
        assert!(
            matches!(load_path(file.path()), Ok(Content::Text(s, info)) if s.len()==256*1024 && info.partial)
        );
    }

    #[test]
    fn delimited_dispatch_preserves_source_text_and_only_reads_regular_files() {
        let dir = tempfile::tempdir().unwrap();
        let csv = dir.path().join("sample.CsV");
        let bytes = b"\xef\xbb\xbfid,comment\r\n001,\"a,\r\nb\"\r=1+2,\"say \"\"hi\"\"\"";
        std::fs::write(&csv, bytes).unwrap();
        let Content::Text(value, info) = load_path(&csv).unwrap() else {
            panic!()
        };
        assert_eq!(value, "id,comment\n001,\"a,\nb\"\n=1+2,\"say \"\"hi\"\"\"");
        assert!(!info.partial && matches!(info.table, Some(Ok(_))));
        assert_eq!(std::fs::read(&csv).unwrap(), bytes);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);

        let tsv = dir.path().join("sample.TsV");
        let utf16: Vec<_> = "\u{feff}Å\tÖ\r\n1\t2"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        std::fs::write(&tsv, &utf16).unwrap();
        assert!(matches!(load_path(&tsv), Ok(Content::Text(value, info))
            if value == "Å\tÖ\n1\t2" && matches!(info.table, Some(Ok(_)))));
        assert_eq!(std::fs::read(&tsv).unwrap(), utf16);

        let plain = dir.path().join("sample.csv.txt");
        std::fs::write(&plain, bytes).unwrap();
        assert!(matches!(load_path(&plain), Ok(Content::Text(_, info)) if info.table.is_none()));
        let folder = dir.path().join("folder.csv");
        std::fs::create_dir(&folder).unwrap();
        assert!(load_path(&folder).is_err());
    }

    #[test]
    fn delimited_text_fallbacks_do_not_override_binary_detection() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sample.csv");
        for value in ["one column\n", "a,b\nc,\"broken"] {
            std::fs::write(&path, value).unwrap();
            assert!(matches!(load_path(&path), Ok(Content::Text(text, info))
                if text == value && matches!(info.table, Some(Err(_)))));
        }
        std::fs::write(&path, b"").unwrap();
        assert!(matches!(load_path(&path), Ok(Content::Text(text, info))
            if text.is_empty() && info.table.is_none()));
        for bytes in [b"a,\0b\n".as_slice(), b"a,\xff\n"] {
            std::fs::write(&path, bytes).unwrap();
            assert!(load_path(&path).is_err());
        }
        let mut png = Cursor::new(Vec::new());
        RgbaImage::new(1, 1)
            .write_to(&mut png, image::ImageFormat::Png)
            .unwrap();
        std::fs::write(&path, png.into_inner()).unwrap();
        assert!(matches!(load_path(&path), Ok(Content::Image(_))));
    }

    #[test]
    fn delimited_prefix_keeps_cut_text_for_find_without_claiming_an_entire_record() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bounded.csv");
        let mut bytes = b"a,b\n1,\"quoted\n".to_vec();
        bytes.resize(256 * 1024 - 1, b'c');
        bytes.extend_from_slice("🦊\"\nnot,loaded".as_bytes());
        std::fs::write(&path, bytes).unwrap();
        let Content::Text(value, info) = load_path(&path).unwrap() else {
            panic!()
        };
        assert!(info.partial && matches!(info.table, Some(Ok(_))));
        assert_eq!(value.len(), 256 * 1024 - 1);
        assert!(value.starts_with("a,b\n1,\"quoted\n"));
        assert!(!value.contains("not,loaded"));
    }

    #[test]
    fn bitmap_and_invalid_input() {
        let mut bytes = Cursor::new(Vec::new());
        RgbaImage::from_pixel(4, 3, image::Rgba([1, 2, 3, 255]))
            .write_to(&mut bytes, image::ImageFormat::Bmp)
            .unwrap();
        let image = picture(bytes.get_ref()).unwrap();
        assert_eq!(image.size(0), gpui::size(4.into(), 3.into()));
        assert_eq!(&image.as_bytes(0).unwrap()[..4], &[3, 2, 1, 255]);
        assert!(parse(b"image/png\ninvalid".to_vec(), None).is_err());
        assert!(parse(b"application/pdf\ninvalid".to_vec(), None).is_err());
    }

    #[test]
    fn image_budget_bounds_each_edge_and_all_retained_frames() {
        assert_eq!(frame_limit(1, 1), Some(1000));
        assert_eq!(frame_limit(IMAGE_EDGE, 1), Some(1000));
        assert_eq!(frame_limit(4000, 2000), Some(4));
        assert_eq!(frame_limit(8000, 4000), Some(1));
        for (w, h) in [
            (0, 1),
            (1, 0),
            (8001, 4000),
            (IMAGE_EDGE + 1, 1),
            (1, IMAGE_EDGE + 1),
            (u32::MAX, u32::MAX),
        ] {
            assert_eq!(frame_limit(w, h), None);
        }
    }

    #[test]
    fn animated_decode_preserves_delays_and_rejects_an_oversized_subframe() {
        use image::{Delay, Rgba, codecs::gif::GifEncoder};
        let mut bytes = vec![];
        let frames = [40, 90].map(|ms| {
            Frame::from_parts(
                RgbaImage::from_pixel(3, 2, Rgba([10, 20, 30, 255])),
                0,
                0,
                Delay::from_numer_denom_ms(ms, 1),
            )
        });
        GifEncoder::new(&mut bytes).encode_frames(frames).unwrap();
        let image = picture(&bytes).unwrap();
        assert_eq!(image.frame_count(), 2);
        for (i, ms) in [40, 90].into_iter().enumerate() {
            assert_eq!(image.size(i), gpui::size(3.into(), 2.into()));
            assert_eq!(&image.as_bytes(i).unwrap()[..4], &[30, 20, 10, 255]);
            assert_eq!(image.delay(i), Delay::from_numer_denom_ms(ms, 1));
        }
        // Keep the 3-pixel frame, but advertise a 1-pixel-wide GIF canvas.
        bytes[6..8].copy_from_slice(&1u16.to_le_bytes());
        assert!(picture(&bytes).is_err());
        bytes[6..8].copy_from_slice(&u16::MAX.to_le_bytes());
        assert!(picture(&bytes).is_err());
    }

    #[test]
    fn still_image_dimensions_follow_exif_before_manual_rotation() {
        let mut jpeg = Cursor::new(Vec::new());
        image::RgbImage::new(7, 3)
            .write_to(&mut jpeg, image::ImageFormat::Jpeg)
            .unwrap();
        let mut bytes = jpeg.into_inner();
        // A little-endian APP1 block with a single Orientation = 6 tag.
        let exif = b"\xff\xe1\x00\x22Exif\0\0II*\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        bytes.splice(2..2, exif.iter().copied());
        let image = picture(&bytes).unwrap();
        assert_eq!(image.size(0), gpui::size(3.into(), 7.into()));
    }

    #[test]
    fn thumbnails_bound_pdf_size_and_leave_small_list_rows_alone() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("Sample.PDF");
        std::fs::write(
            &path,
            b"%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 640 480] >> endobj
trailer << /Root 1 0 R /Size 4 >>
%%EOF",
        )
        .unwrap();
        assert!(thumb(path.clone(), false).is_none());
        let pic = thumb(path.clone(), true).unwrap();
        assert_eq!(pic.size(0), gpui::size(240.into(), 180.into()));
        std::fs::OpenOptions::new()
            .write(true)
            .open(&path)
            .unwrap()
            .set_len(PDF_THUMB_LIMIT + 1)
            .unwrap();
        assert!(thumb(path.clone(), true).is_none());
        std::fs::write(&path, b"invalid").unwrap();
        assert!(thumb(path, true).is_none());
    }

    #[test]
    fn pdf_page_navigation() {
        let data = PdfData::from(
            b"%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 20 40] >> endobj
4 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 40 20] >> endobj
trailer << /Root 1 0 R /Size 5 >>
%%EOF"
                .to_vec(),
        );
        assert!(matches!(
            pdf(data.clone(), 0),
            Ok(Content::Pdf {
                page: 0,
                total: 2,
                ratio: 0.5,
                ..
            })
        ));
        assert!(matches!(
            pdf(data.clone(), 1),
            Ok(Content::Pdf {
                page: 1,
                total: 2,
                ratio: 2.0,
                ..
            })
        ));
        // The narrow first page would exceed the height limit.
        assert!(pdf_detail(data.clone(), 0, PDF_EDGE / 2 + 1).is_err());
        assert!(pdf(data, 2).is_err());
    }

    #[test]
    fn pdf_detail_resolves_vector_strokes_too_fine_for_the_initial_raster() {
        // Two quarter-point bars with a quarter-point gap. At the initial
        // two pixels per point each stroke covers only half a pixel.
        let marks = "0 g 4 0 0.25 32 re f 4.5 0 0.25 32 re f";
        let document = |height| {
            PdfData::from(
                format!(
                    "%PDF-1.4
1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj
2 0 obj << /Type /Pages /Kids [3 0 R] /Count 1 >> endobj
3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 64 {height}] /Contents 4 0 R >> endobj
4 0 obj << /Length {} >> stream
{marks}
endstream
endobj
trailer << /Root 1 0 R /Size 5 >>
%%EOF",
                    marks.len()
                )
                .into_bytes(),
            )
        };
        let data = document(32);
        let Content::Pdf {
            image: original, ..
        } = pdf(data.clone(), 0).unwrap()
        else {
            panic!();
        };
        assert_eq!(original.size(0), gpui::size(128.into(), 64.into()));
        let Content::Pdf { image, .. } = pdf_detail(data.clone(), 0, 256).unwrap() else {
            panic!();
        };
        assert_eq!(image.size(0), gpui::size(256.into(), 128.into()));
        let blue = |image: &Picture, x: usize| {
            let width = image.size(0).width.0 as usize;
            image.as_bytes(0).unwrap()[4 * (width * 16 + x)]
        };
        assert!((1..255).contains(&blue(&original, 8)));
        assert_eq!([16, 17, 18, 19].map(|x| blue(&image, x)), [0, 255, 0, 255]);
        // Even a bad request that bypasses the layout calculation must
        // be rejected before Hayro allocates its pixmap.
        for width in [0, PDF_EDGE + 1, u32::MAX] {
            assert!(pdf_detail(data.clone(), 0, width).is_err());
        }
        // Both sides fit separately, but a 3000² raster exceeds 32 MiB.
        assert!(pdf_detail(document(64), 0, 3000).is_err());
    }

    #[test]
    fn pdf_detail_bounds_both_axes_and_area_and_skips_marginal_gains() {
        assert_eq!(detail_width(1349., 0.75, 1200), None);
        assert_eq!(detail_width(1600.25, 0.75, 1200), Some(1601));
        assert_eq!(detail_width(30000., 0.5, 1200), Some(2048));
        assert_eq!(detail_width(30000., 2., 1200), Some(4096));
        assert_eq!(detail_width(30000., 1., 1200), Some(2896));
        for ratio in [0.01, 0.25, 0.5, 0.707, 1., 1.5, 2., 10., 100.] {
            let width = detail_width(f32::MAX, ratio, 1).unwrap();
            let height = (width as f32 / ratio) as u32;
            assert!((1..=PDF_EDGE).contains(&width));
            assert!((1..=PDF_EDGE).contains(&height));
            assert!(width * height <= PDF_PIXELS);
            assert_eq!(detail_width(f32::MAX, ratio, width as i32), None);
        }
        for bad in [0., -1., f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            assert_eq!(detail_width(bad, 1., 1), None);
            assert_eq!(detail_width(2048., bad, 1), None);
        }
        assert_eq!(detail_width(2048., f32::MAX, 1), None);
        assert_eq!(detail_width(2048., f32::MIN_POSITIVE, 1), None);
    }
}
