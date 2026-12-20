use std::{
    fs::File,
    io::{self, Read},
    path::Path,
};

const TEXT_LIMIT: usize = 256 * 1024;
const DOCUMENT_LIMIT: usize = 32 * 1024 * 1024;

pub fn read(path: &Path) -> Result<Vec<u8>, String> {
    let mut file = File::open(path).map_err(read_error)?;
    let metadata = file.metadata().map_err(read_error)?;
    if !metadata.is_file() {
        return Err("This item is no longer a file.".into());
    }
    let mut prefix = Vec::new();
    (&mut file)
        .take(16)
        .read_to_end(&mut prefix)
        .map_err(read_error)?;
    let media = media_type(&prefix);
    let limit = if media.is_some() {
        DOCUMENT_LIMIT
    } else {
        TEXT_LIMIT
    };
    if media.is_some() && metadata.len() > limit as u64 {
        return Err("This file is too large to preview.".into());
    }

    // A short media-type line followed by raw bytes keeps large files out of JSON.
    let header = media.unwrap_or("text/plain;partial=0");
    let mut response = Vec::from(header.as_bytes());
    response.push(b'\n');
    let body_start = response.len();
    response.extend_from_slice(&prefix);
    file.take((limit + 1 - prefix.len()) as u64)
        .read_to_end(&mut response)
        .map_err(read_error)?;
    if response.len() - body_start > limit {
        if media.is_some() {
            return Err("This file is too large to preview.".into());
        }
        response[body_start - 2] = b'1';
        response.truncate(body_start + limit);
    }
    Ok(response)
}

fn media_type(prefix: &[u8]) -> Option<&'static str> {
    if prefix.starts_with(b"%PDF-") {
        Some("application/pdf")
    } else if prefix.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if prefix.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if prefix.starts_with(b"GIF87a") || prefix.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if prefix.starts_with(b"RIFF") && prefix.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else if prefix.starts_with(b"BM") && prefix.get(6..10) == Some(b"\0\0\0\0") {
        Some("image/bmp")
    } else if matches!(prefix.get(4..12), Some(b"ftypavif" | b"ftypavis")) {
        Some("image/avif")
    } else {
        None
    }
}

fn read_error(error: io::Error) -> String {
    format!("Couldn’t read this file. {error}")
}
