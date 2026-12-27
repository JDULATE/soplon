//! What changed between two photos.
//!
//! A new key or folder is reported once, with what it holds counted,
//! instead of once for every subkey, value and file inside it.

use crate::model::{Entry, Snapshot, Sorted, Value, Values, parent, under};
use serde::Serialize;
use std::collections::{BTreeMap, HashSet};

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "tipo", rename_all = "snake_case")]
pub enum Change {
    KeyAdded {
        path: String,
        keys: usize,
        values: usize,
    },
    KeyRemoved {
        path: String,
        keys: usize,
        values: usize,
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

    pub fn is_registry(&self) -> bool {
        matches!(
            self,
            Change::KeyAdded { .. }
                | Change::KeyRemoved { .. }
                | Change::ValueAdded { .. }
                | Change::ValueRemoved { .. }
                | Change::ValueChanged { .. }
        )
    }
}

/// Only what both photos could see is compared: a folder one of them could
/// not read would otherwise show up as entirely added or removed.
pub fn diff(before: &Snapshot, after: &Snapshot) -> Vec<Change> {
    let reg_roots: Vec<&str> = before
        .reg_roots
        .iter()
        .filter(|r| after.reg_roots.iter().any(|a| a.eq_ignore_ascii_case(r)))
        .map(String::as_str)
        .collect();
    let file_roots: Vec<&str> = before
        .file_roots
        .iter()
        .filter(|r| {
            after
                .file_roots
                .iter()
                .any(|a| a.path.eq_ignore_ascii_case(&r.path))
        })
        .map(|r| r.path.as_str())
        .collect();
    let in_reg = |p: &str| reg_roots.iter().any(|r| under(p, r));
    let in_files = |p: &str| file_roots.iter().any(|r| under(p, r));

    let mut out = Vec::new();
    registry(&before.reg, &after.reg, &in_reg, &mut out);
    files(&before.files, &after.files, &in_files, &mut out);
    out
}

fn registry(
    before: &Sorted<Values>,
    after: &Sorted<Values>,
    keep: &dyn Fn(&str) -> bool,
    out: &mut Vec<Change>,
) {
    let (added, removed) = only_in(before, after, keep);

    for (top, members) in group(&added) {
        out.push(Change::KeyAdded {
            path: top.to_string(),
            keys: members.len() - 1,
            values: members.iter().map(|m| after[*m].len()).sum(),
        });
    }
    for (top, members) in group(&removed) {
        out.push(Change::KeyRemoved {
            path: top.to_string(),
            keys: members.len() - 1,
            values: members.iter().map(|m| before[*m].len()).sum(),
        });
    }

    for_both(before, after, keep, |key, was, now| {
        if was == now {
            return;
        }
        for (name, v) in now.iter() {
            match was.get(name) {
                None => out.push(Change::ValueAdded {
                    key: key.into(),
                    name: name.into(),
                    value: v.clone(),
                }),
                Some(old) if old != v => out.push(Change::ValueChanged {
                    key: key.into(),
                    name: name.into(),
                    before: old.clone(),
                    after: v.clone(),
                }),
                Some(_) => {}
            }
        }
        for (name, v) in was.iter() {
            if !now.contains_key(name) {
                out.push(Change::ValueRemoved {
                    key: key.into(),
                    name: name.into(),
                    value: v.clone(),
                });
            }
        }
    });
}

fn files(
    before: &Sorted<Entry>,
    after: &Sorted<Entry>,
    keep: &dyn Fn(&str) -> bool,
    out: &mut Vec<Change>,
) {
    let (added, removed) = only_in(before, after, keep);

    collapse_files(&added, after, out, true);
    collapse_files(&removed, before, out, false);

    for_both(before, after, keep, |path, was, now| {
        if let (
            Entry::File {
                size: s0,
                modified: m0,
            },
            Entry::File {
                size: s1,
                modified: m1,
            },
        ) = (was, now)
            && (s0 != s1 || m0 != m1)
        {
            out.push(Change::FileChanged {
                path: path.into(),
                before: *s0,
                after: *s1,
            });
        }
    });
}

/// Names only in `before` and only in `after`, found by walking both lists
/// in order.
fn only_in<'a, V>(
    before: &'a Sorted<V>,
    after: &'a Sorted<V>,
    keep: &dyn Fn(&str) -> bool,
) -> (Vec<&'a str>, Vec<&'a str>) {
    let (mut added, mut removed) = (Vec::new(), Vec::new());
    let mut a = before.keys().filter(|k| keep(k)).peekable();
    let mut b = after.keys().filter(|k| keep(k)).peekable();
    loop {
        match (a.peek(), b.peek()) {
            (Some(x), Some(y)) if x == y => {
                a.next();
                b.next();
            }
            (Some(x), Some(y)) if x < y => removed.push(a.next().unwrap_or_default()),
            (Some(_), Some(_)) | (None, Some(_)) => added.push(b.next().unwrap_or_default()),
            (Some(_), None) => removed.push(a.next().unwrap_or_default()),
            (None, None) => break,
        }
    }
    (added, removed)
}

/// Calls `f` for every name in both lists, walking them in order.
fn for_both<V>(
    before: &Sorted<V>,
    after: &Sorted<V>,
    keep: &dyn Fn(&str) -> bool,
    mut f: impl FnMut(&str, &V, &V),
) {
    let mut a = before.iter().filter(|(k, _)| keep(k)).peekable();
    let mut b = after.iter().filter(|(k, _)| keep(k)).peekable();
    while let (Some((x, _)), Some((y, _))) = (a.peek(), b.peek()) {
        match x.cmp(y) {
            std::cmp::Ordering::Equal => {
                let (k, was) = a.next().expect("peeked");
                let (_, now) = b.next().expect("peeked");
                f(k, was, now);
            }
            std::cmp::Ordering::Less => {
                a.next();
            }
            std::cmp::Ordering::Greater => {
                b.next();
            }
        }
    }
}

fn collapse_files(paths: &[&str], snap: &Sorted<Entry>, out: &mut Vec<Change>, added: bool) {
    for (top, members) in group(paths) {
        match snap[top] {
            Entry::Dir => {
                let mut files = 0;
                let mut bytes = 0;
                for m in &members {
                    if let Entry::File { size, .. } = snap[*m] {
                        files += 1;
                        bytes += size;
                    }
                }
                let path = top.to_string();
                out.push(if added {
                    Change::DirAdded { path, files, bytes }
                } else {
                    Change::DirRemoved { path, files, bytes }
                });
            }
            Entry::File { size, .. } => {
                let path = top.to_string();
                out.push(if added {
                    Change::FileAdded { path, size }
                } else {
                    Change::FileRemoved { path, size }
                });
            }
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
    use crate::model::{Root, RootKind};

    pub fn snap() -> Snapshot {
        Snapshot {
            taken: "2026-12-27 10:00:00".into(),
            reg_roots: vec!["HKLM\\SOFTWARE".into()],
            file_roots: vec![Root {
                kind: RootKind::ProgramFiles,
                path: "C:\\Program Files".into(),
                shallow: false,
            }],
            ..Snapshot::default()
        }
    }

    pub fn key(s: &mut Snapshot, path: &str, values: &[(&str, Value)]) {
        s.reg
            .insert(path, values.iter().map(|(n, v)| (*n, v.clone())).collect());
    }

    pub fn file(s: &mut Snapshot, path: &str, size: u64) {
        s.files.insert(path, Entry::File { size, modified: 1 });
    }

    pub fn dir(s: &mut Snapshot, path: &str) {
        s.files.insert(path, Entry::Dir);
    }

    #[test]
    fn nothing_changes_between_equal_photos() {
        let mut a = snap();
        key(&mut a, "HKLM\\SOFTWARE", &[]);
        key(&mut a, "HKLM\\SOFTWARE\\Foo", &[("v", Value::dword(1))]);
        dir(&mut a, "C:\\Program Files");
        file(&mut a, "C:\\Program Files\\a.txt", 3);
        assert!(diff(&a, &a.clone()).is_empty());
    }

    #[test]
    fn a_new_key_is_reported_once_with_its_contents() {
        let mut a = snap();
        key(&mut a, "HKLM\\SOFTWARE", &[]);
        let mut b = a.clone();
        key(&mut b, "HKLM\\SOFTWARE\\Foo", &[("a", Value::dword(1))]);
        key(
            &mut b,
            "HKLM\\SOFTWARE\\Foo\\Bar",
            &[("b", Value::dword(2)), ("c", Value::dword(3))],
        );
        key(&mut b, "HKLM\\SOFTWARE\\Foo\\Bar\\Baz", &[]);
        // Sorts between Foo and Foo\Bar but is not inside Foo.
        key(&mut b, "HKLM\\SOFTWARE\\Foo Two", &[]);
        assert_eq!(
            diff(&a, &b),
            vec![
                Change::KeyAdded {
                    path: "HKLM\\SOFTWARE\\Foo".into(),
                    keys: 2,
                    values: 3
                },
                Change::KeyAdded {
                    path: "HKLM\\SOFTWARE\\Foo Two".into(),
                    keys: 0,
                    values: 0
                },
            ]
        );
        assert_eq!(
            diff(&b, &a),
            vec![
                Change::KeyRemoved {
                    path: "HKLM\\SOFTWARE\\Foo".into(),
                    keys: 2,
                    values: 3
                },
                Change::KeyRemoved {
                    path: "HKLM\\SOFTWARE\\Foo Two".into(),
                    keys: 0,
                    values: 0
                },
            ]
        );
    }

    #[test]
    fn values_are_added_changed_and_removed_in_existing_keys() {
        let mut a = snap();
        key(
            &mut a,
            "HKLM\\SOFTWARE\\Run",
            &[
                ("keep", Value::dword(1)),
                ("edit", Value::dword(1)),
                ("gone", Value::dword(1)),
            ],
        );
        let mut b = snap();
        key(
            &mut b,
            "HKLM\\SOFTWARE\\Run",
            &[
                ("keep", Value::dword(1)),
                ("edit", Value::dword(2)),
                ("new", Value::string("x.exe")),
            ],
        );
        let k = "HKLM\\SOFTWARE\\Run".to_string();
        assert_eq!(
            diff(&a, &b),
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
        dir(&mut a, "C:\\Program Files");
        file(&mut a, "C:\\Program Files\\old.txt", 5);
        let mut b = a.clone();
        dir(&mut b, "C:\\Program Files\\Foo");
        file(&mut b, "C:\\Program Files\\Foo\\foo.exe", 1000);
        dir(&mut b, "C:\\Program Files\\Foo\\lib");
        file(&mut b, "C:\\Program Files\\Foo\\lib\\a.dll", 24);
        file(&mut b, "C:\\Program Files\\new.txt", 7);
        b.files.insert(
            "C:\\Program Files\\old.txt",
            Entry::File {
                size: 6,
                modified: 2,
            },
        );
        assert_eq!(
            diff(&a, &b),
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
    }

    #[test]
    fn places_only_one_photo_could_read_are_not_compared() {
        let mut a = snap();
        dir(&mut a, "C:\\Program Files");
        let mut b = a.clone();
        b.file_roots.push(Root {
            kind: RootKind::Tasks,
            path: "C:\\Windows\\System32\\Tasks".into(),
            shallow: false,
        });
        file(&mut b, "C:\\Windows\\System32\\Tasks\\Foo", 900);
        b.reg_roots.push("HKCU\\Software".into());
        key(&mut b, "HKCU\\Software", &[]);
        assert!(diff(&a, &b).is_empty());
    }
}
