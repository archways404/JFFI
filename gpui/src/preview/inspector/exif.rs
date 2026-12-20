use chrono::NaiveDateTime;

#[derive(Default)]
pub(super) struct Capture {
    pub camera: Option<String>,
    pub lens: Option<String>,
    pub taken: Option<String>,
}

// Only borrow complete RIFF chunks. The general WebP metadata reader can
// allocate the entire declared chunk length before noticing a short input.
pub(super) fn webp_chunk(bytes: &[u8]) -> Option<&[u8]> {
    let mut chunks = bytes.get(12..)?;
    while let Some(header) = chunks.get(..8) {
        let len = u32::from_le_bytes(header[4..].try_into().ok()?) as usize;
        let data = &chunks[8..];
        if &header[..4] == b"EXIF" {
            let chunk = data.get(..len)?;
            return Some(chunk.strip_prefix(b"Exif\0\0").unwrap_or(chunk));
        }
        chunks = data.get(len.checked_add(len % 2)?..)?;
    }
    None
}

// Read just the camera and capture tags in the primary TIFF directory and
// its Exif subdirectory. Never follow thumbnails, GPS, or arbitrary IFD chains.
pub(super) fn capture(bytes: &[u8]) -> Option<Capture> {
    let little = match bytes.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let short = |s: &[u8]| {
        let bytes = *s.first_chunk()?;
        Some(if little {
            u16::from_le_bytes(bytes)
        } else {
            u16::from_be_bytes(bytes)
        })
    };
    let offset = |s: &[u8]| {
        let bytes = *s.first_chunk()?;
        let n = if little {
            u32::from_le_bytes(bytes)
        } else {
            u32::from_be_bytes(bytes)
        };
        Some(n as usize)
    };
    let tag = |dir: usize, id: u16, kind: u16| {
        let table = bytes.get(dir..)?;
        let count = usize::from(short(table)?).min(256);
        let (entries, _) = table[2..].as_chunks::<12>();
        entries
            .iter()
            .take(count)
            .find(|entry| short(&entry[..]) == Some(id) && short(&entry[2..]) == Some(kind))
    };
    let text = |dir, id| {
        let entry = tag(dir, id, 2)?; // ASCII
        let len = offset(&entry[4..])?;
        if !(1..=128).contains(&len) {
            return None;
        }
        let data = if len <= 4 {
            &entry[8..]
        } else {
            bytes.get(offset(&entry[8..])?..)?
        };
        let raw = data.get(..len)?.split(|&c| c == 0).next()?;
        let value = std::str::from_utf8(raw).ok()?.trim();
        (!value.is_empty() && !value.chars().any(char::is_control)).then(|| value.to_owned())
    };
    let primary = offset(bytes.get(4..)?)?;
    let camera = text(primary, 0x0110).or_else(|| text(primary, 0x010f));
    let exif = tag(primary, 0x8769, 4)
        .filter(|entry| offset(&entry[4..]) == Some(1))
        .and_then(|entry| offset(&entry[8..]));
    let lens = exif.and_then(|dir| text(dir, 0xa434));
    let taken = exif
        .and_then(|dir| text(dir, 0x9003))
        .and_then(|value| NaiveDateTime::parse_from_str(&value, "%Y:%m:%d %H:%M:%S").ok())
        .map(|date| date.to_string());
    Some(Capture {
        camera,
        lens,
        taken,
    })
}
