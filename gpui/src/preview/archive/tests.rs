use super::*;
use crate::preview::archive::Command;
use rawzip::{DataDescriptorOutput, ZipArchiveWriter, path::EntryPath};
use std::{cell::Cell, io::Write};

fn add(zip: &mut ZipArchiveWriter<Vec<u8>>, name: &[u8], data: &[u8]) {
    let (mut file, config) = zip.new_file(EntryPath::verbatim(name)).start().unwrap();
    let mut writer = config.wrap(&mut file);
    writer.write_all(data).unwrap();
    let (_, sizes) = writer.finish().unwrap();
    file.finish(sizes).unwrap();
}

fn list(zip: ZipArchiveWriter<Vec<u8>>) -> Archive {
    let data = zip.finish().unwrap();
    read(&data, data.len() as u64).unwrap()
}

#[test]
fn navigates_sorted_implied_and_explicit_folders_without_opening_members() {
    let mut zip = ZipArchiveWriter::new(Vec::new());
    add(&mut zip, b"z.txt", b"z");
    add(&mut zip, "Photos/Åre/雪.jpg".as_bytes(), b"12345");
    add(&mut zip, b"Photos\\notes.txt", b"123");
    zip.new_dir("Photos/").create().unwrap();
    zip.new_dir("empty/").create().unwrap();
    add(&mut zip, b"a.txt", b"abc");
    add(&mut zip, b"a.txt", b"d");
    let mut archive = list(zip);
    assert!(archive.notice.is_none());
    assert_eq!(
        archive.summary,
        "ZIP total · 5 files · 3 folders · 13 B uncompressed"
    );
    assert_eq!(
        archive
            .here
            .items
            .iter()
            .map(|m| (m.name.as_ref(), m.size))
            .collect::<Vec<_>>(),
        [
            ("empty", 0),
            ("Photos", 8),
            ("a.txt", 3),
            ("a.txt", 1),
            ("z.txt", 1)
        ]
    );
    archive.apply(Command::Enter(0));
    assert!(archive.here.items.is_empty());
    archive.apply(Command::Enter(0));
    archive.apply(Command::Up);
    archive.apply(archive.key("down", 2).unwrap());
    archive.here.offset.y = gpui::px(-32.);
    archive.apply(archive.key("enter", 2).unwrap());
    assert_eq!(archive.here.offset.y, gpui::px(0.));
    assert_eq!(archive.path(), "ZIP contents / Photos");
    assert_eq!(archive.here.items[1].name, "notes.txt");
    archive.apply(Command::Enter(0));
    assert_eq!(archive.here.items[0].name, "雪.jpg");
    archive.apply(Command::Enter(0));
    assert_eq!(archive.path(), "ZIP contents / Photos / Åre");
    archive.apply(Command::Up);
    archive.apply(Command::Up);
    assert_eq!(archive.here.selected, 1);
    assert_eq!(archive.here.offset.y, gpui::px(-32.));
    archive.apply(Command::Up);
    assert_eq!(archive.path(), "ZIP contents");
    for (key, selected) in [
        ("pagedown", 3),
        ("end", 4),
        ("down", 4),
        ("pageup", 2),
        ("home", 0),
        ("up", 0),
    ] {
        archive.apply(archive.key(key, 2).unwrap());
        assert_eq!(archive.here.selected, selected);
    }
    for key in ["left", "right", "space", "escape"] {
        assert!(archive.key(key, 2).is_none());
    }
}

#[test]
fn numbered_members_follow_file_view_order() {
    let mut zip = ZipArchiveWriter::new(Vec::new());
    for name in [
        "Frame-10.svg",
        "Frame-1.svg",
        "Frame-150.svg",
        "Frame-99.svg",
        "Frame-2.svg",
        "Set-10/f",
        "Set-3/f",
    ] {
        add(&mut zip, name.as_bytes(), b"");
    }
    let archive = list(zip);
    assert_eq!(
        archive
            .here
            .items
            .iter()
            .map(|m| m.name.as_ref())
            .collect::<Vec<_>>(),
        [
            "Set-3",
            "Set-10",
            "Frame-1.svg",
            "Frame-2.svg",
            "Frame-10.svg",
            "Frame-99.svg",
            "Frame-150.svg"
        ]
    );
}

#[test]
fn unicode_path_needs_a_matching_checksum_and_root_marker_is_ignored() {
    let mut zip = ZipArchiveWriter::new(Vec::new());
    zip.new_dir(EntryPath::verbatim(b"./".as_slice()))
        .create()
        .unwrap();
    for raw in [b"old.txt", b"new.txt"] {
        let mut field = vec![1];
        field.extend_from_slice(&rawzip::crc32(b"old.txt").to_le_bytes());
        field.extend_from_slice("Ω.txt".as_bytes());
        let (entry, _) = zip
            .new_file(EntryPath::verbatim(raw.as_slice()))
            .extra_field(
                ExtraFieldId::INFO_ZIP_UNICODE_PATH,
                &field,
                rawzip::Header::CENTRAL,
            )
            .unwrap()
            .start()
            .unwrap();
        entry.finish(DataDescriptorOutput::new(0, 0)).unwrap();
    }
    let archive = list(zip);
    assert!(archive.notice.is_none());
    assert_eq!(archive.here.items.len(), 2);
    assert_eq!(archive.here.items[0].name, "new.txt");
    assert_eq!(archive.here.items[1].name, "Ω.txt");
}

#[test]
fn skips_invalid_and_excessive_paths_without_masking_valid_entries() {
    let mut zip = ZipArchiveWriter::new(Vec::new());
    for path in [
        "../outside",
        "a\\..\\b",
        "/absolute",
        "C:\\file",
        "\\\\server\\share",
        "tab\tstop",
        "bidi\u{202e}exe",
        "null\0name",
        &"x".repeat(MAX_PATH + 1),
        &format!("{}deep", "d/".repeat(MAX_DEPTH)),
    ] {
        add(&mut zip, path.as_bytes(), b"discard");
    }
    add(&mut zip, b"./ok//caf\x82.txt", b"kept");
    let archive = list(zip);
    assert_eq!(archive.here.items.len(), 1);
    assert_eq!(
        archive.here.items[0].children.as_ref().unwrap()[0].name,
        "café.txt"
    );
    assert!(archive.notice.unwrap().contains("Skipped 10"));
    assert!(
        archive
            .summary
            .ends_with("1 file · 1 folder · 4 B uncompressed")
    );
    assert!(name(b"invalid\xff", true).is_none());
}

#[test]
fn distinguishes_empty_zip_from_malformed_directory_and_inconsistent_count() {
    let empty = list(ZipArchiveWriter::new(Vec::new()));
    assert!(empty.here.items.is_empty() && empty.notice.is_none());
    assert!(read(&b"not a zip"[..], 9).is_err());
    let mut zip = ZipArchiveWriter::new(Vec::new());
    add(&mut zip, b"sample", b"sample");
    let data = zip.finish().unwrap();
    let len = data.len();
    assert!(read(&data[..len - 1], (len - 1) as u64).is_err());
    let mut wrong = data.clone();
    wrong[len - 14..len - 10].fill(0);
    assert!(read(&wrong, len as u64).is_err());
    let mut damaged = data;
    let header = damaged.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    damaged[header] = 0;
    assert!(read(&damaged, len as u64).is_err());
}

#[test]
fn zip64_sizes_are_metadata_only_and_overflow_is_rejected() {
    let make = |sizes: &[u64]| {
        let mut zip = ZipArchiveWriter::new(Vec::new());
        for &size in sizes {
            let (entry, _) = zip
                .new_file("huge")
                .encrypted(true)
                .compression_method(rawzip::CompressionMethod::DEFLATE)
                .start()
                .unwrap();
            entry.finish(DataDescriptorOutput::new(0, size)).unwrap();
        }
        zip.finish().unwrap()
    };
    let large = make(&[1 << 36]);
    let archive = read(&large, large.len() as u64).unwrap();
    assert_eq!(archive.here.items[0].size, 1 << 36);
    let overflow = make(&[u64::MAX, 1]);
    assert!(read(&overflow, overflow.len() as u64).is_err());
}

struct Measured<'a> {
    data: &'a [u8],
    read: Cell<usize>,
    first: Cell<u64>,
}

impl ReaderAt for Measured<'_> {
    fn read_at(&self, buf: &mut [u8], offset: u64) -> std::io::Result<usize> {
        self.first.set(self.first.get().min(offset));
        let n = self.data.read_at(buf, offset)?;
        self.read.set(self.read.get() + n);
        Ok(n)
    }
}

fn measured(data: &[u8]) -> (Result<Archive>, usize, u64) {
    let reader = Measured {
        data,
        read: Cell::new(0),
        first: Cell::new(u64::MAX),
    };
    let result = read(&reader, data.len() as u64);
    (result, reader.read.get(), reader.first.get())
}

#[test]
fn large_payload_and_missing_end_record_require_only_bounded_tail_reads() {
    let payload = vec![0; 2 * 1024 * 1024];
    let mut zip = ZipArchiveWriter::new(Vec::new());
    add(&mut zip, b"large", &payload);
    let data = zip.finish().unwrap();
    let (archive, count, first) = measured(&data);
    assert_eq!(archive.unwrap().here.items[0].size, payload.len() as u64);
    assert!(count <= 16 * 1024 && first >= (data.len() - 8192) as u64);
    let (error, count, _) = measured(&payload);
    assert!(error.is_err() && count <= 66 * 1024);
}

#[test]
fn caps_actual_entries_even_when_the_declared_count_is_small() {
    let mut zip = ZipArchiveWriter::new(Vec::new());
    for _ in 0..=MAX_RECORDS {
        add(&mut zip, b"same", b"x");
    }
    let mut data = zip.finish().unwrap();
    let len = data.len();
    data[len - 14..len - 10].copy_from_slice(&[1, 0, 1, 0]);
    let archive = read(&data, len as u64).unwrap();
    assert_eq!(archive.here.items.len(), MAX_RECORDS);
    assert!(archive.notice.unwrap().contains(&MAX_RECORDS.to_string()));
    assert!(archive.summary.starts_with("In this preview"));
}

#[test]
fn bounds_directory_reads_and_synthetic_folders_independently() {
    let mut zip = ZipArchiveWriter::new(Vec::new());
    for _ in 0..100 {
        let (entry, _) = zip
            .new_file("file")
            .comment(vec![0; 60_000])
            .start()
            .unwrap();
        entry.finish(DataDescriptorOutput::new(0, 0)).unwrap();
    }
    let (archive, count, _) = measured(&zip.finish().unwrap());
    let archive = archive.unwrap();
    assert!(archive.notice.is_some() && archive.here.items.len() < 100);
    assert!(count < MAX_DIRECTORY_BYTES as usize + 512 * 1024);
    let mut zip = ZipArchiveWriter::new(Vec::new());
    for i in 0..=MAX_ITEMS / MAX_DEPTH {
        let path = format!("{i}/{}file", "dir/".repeat(MAX_DEPTH - 2));
        add(&mut zip, path.as_bytes(), &[]);
    }
    let archive = list(zip);
    assert_eq!(archive.here.items.len(), MAX_ITEMS / MAX_DEPTH);
    assert!(archive.notice.is_some());
}
