//! Streaming counterpart of writePacked in indexer/index/scan.zig.
//! Each row starts with byte 1. Only a final JSON [] publishes the rows.
//! An error line, including from an older worker, uses the normal reply path.
use super::{Entry, Result, Server};
use std::io::{self, BufRead, ErrorKind};

impl Server {
    pub(super) fn browse_packed(&mut self, path: &str) -> Result<Result<Vec<Entry>>> {
        let buffer = self.send(&serde_json::json!({"read":{"browsePacked":path}}))?;
        let rows = read_rows(&mut self.output).map_err(|e| e.to_string())?;
        Ok(self.receive::<[(); 0]>(buffer)?.map(|[]| rows))
    }
}

fn text(bytes: &[u8]) -> io::Result<&str> {
    std::str::from_utf8(bytes).map_err(|e| io::Error::new(ErrorKind::InvalidData, e))
}

fn read_rows(input: &mut impl BufRead) -> io::Result<Vec<Entry>> {
    let mut rows = Vec::new();
    let mut bytes = Vec::new();
    while input.fill_buf()?.first() == Some(&1) {
        let mut header = [0; 32];
        input.read_exact(&mut header)?;
        let kind_end = header[1] as usize;
        let type_end = kind_end + header[2] as usize;
        let category_end = type_end + header[3] as usize;
        let name_len = u16::from_le_bytes([header[4], header[5]]) as usize;
        let suffix = u16::from_le_bytes([header[6], header[7]]) as usize;
        let id = i64::from_le_bytes(header[8..16].try_into().unwrap());
        let size = i64::from_le_bytes(header[16..24].try_into().unwrap());
        let modified = i64::from_le_bytes(header[24..32].try_into().unwrap());
        if kind_end == 0 || header[3] == 0 || name_len == 0 || suffix >= name_len || size < -1 {
            return Err(ErrorKind::InvalidData.into());
        }
        bytes.resize(category_end + name_len, 0);
        input.read_exact(&mut bytes)?;
        let name = text(&bytes[category_end..])?;
        let extension = if suffix == 0 {
            None
        } else {
            Some(
                name.get(name_len - suffix..)
                    .ok_or(ErrorKind::InvalidData)?
                    .to_owned(),
            )
        };
        let file_type = text(&bytes[kind_end..type_end])?;
        rows.push(Entry {
            root_id: 0,
            id,
            name: name.to_owned(),
            kind: text(&bytes[..kind_end])?.to_owned(),
            file_type: (!file_type.is_empty()).then(|| file_type.to_owned()),
            category: text(&bytes[type_end..category_end])?.to_owned(),
            extension,
            size: u64::try_from(size).ok(),
            modified_ms: (modified != i64::MIN).then_some(modified),
            trail: Vec::new(),
        });
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufReader, Read};

    fn record() -> Vec<u8> {
        let mut bytes = vec![1, 4, 0, 5, 6, 0, 2, 0];
        bytes.extend(37_i64.to_le_bytes());
        bytes.extend(0_i64.to_le_bytes());
        bytes.extend(i64::MIN.to_le_bytes());
        bytes.extend("fileotherabc.é".as_bytes());
        bytes
    }

    #[test]
    fn partial_reads_stop_at_the_status_line_even_after_multiple_rows() {
        for status in ["[]\n", "{\"error\":\"AccessDenied\"}\n"] {
            let mut bytes = record().repeat(2);
            bytes.extend(status.as_bytes());
            let mut input = BufReader::with_capacity(3, &bytes[..]);
            let rows = read_rows(&mut input).unwrap();
            assert_eq!(rows.len(), 2);
            assert_eq!(rows[1].id, 37);
            assert_eq!(rows[1].extension.as_deref(), Some("é"));
            assert_eq!(rows[1].size, Some(0));
            assert_eq!(rows[1].modified_ms, None);
            assert_eq!(rows[1].file_type, None);
            let mut remaining = String::new();
            input.read_to_string(&mut remaining).unwrap();
            assert_eq!(remaining, status);
        }
    }

    #[test]
    fn malformed_or_truncated_rows_break_the_transport() {
        let mut bytes = record();
        for end in 1..bytes.len() {
            assert!(read_rows(&mut &bytes[..end]).is_err());
        }
        for suffix in [1, 7] {
            bytes[6] = suffix;
            assert!(read_rows(&mut &bytes[..]).is_err());
        }
        bytes[6] = 2;
        bytes[32] = 0xff;
        assert!(read_rows(&mut &bytes[..]).is_err());
    }
}
