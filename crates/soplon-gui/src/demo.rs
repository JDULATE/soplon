//! Demo mode for screenshots: `SOPLON_DEMO=<carpeta>` fills the window with
//! a made-up installation (no paths or names from this PC), saves a raw
//! snapshot of each screen in that folder and quits. `SOPLON_DEMO=` with an
//! empty value only shows the demo.

use crate::{AppWindow, PhotoItem, show_report, undo};
use slint::{ComponentHandle, ModelRc, VecModel};
use soplon_core::Value;
use soplon_core::diff::Change;
use soplon_core::report::{Category, Item, Kind, Report};
use soplon_core::undo::{Done, Journal, Outcome, Papelera, Plan, Skipped, Step, Summary, Undo};
use std::path::{Path, PathBuf};
use std::time::Duration;

fn item(category: Category, kind: Kind, summary: &str, details: &[&str]) -> Item {
    Item {
        category,
        kind,
        summary: summary.into(),
        details: details.iter().map(|d| d.to_string()).collect(),
        change: Change::FileAdded {
            path: String::new(),
            size: 0,
        },
        noise: false,
    }
}

pub fn report() -> Report {
    use Category::*;
    use Kind::*;
    let items = vec![
        item(
            Services,
            Added,
            "Servicio nuevo: FooUpdate",
            &[
                "Nombre: Foo Update Service",
                "Ejecuta: \"C:\\Program Files\\Foo\\update.exe\" /service",
                "Inicio: automático",
            ],
        ),
        item(
            Services,
            Added,
            "Driver nuevo: foofilter",
            &[
                "Ejecuta: \\SystemRoot\\System32\\drivers\\foofilter.sys",
                "Inicio: con el núcleo (system)",
            ],
        ),
        item(
            Startup,
            Added,
            "Se añade al arranque: FooTray",
            &[
                "Ejecuta: \"C:\\Program Files\\Foo\\tray.exe\" --minimized",
                "En: HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run",
            ],
        ),
        item(Tasks, Added, "Tarea nueva: FooUpdateTaskMachineCore", &[]),
        item(Tasks, Added, "Tarea nueva: FooUpdateTaskMachineUA", &[]),
        item(
            Firewall,
            Added,
            "Regla nueva: Foo Sync",
            &[
                "Acción: Allow",
                "Dirección: In",
                "Programa: C:\\Program Files\\Foo\\foo.exe",
            ],
        ),
        item(
            Programs,
            Added,
            "Programa registrado: Foo Suite",
            &[
                "Versión: 3.1.0",
                "Editor: Foo Software",
                "Desinstalar: \"C:\\Program Files\\Foo\\uninstall.exe\"",
            ],
        ),
        item(
            Shortcuts,
            Added,
            "Archivo nuevo: C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\Foo Suite.lnk (2,1 KB)",
            &[],
        ),
        item(
            Shortcuts,
            Added,
            "Archivo nuevo: C:\\Users\\Public\\Desktop\\Foo Suite.lnk (2,1 KB)",
            &[],
        ),
        item(
            ProgramFiles,
            Added,
            "Carpeta nueva: C:\\Program Files\\Foo",
            &["412 archivos, 186,4 MB"],
        ),
        item(
            SharedData,
            Added,
            "Carpeta nueva: C:\\ProgramData\\Foo",
            &["7 archivos, 1,2 MB"],
        ),
        item(
            UserData,
            Added,
            "Carpeta nueva: C:\\Users\\Usuario\\AppData\\Roaming\\Foo",
            &["23 archivos, 4,8 MB"],
        ),
        item(
            UserData,
            Added,
            "Carpeta nueva: C:\\Users\\Usuario\\AppData\\Local\\Foo\\Cache",
            &["118 archivos, 32,0 MB"],
        ),
        item(
            Classes,
            Added,
            "Clave nueva: HKLM\\SOFTWARE\\Classes\\.foo",
            &["1 subclave, 2 valores"],
        ),
        item(
            Classes,
            Added,
            "Clave nueva: HKLM\\SOFTWARE\\Classes\\FooSuite.Document",
            &["4 subclaves, 6 valores"],
        ),
        item(
            Registry,
            Added,
            "Clave nueva: HKLM\\SOFTWARE\\Foo Software",
            &["3 subclaves, 18 valores"],
        ),
        item(
            Registry,
            Changed,
            "Valor cambiado: HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced → TaskbarDa",
            &["1 → 0"],
        ),
    ];
    Report {
        before: "2026-12-27 10:31:05".into(),
        after: "2026-12-27 10:34:52".into(),
        admin: true,
        items,
    }
}

fn photos() -> Vec<PhotoItem> {
    [
        ("20261227-103452-despues", "2026-12-27 10:34:52", 2),
        ("20261227-103105-antes", "2026-12-27 10:31:05", 1),
        ("20261226-181540", "2026-12-26 18:15:40", 0),
    ]
    .iter()
    .enumerate()
    .map(|(i, (name, taken, role))| PhotoItem {
        index: i as i32,
        name: (*name).into(),
        taken: (*taken).into(),
        counts: "412.380 claves, 286.904 archivos".into(),
        size: "21,7 MB".into(),
        role: *role,
    })
    .collect()
}

const BEFORE: &str = "2026-12-27 10:31:05";
const AFTER: &str = "2026-12-27 10:34:52";
const PAPELERAS: &str = "C:\\Users\\Usuario\\AppData\\Local\\soplon\\papelera";

fn skipped(what: &str, why: &str) -> Skipped {
    Skipped {
        what: what.into(),
        why: why.into(),
    }
}

const NOISE: &str =
    "es ruido (Windows u otro programa lo cambió solo); usa --sin-filtro para incluirlo";

/// The undo plan for the made-up installation.
pub fn plan() -> Plan {
    let pf = "C:\\Program Files\\Foo";
    let mut skipped_items = vec![
        skipped(
            "Valor cambiado: HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\Advanced → TaskbarDa",
            "valor cambiado en una clave que ya existía; para devolverlo usa --incluir-cambios",
        ),
        skipped(
            "Archivo nuevo: C:\\Windows\\Prefetch\\FOOSUITE-3.1-SETUP.EXE-1A2B3C4D.pf",
            "está en la carpeta de Windows y no es un driver del programa",
        ),
    ];
    for n in 1..=9 {
        skipped_items.push(skipped(
            &format!(
                "Archivo nuevo: C:\\Users\\Usuario\\AppData\\Local\\Microsoft\\Edge\\User Data\\Default\\Cache\\f_00{n:04}"
            ),
            NOISE,
        ));
    }
    Plan {
        before: BEFORE.into(),
        after: AFTER.into(),
        advice: vec![
            "Foo Suite tiene su propio desinstalador: \"C:\\Program Files\\Foo\\uninstall.exe\". Lo mejor es usarlo primero y deshacer luego lo que deje.".into(),
        ],
        steps: vec![
            Step::DeleteService {
                name: "FooUpdate".into(),
                key: String::new(),
            },
            Step::DeleteService {
                name: "foofilter".into(),
                key: String::new(),
            },
            Step::DeleteTask {
                task: "\\FooUpdateTaskMachineCore".into(),
                file: String::new(),
            },
            Step::DeleteTask {
                task: "\\FooUpdateTaskMachineUA".into(),
                file: String::new(),
            },
            Step::DeleteFirewallRule {
                name: "Foo Sync".into(),
                key: String::new(),
                ids: vec!["{1}".into()],
            },
            Step::DeleteValue {
                key: "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run".into(),
                name: "FooTray".into(),
                expect: Value::string("tray.exe"),
            },
            Step::DeleteKey {
                path: "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\FooSuite".into(),
                expect: Vec::new(),
            },
            Step::DeleteKey {
                path: "HKLM\\SOFTWARE\\Classes\\.foo".into(),
                expect: Vec::new(),
            },
            Step::DeleteKey {
                path: "HKLM\\SOFTWARE\\Foo Software".into(),
                expect: Vec::new(),
            },
            Step::Quarantine {
                path: pf.into(),
                dir: true,
                size: None,
                admin: true,
            },
            Step::Quarantine {
                path: "C:\\Users\\Usuario\\AppData\\Roaming\\Foo".into(),
                dir: true,
                size: None,
                admin: false,
            },
        ],
        skipped: skipped_items,
        lost: vec![
            "Archivo cambiado: C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\Startup\\desktop.ini".into(),
        ],
    }
}

fn outcome() -> Outcome {
    let p = plan();
    let mut done: Vec<String> = p.steps.iter().map(Step::describe).collect();
    let in_use = done.remove(9);
    Outcome {
        done,
        skipped: vec![skipped(
            "Borrar el valor HKCU\\Software\\Foo → Ultima",
            "cambió desde la foto; no se toca",
        )],
        failed: vec![skipped(
            &in_use,
            "El proceso no tiene acceso al archivo porque está siendo utilizado por otro proceso. (os error 32)",
        )],
    }
}

fn journal() -> Journal {
    let done = outcome()
        .done
        .into_iter()
        .map(|what| Done {
            what,
            undo: Undo::DeleteKey {
                path: String::new(),
            },
            left: None,
            restored: false,
        })
        .collect();
    Journal {
        version: 1,
        created: "2026-12-27 10:40:10".into(),
        before: BEFORE.into(),
        after: AFTER.into(),
        done,
        restored: false,
    }
}

fn papeleras() -> Vec<Papelera> {
    let dir = Path::new(PAPELERAS);
    let one =
        |name: &str, created: &str, b: &str, a: &str, done, restored_steps, restored| Papelera {
            path: dir.join(name),
            name: name.into(),
            info: Ok(Summary {
                created: created.into(),
                before: b.into(),
                after: a.into(),
                done,
                restored_steps,
                restored,
            }),
        };
    vec![
        one(
            "20261219-201533",
            "2026-12-19 20:15:33",
            "2026-12-19 19:58:02",
            "2026-12-19 20:03:47",
            4,
            4,
            true,
        ),
        one(
            "20261223-091207",
            "2026-12-23 09:12:07",
            "2026-12-23 08:50:11",
            "2026-12-23 08:55:40",
            27,
            25,
            false,
        ),
        one(
            "20261227-104010",
            "2026-12-27 10:40:10",
            BEFORE,
            AFTER,
            10,
            0,
            false,
        ),
    ]
}

/// A screen to set up, and the file name its snapshot is saved under.
type Screen = (&'static str, fn(&AppWindow));

pub fn run(ui: &AppWindow, dir: PathBuf) {
    ui.set_elevated(true);
    ui.set_installer_name("FooSuite-3.1-setup.exe".into());
    ui.set_photos(ModelRc::new(VecModel::from(photos())));
    ui.set_can_compare_photos(true);
    undo::show_backups(ui, &papeleras(), Path::new(PAPELERAS));
    ui.window().set_size(slint::LogicalSize::new(1040.0, 700.0));
    if dir.as_os_str().is_empty() {
        show_report(ui, report());
        ui.set_can_undo(true);
        return;
    }
    let _ = std::fs::create_dir_all(&dir);
    let w = ui.as_weak();
    // Each step sets a screen up, then the next one saves it.
    let steps: Vec<Screen> = vec![
        ("inicio", |_| {}),
        ("resultados", |ui| {
            show_report(ui, report());
            ui.set_can_undo(true);
            ui.invoke_toggle(0);
            ui.invoke_toggle(2);
        }),
        ("deshacer", |ui| {
            show_report(ui, report());
            ui.set_can_undo(true);
            undo::show_plan(ui, plan());
        }),
        ("deshacer-sin-admin", |ui| {
            ui.set_elevated(false);
            undo::show_plan(ui, plan());
        }),
        ("deshacer-hecho", |ui| {
            ui.set_elevated(true);
            undo::show_outcome(
                ui,
                &outcome(),
                &Path::new(PAPELERAS).join("20261227-104010"),
            );
        }),
        ("fotos", |ui| ui.set_page(1)),
        ("copias", |ui| ui.set_page(3)),
        ("restaurar", |ui| {
            undo::show_restore_plan(ui, &journal(), None)
        }),
        ("acerca", |ui| ui.set_page(2)),
        ("actualizar", |ui| {
            ui.set_page(2);
            ui.set_update_text(
                "Hay una versión nueva: v9.9.9.\n\nDeshacer desde la app y actualizaciones manuales."
                    .into(),
            );
            ui.set_update_offer("Instalar v9.9.9".into());
        }),
    ];
    step(w, dir, steps, 0);
}

fn step(w: slint::Weak<AppWindow>, dir: PathBuf, steps: Vec<Screen>, i: usize) {
    let Some(ui) = w.upgrade() else { return };
    if i == steps.len() {
        let _ = slint::quit_event_loop();
        return;
    }
    (steps[i].1)(&ui);
    slint::Timer::single_shot(Duration::from_millis(700), move || {
        if let Some(ui) = w.upgrade()
            && let Ok(shot) = ui.window().take_snapshot()
        {
            let mut bytes = Vec::with_capacity(8 + shot.as_bytes().len());
            bytes.extend_from_slice(&shot.width().to_le_bytes());
            bytes.extend_from_slice(&shot.height().to_le_bytes());
            bytes.extend_from_slice(shot.as_bytes());
            let _ = std::fs::write(dir.join(format!("{}.rgba", steps[i].0)), bytes);
        }
        step(w, dir, steps, i + 1);
    });
}
