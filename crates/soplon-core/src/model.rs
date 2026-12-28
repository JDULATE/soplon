//! What a photo holds, and how it is read.
//!
//! A photo is a stream of records (keys with their values, folders, files)
//! plus a small `Meta` describing it. Nothing requires the whole photo in
//! memory: it is written and read record by record.

use crate::Error;
use serde::{Deserialize, Serialize};

pub const REG_SZ: u32 = 1;
pub const REG_EXPAND_SZ: u32 = 2;
pub const REG_BINARY: u32 = 3;
pub const REG_DWORD: u32 = 4;
pub const REG_MULTI_SZ: u32 = 7;
pub const REG_QWORD: u32 = 11;

/// Text longer than this is cut when displayed.
const DISPLAY_MAX: usize = 300;

/// One registry value, with its data whole.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Value {
    pub kind: u32,
    pub data: Box<[u8]>,
}

impl Value {
    pub fn new(kind: u32, bytes: &[u8]) -> Self {
        Value {
            kind,
            data: bytes.into(),
        }
    }

    pub fn string(s: &str) -> Self {
        let bytes: Vec<u8> = s
            .encode_utf16()
            .chain([0])
            .flat_map(u16::to_le_bytes)
            .collect();
        Value::new(REG_SZ, &bytes)
    }

    pub fn dword(n: u32) -> Self {
        Value::new(REG_DWORD, &n.to_le_bytes())
    }

    /// The value as text, when it is a string.
    pub fn as_text(&self) -> Option<String> {
        let b = &self.data;
        match self.kind {
            REG_SZ | REG_EXPAND_SZ => Some(utf16(b)),
            REG_MULTI_SZ => Some(
                utf16_raw(b)
                    .split('\0')
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join("; "),
            ),
            _ => None,
        }
    }

    pub fn as_number(&self) -> Option<u64> {
        let b = &self.data;
        match (self.kind, b.len()) {
            (REG_DWORD, 4) => Some(u64::from(u32::from_le_bytes(b[..4].try_into().ok()?))),
            (REG_QWORD, 8) => Some(u64::from_le_bytes(b[..8].try_into().ok()?)),
            _ => None,
        }
    }

    /// A short human-readable rendering.
    pub fn display(&self) -> String {
        if let Some(t) = self.as_text() {
            if t.chars().count() > DISPLAY_MAX {
                let cut: String = t.chars().take(DISPLAY_MAX).collect();
                return format!("\"{cut}…\"");
            }
            return format!("\"{t}\"");
        }
        if let Some(n) = self.as_number() {
            return n.to_string();
        }
        let b = &self.data;
        if b.is_empty() {
            return "(vacío)".into();
        }
        let hex: Vec<String> = b.iter().take(16).map(|x| format!("{x:02x}")).collect();
        if b.len() > 16 {
            format!("{} … ({} bytes)", hex.join(" "), b.len())
        } else {
            hex.join(" ")
        }
    }
}

fn utf16_raw(b: &[u8]) -> String {
    let units: Vec<u16> = b
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    String::from_utf16_lossy(&units)
}

fn utf16(b: &[u8]) -> String {
    let s = utf16_raw(b);
    match s.find('\0') {
        Some(i) => s[..i].to_string(),
        None => s,
    }
}

/// The places in the file system a photo covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum RootKind {
    ProgramFiles,
    ProgramFilesX86,
    ProgramData,
    RoamingAppData,
    LocalAppData,
    UserDesktop,
    PublicDesktop,
    Tasks,
    Drivers,
    System32,
    SysWow64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Root {
    pub kind: RootKind,
    pub path: String,
    /// Only the folder's own entries, not those of its subfolders.
    pub shallow: bool,
}

/// What a photo is: when, by whom, what it covers and how much it holds.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Meta {
    /// Local time it was taken, as "YYYY-MM-DD HH:MM:SS".
    pub taken: String,
    pub admin: bool,
    /// Registry keys it covers, such as "HKLM\SOFTWARE", that could be read.
    pub reg_roots: Vec<String>,
    /// Folders it covers that could be read.
    pub file_roots: Vec<Root>,
    pub keys: u64,
    pub values: u64,
    /// Files and folders.
    pub files: u64,
    /// Keys and folders that could not be opened (usually for lack of rights).
    pub unreadable: u64,
    /// How long it took, in milliseconds.
    pub millis: u64,
}

impl Meta {
    /// The root a path belongs to (the innermost one).
    pub fn root_of(&self, path: &str) -> Option<&Root> {
        self.file_roots
            .iter()
            .filter(|r| under(path, &r.path))
            .max_by_key(|r| r.path.len())
    }

    pub fn records(&self) -> u64 {
        self.keys + self.values + self.files
    }
}

/// One record of a photo, borrowed from the reader.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rec<'a> {
    Key {
        path: &'a str,
    },
    Value {
        key: &'a str,
        name: &'a str,
        kind: u32,
        data: &'a [u8],
    },
    Dir {
        path: &'a str,
    },
    /// `modified` is the last-write time as a Windows FILETIME.
    File {
        path: &'a str,
        size: u64,
        modified: u64,
    },
}

impl Rec<'_> {
    /// The key or file path the record is about.
    pub fn path(&self) -> &str {
        match self {
            Rec::Key { path } | Rec::Dir { path } | Rec::File { path, .. } => path,
            Rec::Value { key, .. } => key,
        }
    }

    pub fn to_owned(&self) -> OwnedRec {
        match *self {
            Rec::Key { path } => OwnedRec::Key { path: path.into() },
            Rec::Value {
                key,
                name,
                kind,
                data,
            } => OwnedRec::Value {
                key: key.into(),
                name: name.into(),
                value: Value::new(kind, data),
            },
            Rec::Dir { path } => OwnedRec::Dir { path: path.into() },
            Rec::File {
                path,
                size,
                modified,
            } => OwnedRec::File {
                path: path.into(),
                size,
                modified,
            },
        }
    }
}

/// A record that owns its data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OwnedRec {
    Key {
        path: String,
    },
    Value {
        key: String,
        name: String,
        value: Value,
    },
    Dir {
        path: String,
    },
    File {
        path: String,
        size: u64,
        modified: u64,
    },
}

impl OwnedRec {
    pub fn as_rec(&self) -> Rec<'_> {
        match self {
            OwnedRec::Key { path } => Rec::Key { path },
            OwnedRec::Value { key, name, value } => Rec::Value {
                key,
                name,
                kind: value.kind,
                data: &value.data,
            },
            OwnedRec::Dir { path } => Rec::Dir { path },
            OwnedRec::File {
                path,
                size,
                modified,
            } => Rec::File {
                path,
                size: *size,
                modified: *modified,
            },
        }
    }

    pub fn path(&self) -> &str {
        match self {
            OwnedRec::Key { path } | OwnedRec::Dir { path } | OwnedRec::File { path, .. } => path,
            OwnedRec::Value { key, .. } => key,
        }
    }
}

/// Something that can be read as a photo, as many times as needed.
pub trait Records {
    fn meta(&self) -> &Meta;
    /// Calls `f` on every record, values right after their key.
    fn each(&self, f: &mut dyn FnMut(Rec<'_>)) -> Result<(), Error>;
}

/// A photo held in memory, for tests and small tools.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MemPhoto {
    pub meta: Meta,
    pub recs: Vec<OwnedRec>,
}

impl MemPhoto {
    /// Adds a key with its values (replacing any key of that path).
    pub fn key(&mut self, path: &str, values: &[(&str, Value)]) {
        self.remove(path, true);
        self.recs.push(OwnedRec::Key { path: path.into() });
        self.meta.keys += 1;
        for (name, value) in values {
            self.recs.push(OwnedRec::Value {
                key: path.into(),
                name: (*name).into(),
                value: value.clone(),
            });
            self.meta.values += 1;
        }
    }

    pub fn file(&mut self, path: &str, size: u64) {
        self.file_at(path, size, 1);
    }

    pub fn file_at(&mut self, path: &str, size: u64, modified: u64) {
        self.remove(path, false);
        self.recs.push(OwnedRec::File {
            path: path.into(),
            size,
            modified,
        });
        self.meta.files += 1;
    }

    pub fn dir(&mut self, path: &str) {
        self.remove(path, false);
        self.recs.push(OwnedRec::Dir { path: path.into() });
        self.meta.files += 1;
    }

    fn remove(&mut self, path: &str, registry: bool) {
        self.recs.retain(|r| match r {
            OwnedRec::Key { path: p } | OwnedRec::Value { key: p, .. } => !(registry && p == path),
            OwnedRec::Dir { path: p } | OwnedRec::File { path: p, .. } => registry || p != path,
        });
        let m = &mut self.meta;
        m.keys = self
            .recs
            .iter()
            .filter(|r| matches!(r, OwnedRec::Key { .. }))
            .count() as u64;
        m.values = self
            .recs
            .iter()
            .filter(|r| matches!(r, OwnedRec::Value { .. }))
            .count() as u64;
        m.files = self.recs.len() as u64 - m.keys - m.values;
    }
}

impl Records for MemPhoto {
    fn meta(&self) -> &Meta {
        &self.meta
    }

    fn each(&self, f: &mut dyn FnMut(Rec<'_>)) -> Result<(), Error> {
        for r in &self.recs {
            f(r.as_rec());
        }
        Ok(())
    }
}

/// Whether `path` is `root` or inside it, ignoring case.
pub fn under(path: &str, root: &str) -> bool {
    path.len() >= root.len()
        && path.is_char_boundary(root.len())
        && path[..root.len()].eq_ignore_ascii_case(root)
        && (path.len() == root.len()
            || path.as_bytes()[root.len()] == b'\\'
            || root.ends_with('\\'))
}

/// The parent of a registry or file path.
pub fn parent(path: &str) -> Option<&str> {
    path.rsplit_once('\\').map(|(p, _)| p)
}

/// The last segment of a path.
pub fn leaf(path: &str) -> &str {
    path.rsplit_once('\\').map_or(path, |(_, l)| l)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_keep_their_data_whole() {
        let long = vec![7u8; 200];
        assert_eq!(&*Value::new(REG_BINARY, &long).data, &long[..]);
    }

    #[test]
    fn values_render_as_text() {
        assert_eq!(Value::string("C:\\x.exe").display(), "\"C:\\x.exe\"");
        assert_eq!(Value::dword(2).display(), "2");
        assert_eq!(Value::new(REG_BINARY, &[0xab, 0x01]).display(), "ab 01");
        assert_eq!(
            Value::new(REG_BINARY, &[0u8; 20]).display(),
            "00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 00 … (20 bytes)"
        );
        let multi: Vec<u8> = "a\0b\0\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(Value::new(REG_MULTI_SZ, &multi).display(), "\"a; b\"");
        let long = "x".repeat(400);
        let shown = Value::string(&long).display();
        assert!(shown.ends_with("…\"") && shown.chars().count() == 300 + 3);
    }

    #[test]
    fn under_respects_segment_boundaries_and_case() {
        assert!(under("C:\\Program Files\\Foo", "c:\\program files"));
        assert!(under("C:\\Program Files", "C:\\Program Files"));
        assert!(!under("C:\\Program Files (x86)\\Foo", "C:\\Program Files"));
        assert!(under("C:\\x", "C:\\"));
        assert_eq!(parent("HKLM\\SOFTWARE\\Foo"), Some("HKLM\\SOFTWARE"));
        assert_eq!(leaf("HKLM\\SOFTWARE\\Foo"), "Foo");
    }

    #[test]
    fn a_memory_photo_replaces_entries_and_counts_them() {
        let mut p = MemPhoto::default();
        p.key("HKLM\\A", &[("x", Value::dword(1)), ("y", Value::dword(2))]);
        p.key("HKLM\\A", &[("x", Value::dword(3))]);
        p.dir("C:\\D");
        p.file("C:\\D\\f", 4);
        p.file("C:\\D\\f", 5);
        assert_eq!((p.meta.keys, p.meta.values, p.meta.files), (1, 1, 2));
        let mut seen = Vec::new();
        p.each(&mut |r| seen.push(r.to_owned())).unwrap();
        assert_eq!(seen.len(), 4);
    }
}
