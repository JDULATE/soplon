//! Photos of the real system: a scratch registry key under HKCU and a scratch
//! folder, changed between two photos. Both are removed at the end.
#![cfg(windows)]

use soplon_core::collect::{Options, take};
use soplon_core::diff::Change;
use soplon_core::report::{self, Category};
use soplon_core::store::Photo;
use soplon_core::{Rec, Records, Root, RootKind, Value};
use std::fs;
use windows_sys::Win32::System::Registry::*;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn set_string(key: &str, name: &str, value: &str) {
    let mut h: HKEY = std::ptr::null_mut();
    let k = wide(key);
    let n = wide(name);
    let v: Vec<u8> = wide(value).iter().flat_map(|u| u.to_le_bytes()).collect();
    unsafe {
        assert_eq!(
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                k.as_ptr(),
                0,
                std::ptr::null(),
                0,
                KEY_WRITE,
                std::ptr::null(),
                &mut h,
                std::ptr::null_mut()
            ),
            0
        );
        assert_eq!(
            RegSetValueExW(h, n.as_ptr(), 0, REG_SZ, v.as_ptr(), v.len() as u32),
            0
        );
        RegCloseKey(h);
    }
}

fn delete_tree(key: &str) {
    let k = wide(key);
    unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, k.as_ptr()) };
}

#[test]
fn changes_to_the_real_registry_and_disk_are_seen() {
    let id = std::process::id();
    let sub = format!("Software\\SoplonPrueba-{id}");
    let dir = std::env::temp_dir().join(format!("soplon-prueba-{id}"));
    delete_tree(&sub);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("vieja")).unwrap();
    fs::write(dir.join("cambia.txt"), "1").unwrap();
    set_string(&sub, "Fijo", "igual");
    set_string(&sub, "Cambia", "antes");

    let opts = Options {
        reg_roots: vec![format!("HKCU\\{sub}")],
        file_roots: vec![Root {
            kind: RootKind::LocalAppData,
            path: dir.to_str().unwrap().into(),
            shallow: false,
        }],
        exclude: vec![],
    };
    let photo_a = dir.with_extension("a.snap");
    let photo_b = dir.with_extension("b.snap");
    let meta = take(&opts, &photo_a).unwrap();
    assert_eq!(meta.reg_roots.len(), 1);
    assert_eq!(meta.file_roots.len(), 1);
    assert_eq!((meta.keys, meta.values, meta.files), (1, 2, 3));
    let before = Photo::open(&photo_a).unwrap();
    assert_eq!(before.meta, meta);

    set_string(&sub, "Cambia", "después");
    set_string(&sub, "Nuevo", "C:\\Programa\\nuevo.exe");
    set_string(&format!("{sub}\\Hija\\Nieta"), "x", "y");
    fs::create_dir_all(dir.join("nueva").join("sub")).unwrap();
    fs::write(dir.join("nueva").join("sub").join("a.bin"), [0u8; 2048]).unwrap();
    fs::write(dir.join("cambia.txt"), "12345").unwrap();
    fs::remove_dir(dir.join("vieja")).unwrap();

    take(&opts, &photo_b).unwrap();
    let after = Photo::open(&photo_b).unwrap();
    let changes = soplon_core::diff::diff(&before, &after).unwrap();
    let r = report::build(&before, &after).unwrap();
    delete_tree(&sub);
    fs::remove_dir_all(&dir).unwrap();
    fs::remove_file(&photo_a).unwrap();
    fs::remove_file(&photo_b).unwrap();

    let root = format!("HKCU\\{sub}");
    let d = dir.to_str().unwrap();
    assert!(
        changes.contains(&Change::KeyAdded {
            path: format!("{root}\\Hija"),
            keys: 1,
            values: 1,
            own: vec![],
        }),
        "{changes:#?}"
    );
    assert!(changes.contains(&Change::ValueChanged {
        key: root.clone(),
        name: "Cambia".into(),
        before: Value::string("antes"),
        after: Value::string("después"),
    }));
    assert!(changes.contains(&Change::ValueAdded {
        key: root.clone(),
        name: "Nuevo".into(),
        value: Value::string("C:\\Programa\\nuevo.exe"),
    }));
    assert!(changes.contains(&Change::DirAdded {
        path: format!("{d}\\nueva"),
        files: 1,
        bytes: 2048
    }));
    assert!(changes.contains(&Change::DirRemoved {
        path: format!("{d}\\vieja"),
        files: 0,
        bytes: 0
    }));
    assert!(changes.contains(&Change::FileChanged {
        path: format!("{d}\\cambia.txt"),
        before: 1,
        after: 5
    }));
    assert_eq!(changes.len(), 6, "{changes:#?}");
    assert!(
        r.items
            .iter()
            .all(|i| matches!(i.category, Category::Registry | Category::UserData))
    );
}

#[test]
fn a_full_photo_covers_the_usual_places() {
    let path = std::env::temp_dir().join(format!("soplon-completa-{}.snap", std::process::id()));
    let meta = take(&Options::default(), &path).unwrap();
    assert!(meta.reg_roots.iter().any(|r| r == "HKLM\\SOFTWARE"));
    assert!(meta.keys > 1000 && meta.files > 1000);
    assert!(
        meta.file_roots
            .iter()
            .any(|r| r.kind == RootKind::ProgramFiles)
    );
    assert_eq!(meta.taken.len(), 19);
    let photo = Photo::open(&path).unwrap();
    let (mut keys, mut values, mut files, mut microsoft) = (0u64, 0u64, 0u64, false);
    photo
        .each(&mut |r| match r {
            Rec::Key { path } => {
                keys += 1;
                microsoft |= path == "HKLM\\SOFTWARE\\Microsoft";
            }
            Rec::Value { .. } => values += 1,
            _ => files += 1,
        })
        .unwrap();
    fs::remove_file(&path).unwrap();
    assert_eq!((keys, values, files), (meta.keys, meta.values, meta.files));
    assert!(microsoft);
}
