//! "Buscar actualizaciones" in the About page. Soplón goes online only from
//! here, when the person presses the button; the work runs on a worker
//! thread so the window never freezes.

use crate::AppWindow;
use slint::ComponentHandle;
use soplon_update::Release;
use std::cell::RefCell;

thread_local! {
    /// The newer release found by the last check, waiting to be installed.
    static FOUND: RefCell<Option<Release>> = const { RefCell::new(None) };
}

pub fn wire(ui: &AppWindow) {
    let w = ui.as_weak();
    ui.on_check_update(move || {
        let Some(ui) = w.upgrade() else { return };
        ui.set_update_busy(true);
        ui.set_update_text("Consultando GitHub…".into());
        let w = ui.as_weak();
        std::thread::spawn(move || {
            let result = soplon_update::check(env!("CARGO_PKG_VERSION"));
            let _ = slint::invoke_from_event_loop(move || {
                let Some(ui) = w.upgrade() else { return };
                ui.set_update_busy(false);
                match result {
                    Ok(None) => ui.set_update_text(
                        format!("Tienes la última versión (v{}).", env!("CARGO_PKG_VERSION"))
                            .into(),
                    ),
                    Ok(Some(r)) => {
                        ui.set_update_text(offer_text(&r).into());
                        ui.set_update_offer(format!("Instalar {}", r.tag).into());
                        FOUND.with(|f| *f.borrow_mut() = Some(r));
                    }
                    Err(e) => ui.set_update_text(format!("No se pudo comprobar: {e}.").into()),
                }
            });
        });
    });

    let w = ui.as_weak();
    ui.on_install_update(move || {
        let Some(ui) = w.upgrade() else { return };
        let Some(release) = FOUND.with(|f| f.borrow().clone()) else {
            return;
        };
        ui.set_update_busy(true);
        ui.set_update_text(format!("Descargando y comprobando {}…", release.tag).into());
        let w = ui.as_weak();
        std::thread::spawn(move || {
            let result = install(&release);
            let _ = slint::invoke_from_event_loop(move || {
                let Some(ui) = w.upgrade() else { return };
                ui.set_update_busy(false);
                match result {
                    Ok(version) => {
                        ui.set_update_done(true);
                        ui.set_update_text(
                            format!(
                                "Actualizado a v{version}. Esta ventana sigue siendo la versión \
                                 anterior hasta que reinicies Soplón."
                            )
                            .into(),
                        );
                    }
                    Err(e) => ui.set_update_text(format!("No se actualizó: {e}.").into()),
                }
            });
        });
    });

    ui.on_restart_app(move || {
        if let Ok(exe) = std::env::current_exe()
            && std::process::Command::new(exe).spawn().is_ok()
        {
            let _ = slint::quit_event_loop();
        }
    });
}

/// What the person reads when a newer version exists: its tag and the first
/// lines of its notes.
fn offer_text(r: &Release) -> String {
    let notes: Vec<&str> = r
        .notes
        .lines()
        .map(str::trim)
        // The summary before the first Markdown heading.
        .take_while(|l| !l.starts_with('#'))
        .filter(|l| !l.is_empty())
        .take(4)
        .collect();
    let mut t = format!("Hay una versión nueva: {}.", r.tag);
    if !notes.is_empty() {
        t.push_str("\n\n");
        t.push_str(&notes.join("\n"));
    }
    t
}

/// Downloads, verifies and installs on the worker thread.
fn install(release: &Release) -> Result<String, String> {
    let dir = soplon_update::target_dir().map_err(|e| e.to_string())?;
    soplon_update::check_writable(&dir).map_err(|e| e.to_string())?;
    let tmp = std::env::temp_dir().join("soplon-actualiza");
    let result = soplon_update::download_and_verify(release, &tmp)
        .and_then(|d| soplon_update::install(release, &d))
        .map(|i| i.version)
        .map_err(|e| e.to_string());
    let _ = std::fs::remove_dir_all(&tmp);
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use soplon_update::Asset;

    fn release(notes: &str) -> Release {
        let asset = |n: &str| Asset {
            name: n.into(),
            url: String::new(),
            size: 0,
        };
        Release {
            tag: "v9.9.9".into(),
            version: "9.9.9".into(),
            notes: notes.into(),
            zip: asset("a.zip"),
            sha256: asset("a.zip.sha256"),
        }
    }

    #[test]
    fn the_offer_shows_the_tag_and_a_few_lines_of_notes() {
        let t = offer_text(&release("Uno\n\nDos\nTres\nCuatro\nCinco"));
        assert!(t.starts_with("Hay una versión nueva: v9.9.9."));
        assert!(t.contains("Cuatro") && !t.contains("Cinco"), "{t}");
        assert_eq!(offer_text(&release("")), "Hay una versión nueva: v9.9.9.");
        let t = offer_text(&release("Resumen.\n\n## Descarga\n\nBaja el zip"));
        assert!(t.ends_with("Resumen."), "{t}");
    }
}
