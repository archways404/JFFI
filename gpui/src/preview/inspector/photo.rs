use super::{Explorer, Key, exif, field, media, media_online};
use crate::{Engine, view::Palette};
use gpui::{prelude::*, *};
use image::{ImageDecoder, ImageFormat, ImageReader, metadata::Orientation};
use std::{
    fs::File,
    io::{Cursor, Read},
    path::PathBuf,
    time::Duration,
};

#[derive(PartialEq)]
struct Request {
    key: Key,
    generation: u64,
    live: Option<PathBuf>,
}

#[derive(Default)]
pub(crate) struct PhotoCache {
    busy: bool,
    // Cache failures too, so unsupported files do not retry on each frame.
    result: Option<(Request, Option<Photo>)>,
}

impl PhotoCache {
    fn begin(&mut self, request: &Request) -> bool {
        if self.result.as_ref().is_some_and(|(key, _)| key == request) {
            return false;
        }
        self.result = None;
        !std::mem::replace(&mut self.busy, true)
    }

    fn finish(&mut self, request: Request, photo: Option<Photo>, selected: Option<&Request>) {
        self.busy = false;
        self.result = (selected == Some(&request)).then_some((request, photo));
    }
}

impl Explorer {
    fn photo_request(&self) -> Option<Request> {
        if !self.inspector || self.bench.is_some() {
            return None;
        }
        let row = &self.rows[self.inspected_row()?];
        if row.category != "images" || !media_online(row, &self.roots) {
            return None;
        }
        Some(Request {
            key: Key::new(row, false),
            generation: self.generation,
            live: self.live_path(row),
        })
    }

    pub(super) fn inspector_photo(&self, cx: &mut Context<Self>) -> Option<Div> {
        let mut cache = self.preview.photo.borrow_mut();
        let Some(request) = self.photo_request() else {
            cache.result = None;
            return None;
        };
        if cache.begin(&request) {
            // Only one reader per pane. Sample the latest selection after a
            // short pause so held arrow keys don't start a process per photo.
            cx.spawn(async move |this, cx| {
                cx.background_executor()
                    .timer(Duration::from_millis(75))
                    .await;
                let Ok(Some((engine, request))) = this.update(cx, |this, _| {
                    if let Some(request) = this.photo_request() {
                        Some((this.engine.clone(), request))
                    } else {
                        this.preview.photo.get_mut().busy = false;
                        None
                    }
                }) else {
                    return;
                };
                let (request, photo) = cx
                    .background_spawn(async move {
                        let photo = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            read_photo(&engine, &request)
                        }))
                        .ok()
                        .flatten();
                        (request, photo)
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    let selected = this.photo_request();
                    this.preview
                        .photo
                        .get_mut()
                        .finish(request, photo, selected.as_ref());
                    // A change during the read schedules just the latest request.
                    if selected.is_some() {
                        this.repaint_background(cx);
                    }
                });
            })
            .detach();
        }
        let p = self.palette();
        let message = match &cache.result {
            Some((_, Some(photo))) => {
                let scope = format!("{}-{}", request.key.root, request.key.id);
                return Some(photo.panel(p, &scope));
            }
            Some((_, None)) => "Image details unavailable",
            None => "Reading image details…",
        };
        Some(
            div()
                .mt_2()
                .text_xs()
                .text_color(rgb(p.muted))
                .child(message),
        )
    }
}

fn read_photo(engine: &Engine, request: &Request) -> Option<Photo> {
    let path = media::media_path(
        engine,
        request.key.root,
        request.key.id,
        request.live.clone(),
    )?;
    let file = File::open(path).ok()?;
    if !file.metadata().ok()?.is_file() {
        return None;
    }
    read_header(file)
}

const HEADER_LIMIT: usize = 512 * 1024;

fn read_header(mut reader: impl Read) -> Option<Photo> {
    // The image crate's JPEG header reader buffers its entire input. Give it
    // a small prefix, extending once for unusually large camera profiles.
    let mut bytes = Vec::new();
    for limit in [64 * 1024, HEADER_LIMIT] {
        reader
            .by_ref()
            .take((limit - bytes.len()) as u64)
            .read_to_end(&mut bytes)
            .ok()?;
        if let Some(photo) = Photo::from_header(&bytes) {
            return Some(photo);
        }
        if bytes.len() < limit {
            break;
        }
    }
    None
}

struct Photo {
    width: u32,
    height: u32,
    capture: exif::Capture,
}

impl Photo {
    fn from_header(bytes: &[u8]) -> Option<Self> {
        #[cfg(windows)]
        if bytes.get(4..8) == Some(b"ftyp") {
            // AVIF and HEIF can be supplied by installed Windows codecs.
            let (width, height) = media::wic_dimensions(bytes)?;
            return Some(Self {
                width,
                height,
                capture: Default::default(),
            });
        }
        let mut reader = ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .ok()?;
        use ImageFormat::*;
        let format = reader.format()?;
        if !matches!(format, Jpeg | Png | Gif | WebP | Bmp | Tiff | Ico) {
            return None;
        }
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(4 * 1024 * 1024);
        reader.limits(limits);
        let mut decoder = reader.into_decoder().ok()?;
        let (mut width, mut height) = decoder.dimensions();
        if width == 0 || height == 0 {
            return None;
        }
        let embedded = match format {
            Jpeg | Png => decoder.exif_metadata().ok().flatten(),
            _ => None,
        };
        let tags = match format {
            Tiff => Some(bytes),
            WebP => exif::webp_chunk(bytes),
            _ => embedded.as_deref(),
        };
        if let Some(tags) = tags
            && let Some(orientation) = Orientation::from_exif_chunk(tags)
            && matches!(orientation.to_exif(), 5..=8)
        {
            std::mem::swap(&mut width, &mut height);
        }
        let capture = tags.and_then(exif::capture).unwrap_or_default();
        Some(Self {
            width,
            height,
            capture,
        })
    }

    fn description(&self) -> String {
        let (w, h) = (self.width, self.height);
        let (mut a, mut b) = (w, h);
        while b != 0 {
            (a, b) = (b, a % b);
        }
        let shape = match w.cmp(&h) {
            std::cmp::Ordering::Less => "Portrait",
            std::cmp::Ordering::Equal => "Square",
            std::cmp::Ordering::Greater => "Landscape",
        };
        let pixels = u64::from(w) * u64::from(h);
        let detail = match pixels {
            1 => "1 pixel".to_string(),
            2..100_000 => format!("{pixels} pixels"),
            _ => format!("{:.1} MP", pixels as f64 / 1_000_000.),
        };
        format!("{detail} · {}:{} · {shape}", w / a, h / a)
    }

    fn panel(&self, p: Palette, scope: &str) -> Div {
        let dimensions = format!("{} × {} px", self.width, self.height);
        let mut body = div()
            .child(field(p, scope, "Dimensions", dimensions))
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(p.muted))
                    .child(self.description()),
            );
        for (label, value) in [
            ("Date taken", &self.capture.taken),
            ("Camera", &self.capture.camera),
            ("Lens", &self.capture.lens),
        ] {
            if let Some(value) = value {
                body = body.child(field(p, scope, label, value.clone()));
            }
        }
        body
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Engine, HEADER_LIMIT, ImageFormat, Key, PhotoCache, Request, exif, media_online,
        read_header, read_photo,
    };
    use image::{ExtendedColorType, ImageEncoder, RgbImage, codecs::jpeg::JpegEncoder};
    use std::io::{Cursor, Read};

    fn request(root: i64) -> Request {
        Request {
            key: Key {
                root,
                id: 12,
                name: "test.jpg".into(),
                large: false,
                size: Some(100),
                modified: Some(12),
            },
            generation: 1,
            live: None,
        }
    }

    fn camera_tags(orientation: u8) -> Vec<u8> {
        // Little-endian TIFF. The primary IFD, Exif IFD, lens and capture
        // date start at byte offsets 8, 50, 80 and 86 respectively.
        let mut bytes = b"II*\0\x08\0\0\0\x03\0".to_vec();
        bytes.extend_from_slice(b"\x10\x01\x02\0\x04\0\0\0Z 8\0");
        bytes.extend_from_slice(b"\x12\x01\x03\0\x01\0\0\0");
        bytes.extend_from_slice(&[orientation, 0, 0, 0]);
        bytes.extend_from_slice(b"\x69\x87\x04\0\x01\0\0\0\x32\0\0\0\0\0\0\0");
        bytes.extend_from_slice(b"\x02\0\x03\x90\x02\0\x14\0\0\0\x56\0\0\0");
        bytes.extend_from_slice(b"\x34\xa4\x02\0\x06\0\0\0\x50\0\0\0\0\0\0\0");
        bytes.extend_from_slice(b"35 mm\x002025:01:02 03:04:05\0");
        bytes
    }

    #[test]
    fn missing_and_offline_locations_never_start_media_reads() {
        let mut row: crate::Entry = serde_json::from_value(serde_json::json!({
            "rootId": 2, "id": 12, "kind": "file", "name": "photo.png", "category": "images"
        }))
        .unwrap();
        let mut root = crate::Location {
            root_id: 1,
            path: String::new(),
            identity: None,
            offline: false,
            indexing: false,
        };
        assert!(!media_online(&row, std::slice::from_ref(&root)));
        root.root_id = 2;
        root.offline = true;
        assert!(!media_online(&row, std::slice::from_ref(&root)));
        root.offline = false;
        assert!(media_online(&row, &[root]));
        row.root_id = 0;
        assert!(media_online(&row, &[]));
        row.kind = "sym_link".into();
        assert!(!media_online(&row, &[]));
    }

    #[test]
    fn portrait_jpeg_uses_display_dimensions_and_the_capture_date() {
        for orientation in 1..=8 {
            let mut jpeg = Vec::new();
            let mut encoder = JpegEncoder::new(&mut jpeg);
            encoder.set_exif_metadata(camera_tags(orientation)).unwrap();
            encoder
                .write_image(&[0; 8 * 6 * 3], 8, 6, ExtendedColorType::Rgb8)
                .unwrap();
            let photo = read_header(jpeg.as_slice()).unwrap();
            assert_eq!(photo.capture.camera.as_deref(), Some("Z 8"));
            assert_eq!(photo.capture.lens.as_deref(), Some("35 mm"));
            assert_eq!(photo.capture.taken.as_deref(), Some("2025-01-02 03:04:05"));
            if orientation >= 5 {
                assert_eq!((photo.width, photo.height), (6, 8));
                assert_eq!(photo.description(), "48 pixels · 3:4 · Portrait");
            } else {
                assert_eq!((photo.width, photo.height), (8, 6));
            }
        }
    }

    #[test]
    fn png_and_webp_preserve_capture_metadata_and_display_rotation() {
        use image::codecs::{png::PngEncoder, webp::WebPEncoder};
        let mut png = Vec::new();
        let mut webp = Vec::new();
        fn encode(mut encoder: impl ImageEncoder) {
            encoder.set_exif_metadata(camera_tags(8)).unwrap();
            encoder
                .write_image(&[0; 8 * 6 * 3], 8, 6, ExtendedColorType::Rgb8)
                .unwrap();
        }
        encode(PngEncoder::new(&mut png));
        encode(WebPEncoder::new_lossless(&mut webp));
        for bytes in [png, webp] {
            let photo = read_header(bytes.as_slice()).unwrap();
            assert_eq!((photo.width, photo.height), (6, 8));
            assert_eq!(photo.capture.camera.as_deref(), Some("Z 8"));
        }
    }

    #[test]
    fn standard_headers_work_on_a_disposable_live_file_regardless_of_extension() {
        let temp = tempfile::tempdir().unwrap();
        let engine = Engine {
            exe: temp.path().join("no-engine"),
            search: Default::default(),
            db: temp.path().join("no-db"),
        };
        let mut live = request(0);
        assert!(read_photo(&engine, &live).is_none());
        let path = temp.path().join("photo.jpg");
        live.live = Some(path.clone());
        use ImageFormat::*;
        for format in [Png, Gif, Bmp, WebP, Tiff] {
            let mut bytes = Cursor::new(Vec::new());
            RgbImage::new(40, 30).write_to(&mut bytes, format).unwrap();
            std::fs::write(&path, bytes.get_ref()).unwrap();
            let photo = read_photo(&engine, &live).unwrap();
            assert_eq!((photo.width, photo.height), (40, 30), "{format:?}");
            assert!(photo.capture.taken.is_none());
            #[cfg(windows)]
            if format == Png {
                assert_eq!(
                    super::media::wic_dimensions(bytes.get_ref()),
                    Some((40, 30))
                );
            }
        }
        assert!(!engine.db.exists());
    }

    #[test]
    fn no_pixel_buffer_or_unbounded_read_is_needed_for_large_images() {
        let mut bmp = Cursor::new(Vec::new());
        RgbImage::new(1, 1)
            .write_to(&mut bmp, ImageFormat::Bmp)
            .unwrap();
        bmp.get_mut()[18..22].copy_from_slice(&12_000u32.to_le_bytes());
        bmp.get_mut()[22..26].copy_from_slice(&8_000u32.to_le_bytes());
        // Only a header is present for this 96 MP image.
        let photo = read_header(&bmp.get_ref()[..54]).unwrap();
        assert_eq!((photo.width, photo.height), (12_000, 8_000));
        assert_eq!(photo.description(), "96.0 MP · 3:2 · Landscape");
        let mut large = std::io::repeat(0).take(4 * HEADER_LIMIT as u64);
        assert!(read_header(&mut large).is_none());
        assert_eq!(large.limit(), 3 * HEADER_LIMIT as u64);
    }

    #[test]
    fn malformed_or_truncated_exif_is_optional() {
        let mut bytes = camera_tags(6);
        for end in 0..bytes.len() {
            let _ = exif::capture(&bytes[..end]);
        }
        bytes[42..46].fill(0xff);
        let capture = exif::capture(&bytes).unwrap();
        assert_eq!(capture.camera.as_deref(), Some("Z 8"));
        assert!(capture.taken.is_none());
        assert!(capture.lens.is_none());
        let big = b"MM\0*\0\0\0\x08\0\x01\x01\x10\0\x02\0\0\0\x04D90\0";
        assert_eq!(exif::capture(big).unwrap().camera.as_deref(), Some("D90"));
        assert!(exif::webp_chunk(b"RIFF....WEBPEXIF\xff\xff\xff\xff").is_none());
        assert_eq!(
            exif::webp_chunk(b"RIFF....WEBPXMP \x01\0\0\0a\0EXIF\x03\0\0\0abc"),
            Some(&b"abc"[..])
        );
    }

    #[test]
    fn rapid_switches_drop_stale_reads_and_cache_a_failure_only_for_the_exact_file() {
        let mut cache = PhotoCache::default();
        assert!(cache.begin(&request(1)));
        for root in 2..100 {
            assert!(!cache.begin(&request(root)));
        }
        cache.finish(request(1), None, Some(&request(99)));
        assert!(cache.result.is_none());
        assert!(cache.begin(&request(99)));
        cache.finish(request(99), None, Some(&request(99)));
        assert!(!cache.begin(&request(99)));
        let mut modified = request(99);
        modified.key.modified = Some(13);
        assert!(cache.begin(&modified));
        assert!(cache.result.is_none());
        cache.finish(modified, None, None);
        assert!(!cache.busy);
        assert!(cache.result.is_none());
    }
}
