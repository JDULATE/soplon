//! Demo mode for screenshots: `SOPLON_DEMO=<carpeta>` fills the window with
//! a made-up installation (no paths or names from this PC), saves a raw
//! snapshot of each screen in that folder and quits. `SOPLON_DEMO=` with an
//! empty value only shows the demo.

use crate::{AppWindow, PhotoItem, show_report};
use slint::{ComponentHandle, ModelRc, VecModel};
use soplon_core::diff::Change;
use soplon_core::report::{Category, Item, Kind, Report};
use std::path::PathBuf;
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

/// A screen to set up, and the file name its snapshot is saved under.
type Step = (&'static str, fn(&AppWindow));

pub fn run(ui: &AppWindow, dir: PathBuf) {
    ui.set_elevated(true);
    ui.set_installer_name("FooSuite-3.1-setup.exe".into());
    ui.set_photos(ModelRc::new(VecModel::from(photos())));
    ui.set_can_compare_photos(true);
    ui.window().set_size(slint::LogicalSize::new(1040.0, 700.0));
    if dir.as_os_str().is_empty() {
        show_report(ui, report());
        return;
    }
    let _ = std::fs::create_dir_all(&dir);
    let w = ui.as_weak();
    // Each step sets a screen up, then the next one saves it.
    let steps: Vec<Step> = vec![
        ("inicio", |_| {}),
        ("resultados", |ui| {
            show_report(ui, report());
            ui.invoke_toggle(0);
            ui.invoke_toggle(2);
        }),
        ("fotos", |ui| ui.set_page(1)),
        ("acerca", |ui| ui.set_page(2)),
    ];
    step(w, dir, steps, 0);
}

fn step(w: slint::Weak<AppWindow>, dir: PathBuf, steps: Vec<Step>, i: usize) {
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
