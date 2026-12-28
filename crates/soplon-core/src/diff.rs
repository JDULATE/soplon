//! What changed between two photos, without holding either in memory.
//!
//! 1. The photo before is read once into an index of two hashes per record:
//!    what it is (its path) and what it holds (its data, size and date).
//! 2. The photo after is read and looked up in the index: records not there
//!    were added, records whose content differs were changed.
//! 3. The photo before is read again to pick up the records nobody claimed
//!    (removed) and the old side of the changed ones.
//!
//! Only the changes are kept whole. A new key or folder is then reported
//! once, with what it holds counted.

use crate::Error;
use crate::model::{OwnedRec, Rec, Records, Value, parent, under};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::{DefaultHasher, Hasher};

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "tipo", rename_all = "snake_case")]
pub enum Change {
    /// `own` are the values of the key itself, not of its subkeys.
    KeyAdded {
        path: String,
        keys: usize,
        values: usize,
        own: Vec<(String, Value)>,
    },
    KeyRemoved {
        path: String,
        keys: usize,
        values: usize,
        own: Vec<(String, Value)>,
    },
    ValueAdded {
        key: String,
        name: String,
        value: Value,
    },
    ValueRemoved {
        key: String,
        name: String,
        value: Value,
    },
    ValueChanged {
        key: String,
        name: String,
        before: Value,
        after: Value,
    },
    DirAdded {
        path: String,
        files: usize,
        bytes: u64,
    },
    DirRemoved {
        path: String,
        files: usize,
        bytes: u64,
    },
    FileAdded {
        path: String,
        size: u64,
    },
    FileRemoved {
        path: String,
        size: u64,
    },
    FileChanged {
        path: String,
        before: u64,
        after: u64,
    },
}

impl Change {
    /// The key or file path the change is about.
    pub fn path(&self) -> &str {
        match self {
            Change::KeyAdded { path, .. }
            | Change::KeyRemoved { path, .. }
            | Change::DirAdded { path, .. }
            | Change::DirRemoved { path, .. }
            | Change::FileAdded { path, .. }
            | Change::FileRemoved { path, .. }
            | Change::FileChanged { path, .. } => path,
            Change::ValueAdded { key, .. }
            | Change::ValueRemoved { key, .. }
            | Change::ValueChanged { key, .. } => key,
        }
    }

    /// The value name for value changes, "" otherwise.
    pub fn name(&self) -> &str {
        match self {
            Change::ValueAdded { name, .. }
            | Change::ValueRemoved { name, .. }
            | Change::ValueChanged { name, .. } => name,
            _ => "",
        }
    }

    fn rank(&self) -> u8 {
        match self {
            Change::KeyAdded { .. } => 0,
            Change::KeyRemoved { .. } => 1,
            Change::ValueChanged { .. } => 2,
            Change::ValueAdded { .. } => 3,
            Change::ValueRemoved { .. } => 4,
            Change::DirAdded { .. } => 5,
            Change::FileAdded { .. } => 6,
            Change::DirRemoved { .. } => 7,
            Change::FileRemoved { .. } => 8,
            Change::FileChanged { .. } => 9,
        }
    }

    pub fn is_registry(&self) -> bool {
        self.rank() <= 4
    }
}

/// What a record is: kind and path (and value name).
fn id(r: &Rec<'_>) -> u64 {
    let mut h = DefaultHasher::new();
    match r {
        Rec::Key { path } => {
            h.write_u8(1);
            h.write(path.as_bytes());
        }
        Rec::Value { key, name, .. } => {
            h.write_u8(2);
            h.write(key.as_bytes());
            h.write_u8(0xff);
            h.write(name.as_bytes());
        }
        Rec::Dir { path } => {
            h.write_u8(3);
            h.write(path.as_bytes());
        }
        Rec::File { path, .. } => {
            h.write_u8(4);
            h.write(path.as_bytes());
        }
    }
    h.finish()
}

/// What a record holds.
fn content(r: &Rec<'_>) -> u64 {
    match r {
        Rec::Key { .. } | Rec::Dir { .. } => 0,
        Rec::Value { kind, data, .. } => {
            let mut h = DefaultHasher::new();
            h.write_u32(*kind);
            h.write(data);
            h.finish()
        }
        Rec::File { size, modified, .. } => {
            let mut h = DefaultHasher::new();
            h.write_u64(*size);
            h.write_u64(*modified);
            h.finish()
        }
    }
}

struct Bits(Vec<u64>);

impl Bits {
    fn new(n: usize) -> Self {
        Bits(vec![0; n.div_ceil(64)])
    }
    fn get(&self, i: usize) -> bool {
        self.0[i / 64] & (1 << (i % 64)) != 0
    }
    fn set(&mut self, i: usize, on: bool) {
        if on {
            self.0[i / 64] |= 1 << (i % 64);
        } else {
            self.0[i / 64] &= !(1 << (i % 64));
        }
    }
}

/// Only what both photos could see is compared: a folder one of them could
/// not read would otherwise show up as entirely added or removed.
pub fn diff(before: &dyn Records, after: &dyn Records) -> Result<Vec<Change>, Error> {
    let (b, a) = (before.meta(), after.meta());
    let reg_roots: Vec<String> = b
        .reg_roots
        .iter()
        .filter(|r| a.reg_roots.iter().any(|x| x.eq_ignore_ascii_case(r)))
        .cloned()
        .collect();
    let file_roots: Vec<String> = b
        .file_roots
        .iter()
        .filter(|r| {
            a.file_roots
                .iter()
                .any(|x| x.path.eq_ignore_ascii_case(&r.path))
        })
        .map(|r| r.path.clone())
        .collect();
    let keep = |r: &Rec<'_>| -> bool {
        let p = r.path();
        match r {
            Rec::Key { .. } | Rec::Value { .. } => reg_roots.iter().any(|x| under(p, x)),
            Rec::Dir { .. } | Rec::File { .. } => file_roots.iter().any(|x| under(p, x)),
        }
    };

    // 1. Index of the photo before.
    let mut index: Vec<(u64, u64)> = Vec::with_capacity(b.records() as usize);
    before.each(&mut |r| {
        if keep(&r) {
            index.push((id(&r), content(&r)));
        }
    })?;
    index.sort_unstable();
    index.dedup_by_key(|e| e.0);
    index.shrink_to_fit();
    let find = |id: u64| index.binary_search_by_key(&id, |e| e.0).ok();

    // 2. The photo after.
    let mut seen = Bits::new(index.len());
    let mut changed = Bits::new(index.len());
    let mut added: Vec<OwnedRec> = Vec::new();
    let mut added_ids: HashSet<u64> = HashSet::new();
    let mut changed_after: HashMap<u64, OwnedRec> = HashMap::new();
    after.each(&mut |r| {
        if !keep(&r) {
            return;
        }
        let i = id(&r);
        match find(i) {
            None => {
                if added_ids.insert(i) {
                    added.push(r.to_owned());
                }
            }
            Some(at) if !seen.get(at) => {
                seen.set(at, true);
                if index[at].1 != content(&r) {
                    changed.set(at, true);
                    changed_after.insert(i, r.to_owned());
                }
            }
            Some(_) => {}
        }
    })?;

    // 3. The photo before again.
    let mut removed: Vec<OwnedRec> = Vec::new();
    let mut changed_pairs: Vec<(OwnedRec, OwnedRec)> = Vec::new();
    before.each(&mut |r| {
        if !keep(&r) {
            return;
        }
        let i = id(&r);
        let Some(at) = find(i) else { return };
        if !seen.get(at) {
            // Marked so a duplicate record is not reported twice.
            seen.set(at, true);
            removed.push(r.to_owned());
        } else if changed.get(at) {
            changed.set(at, false);
            if let Some(now) = changed_after.remove(&i) {
                changed_pairs.push((r.to_owned(), now));
            }
        }
    })?;
    drop(index);

    let mut out = Vec::new();
    registry(&added, true, &mut out);
    registry(&removed, false, &mut out);
    files(&added, true, &mut out);
    files(&removed, false, &mut out);
    for (was, now) in changed_pairs {
        match (was, now) {
            (
                OwnedRec::Value {
                    key,
                    name,
                    value: before,
                },
                OwnedRec::Value { value: after, .. },
            ) => out.push(Change::ValueChanged {
                key,
                name,
                before,
                after,
            }),
            (
                OwnedRec::File {
                    path, size: before, ..
                },
                OwnedRec::File { size: after, .. },
            ) => out.push(Change::FileChanged {
                path,
                before,
                after,
            }),
            _ => {}
        }
    }
    out.sort_by(|x, y| (x.rank(), x.path(), x.name()).cmp(&(y.rank(), y.path(), y.name())));
    Ok(out)
}

/// Keys and values only in one photo: whole new (or gone) keys become one
/// change each; values of keys present in both are listed one by one.
fn registry(recs: &[OwnedRec], added: bool, out: &mut Vec<Change>) {
    let keys: Vec<&str> = recs
        .iter()
        .filter_map(|r| match r {
            OwnedRec::Key { path } => Some(path.as_str()),
            _ => None,
        })
        .collect();
    let groups = group(&keys);
    let mut top_of: HashMap<&str, &str> = HashMap::new();
    for (top, members) in &groups {
        for m in members {
            top_of.insert(m, top);
        }
    }
    let mut counts: HashMap<&str, usize> = HashMap::new();
    let mut own: HashMap<&str, Vec<(String, Value)>> = HashMap::new();
    for r in recs {
        let OwnedRec::Value { key, name, value } = r else {
            continue;
        };
        match top_of.get(key.as_str()) {
            Some(top) => {
                *counts.entry(top).or_default() += 1;
                if key == top {
                    own.entry(top)
                        .or_default()
                        .push((name.clone(), value.clone()));
                }
            }
            None => out.push(if added {
                Change::ValueAdded {
                    key: key.clone(),
                    name: name.clone(),
                    value: value.clone(),
                }
            } else {
                Change::ValueRemoved {
                    key: key.clone(),
                    name: name.clone(),
                    value: value.clone(),
                }
            }),
        }
    }
    for (top, members) in groups {
        let path = top.to_string();
        let keys = members.len() - 1;
        let values = counts.get(top).copied().unwrap_or(0);
        let mut own = own.remove(top).unwrap_or_default();
        own.sort_by(|a, b| a.0.cmp(&b.0));
        out.push(if added {
            Change::KeyAdded {
                path,
                keys,
                values,
                own,
            }
        } else {
            Change::KeyRemoved {
                path,
                keys,
                values,
                own,
            }
        });
    }
}

fn files(recs: &[OwnedRec], added: bool, out: &mut Vec<Change>) {
    let mut entries: BTreeMap<&str, Option<u64>> = BTreeMap::new();
    for r in recs {
        match r {
            OwnedRec::Dir { path } => {
                entries.insert(path, None);
            }
            OwnedRec::File { path, size, .. } => {
                entries.insert(path, Some(*size));
            }
            _ => {}
        }
    }
    let paths: Vec<&str> = entries.keys().copied().collect();
    for (top, members) in group(&paths) {
        let path = top.to_string();
        match entries[top] {
            None => {
                let sizes = members.iter().filter_map(|m| entries[m]);
                let (files, bytes) = sizes.fold((0, 0), |(n, b), s| (n + 1, b + s));
                out.push(if added {
                    Change::DirAdded { path, files, bytes }
                } else {
                    Change::DirRemoved { path, files, bytes }
                });
            }
            Some(size) => out.push(if added {
                Change::FileAdded { path, size }
            } else {
                Change::FileRemoved { path, size }
            }),
        }
    }
}

/// Groups paths under the outermost one of them that contains them, in
/// path order. Each group lists its top path first.
fn group<'a>(paths: &[&'a str]) -> Vec<(&'a str, Vec<&'a str>)> {
    let set: HashSet<&str> = paths.iter().copied().collect();
    let mut groups: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
    for &p in paths {
        let mut top = p;
        while let Some(up) = parent(top) {
            if !set.contains(up) {
                break;
            }
            top = up;
        }
        groups.entry(top).or_default().push(p);
    }
    groups
        .into_iter()
        .map(|(top, mut members)| {
            members.sort_by_key(|m| (*m != top, *m));
            (top, members)
        })
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::model::{MemPhoto, Root, RootKind};

    pub fn snap() -> MemPhoto {
        let mut p = MemPhoto::default();
        p.meta.taken = "2026-12-27 10:00:00".into();
        p.meta.reg_roots = vec!["HKLM\\SOFTWARE".into()];
        p.meta.file_roots = vec![Root {
            kind: RootKind::ProgramFiles,
            path: "C:\\Program Files".into(),
            shallow: false,
        }];
        p
    }

    fn d(a: &MemPhoto, b: &MemPhoto) -> Vec<Change> {
        diff(a, b).unwrap()
    }

    #[test]
    fn nothing_changes_between_equal_photos() {
        let mut a = snap();
        a.key("HKLM\\SOFTWARE", &[]);
        a.key("HKLM\\SOFTWARE\\Foo", &[("v", Value::dword(1))]);
        a.dir("C:\\Program Files");
        a.file("C:\\Program Files\\a.txt", 3);
        assert!(d(&a, &a.clone()).is_empty());
    }

    #[test]
    fn a_new_key_is_reported_once_with_its_contents() {
        let mut a = snap();
        a.key("HKLM\\SOFTWARE", &[]);
        let mut b = a.clone();
        b.key("HKLM\\SOFTWARE\\Foo", &[("a", Value::dword(1))]);
        b.key(
            "HKLM\\SOFTWARE\\Foo\\Bar",
            &[("b", Value::dword(2)), ("c", Value::dword(3))],
        );
        b.key("HKLM\\SOFTWARE\\Foo\\Bar\\Baz", &[]);
        // Sorts between Foo and Foo\Bar but is not inside Foo.
        b.key("HKLM\\SOFTWARE\\Foo Two", &[]);
        let own = vec![("a".to_string(), Value::dword(1))];
        assert_eq!(
            d(&a, &b),
            vec![
                Change::KeyAdded {
                    path: "HKLM\\SOFTWARE\\Foo".into(),
                    keys: 2,
                    values: 3,
                    own: own.clone()
                },
                Change::KeyAdded {
                    path: "HKLM\\SOFTWARE\\Foo Two".into(),
                    keys: 0,
                    values: 0,
                    own: vec![]
                },
            ]
        );
        assert_eq!(
            d(&b, &a),
            vec![
                Change::KeyRemoved {
                    path: "HKLM\\SOFTWARE\\Foo".into(),
                    keys: 2,
                    values: 3,
                    own
                },
                Change::KeyRemoved {
                    path: "HKLM\\SOFTWARE\\Foo Two".into(),
                    keys: 0,
                    values: 0,
                    own: vec![]
                },
            ]
        );
    }

    #[test]
    fn values_are_added_changed_and_removed_in_existing_keys() {
        let mut a = snap();
        a.key(
            "HKLM\\SOFTWARE\\Run",
            &[
                ("keep", Value::dword(1)),
                ("edit", Value::dword(1)),
                ("gone", Value::dword(1)),
            ],
        );
        let mut b = snap();
        b.key(
            "HKLM\\SOFTWARE\\Run",
            &[
                ("keep", Value::dword(1)),
                ("edit", Value::dword(2)),
                ("new", Value::string("x.exe")),
            ],
        );
        let k = "HKLM\\SOFTWARE\\Run".to_string();
        assert_eq!(
            d(&a, &b),
            vec![
                Change::ValueChanged {
                    key: k.clone(),
                    name: "edit".into(),
                    before: Value::dword(1),
                    after: Value::dword(2)
                },
                Change::ValueAdded {
                    key: k.clone(),
                    name: "new".into(),
                    value: Value::string("x.exe")
                },
                Change::ValueRemoved {
                    key: k,
                    name: "gone".into(),
                    value: Value::dword(1)
                },
            ]
        );
    }

    #[test]
    fn a_new_folder_is_reported_once_with_its_files_counted() {
        let mut a = snap();
        a.dir("C:\\Program Files");
        a.file("C:\\Program Files\\old.txt", 5);
        let mut b = a.clone();
        b.dir("C:\\Program Files\\Foo");
        b.file("C:\\Program Files\\Foo\\foo.exe", 1000);
        b.dir("C:\\Program Files\\Foo\\lib");
        b.file("C:\\Program Files\\Foo\\lib\\a.dll", 24);
        b.file("C:\\Program Files\\new.txt", 7);
        b.file_at("C:\\Program Files\\old.txt", 6, 2);
        let gone = {
            let mut g = a.clone();
            g.dir("C:\\Program Files\\Viejo");
            g.file("C:\\Program Files\\Viejo\\x", 9);
            g
        };
        assert_eq!(
            d(&a, &b),
            vec![
                Change::DirAdded {
                    path: "C:\\Program Files\\Foo".into(),
                    files: 2,
                    bytes: 1024
                },
                Change::FileAdded {
                    path: "C:\\Program Files\\new.txt".into(),
                    size: 7
                },
                Change::FileChanged {
                    path: "C:\\Program Files\\old.txt".into(),
                    before: 5,
                    after: 6
                },
            ]
        );
        assert_eq!(
            d(&gone, &a),
            vec![Change::DirRemoved {
                path: "C:\\Program Files\\Viejo".into(),
                files: 1,
                bytes: 9
            }]
        );
    }

    #[test]
    fn duplicate_records_are_not_reported() {
        let mut a = snap();
        a.dir("C:\\Program Files");
        let mut b = a.clone();
        a.recs.push(a.recs[0].clone());
        b.dir("C:\\Program Files\\Nueva");
        b.recs.push(b.recs[1].clone());
        assert_eq!(
            d(&a, &b),
            vec![Change::DirAdded {
                path: "C:\\Program Files\\Nueva".into(),
                files: 0,
                bytes: 0
            }]
        );
        assert!(d(&a, &a).is_empty());
    }

    #[test]
    fn places_only_one_photo_could_read_are_not_compared() {
        let mut a = snap();
        a.dir("C:\\Program Files");
        let mut b = a.clone();
        b.meta.file_roots.push(Root {
            kind: RootKind::Tasks,
            path: "C:\\Windows\\System32\\Tasks".into(),
            shallow: false,
        });
        b.file("C:\\Windows\\System32\\Tasks\\Foo", 900);
        b.meta.reg_roots.push("HKCU\\Software".into());
        b.key("HKCU\\Software", &[]);
        assert!(d(&a, &b).is_empty());
    }
}
