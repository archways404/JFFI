//! Report logical bytes and elapsed microseconds for one direct directory walk.
//! Keep process startup and output outside the native filesystem measurement.
use std::{env, fs, io, path::PathBuf, time::Instant};

fn main() -> io::Result<()> {
    let root = PathBuf::from(env::args_os().nth(1).expect("Expected a folder"));
    let start = Instant::now();
    let mut remaining = vec![root];
    let mut bytes = 0u64;
    while let Some(folder) = remaining.pop() {
        for item in fs::read_dir(folder)? {
            let entry = item?;
            let metadata = entry.metadata()?; // Does not follow symlinks.
            if metadata.is_dir() {
                remaining.push(entry.path());
            } else if metadata.is_file() {
                bytes = bytes.checked_add(metadata.len()).expect("Size overflow");
            }
        }
    }
    let micros = start.elapsed().as_micros();
    println!("{bytes} {micros}");
    Ok(())
}
