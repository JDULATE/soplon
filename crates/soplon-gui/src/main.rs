//! Soplón's desktop app: a native Slint window over soplon-core.
//!
//! Photos and comparisons run on worker threads and report back through the
//! event loop, so the window never freezes.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Instant;

use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use soplon_core::report::{self, Category, Kind, Report};
use soplon_core::store::{self, Photo};

slint::include_modules!();

mod demo;
mod undo;
mod update;
#[cfg(windows)]
mod win;

#[derive(Default)]
struct State {
    /// The "before" photo of the current watch.
    before: Option<PathBuf>,
    installer: Option<PathBuf>,
    report: Option<Report>,
    /// Report items shown expanded.
    expanded: std::collections::HashSet<usize>,
    /// Categories in the order shown in the sidebar.
    categories: Vec<Category>,
    photos: Vec<PathBuf>,
    pick_before: Option<usize>,
    pick_after: Option<usize>,
    /// Ticks the "Tomando la foto… N s" text while a worker runs.
    timer: Option<slint::Timer>,
    /// The two saved photos of the comparison shown, the only ones undo
    /// works from (never the live system).
    compared: Option<(PathBuf, PathBuf)>,
    /// The undo plan waiting for confirmation.
    plan: Option<soplon_core::undo::Plan>,
    /// The papelera of the last undo.
    papelera: Option<PathBuf>,
    /// Papeleras on the backups page, oldest first.
    backups: Vec<PathBuf>,
    /// The papelera whose restore waits for confirmation.
    restore: Option<PathBuf>,
    /// Screenshot mode: nothing is undone or restored.
    demo: bool,
}

type Shared = Rc<RefCell<State>>;

thread_local! {
    static STATE: RefCell<Option<Shared>> = const { RefCell::new(None) };
}

fn state() -> Shared {
    STATE.with(|s| s.borrow().clone().expect("state is set at start"))
}

fn main() -> Result<(), slint::PlatformError> {
    // Leftovers of an earlier update (local only, no network).
    soplon_update::cleanup_old();
    let ui = AppWindow::new()?;
    ui.set_version(env!("CARGO_PKG_VERSION").into());
    let st: Shared = Rc::new(RefCell::new(State::default()));
    STATE.with(|s| *s.borrow_mut() = Some(st.clone()));

    ui.set_elevated(is_admin());
    wire(&ui);
    undo::wire(&ui);
    update::wire(&ui);

    if let Some(shots) = std::env::var_os("SOPLON_DEMO") {
        // Synthetic data for screenshots: no real paths from this PC.
        st.borrow_mut().demo = true;
        demo::run(&ui, PathBuf::from(shots));
    } else {
        refresh_photos(&ui);
        undo::refresh_backups(&ui);
    }
    ui.run()
}

#[cfg(windows)]
fn is_admin() -> bool {
    soplon_core::collect::is_admin()
}

#[cfg(not(windows))]
fn is_admin() -> bool {
    false
}

fn wire(ui: &AppWindow) {
    let w = ui.as_weak();
    ui.on_restart_elevated(move || {
        #[cfg(windows)]
        if win::restart_elevated() {
            let _ = slint::quit_event_loop();
        } else if let Some(ui) = w.upgrade() {
            ui.set_message("No se reinició como administrador.".into());
        }
        let _ = &w;
    });

    let w = ui.as_weak();
    ui.on_choose_installer(move || {
        let Some(ui) = w.upgrade() else { return };
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Elige el instalador que quieres vigilar")
            .add_filter("Programas", &["exe", "msi"])
            .pick_file()
        {
            ui.set_installer_name(file_name(&path).into());
            state().borrow_mut().installer = Some(path);
        }
    });

    let w = ui.as_weak();
    ui.on_clear_installer(move || {
        if let Some(ui) = w.upgrade() {
            ui.set_installer_name("".into());
        }
        state().borrow_mut().installer = None;
    });

    let w = ui.as_weak();
    ui.on_take_before(move || {
        let Some(ui) = w.upgrade() else { return };
        ui.set_message("".into());
        shoot(
            &ui,
            "antes",
            "Tomando la foto de antes…",
            |ui, result| match result {
                Ok(path) => {
                    let text = Photo::open(&path).map(|p| describe(&p)).unwrap_or_default();
                    ui.set_before_text(format!("Foto lista: {text}.").into());
                    ui.set_stage(2);
                    let installer = {
                        let s = state();
                        let mut s = s.borrow_mut();
                        s.before = Some(path);
                        s.installer.clone()
                    };
                    if let Some(inst) = installer {
                        run_installer(ui, inst);
                    }
                }
                Err(e) => {
                    ui.set_stage(0);
                    ui.set_message(e.into());
                }
            },
        );
    });

    let w = ui.as_weak();
    ui.on_compare(move || {
        let Some(ui) = w.upgrade() else { return };
        let Some(before) = state().borrow().before.clone() else {
            return;
        };
        shoot(
            &ui,
            "despues",
            "Tomando la foto de después…",
            move |ui, result| match result {
                Ok(after) => compare(ui, before.clone(), after),
                Err(e) => {
                    ui.set_stage(2);
                    ui.set_message(e.into());
                }
            },
        );
    });

    let w = ui.as_weak();
    ui.on_reset(move || {
        let Some(ui) = w.upgrade() else { return };
        {
            let s = state();
            let mut s = s.borrow_mut();
            s.before = None;
            s.report = None;
            s.expanded.clear();
            s.compared = None;
            s.plan = None;
        }
        ui.set_undo_view(0);
        ui.set_can_undo(false);
        ui.set_stage(0);
        ui.set_message("".into());
        ui.set_installer_status("".into());
        ui.set_search("".into());
        ui.set_selected_category(-1);
    });

    let w = ui.as_weak();
    ui.on_filter_changed(move || {
        if let Some(ui) = w.upgrade() {
            show_changes(&ui);
        }
    });

    let w = ui.as_weak();
    ui.on_toggle(move |i| {
        let Some(ui) = w.upgrade() else { return };
        {
            let s = state();
            let mut s = s.borrow_mut();
            let i = i as usize;
            if !s.expanded.remove(&i) {
                s.expanded.insert(i);
            }
        }
        show_changes(&ui);
    });

    let w = ui.as_weak();
    ui.on_save_html(move || {
        let Some(ui) = w.upgrade() else { return };
        let page = match &state().borrow().report {
            Some(r) => soplon_core::html::render(r),
            None => return,
        };
        let Some(path) = rfd::FileDialog::new()
            .set_title("Guardar informe")
            .set_file_name("informe-soplon.html")
            .add_filter("Página web", &["html"])
            .save_file()
        else {
            return;
        };
        match std::fs::write(&path, page) {
            Ok(()) => {
                ui.set_message(format!("Informe guardado: {}", file_name(&path)).into());
                #[cfg(windows)]
                win::open(&path);
            }
            Err(e) => ui.set_message(format!("No se pudo guardar el informe: {e}").into()),
        }
    });

    let w = ui.as_weak();
    ui.on_page_changed(move |p| {
        let Some(ui) = w.upgrade() else { return };
        match p {
            1 => refresh_photos(&ui),
            3 => {
                ui.set_backup_view(0);
                ui.set_backup_message("".into());
                undo::refresh_backups(&ui);
            }
            _ => {}
        }
    });

    let w = ui.as_weak();
    ui.on_choose_photo(move |i, role| {
        let Some(ui) = w.upgrade() else { return };
        {
            let s = state();
            let mut s = s.borrow_mut();
            let i = Some(i as usize);
            if role == 1 {
                s.pick_before = if s.pick_before == i { None } else { i };
                if s.pick_after == s.pick_before {
                    s.pick_after = None;
                }
            } else {
                s.pick_after = if s.pick_after == i { None } else { i };
                if s.pick_before == s.pick_after {
                    s.pick_before = None;
                }
            }
        }
        show_photos(&ui);
    });

    let w = ui.as_weak();
    ui.on_delete_photo(move |i| {
        let Some(ui) = w.upgrade() else { return };
        let path = state().borrow().photos.get(i as usize).cloned();
        if let Some(path) = path {
            if let Err(e) = std::fs::remove_file(&path) {
                ui.set_message(format!("No se pudo borrar: {e}").into());
            }
            let s = state();
            let mut s = s.borrow_mut();
            s.pick_before = None;
            s.pick_after = None;
        }
        refresh_photos(&ui);
    });

    let w = ui.as_weak();
    ui.on_compare_photos(move || {
        let Some(ui) = w.upgrade() else { return };
        let pair = {
            let s = state();
            let s = s.borrow();
            match (s.pick_before, s.pick_after) {
                (Some(b), Some(a)) => s.photos.get(b).cloned().zip(s.photos.get(a).cloned()),
                _ => None,
            }
        };
        if let Some((before, after)) = pair {
            ui.set_page(0);
            compare(&ui, before, after);
        }
    });
}

/// Takes a photo on a worker thread, showing progress, then calls `done` on
/// the UI thread with its path.
fn shoot(
    ui: &AppWindow,
    label: &'static str,
    text: &'static str,
    done: impl FnOnce(&AppWindow, Result<PathBuf, String>) + Send + 'static,
) {
    ui.set_stage(1);
    ui.set_busy_text(text.into());
    start_ticker(ui, text);
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let result = take(label);
        let _ = slint::invoke_from_event_loop(move || {
            state().borrow_mut().timer = None;
            if let Some(ui) = w.upgrade() {
                done(&ui, result);
            }
        });
    });
}

#[cfg(windows)]
fn take(label: &str) -> Result<PathBuf, String> {
    use soplon_core::collect;
    let path = store::default_dir().join(store::file_name(&collect::local_time(), Some(label)));
    collect::take(&collect::Options::default(), &path).map_err(|e| e.to_string())?;
    Ok(path)
}

#[cfg(not(windows))]
fn take(_label: &str) -> Result<PathBuf, String> {
    Err("Soplón solo funciona en Windows".into())
}

fn start_ticker(ui: &AppWindow, text: &'static str) {
    ui.set_busy_text(text.into());
    let start = Instant::now();
    let w = ui.as_weak();
    let timer = slint::Timer::default();
    timer.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(500),
        move || {
            if let Some(ui) = w.upgrade() {
                ui.set_busy_text(format!("{text} {} s", start.elapsed().as_secs()).into());
            }
        },
    );
    state().borrow_mut().timer = Some(timer);
}

/// Compares two saved photos on a worker thread and shows the result,
/// with the same noise filter as the CLI (built-in rules and ruido.txt).
fn compare(ui: &AppWindow, before: PathBuf, after: PathBuf) {
    ui.set_stage(1);
    ui.set_message("".into());
    ui.set_can_undo(false);
    state().borrow_mut().compared = None;
    start_ticker(ui, "Comparando las fotos…");
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let result = (|| {
            let filter = soplon_core::filter::Filter::user()?;
            let b = Photo::open(&before).map_err(|e| e.to_string())?;
            let a = Photo::open(&after).map_err(|e| e.to_string())?;
            report::build_with(&b, &a, &filter).map_err(|e| e.to_string())
        })();
        let _ = slint::invoke_from_event_loop(move || {
            state().borrow_mut().timer = None;
            let Some(ui) = w.upgrade() else { return };
            match result {
                Ok(r) => {
                    show_report(&ui, r);
                    state().borrow_mut().compared = Some((before, after));
                    ui.set_can_undo(true);
                }
                Err(e) => {
                    ui.set_stage(if state().borrow().before.is_some() {
                        2
                    } else {
                        0
                    });
                    ui.set_message(e.into());
                }
            }
        });
    });
}

fn run_installer(ui: &AppWindow, path: PathBuf) {
    let name = file_name(&path);
    #[cfg(windows)]
    match win::launch(&path) {
        Some(process) => {
            ui.set_installer_status(
                format!("Ejecutando {name}… cuando termine, pulsa «Comparar ahora».").into(),
            );
            let w = ui.as_weak();
            std::thread::spawn(move || {
                process.wait();
                let _ = slint::invoke_from_event_loop(move || {
                    if let Some(ui) = w.upgrade() {
                        ui.set_installer_status(
                            format!("{name} terminó. Si dejó otra ventana abierta, termínala y luego compara.").into(),
                        );
                    }
                });
            });
        }
        None => ui.set_installer_status(
            format!("No se pudo abrir {name}. Ábrelo tú y luego compara.").into(),
        ),
    }
    #[cfg(not(windows))]
    ui.set_installer_status(format!("Abre {name} y luego compara.").into());
}

fn show_report(ui: &AppWindow, mut r: Report) {
    // Noise stays out of the window, as in the CLI; only its count is shown.
    let hidden = r.hidden();
    r.items.retain(|i| !i.noise);
    let cats = r.categories();
    ui.set_result_title(
        match r.items.len() {
            0 => "Sin cambios".to_string(),
            1 => "1 cambio".to_string(),
            n => format!("{n} cambios"),
        }
        .into(),
    );
    let noise = match hidden {
        0 => String::new(),
        n => format!(
            " · {} ocultos como ruido",
            report::count(n, "cambio", "cambios")
        ),
    };
    ui.set_result_subtitle(format!("Entre {} y {}{noise}", r.before, r.after).into());
    let items: Vec<CategoryItem> = cats
        .iter()
        .map(|c| CategoryItem {
            title: c.title().into(),
            count: r.count(*c) as i32,
            important: c.important(),
        })
        .collect();
    ui.set_categories(ModelRc::new(VecModel::from(items)));
    ui.set_total(r.items.len() as i32);
    ui.set_selected_category(-1);
    ui.set_search("".into());
    {
        let s = state();
        let mut s = s.borrow_mut();
        s.categories = cats;
        s.expanded.clear();
        s.report = Some(r);
    }
    show_changes(ui);
    ui.set_undo_view(0);
    ui.set_stage(3);
}

/// Shows the report items that match the selected category and the search.
fn show_changes(ui: &AppWindow) {
    let s = state();
    let s = s.borrow();
    let Some(r) = &s.report else { return };
    let cat = usize::try_from(ui.get_selected_category())
        .ok()
        .and_then(|i| s.categories.get(i).copied());
    let q = ui.get_search().trim().to_lowercase();
    let rows: Vec<ChangeItem> = r
        .items
        .iter()
        .enumerate()
        .filter(|(_, i)| cat.is_none_or(|c| i.category == c))
        .filter(|(_, i)| {
            q.is_empty()
                || i.summary.to_lowercase().contains(&q)
                || i.details.iter().any(|d| d.to_lowercase().contains(&q))
        })
        .map(|(n, i)| ChangeItem {
            index: n as i32,
            kind: match i.kind {
                Kind::Added => 0,
                Kind::Removed => 1,
                Kind::Changed => 2,
            },
            sign: SharedString::from(i.kind.sign().to_string()),
            summary: i.summary.as_str().into(),
            details: i.details.join("\n").into(),
            category: i.category.title().into(),
            expanded: s.expanded.contains(&n),
        })
        .collect();
    ui.set_shown(rows.len() as i32);
    ui.set_changes(ModelRc::new(VecModel::from(rows)));
}

fn refresh_photos(ui: &AppWindow) {
    state().borrow_mut().photos = store::list(&store::default_dir());
    show_photos(ui);
}

fn show_photos(ui: &AppWindow) {
    let s = state();
    let s = s.borrow();
    // Newest first.
    let rows: Vec<PhotoItem> = s
        .photos
        .iter()
        .enumerate()
        .rev()
        .map(|(i, p)| {
            let (taken, counts, size) = match Photo::open(p) {
                Ok(ph) => (ph.meta.taken.clone(), counts(&ph), report::size(ph.size())),
                Err(_) => (String::new(), "no se puede leer".into(), String::new()),
            };
            PhotoItem {
                index: i as i32,
                name: p.file_stem().and_then(|s| s.to_str()).unwrap_or("?").into(),
                taken: taken.into(),
                counts: counts.into(),
                size: size.into(),
                role: if s.pick_before == Some(i) {
                    1
                } else if s.pick_after == Some(i) {
                    2
                } else {
                    0
                },
            }
        })
        .collect();
    ui.set_can_compare_photos(s.pick_before.is_some() && s.pick_after.is_some());
    ui.set_photos(ModelRc::new(VecModel::from(rows)));
}

fn counts(p: &Photo) -> String {
    format!(
        "{} claves, {} archivos",
        thousands(p.meta.keys),
        thousands(p.meta.files)
    )
}

fn describe(p: &Photo) -> String {
    format!(
        "{} · {} · {:.1} s",
        p.meta.taken,
        counts(p),
        p.meta.millis as f64 / 1000.0
    )
}

fn file_name(p: &std::path::Path) -> String {
    p.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string()
}

fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i).is_multiple_of(3) {
            out.push('.');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_use_dots() {
        assert_eq!(thousands(0), "0");
        assert_eq!(thousands(571_113), "571.113");
    }
}
