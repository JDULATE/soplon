//! Saving photos to disk and reading them back.
//!
//! A photo file is an 8-byte header ("SOPLON" plus a format version) and
//! the snapshot serialized with postcard into an LZ4 frame stream.

use crate::{Error, Snapshot};
use std::fs;
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};

const MAGIC: &[u8; 6] = b"SOPLON";
const FORMAT: u16 = 1;

fn write_to<W: Write>(snap: &Snapshot, mut w: W) -> std::io::Result<W> {
    w.write_all(MAGIC)?;
    w.write_all(&FORMAT.to_le_bytes())?;
    let mut lz = lz4_flex::frame::FrameEncoder::new(w);
    postcard::to_io(snap, &mut lz).map_err(std::io::Error::other)?;
    lz.finish().map_err(std::io::Error::other)
}

pub fn encode(snap: &Snapshot) -> Vec<u8> {
    write_to(snap, Vec::new()).expect("writing to memory cannot fail")
}

pub fn decode(bytes: &[u8], name: &str) -> Result<Snapshot, Error> {
    if bytes.len() < 8 || &bytes[..6] != MAGIC {
        return Err(Error::NotSnapshot(name.into()));
    }
    if u16::from_le_bytes([bytes[6], bytes[7]]) > FORMAT {
        return Err(Error::NewerFormat(name.into()));
    }
    let mut body = Vec::new();
    lz4_flex::frame::FrameDecoder::new(&bytes[8..])
        .read_to_end(&mut body)
        .map_err(|e| Error::Corrupt(name.into(), e.to_string()))?;
    postcard::from_bytes(&body).map_err(|e| Error::Corrupt(name.into(), e.to_string()))
}

/// Writes the photo next to its final name and then renames it, so a photo
/// cut short by a crash never looks complete. It is serialized straight into
/// the compressor and the file, never held whole in memory. Returns its size
/// on disk.
pub fn save(snap: &Snapshot, path: &Path) -> Result<u64, Error> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    let file = write_to(snap, BufWriter::new(fs::File::create(&tmp)?))?;
    file.into_inner().map_err(|e| e.into_error())?.sync_all()?;
    fs::rename(&tmp, path)?;
    Ok(fs::metadata(path)?.len())
}

pub fn load(path: &Path) -> Result<Snapshot, Error> {
    decode(&fs::read(path)?, &path.display().to_string())
}

/// Where photos are kept: %LOCALAPPDATA%\soplon\fotos.
pub fn default_dir() -> PathBuf {
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join("soplon")
        .join("fotos")
}

/// Saved photos, oldest first.
pub fn list(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "snap"))
        .collect();
    out.sort();
    out
}

/// A file name for a photo taken at `taken` ("YYYY-MM-DD HH:MM:SS"), with an
/// optional label such as "antes".
pub fn file_name(taken: &str, label: Option<&str>) -> String {
    let stamp: String = taken
        .chars()
        .filter(char::is_ascii_digit)
        .enumerate()
        .flat_map(|(i, c)| (i == 8).then_some('-').into_iter().chain([c]))
        .collect();
    match label.map(clean_label).filter(|l| !l.is_empty()) {
        Some(l) => format!("{stamp}-{l}.snap"),
        None => format!("{stamp}.snap"),
    }
}

fn clean_label(l: &str) -> String {
    l.chars()
        .map(|c| {
            if c.is_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect::<String>()
        .trim_matches('-')
        .to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::tests::{dir, file, key, snap};
    use crate::model::Value;

    #[test]
    fn a_photo_round_trips() {
        let mut s = snap();
        key(
            &mut s,
            "HKLM\\SOFTWARE\\Foo",
            &[("v", Value::string("hola")), ("n", Value::dword(7))],
        );
        dir(&mut s, "C:\\Program Files\\Foo");
        file(&mut s, "C:\\Program Files\\Foo\\a.exe", 123);
        s.admin = true;
        let bytes = encode(&s);
        assert_eq!(&bytes[..6], b"SOPLON");
        assert_eq!(decode(&bytes, "x").unwrap(), s);
    }

    #[test]
    fn other_files_and_newer_formats_are_refused() {
        assert!(matches!(
            decode(b"hello world", "x"),
            Err(Error::NotSnapshot(_))
        ));
        let mut bytes = encode(&snap());
        bytes[6] = 9;
        assert!(matches!(decode(&bytes, "x"), Err(Error::NewerFormat(_))));
        let mut bytes = encode(&snap());
        bytes.truncate(12);
        assert!(matches!(decode(&bytes, "x"), Err(Error::Corrupt(..))));
    }

    #[test]
    fn a_saved_photo_loads_back() {
        let mut s = snap();
        key(
            &mut s,
            "HKLM\\SOFTWARE\\Foo",
            &[("v", Value::string("hola"))],
        );
        file(&mut s, "C:\\Program Files\\a.exe", 9);
        let dir = std::env::temp_dir().join(format!("soplon-test-{}", std::process::id()));
        let path = dir.join("x.snap");
        let size = save(&s, &path).unwrap();
        assert!(size > 8);
        assert_eq!(load(&path).unwrap(), s);
        assert_eq!(list(&dir), vec![path]);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn file_names_sort_by_time_and_carry_a_clean_label() {
        assert_eq!(
            file_name("2026-12-27 10:31:05", None),
            "20261227-103105.snap"
        );
        assert_eq!(
            file_name("2026-12-27 10:31:05", Some("Antes de 7-Zip")),
            "20261227-103105-antes-de-7-zip.snap"
        );
        assert_eq!(
            file_name("2026-12-27 10:31:05", Some("!!")),
            "20261227-103105.snap"
        );
    }
}
