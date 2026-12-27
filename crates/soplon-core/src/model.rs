//! What a photo holds.

use serde::{Deserialize, Serialize};

/// Values whose data is at most this long are kept whole; longer ones keep
/// only their length and a hash, enough to tell that they changed.
pub const INLINE_MAX: usize = 64;
/// Strings are kept whole up to this length, so a report can show the
/// command a new service or startup entry runs.
pub const INLINE_MAX_STRING: usize = 1024;

pub const REG_SZ: u32 = 1;
pub const REG_EXPAND_SZ: u32 = 2;
pub const REG_BINARY: u32 = 3;
pub const REG_DWORD: u32 = 4;
pub const REG_MULTI_SZ: u32 = 7;
pub const REG_QWORD: u32 = 11;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Data {
    Inline(Box<[u8]>),
    Digest { len: u32, hash: u64 },
}

impl Data {
    pub fn new(kind: u32, bytes: &[u8]) -> Self {
        let max = match kind {
            REG_SZ | REG_EXPAND_SZ | REG_MULTI_SZ => INLINE_MAX_STRING,
            _ => INLINE_MAX,
        };
        if bytes.len() <= max {
            Data::Inline(bytes.into())
        } else {
            Data::Digest {
                len: bytes.len() as u32,
                hash: fnv1a(bytes),
            }
        }
    }

    pub fn len(&self) -> usize {
        match self {
            Data::Inline(b) => b.len(),
            Data::Digest { len, .. } => *len as usize,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// One registry value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Value {
    pub kind: u32,
    pub data: Data,
}

impl Value {
    pub fn new(kind: u32, bytes: &[u8]) -> Self {
        Value {
            kind,
            data: Data::new(kind, bytes),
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
        let Data::Inline(b) = &self.data else {
            return None;
        };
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
        let Data::Inline(b) = &self.data else {
            return None;
        };
        match (self.kind, b.len()) {
            (REG_DWORD, 4) => Some(u64::from(u32::from_le_bytes(b[..4].try_into().ok()?))),
            (REG_QWORD, 8) => Some(u64::from_le_bytes(b[..8].try_into().ok()?)),
            _ => None,
        }
    }

    /// A short human-readable rendering.
    pub fn display(&self) -> String {
        if let Some(t) = self.as_text() {
            return format!("\"{t}\"");
        }
        if let Some(n) = self.as_number() {
            return n.to_string();
        }
        match &self.data {
            Data::Digest { len, .. } => format!("({len} bytes)"),
            Data::Inline(b) if b.is_empty() => "(vacío)".into(),
            Data::Inline(b) => {
                let hex: Vec<String> = b.iter().take(16).map(|x| format!("{x:02x}")).collect();
                let more = if b.len() > 16 { " …" } else { "" };
                format!("{}{more}", hex.join(" "))
            }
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

/// Entries sorted by name, for compact storage and lookups by binary search.
/// Two of them are compared by walking both in order.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Sorted<V>(Vec<(Box<str>, V)>);

impl<V> Default for Sorted<V> {
    fn default() -> Self {
        Sorted(Vec::new())
    }
}

impl<V> Sorted<V> {
    /// Sorts the entries; of two with the same name the last one is kept.
    pub fn from_unsorted(mut v: Vec<(Box<str>, V)>) -> Self {
        v.sort_by(|a, b| a.0.cmp(&b.0));
        let mut out: Vec<(Box<str>, V)> = Vec::with_capacity(v.len());
        for e in v {
            match out.last_mut() {
                Some(last) if last.0 == e.0 => *last = e,
                _ => out.push(e),
            }
        }
        Sorted(out)
    }

    /// Like `from_unsorted` but faster, for entries whose duplicates are
    /// equal anyway (a folder that two roots both list): any one is kept.
    pub fn from_unique(mut v: Vec<(Box<str>, V)>) -> Self {
        v.sort_unstable_by(|a, b| a.0.cmp(&b.0));
        v.dedup_by(|a, b| a.0 == b.0);
        Sorted(v)
    }

    pub fn get(&self, name: &str) -> Option<&V> {
        self.0
            .binary_search_by(|(k, _)| (**k).cmp(name))
            .ok()
            .map(|i| &self.0[i].1)
    }

    pub fn contains_key(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    /// Adds or replaces one entry, keeping the order.
    pub fn insert(&mut self, name: impl Into<Box<str>>, value: V) {
        let name = name.into();
        match self.0.binary_search_by(|(k, _)| k.cmp(&name)) {
            Ok(i) => self.0[i].1 = value,
            Err(i) => self.0.insert(i, (name, value)),
        }
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, &V)> {
        self.0.iter().map(|(k, v)| (&**k, v))
    }

    pub fn keys(&self) -> impl Iterator<Item = &str> {
        self.0.iter().map(|(k, _)| &**k)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl<V> std::ops::Index<&str> for Sorted<V> {
    type Output = V;
    fn index(&self, name: &str) -> &V {
        self.get(name).expect("entry exists")
    }
}

impl<K: Into<Box<str>>, V> FromIterator<(K, V)> for Sorted<V> {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        Sorted::from_unsorted(iter.into_iter().map(|(k, v)| (k.into(), v)).collect())
    }
}

/// The values of one key, by name ("" is the default value).
pub type Values = Sorted<Value>;

/// One file-system entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Entry {
    Dir,
    /// `modified` is the last-write time as a Windows FILETIME.
    File {
        size: u64,
        modified: u64,
    },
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

/// A photo of the system at one moment.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// Local time it was taken, as "YYYY-MM-DD HH:MM:SS".
    pub taken: String,
    pub admin: bool,
    /// Registry keys it covers, such as "HKLM\SOFTWARE", that could be read.
    pub reg_roots: Vec<String>,
    /// Folders it covers that could be read.
    pub file_roots: Vec<Root>,
    /// Every key under `reg_roots`, with its values.
    pub reg: Sorted<Values>,
    /// Every file and folder under `file_roots`, by full path.
    pub files: Sorted<Entry>,
    /// Keys and folders that could not be opened (usually for lack of rights).
    pub unreadable: u64,
    /// How long it took, in milliseconds.
    pub millis: u64,
}

impl Snapshot {
    pub fn values(&self) -> usize {
        self.reg.iter().map(|(_, v)| v.len()).sum()
    }

    /// The root kind a path belongs to (the innermost one).
    pub fn root_of(&self, path: &str) -> Option<&Root> {
        self.file_roots
            .iter()
            .filter(|r| under(path, &r.path))
            .max_by_key(|r| r.path.len())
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
    fn short_data_is_kept_and_long_data_is_hashed() {
        assert_eq!(
            Data::new(REG_BINARY, &[1, 2, 3]),
            Data::Inline(vec![1, 2, 3].into())
        );
        let long = vec![7u8; 200];
        let d = Data::new(REG_BINARY, &long);
        assert!(matches!(d, Data::Digest { len: 200, .. }));
        assert_ne!(d, Data::new(REG_BINARY, &[8u8; 200]));
        // Strings get more room, so commands survive.
        assert!(matches!(Data::new(REG_SZ, &long), Data::Inline(_)));
    }

    #[test]
    fn values_render_as_text() {
        assert_eq!(Value::string("C:\\x.exe").display(), "\"C:\\x.exe\"");
        assert_eq!(Value::dword(2).display(), "2");
        assert_eq!(Value::new(REG_BINARY, &[0xab, 0x01]).display(), "ab 01");
        let multi: Vec<u8> = "a\0b\0\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        assert_eq!(Value::new(REG_MULTI_SZ, &multi).display(), "\"a; b\"");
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
    fn sorted_finds_inserts_and_keeps_the_last_duplicate() {
        let mut s: Sorted<u8> = [("b", 1), ("a", 2), ("b", 3)].into_iter().collect();
        assert_eq!(s.keys().collect::<Vec<_>>(), ["a", "b"]);
        assert_eq!(s.get("b"), Some(&3));
        s.insert("ab", 4);
        s.insert("a", 5);
        assert_eq!(
            s.iter().collect::<Vec<_>>(),
            [("a", &5), ("ab", &4), ("b", &3)]
        );
        assert!(!s.contains_key("c"));
    }
}
