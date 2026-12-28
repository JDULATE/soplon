//! Undo on the real system, limited to a scratch key under HKCU and a
//! scratch folder that the test creates and removes. Services, tasks and
//! firewall rules are only exercised in the unit tests, in memory.
#![cfg(windows)]

use soplon_core::collect::{Options, take};
use soplon_core::diff::{Change, diff};
use soplon_core::store::Photo;
use soplon_core::undo::{self, System, win::WinSystem};
use soplon_core::{Root, RootKind, Value};
use std::fs;
use std::path::Path;

fn photo(opts: &Options, path: &Path) -> Photo {
    take(opts, path).unwrap();
    Photo::open(path).unwrap()
}

#[test]
fn undo_and_restore_on_a_scratch_key_and_folder() {
    let id = std::process::id();
    let key = format!("HKCU\\Software\\SoplonDeshacer-{id}");
    let work = std::env::temp_dir().join(format!("soplon-deshacer-{id}"));
    let _ = fs::remove_dir_all(&work);
    let dir = work.join("vigilada");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("queda.txt"), "1").unwrap();

    let mut sys = WinSystem::new();
    let _ = sys.delete_tree(&key);
    sys.set_value(&key, "Fijo", &Value::string("igual"))
        .unwrap();
    sys.set_value(&key, "Cambia", &Value::string("antes"))
        .unwrap();
    sys.set_value(&key, "Borrar", &Value::dword(7)).unwrap();
    sys.set_value(&format!("{key}\\Vieja"), "v", &Value::dword(1))
        .unwrap();
    sys.set_value(
        &format!("{key}\\Vieja\\Nieta"),
        "w",
        &Value::new(3, &[1, 2, 3]),
    )
    .unwrap();

    let opts = Options {
        reg_roots: vec![key.clone()],
        file_roots: vec![Root {
            kind: RootKind::LocalAppData,
            path: dir.to_str().unwrap().into(),
            shallow: false,
        }],
        exclude: vec![],
    };
    let before = photo(&opts, &work.join("antes.snap"));

    // What "the program" does.
    sys.set_value(&key, "Cambia", &Value::string("después"))
        .unwrap();
    sys.delete_value(&key, "Borrar").unwrap();
    sys.set_value(&key, "Nuevo", &Value::string("C:\\x.exe"))
        .unwrap();
    sys.set_value(&format!("{key}\\Nueva\\Sub"), "s", &Value::dword(9))
        .unwrap();
    sys.delete_tree(&format!("{key}\\Vieja")).unwrap();
    fs::create_dir_all(dir.join("App").join("bin")).unwrap();
    fs::write(dir.join("App").join("bin").join("app.exe"), [7u8; 1000]).unwrap();
    fs::write(dir.join("nuevo.txt"), "hola").unwrap();
    fs::write(dir.join("queda.txt"), "12").unwrap();
    let after = photo(&opts, &work.join("despues.snap"));

    // By default the changes in the key that already existed are left
    // alone: only what the program added is undone.
    let cautious = undo::plan(&before, &after).unwrap();
    assert_eq!(cautious.steps.len(), 3, "{cautious:#?}");
    assert_eq!(cautious.skipped.len(), 4, "{cautious:#?}");
    assert!(
        cautious
            .skipped
            .iter()
            .all(|s| s.why.contains("--incluir-cambios"))
    );

    let filter = soplon_core::filter::Filter::builtin();
    let plan = undo::plan_with_options(&before, &after, &filter, true).unwrap();
    assert_eq!(plan.lost.len(), 1, "{plan:#?}");
    assert!(plan.skipped.is_empty(), "{plan:#?}");
    assert_eq!(plan.steps.len(), 8, "{plan:#?}");

    let pap = work.join("papelera");
    let out = undo::execute(&plan, &mut sys, &pap, "2026-12-27 12:00:00").unwrap();
    assert!(out.failed.is_empty() && out.skipped.is_empty(), "{out:#?}");

    // Everything but the edited file is as it was.
    let now = photo(&opts, &work.join("ahora.snap"));
    let left = diff(&before, &now).unwrap();
    assert!(
        matches!(left.as_slice(), [Change::FileChanged { path, .. }] if path.ends_with("queda.txt")),
        "{left:#?}"
    );
    assert_eq!(
        sys.value(&format!("{key}\\Vieja\\Nieta"), "w").unwrap(),
        Some(Value::new(3, &[1, 2, 3]))
    );

    // A second run finds nothing left to do: every step is skipped.
    let again = undo::execute(&plan, &mut sys, &work.join("papelera2"), "x").unwrap();
    assert!(again.done.is_empty(), "{again:#?}");

    // And the restore puts the program's changes back.
    let back = undo::restore(&pap, &mut sys).unwrap();
    assert!(back.failed.is_empty(), "{back:#?}");
    let restored = photo(&opts, &work.join("restaurado.snap"));
    let left = diff(&after, &restored).unwrap();
    assert!(left.is_empty(), "{left:#?}");
    assert_eq!(
        fs::read(dir.join("App").join("bin").join("app.exe")).unwrap(),
        vec![7u8; 1000]
    );

    sys.delete_tree(&key).unwrap();
    fs::remove_dir_all(&work).unwrap();
}

#[test]
fn keys_under_a_volatile_key_are_recreated_volatile() {
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_ALL_ACCESS, REG_OPTION_VOLATILE, RegCloseKey, RegCreateKeyExW,
    };
    let id = std::process::id();
    let sub = format!("Software\\SoplonVolatil-{id}");
    let wide: Vec<u16> = sub.encode_utf16().chain([0]).collect();
    let mut h: HKEY = std::ptr::null_mut();
    // SAFETY: valid hive, null-terminated name, out pointer.
    let r = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            wide.as_ptr(),
            0,
            std::ptr::null(),
            REG_OPTION_VOLATILE,
            KEY_ALL_ACCESS,
            std::ptr::null(),
            &mut h,
            std::ptr::null_mut(),
        )
    };
    assert_eq!(r, 0);
    // SAFETY: h was just opened.
    unsafe { RegCloseKey(h) };

    let key = format!("HKCU\\{sub}");
    let mut sys = WinSystem::new();
    let child = format!("{key}\\Hija");
    sys.create_key(&child).unwrap();
    sys.set_value(&child, "v", &Value::dword(3)).unwrap();
    assert_eq!(sys.tree(&key).unwrap().len(), 2);
    assert_eq!(sys.value(&child, "v").unwrap(), Some(Value::dword(3)));
    sys.delete_tree(&key).unwrap();
    assert!(sys.values(&key).unwrap().is_none());
}
