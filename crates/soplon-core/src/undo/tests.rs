use super::*;
use crate::model::{MemPhoto, Root};

const SVC: &str = "HKLM\\SYSTEM\\CurrentControlSet\\Services";
const FW: &str = "HKLM\\SYSTEM\\CurrentControlSet\\Services\\SharedAccess\\Parameters\\FirewallPolicy\\FirewallRules";
const RUN: &str = "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const UNINSTALL: &str = "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall";

fn root(kind: RootKind, path: &str) -> Root {
    Root {
        kind,
        path: path.into(),
        shallow: false,
    }
}

fn base() -> MemPhoto {
    let mut p = MemPhoto::default();
    p.meta.taken = "2026-12-27 10:00:00".into();
    p.meta.reg_roots = vec![
        "HKLM\\SOFTWARE".into(),
        "HKLM\\SYSTEM\\CurrentControlSet\\Services".into(),
        "HKCU\\Software".into(),
    ];
    p.meta.file_roots = vec![
        root(RootKind::ProgramFiles, "C:\\Program Files"),
        root(RootKind::LocalAppData, "C:\\Users\\u\\AppData\\Local"),
        root(RootKind::Tasks, "C:\\Windows\\System32\\Tasks"),
        root(RootKind::Drivers, "C:\\Windows\\System32\\drivers"),
        Root {
            kind: RootKind::System32,
            path: "C:\\Windows\\System32".into(),
            shallow: true,
        },
    ];
    p.key("HKLM\\SOFTWARE", &[]);
    p.key(UNINSTALL, &[]);
    p.key(
        "HKLM\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Schedule\\TaskCache\\Tree",
        &[],
    );
    p.key(SVC, &[]);
    p.key(
        FW,
        &[(
            "{OLD}",
            Value::string("v2.31|Action=Allow|Name=Compartido|"),
        )],
    );
    p.key("HKCU\\Software", &[]);
    p.key(RUN, &[]);
    p.key("HKCU\\Software\\Vieja", &[("a", Value::dword(1))]);
    p.key("HKCU\\Software\\Vieja\\Hija", &[("b", Value::string("x"))]);
    p.key(
        "HKCU\\Software\\Config",
        &[("modo", Value::dword(1)), ("borrado", Value::string("y"))],
    );
    p.key(
        "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\UserAssist\\X",
        &[("n", Value::dword(1))],
    );
    for d in [
        "C:\\Program Files",
        "C:\\Users\\u\\AppData\\Local",
        "C:\\Windows\\System32\\Tasks",
        "C:\\Windows\\System32\\drivers",
        "C:\\Windows\\System32",
    ] {
        p.dir(d);
    }
    p.file("C:\\Program Files\\viejo.txt", 4);
    p.file("C:\\Program Files\\cambia.txt", 4);
    p
}

/// What a typical installer leaves behind.
fn installed() -> MemPhoto {
    let mut p = base();
    p.meta.taken = "2026-12-27 10:05:00".into();
    p.key(
        &format!("{SVC}\\FooSvc"),
        &[
            (
                "ImagePath",
                Value::string("\"C:\\Program Files\\Foo\\svc.exe\""),
            ),
            ("Start", Value::dword(2)),
            ("Type", Value::dword(0x10)),
        ],
    );
    p.key(
        &format!("{SVC}\\foodrv"),
        &[
            (
                "ImagePath",
                Value::string("\\SystemRoot\\System32\\drivers\\foodrv.sys"),
            ),
            ("Type", Value::dword(1)),
        ],
    );
    // A subkey added to a service that already existed.
    p.key(&format!("{SVC}\\SharedAccess\\Extra"), &[]);
    p.key(
        FW,
        &[
            (
                "{OLD}",
                Value::string("v2.31|Action=Allow|Name=Compartido|"),
            ),
            (
                "{R1}",
                Value::string("v2.31|Action=Allow|Dir=In|Name=Foo Server|"),
            ),
            (
                "{R2}",
                Value::string("v2.31|Action=Allow|Dir=Out|Name=Foo Server|"),
            ),
            ("{R3}", Value::string("v2.31|Action=Block|Name=Compartido|")),
        ],
    );
    p.key(RUN, &[("Foo", Value::string("C:\\Foo\\tray.exe"))]);
    p.key(
        &format!("{UNINSTALL}\\Foo"),
        &[
            ("DisplayName", Value::string("Foo Suite")),
            (
                "UninstallString",
                Value::string("C:\\Program Files\\Foo\\unins000.exe"),
            ),
        ],
    );
    p.key("HKLM\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\Schedule\\TaskCache\\Tree\\FooUpdate", &[]);
    p.key("HKCU\\Software\\Config", &[("modo", Value::dword(2))]);
    p.recs.retain(|r| !matches!(r, crate::model::OwnedRec::Key { path } if path.starts_with("HKCU\\Software\\Vieja")));
    p.recs.retain(|r| !matches!(r, crate::model::OwnedRec::Value { key, .. } if key.starts_with("HKCU\\Software\\Vieja")));
    p.key(
        "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\UserAssist\\X",
        &[("n", Value::dword(2))],
    );
    p.dir("C:\\Program Files\\Foo");
    p.file("C:\\Program Files\\Foo\\svc.exe", 100);
    p.file("C:\\Windows\\System32\\Tasks\\FooUpdate", 300);
    p.dir("C:\\Windows\\System32\\Tasks\\FooCarpeta");
    p.file("C:\\Windows\\System32\\Tasks\\FooCarpeta\\Diaria", 300);
    p.file("C:\\Windows\\System32\\drivers\\foodrv.sys", 50);
    p.file("C:\\Windows\\System32\\foo.dll", 50);
    p.dir("C:\\Users\\u\\AppData\\Local\\Foo");
    p.file("C:\\Users\\u\\AppData\\Local\\Foo\\ajustes.ini", 10);
    p.file("C:\\Users\\u\\AppData\\Local\\Navegador\\Cache\\f_0001", 10);
    p.file_at("C:\\Program Files\\cambia.txt", 9, 7);
    p.recs
        .retain(|r| r.path() != "C:\\Program Files\\viejo.txt");
    p.meta.files -= 1;
    p
}

fn descr(p: &Plan) -> Vec<String> {
    p.steps.iter().map(Step::describe).collect()
}

#[test]
fn an_installer_footprint_becomes_a_safe_plan() {
    let p = plan_with_options(
        &base(),
        &installed(),
        &crate::filter::Filter::builtin(),
        true,
    )
    .unwrap();
    assert_eq!(
        descr(&p),
        vec![
            "Detener y borrar el servicio FooSvc",
            "Detener y borrar el servicio foodrv",
            "Borrar la tarea programada \\FooCarpeta\\Diaria",
            "Borrar la tarea programada \\FooUpdate",
            "Borrar las 2 reglas del firewall «Foo Server»",
            "Borrar el valor HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run → Foo",
            "Devolver HKCU\\Software\\Config → modo a 1",
            "Recrear el valor HKCU\\Software\\Config → borrado = \"y\"",
            "Borrar la clave HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\Foo",
            "Recrear la clave HKCU\\Software\\Vieja (1 valor)",
            "Recrear la clave HKCU\\Software\\Vieja\\Hija (1 valor)",
            "Mover a la papelera la carpeta C:\\Program Files\\Foo",
            "Mover a la papelera la carpeta C:\\Users\\u\\AppData\\Local\\Foo",
            "Mover a la papelera el archivo C:\\Windows\\System32\\drivers\\foodrv.sys",
        ],
        "{p:#?}"
    );
    let why = |what: &str| {
        p.skipped
            .iter()
            .find(|s| s.what.contains(what))
            .map(|s| s.why.clone())
            .unwrap_or_default()
    };
    assert!(why("SharedAccess\\Extra").contains("ya existía"));
    assert!(why("TaskCache").contains("Programador de tareas"));
    assert!(why("UserAssist").contains("ruido"));
    assert!(why("Compartido").contains("mismo nombre"));
    assert!(why("System32\\foo.dll").contains("carpeta de Windows"));
    let cache = why("Cache\\f_0001");
    assert!(
        cache.contains("caché") || cache.starts_with("es ruido"),
        "{cache}"
    );
    assert!(why("FooCarpeta").contains("queda vacía"));
    assert_eq!(p.lost.len(), 2);
    assert!(
        p.lost
            .iter()
            .any(|l| l.starts_with("C:\\Program Files\\viejo.txt (borrado"))
    );
    assert!(
        p.lost
            .iter()
            .any(|l| l.starts_with("C:\\Program Files\\cambia.txt (modificado"))
    );
    assert_eq!(p.advice.len(), 1);
    assert!(p.advice[0].contains("Foo Suite") && p.advice[0].contains("unins000.exe"));
    assert!(p.steps.iter().filter(|s| s.needs_admin()).count() >= 8);
}

#[test]
fn nothing_to_undo_between_equal_photos() {
    let p = plan(&base(), &base()).unwrap();
    assert!(p.steps.is_empty() && p.skipped.is_empty() && p.lost.is_empty());
}

fn system_like(photo: &MemPhoto) -> MemSystem {
    let mut s = MemSystem {
        admin: true,
        ..MemSystem::default()
    };
    let mut current = String::new();
    for r in &photo.recs {
        match r {
            crate::model::OwnedRec::Key { path } => {
                current = path.clone();
                s.keys.insert(path.clone(), BTreeMap::new());
            }
            crate::model::OwnedRec::Value { key, name, value } => {
                assert_eq!(key, &current);
                s.keys
                    .get_mut(key)
                    .unwrap()
                    .insert(name.clone(), value.clone());
            }
            _ => {}
        }
    }
    s.services.insert("FooSvc".into());
    s.services.insert("foodrv".into());
    s
}

fn scratch(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("soplon-undo-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn registry_steps_run_and_restore_exactly() {
    let (before, after) = (base(), installed());
    let mut p = full(&before, &after).unwrap();
    p.steps
        .retain(|s| !matches!(s, Step::Quarantine { .. } | Step::DeleteTask { .. }));
    let mut sys = system_like(&after);
    let original = sys.keys.clone();
    let pap = scratch("reg");
    let out = execute(&p, &mut sys, &pap, "2026-12-27 10:10:00").unwrap();
    assert!(out.failed.is_empty() && out.skipped.is_empty(), "{out:#?}");
    assert_eq!(out.done.len(), p.steps.len());
    assert!(sys.services.is_empty());
    assert_eq!(sys.firewall_deleted, vec!["Foo Server".to_string()]);
    assert_eq!(sys.value(RUN, "Foo").unwrap(), None);
    assert_eq!(
        sys.value("HKCU\\Software\\Config", "modo").unwrap(),
        Some(Value::dword(1))
    );
    assert_eq!(
        sys.value("HKCU\\Software\\Vieja\\Hija", "b").unwrap(),
        Some(Value::string("x"))
    );
    assert!(sys.values(&format!("{UNINSTALL}\\Foo")).unwrap().is_none());

    // The .reg copy holds what was deleted or overwritten.
    let reg = fs::read(pap.join(REG_EXPORT)).unwrap();
    let text = String::from_utf16_lossy(
        &reg[2..]
            .chunks(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect::<Vec<_>>(),
    );
    assert!(text.starts_with("Windows Registry Editor Version 5.00"));
    assert!(text.contains("[HKEY_CURRENT_USER\\Software\\Microsoft\\Windows\\CurrentVersion\\Run]\r\n\"Foo\"=\"C:\\\\Foo\\\\tray.exe\""));
    assert!(text.contains("\"modo\"=dword:00000002"));

    let back = restore(&pap, &mut sys).unwrap();
    assert!(back.failed.is_empty(), "{back:#?}");
    assert_eq!(sys.keys, original);
    assert!(sys.services.contains("FooSvc") && sys.services.contains("foodrv"));
    // A second restore does nothing.
    let again = restore(&pap, &mut sys).unwrap();
    assert!(again.done.is_empty() && again.skipped.len() == 1);
    fs::remove_dir_all(&pap).unwrap();
}

#[test]
fn steps_whose_target_changed_since_the_photo_are_skipped() {
    let p = full(&base(), &installed()).unwrap();
    let mut sys = system_like(&installed());
    sys.set_value(RUN, "Foo", &Value::string("otra cosa"))
        .unwrap();
    sys.set_value("HKCU\\Software\\Config", "modo", &Value::dword(3))
        .unwrap();
    sys.set_value(FW, "{R4}", &Value::string("v2.31|Name=Foo Server|"))
        .unwrap();
    sys.services.remove("foodrv");
    let mut only: Plan = p.clone();
    only.steps
        .retain(|s| !matches!(s, Step::Quarantine { .. } | Step::DeleteTask { .. }));
    let pap = scratch("changed");
    let out = execute(&only, &mut sys, &pap, "x").unwrap();
    let skipped: Vec<&str> = out.skipped.iter().map(|s| s.what.as_str()).collect();
    assert!(skipped.iter().any(|s| s.contains("Run → Foo")));
    assert!(skipped.iter().any(|s| s.contains("Config → modo")));
    assert!(skipped.iter().any(|s| s.contains("Foo Server")));
    assert!(skipped.iter().any(|s| s.contains("servicio foodrv")));
    assert_eq!(
        sys.value(RUN, "Foo").unwrap(),
        Some(Value::string("otra cosa"))
    );
    assert!(sys.firewall_deleted.is_empty());
    fs::remove_dir_all(&pap).unwrap();
}

#[test]
fn without_admin_only_user_changes_are_undone() {
    let p = full(&base(), &installed()).unwrap();
    let mut sys = system_like(&installed());
    sys.admin = false;
    let mut only = p.clone();
    only.steps
        .retain(|s| !matches!(s, Step::Quarantine { .. } | Step::DeleteTask { .. }));
    let pap = scratch("noadmin");
    let out = execute(&only, &mut sys, &pap, "x").unwrap();
    assert!(out.done.iter().all(|d| d.contains("HKCU")), "{out:#?}");
    assert!(out.skipped.iter().all(|s| s.why.contains("administrador")));
    assert!(sys.services.contains("FooSvc"));
    fs::remove_dir_all(&pap).unwrap();
}

#[test]
fn files_go_to_the_papelera_and_come_back() {
    let work = scratch("files");
    let rootp = work.join("raiz");
    let app = rootp.join("App");
    fs::create_dir_all(app.join("lib")).unwrap();
    fs::write(app.join("lib").join("a.dll"), [1u8; 20]).unwrap();
    fs::write(rootp.join("suelto.txt"), "hola").unwrap();
    let r = rootp.to_str().unwrap().to_string();
    let plan = Plan {
        steps: vec![
            Step::Quarantine {
                path: format!("{r}\\App"),
                dir: true,
                size: None,
                admin: false,
            },
            Step::Quarantine {
                path: format!("{r}\\suelto.txt"),
                dir: false,
                size: Some(4),
                admin: false,
            },
            Step::Quarantine {
                path: format!("{r}\\no-existe"),
                dir: false,
                size: Some(1),
                admin: false,
            },
        ],
        ..Plan::default()
    };
    let pap = work.join("papelera");
    let mut sys = MemSystem::default();
    let out = execute(&plan, &mut sys, &pap, "x").unwrap();
    assert_eq!(out.done.len(), 2, "{out:#?}");
    assert_eq!(out.skipped.len(), 1);
    assert!(!app.exists() && !rootp.join("suelto.txt").exists());
    let back = restore(&pap, &mut sys).unwrap();
    assert!(back.failed.is_empty(), "{back:#?}");
    assert_eq!(
        fs::read(app.join("lib").join("a.dll")).unwrap(),
        vec![1u8; 20]
    );
    assert_eq!(
        fs::read_to_string(rootp.join("suelto.txt")).unwrap(),
        "hola"
    );
    fs::remove_dir_all(&work).unwrap();
}

#[test]
fn a_restore_never_overwrites_a_file_that_came_back() {
    let work = scratch("over");
    let f = work.join("x.txt");
    fs::write(&f, "1").unwrap();
    let plan = Plan {
        steps: vec![Step::Quarantine {
            path: f.to_str().unwrap().into(),
            dir: false,
            size: Some(1),
            admin: false,
        }],
        ..Plan::default()
    };
    let pap = work.join("papelera");
    let mut sys = MemSystem::default();
    execute(&plan, &mut sys, &pap, "x").unwrap();
    fs::write(&f, "nuevo").unwrap();
    let back = restore(&pap, &mut sys).unwrap();
    assert!(back.done.is_empty() && back.failed.is_empty());
    assert_eq!(back.skipped[0].why, "cambió desde el deshacer; no se toca");
    assert_eq!(fs::read_to_string(&f).unwrap(), "nuevo");
    fs::remove_dir_all(&work).unwrap();
}

#[test]
fn task_steps_keep_the_task_xml_to_recreate_it() {
    let work = scratch("task");
    let file = work.join("FooUpdate");
    fs::write(&file, "<Task/>").unwrap();
    let plan = Plan {
        steps: vec![Step::DeleteTask {
            task: "\\FooUpdate".into(),
            file: file.to_str().unwrap().into(),
        }],
        ..Plan::default()
    };
    let pap = work.join("papelera");
    let mut sys = MemSystem {
        admin: true,
        ..MemSystem::default()
    };
    sys.tasks.insert("\\FooUpdate".into());
    let out = execute(&plan, &mut sys, &pap, "x").unwrap();
    assert_eq!(out.done.len(), 1, "{out:#?}");
    assert!(sys.tasks.is_empty());
    restore(&pap, &mut sys).unwrap();
    assert_eq!(sys.tasks_created, vec!["\\FooUpdate".to_string()]);
    fs::remove_dir_all(&work).unwrap();
}

#[test]
fn reg_values_are_written_as_regedit_expects() {
    assert_eq!(reg_data(&Value::string("a\"b\\c")), "\"a\\\"b\\\\c\"");
    assert_eq!(reg_data(&Value::dword(0x2a)), "dword:0000002a");
    assert_eq!(
        reg_data(&Value::new(crate::model::REG_BINARY, &[1, 0xab])),
        "hex:01,ab"
    );
    assert_eq!(
        reg_data(&Value::new(
            crate::model::REG_QWORD,
            &[1, 0, 0, 0, 0, 0, 0, 0]
        )),
        "hex(b):01,00,00,00,00,00,00,00"
    );
    assert_eq!(
        long_hive("HKLM\\SOFTWARE\\X"),
        "HKEY_LOCAL_MACHINE\\SOFTWARE\\X"
    );
    assert_eq!(
        driver_path("\\SystemRoot\\System32\\drivers\\x.sys", "C:\\Windows"),
        "c:\\windows\\system32\\drivers\\x.sys"
    );
    assert_eq!(
        driver_path("\\??\\C:\\Windows\\System32\\drivers\\x.sys", "C:\\Windows"),
        "c:\\windows\\system32\\drivers\\x.sys"
    );
    assert_eq!(
        driver_path("System32\\drivers\\x.sys", "C:\\Windows"),
        "c:\\windows\\system32\\drivers\\x.sys"
    );
}

#[test]
fn noise_is_never_undone_even_when_it_is_a_new_key() {
    let a = base();
    let mut b = base();
    // What the program did…
    b.key(RUN, &[("Prueba", Value::string("C:\\p\\app.exe"))]);
    // …and what App Installer wrote on its own at the same time.
    b.key(
        "HKLM\\SOFTWARE\\Classes\\Local Settings\\Software\\Microsoft\\Windows\\CurrentVersion\\AppModel\\Deployment\\Package\\*\\S-1\\{F00}",
        &[("x", Value::dword(1))],
    );
    let p = plan(&a, &b).unwrap();
    let steps: Vec<String> = p.steps.iter().map(|s| format!("{s:?}")).collect();
    assert!(steps.iter().any(|s| s.contains("Prueba")), "{steps:#?}");
    assert!(
        !steps.iter().any(|s| s.contains("Deployment")),
        "{steps:#?}"
    );
    assert!(p.skipped.iter().any(|s| s.why.starts_with("es ruido")));

    // Without the filter the key would be in the plan.
    let all = plan_with(&a, &b, &crate::filter::Filter::none()).unwrap();
    assert!(
        all.steps
            .iter()
            .any(|s| format!("{s:?}").contains("Deployment"))
    );
}

/// Registry-only steps of the installer footprint, done on a system that
/// looks like the photo after.
fn undone(name: &str) -> (MemSystem, PathBuf, Plan) {
    let (before, after) = (base(), installed());
    let mut p = full(&before, &after).unwrap();
    p.steps
        .retain(|s| !matches!(s, Step::Quarantine { .. } | Step::DeleteTask { .. }));
    let mut sys = system_like(&after);
    let pap = scratch(name).join("papelera");
    let out = execute(&p, &mut sys, &pap, "x").unwrap();
    assert!(out.failed.is_empty() && out.skipped.is_empty(), "{out:#?}");
    (sys, pap, p)
}

#[test]
fn a_restore_leaves_alone_what_changed_after_the_undo() {
    let (mut sys, pap, _) = undone("left-alone");
    // After the undo, Windows writes the Run value again and edits Config.
    sys.set_value(RUN, "Foo", &Value::string("C:\\Otro\\tray.exe"))
        .unwrap();
    sys.set_value("HKCU\\Software\\Config", "modo", &Value::dword(5))
        .unwrap();
    // …and recreates the Uninstall key the undo deleted.
    sys.set_value(&format!("{UNINSTALL}\\Foo"), "X", &Value::dword(1))
        .unwrap();
    let back = restore(&pap, &mut sys).unwrap();
    let skipped: Vec<&str> = back.skipped.iter().map(|s| s.what.as_str()).collect();
    assert_eq!(skipped.len(), 3, "{back:#?}");
    assert!(skipped.iter().any(|s| s.contains("Run → Foo")));
    assert!(skipped.iter().any(|s| s.contains("Config → modo")));
    assert!(skipped.iter().any(|s| s.contains("Uninstall\\Foo")));
    assert!(
        back.skipped
            .iter()
            .all(|s| s.why == "cambió desde el deshacer; no se toca")
    );
    assert!(back.failed.is_empty());
    // What changed is untouched; the rest came back.
    assert_eq!(
        sys.value(RUN, "Foo").unwrap(),
        Some(Value::string("C:\\Otro\\tray.exe"))
    );
    assert_eq!(
        sys.value("HKCU\\Software\\Config", "modo").unwrap(),
        Some(Value::dword(5))
    );
    assert_eq!(
        sys.value(&format!("{UNINSTALL}\\Foo"), "DisplayName")
            .unwrap(),
        None
    );
    assert!(sys.services.contains("FooSvc"));
    // The journal is not finished: what was skipped can still be restored.
    let j = Journal::load(&pap).unwrap();
    assert!(!j.restored);
    assert_eq!(j.done.iter().filter(|d| !d.restored).count(), 3);
    fs::remove_dir_all(pap.parent().unwrap()).unwrap();
}

#[test]
fn a_second_restore_does_only_what_is_left_and_excluir_leaves_steps_out() {
    let (mut sys, pap, p) = undone("again");
    let first = restore_with(&pap, &mut sys, &["run → foo".into(), "SERVICIO".into()]).unwrap();
    assert_eq!(first.skipped.len(), 3, "{first:#?}");
    assert!(
        first
            .skipped
            .iter()
            .all(|s| s.why == "excluido con --excluir")
    );
    assert_eq!(first.done.len(), p.steps.len() - 3);
    assert_eq!(sys.value(RUN, "Foo").unwrap(), None);
    assert!(!Journal::load(&pap).unwrap().restored);

    let second = restore(&pap, &mut sys).unwrap();
    assert_eq!(second.done.len(), 3, "{second:#?}");
    assert!(second.skipped.is_empty() && second.failed.is_empty());
    assert_eq!(
        sys.value(RUN, "Foo").unwrap(),
        Some(Value::string("C:\\Foo\\tray.exe"))
    );
    assert!(Journal::load(&pap).unwrap().restored);
    assert_eq!(
        restore(&pap, &mut sys).unwrap().skipped[0].why,
        "ya se restauró"
    );
    fs::remove_dir_all(pap.parent().unwrap()).unwrap();
}

#[test]
fn old_journals_work_out_what_the_undo_left() {
    let (mut sys, pap, _) = undone("old");
    // A journal written before `left` existed.
    let mut j = Journal::load(&pap).unwrap();
    for d in &mut j.done {
        d.left = None;
    }
    let text = serde_json::to_string(&j).unwrap();
    assert!(!text.contains("\"left\""));
    fs::write(pap.join(JOURNAL), text.replace(",\"restored\":false", "")).unwrap();
    let j = Journal::load(&pap).unwrap();
    assert!(j.done.iter().all(|d| d.left().is_some()), "{j:#?}");
    let modo = j
        .done
        .iter()
        .find(|d| d.what.contains("Config → modo"))
        .unwrap();
    assert_eq!(
        modo.left(),
        Some(Left::ValueShown {
            key: "HKCU\\Software\\Config".into(),
            name: "modo".into(),
            shown: "1".into()
        })
    );
    sys.set_value("HKCU\\Software\\Config", "modo", &Value::dword(9))
        .unwrap();
    let back = restore(&pap, &mut sys).unwrap();
    assert_eq!(back.skipped.len(), 1, "{back:#?}");
    assert!(back.skipped[0].what.contains("Config → modo"));
    assert_eq!(
        sys.value(RUN, "Foo").unwrap(),
        Some(Value::string("C:\\Foo\\tray.exe"))
    );
    fs::remove_dir_all(pap.parent().unwrap()).unwrap();
}

#[test]
fn a_rule_netsh_cannot_see_is_deleted_from_the_registry() {
    let (before, after) = (base(), installed());
    let mut p = plan(&before, &after).unwrap();
    p.steps
        .retain(|s| matches!(s, Step::DeleteFirewallRule { .. }));
    assert_eq!(p.steps.len(), 1);
    let mut sys = system_like(&after);
    sys.netsh_fails = true;
    let pap = scratch("netsh");
    let out = execute(&p, &mut sys, &pap, "x").unwrap();
    assert_eq!(out.done.len(), 1, "{out:#?}");
    let rules = sys.values(FW).unwrap().unwrap();
    assert!(!rules.iter().any(|(n, _)| n == "{R1}" || n == "{R2}"));
    assert!(rules.iter().any(|(n, _)| n == "{OLD}"));
    // Restored, it is a registry value again, and can be deleted again.
    restore(&pap, &mut sys).unwrap();
    assert!(sys.value(FW, "{R1}").unwrap().is_some());
    let again = execute(&p, &mut sys, &pap.join("otra"), "x").unwrap();
    assert_eq!(again.done.len(), 1, "{again:#?}");
    assert!(sys.value(FW, "{R1}").unwrap().is_none());
    fs::remove_dir_all(&pap).unwrap();
}

#[test]
fn by_default_only_what_the_program_added_is_undone() {
    let p = plan(&base(), &installed()).unwrap();
    let all = descr(&p);
    assert!(
        all.iter()
            .all(|d| !d.contains("Config") && !d.contains("Vieja")),
        "{all:#?}"
    );
    // Startup entries, installed programs, services, tasks and the
    // firewall are still undone.
    assert!(all.iter().any(|d| d.ends_with("Run → Foo")));
    assert!(all.iter().any(|d| d.contains("Uninstall\\Foo")));
    assert!(all.iter().any(|d| d.contains("servicio FooSvc")));
    assert!(all.iter().any(|d| d.contains("regla")));
    assert_eq!(all.len(), 10, "{all:#?}");
    let why = |what: &str| {
        p.skipped
            .iter()
            .find(|s| s.what.contains(what))
            .map(|s| s.why.clone())
            .unwrap_or_default()
    };
    assert_eq!(
        why("Config → modo"),
        "cambio en una clave que ya existía; usa --incluir-cambios"
    );
    assert_eq!(
        why("Config → borrado"),
        "cambio en una clave que ya existía; usa --incluir-cambios"
    );
    assert!(why("Clave borrada HKCU\\Software\\Vieja").contains("--incluir-cambios"));
}

#[test]
fn startup_and_uninstall_keys_are_protected_but_lookalikes_are_not() {
    for k in [
        "hkcu\\software\\microsoft\\windows\\currentversion\\run",
        "hklm\\software\\microsoft\\windows\\currentversion\\runonce",
        "hklm\\software\\wow6432node\\microsoft\\windows\\currentversion\\run",
        "hklm\\software\\microsoft\\windows\\currentversion\\uninstall\\foo",
        "hkcu\\software\\microsoft\\windows\\currentversion\\explorer\\startupapproved\\run",
        "hklm\\software\\microsoft\\windows\\currentversion\\app paths\\foo.exe",
    ] {
        assert!(protected_key(k), "{k}");
    }
    for k in [
        "hkcu\\software\\microsoft\\windows\\currentversion\\runtimebroker",
        "hkcu\\software\\config",
        "hklm\\software\\microsoft\\windows\\currentversion\\uninstall",
    ] {
        assert!(!protected_key(k), "{k}");
    }
}

/// The plan with `--incluir-cambios`.
fn full(before: &MemPhoto, after: &MemPhoto) -> Result<Plan, crate::Error> {
    plan_with_options(before, after, &crate::filter::Filter::builtin(), true)
}
