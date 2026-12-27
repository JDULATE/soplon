//! Photos of the real system: a scratch registry key under HKCU and a scratch
//! folder, changed between two photos. Both are removed at the end.
#![cfg(windows)]

use soplon_core::collect::{Options, take};
use soplon_core::diff::Change;
use soplon_core::report::{self, Category};
use soplon_core::{Root, RootKind, Value, store};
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
    let before = take(&opts);
    assert_eq!(before.reg_roots.len(), 1);
    assert_eq!(before.file_roots.len(), 1);

    set_string(&sub, "Cambia", "después");
    set_string(&sub, "Nuevo", "C:\\Programa\\nuevo.exe");
    set_string(&format!("{sub}\\Hija\\Nieta"), "x", "y");
    fs::create_dir_all(dir.join("nueva").join("sub")).unwrap();
    fs::write(dir.join("nueva").join("sub").join("a.bin"), [0u8; 2048]).unwrap();
    fs::write(dir.join("cambia.txt"), "12345").unwrap();
    fs::remove_dir(dir.join("vieja")).unwrap();

    let after = take(&opts);
    // A photo survives the disk unchanged.
    let path = dir.with_extension("snap");
    store::save(&after, &path).unwrap();
    assert_eq!(store::load(&path).unwrap(), after);
    fs::remove_file(&path).unwrap();

    let root = format!("HKCU\\{sub}");
    let changes = soplon_core::diff::diff(&before, &after);
    delete_tree(&sub);
    fs::remove_dir_all(&dir).unwrap();

    assert!(
        changes.contains(&Change::KeyAdded {
            path: format!("{root}\\Hija"),
            keys: 1,
            values: 1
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
        value: Value::string("C:\\Programa\\nuevo.exe")
    }));
    let d = dir.to_str().unwrap();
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

    let r = report::build(&before, &after);
    assert!(
        r.items
            .iter()
            .all(|i| matches!(i.category, Category::Registry | Category::UserData))
    );
}

#[test]
fn a_full_photo_covers_the_usual_places() {
    let snap = take(&Options::default());
    assert!(snap.reg_roots.iter().any(|r| r == "HKLM\\SOFTWARE"));
    assert!(snap.reg.contains_key("HKLM\\SOFTWARE\\Microsoft"));
    assert!(snap.reg.len() > 1000);
    assert!(
        snap.file_roots
            .iter()
            .any(|r| r.kind == RootKind::ProgramFiles)
    );
    assert!(snap.files.len() > 1000);
    assert!(snap.taken.len() == 19);
}
