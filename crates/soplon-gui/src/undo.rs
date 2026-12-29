//! Undoing an installation and putting it back, in the window: the same
//! plan, journal and papeleras as `soplon deshacer` and `soplon restaura`.
//!
//! Plans are built and carried out on worker threads, like photos, with
//! the seconds counter running.

use std::path::{Path, PathBuf};

use slint::{ComponentHandle, ModelRc, VecModel};
use soplon_core::filter::Filter;
use soplon_core::store::Photo;
use soplon_core::undo::{self, Journal, Outcome, Papelera, Plan, RestorePlan, SKIPPED_SHOWN};

use crate::{AppWindow, BackupItem, Line, start_ticker, state};

fn line(kind: i32, text: impl Into<String>) -> Line {
    Line {
        kind,
        text: text.into().into(),
        ..Line::default()
    }
}

fn heading(title: &str, n: usize) -> Line {
    line(0, format!("{} ({n})", title.to_uppercase()))
}

/// The CLI's reasons name its options; the window has a checkbox instead.
fn why(text: &str) -> String {
    text.replace(
        "usa --incluir-cambios",
        "marca «Incluir cambios en claves que ya existían»",
    )
    .replace("; usa --sin-filtro para incluirlo", "")
}

/// The plan's three lists, as the CLI prints them.
pub fn plan_lines(p: &Plan) -> Vec<Line> {
    let mut v: Vec<Line> = p.advice.iter().map(|a| line(5, a.as_str())).collect();
    v.push(heading("Se hará", p.steps.len()));
    if p.steps.is_empty() {
        v.push(line(3, "No hay nada que deshacer."));
    }
    for s in &p.steps {
        v.push(Line {
            admin: s.needs_admin(),
            ..line(1, s.describe())
        });
    }
    if !p.skipped.is_empty() {
        v.push(heading("No se tocará", p.skipped.len()));
        for g in undo::group_skipped(&p.skipped, Some(SKIPPED_SHOWN)) {
            for what in g.shown {
                v.push(line(2, what));
            }
            if g.more > 0 {
                v.push(line(2, format!("… y {} más", g.more)));
            }
            v.push(line(3, why(&g.why)));
        }
    }
    if !p.lost.is_empty() {
        v.push(heading("No se puede deshacer", p.lost.len()));
        v.extend(p.lost.iter().map(|l| line(4, l.as_str())));
    }
    v
}

/// What a run did, item by item.
pub fn outcome_lines(o: &Outcome) -> Vec<Line> {
    let mut v = Vec::new();
    if !o.done.is_empty() {
        v.push(heading("Hecho", o.done.len()));
        v.extend(o.done.iter().map(|d| line(6, d.as_str())));
    }
    if !o.skipped.is_empty() {
        v.push(heading("Omitido", o.skipped.len()));
        v.extend(o.skipped.iter().map(|s| Line {
            note: why(&s.why).into(),
            ..line(2, s.what.as_str())
        }));
    }
    if !o.failed.is_empty() {
        v.push(heading("Con error", o.failed.len()));
        v.extend(o.failed.iter().map(|f| Line {
            note: f.why.as_str().into(),
            ..line(7, f.what.as_str())
        }));
    }
    if v.is_empty() {
        v.push(line(3, "No se hizo nada."));
    }
    v
}

pub fn outcome_summary(o: &Outcome) -> String {
    format!(
        "Hecho: {} · omitidos: {} · con error: {}",
        o.done.len(),
        o.skipped.len(),
        o.failed.len()
    )
}

/// What a restore would put back.
pub fn restore_lines(p: &RestorePlan) -> Vec<Line> {
    let mut v = Vec::new();
    if p.already > 0 {
        v.push(line(3, format!("Ya restaurado antes: {}", p.already)));
    }
    v.push(heading("Se hará", p.todo.len()));
    v.push(line(
        3,
        "Solo si cada cosa sigue como la dejó el deshacer; lo que cambió desde entonces no se toca.",
    ));
    v.extend(p.todo.iter().map(|d| line(1, format!("Revertir: {d}"))));
    v
}

fn set_lines(ui: &AppWindow, lines: Vec<Line>) {
    ui.set_undo_lines(ModelRc::new(VecModel::from(lines)));
}

/// Shows an undo plan for confirmation.
pub fn show_plan(ui: &AppWindow, plan: Plan) {
    ui.set_undo_title("Deshacer la instalación".into());
    ui.set_undo_subtitle(
        format!(
            "Cambios entre {} y {}. Revisa el plan: nada cambia hasta que lo confirmes.",
            plan.before, plan.after
        )
        .into(),
    );
    let admin = plan.steps.iter().filter(|s| s.needs_admin()).count();
    ui.set_undo_warning(if admin > 0 && !ui.get_elevated() {
        let n = if admin == 1 {
            "1 paso necesita".to_string()
        } else {
            format!("{admin} pasos necesitan")
        };
        format!(
            "{n} permisos de administrador y sin ellos se omitirán. Para hacerlos todos, reinicia como administrador y vuelve a comparar las dos fotos en «Fotos guardadas»."
        )
        .into()
    } else {
        "".into()
    });
    ui.set_undo_steps(plan.steps.len() as i32);
    set_lines(ui, plan_lines(&plan));
    state().borrow_mut().plan = Some(plan);
    ui.set_undo_view(1);
}

/// Shows how an undo went and where its backup is.
pub fn show_outcome(ui: &AppWindow, o: &Outcome, papelera: &Path) {
    ui.set_undo_title("Instalación deshecha".into());
    ui.set_undo_subtitle(outcome_summary(o).into());
    ui.set_undo_papelera(papelera.display().to_string().into());
    ui.set_undo_can_restore(!o.done.is_empty());
    set_lines(ui, outcome_lines(o));
    state().borrow_mut().papelera = Some(papelera.to_path_buf());
    ui.set_undo_view(3);
}

/// Builds the plan for the photos just compared, on a worker thread.
fn build_plan(ui: &AppWindow) {
    let Some((before, after)) = state().borrow().compared.clone() else {
        ui.set_message("Deshacer necesita dos fotos guardadas.".into());
        return;
    };
    let include = ui.get_undo_include();
    ui.set_message("".into());
    ui.set_undo_title("Deshacer la instalación".into());
    ui.set_undo_subtitle("".into());
    ui.set_undo_view(2);
    start_ticker(ui, "Preparando el plan…");
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let result = (|| {
            let filter = Filter::user()?;
            let b = Photo::open(&before).map_err(|e| e.to_string())?;
            let a = Photo::open(&after).map_err(|e| e.to_string())?;
            undo::plan_with_options(&b, &a, &filter, include).map_err(|e| e.to_string())
        })();
        let _ = slint::invoke_from_event_loop(move || {
            state().borrow_mut().timer = None;
            let Some(ui) = w.upgrade() else { return };
            match result {
                Ok(plan) => show_plan(&ui, plan),
                Err(e) => {
                    ui.set_undo_view(0);
                    ui.set_message(format!("No se pudo preparar el plan: {e}").into());
                }
            }
        });
    });
}

#[cfg(windows)]
fn run_plan(plan: &Plan) -> (PathBuf, Result<Outcome, String>) {
    let now = soplon_core::collect::local_time();
    let pap = undo::default_dir().join(undo::folder_name(&now));
    let mut sys = undo::win::WinSystem::new();
    let out = undo::execute(plan, &mut sys, &pap, &now).map_err(|e| e.to_string());
    (pap, out)
}

#[cfg(not(windows))]
fn run_plan(_: &Plan) -> (PathBuf, Result<Outcome, String>) {
    (PathBuf::new(), Err("solo funciona en Windows".into()))
}

#[cfg(windows)]
fn run_restore(pap: &Path) -> Result<Outcome, String> {
    let mut sys = undo::win::WinSystem::new();
    undo::restore(pap, &mut sys).map_err(|e| e.to_string())
}

#[cfg(not(windows))]
fn run_restore(_: &Path) -> Result<Outcome, String> {
    Err("solo funciona en Windows".into())
}

/// The screenshots' made-up data must never reach the real system.
fn demo(ui: &AppWindow, set: impl Fn(&AppWindow, slint::SharedString)) -> bool {
    let demo = state().borrow().demo;
    if demo {
        set(ui, "Modo demostración: no se cambia nada.".into());
    }
    demo
}

fn confirm_undo(ui: &AppWindow) {
    if demo(ui, AppWindow::set_message) {
        return;
    }
    let Some(plan) = state().borrow_mut().plan.take() else {
        return;
    };
    ui.set_message("".into());
    ui.set_undo_title("Deshaciendo la instalación".into());
    ui.set_undo_subtitle("".into());
    ui.set_undo_view(2);
    start_ticker(ui, "Deshaciendo los cambios…");
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let (pap, result) = run_plan(&plan);
        drop(plan);
        let _ = slint::invoke_from_event_loop(move || {
            state().borrow_mut().timer = None;
            let Some(ui) = w.upgrade() else { return };
            match result {
                Ok(o) => show_outcome(&ui, &o, &pap),
                Err(e) => {
                    ui.set_undo_view(0);
                    ui.set_message(format!("No se pudo deshacer: {e}").into());
                }
            }
        });
    });
}

/// Lists the papeleras on the backups page.
pub fn show_backups(ui: &AppWindow, all: &[Papelera], dir: &Path) {
    // Newest first.
    let rows: Vec<BackupItem> = all
        .iter()
        .enumerate()
        .rev()
        .map(|(i, p)| {
            let (created, detail, closed) = match &p.info {
                Ok(s) => {
                    let mut detail = format!(
                        "{} · fotos de {} y {}",
                        soplon_core::report::count(s.done, "cambio deshecho", "cambios deshechos"),
                        s.before,
                        s.after
                    );
                    if s.restored {
                        detail.push_str(" · restaurada");
                    } else if s.restored_steps > 0 {
                        detail.push_str(&format!(" · {} ya restaurados", s.restored_steps));
                    }
                    (
                        format!("Deshecho el {}", s.created),
                        detail,
                        s.restored || s.done == 0,
                    )
                }
                Err(e) => (p.name.clone(), format!("No se puede leer: {e}"), true),
            };
            BackupItem {
                index: i as i32,
                name: p.name.as_str().into(),
                created: created.into(),
                detail: detail.into(),
                closed,
            }
        })
        .collect();
    ui.set_backups(ModelRc::new(VecModel::from(rows)));
    ui.set_backups_dir(dir.display().to_string().into());
    state().borrow_mut().backups = all.iter().map(|p| p.path.clone()).collect();
}

pub fn refresh_backups(ui: &AppWindow) {
    let dir = undo::default_dir();
    show_backups(ui, &undo::papeleras(&dir), &dir);
}

/// Shows what restoring a papelera would do.
pub fn show_restore_plan(ui: &AppWindow, j: &Journal, papelera: Option<PathBuf>) {
    let p = undo::restore_plan(j, &[]);
    ui.set_backup_title("Restaurar una copia".into());
    ui.set_backup_subtitle(
        format!(
            "Vuelve a dejar lo que se deshizo el {} (fotos de {} y {}).",
            j.created, j.before, j.after
        )
        .into(),
    );
    ui.set_backup_steps(p.todo.len() as i32);
    ui.set_backup_lines(ModelRc::new(VecModel::from(restore_lines(&p))));
    ui.set_backup_message("".into());
    state().borrow_mut().restore = papelera;
    ui.set_backup_view(1);
}

/// Shows how a restore went.
pub fn show_restore_outcome(ui: &AppWindow, o: &Outcome) {
    ui.set_backup_title("Copia restaurada".into());
    ui.set_backup_subtitle(outcome_summary(o).into());
    let mut lines = outcome_lines(o);
    if !o.skipped.is_empty() || !o.failed.is_empty() {
        lines.push(line(
            3,
            "Lo que quedó sin restaurar sigue en la copia: pulsa «Restaurar» otra vez para intentarlo.",
        ));
    }
    ui.set_backup_lines(ModelRc::new(VecModel::from(lines)));
    ui.set_backup_view(3);
}

fn start_restore(ui: &AppWindow, pap: PathBuf) {
    ui.set_page(3);
    match Journal::load(&pap) {
        Ok(j) if j.restored => {
            ui.set_backup_view(0);
            ui.set_backup_message("Esa copia ya se restauró.".into());
        }
        Ok(j) => show_restore_plan(ui, &j, Some(pap)),
        Err(e) => {
            ui.set_backup_view(0);
            ui.set_backup_message(format!("No se puede leer la copia: {e}").into());
        }
    }
}

fn confirm_restore(ui: &AppWindow) {
    if demo(ui, AppWindow::set_backup_message) {
        return;
    }
    let Some(pap) = state().borrow_mut().restore.take() else {
        return;
    };
    ui.set_backup_message("".into());
    ui.set_backup_title("Restaurando".into());
    ui.set_backup_subtitle("".into());
    ui.set_backup_view(2);
    start_ticker(ui, "Restaurando la copia…");
    let w = ui.as_weak();
    std::thread::spawn(move || {
        let result = run_restore(&pap);
        let _ = slint::invoke_from_event_loop(move || {
            state().borrow_mut().timer = None;
            let Some(ui) = w.upgrade() else { return };
            refresh_backups(&ui);
            match result {
                Ok(o) => show_restore_outcome(&ui, &o),
                Err(e) => {
                    ui.set_backup_view(0);
                    ui.set_backup_message(format!("No se pudo restaurar: {e}").into());
                }
            }
        });
    });
}

pub fn wire(ui: &AppWindow) {
    let w = ui.as_weak();
    ui.on_undo_start(move || {
        if let Some(ui) = w.upgrade() {
            ui.set_undo_include(false);
            build_plan(&ui);
        }
    });
    let w = ui.as_weak();
    ui.on_undo_include_changed(move || {
        if let Some(ui) = w.upgrade() {
            build_plan(&ui);
        }
    });
    let w = ui.as_weak();
    ui.on_undo_confirm(move || {
        if let Some(ui) = w.upgrade() {
            confirm_undo(&ui);
        }
    });
    let w = ui.as_weak();
    ui.on_undo_cancel(move || {
        if let Some(ui) = w.upgrade() {
            state().borrow_mut().plan = None;
            ui.set_message("".into());
            ui.set_undo_view(0);
        }
    });
    let w = ui.as_weak();
    ui.on_undo_restore(move || {
        let Some(ui) = w.upgrade() else { return };
        if demo(&ui, AppWindow::set_message) {
            return;
        }
        let pap = state().borrow().papelera.clone();
        if let Some(pap) = pap {
            refresh_backups(&ui);
            start_restore(&ui, pap);
        }
    });
    ui.on_open_papelera(move || {
        #[cfg(windows)]
        if let Some(pap) = state().borrow().papelera.clone()
            && !state().borrow().demo
        {
            crate::win::open(&pap);
        }
    });
    let w = ui.as_weak();
    ui.on_restore_start(move |i| {
        let Some(ui) = w.upgrade() else { return };
        let pap = state().borrow().backups.get(i as usize).cloned();
        if let Some(pap) = pap {
            start_restore(&ui, pap);
        }
    });
    let w = ui.as_weak();
    ui.on_restore_confirm(move || {
        if let Some(ui) = w.upgrade() {
            confirm_restore(&ui);
        }
    });
    let w = ui.as_weak();
    ui.on_restore_cancel(move || {
        if let Some(ui) = w.upgrade() {
            state().borrow_mut().restore = None;
            ui.set_backup_message("".into());
            ui.set_backup_view(0);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use soplon_core::undo::{Skipped, Step};

    fn skip(what: &str, why: &str) -> Skipped {
        Skipped {
            what: what.into(),
            why: why.into(),
        }
    }

    #[test]
    fn plan_lines_follow_the_cli() {
        let mut p = Plan {
            advice: vec!["Usa su desinstalador".into()],
            steps: vec![
                Step::DeleteTask {
                    task: "\\FooUpdate".into(),
                    file: String::new(),
                },
                Step::Quarantine {
                    path: "C:\\Users\\u\\AppData\\Roaming\\Foo".into(),
                    dir: true,
                    size: None,
                    admin: false,
                },
            ],
            lost: vec!["Archivo cambiado: C:\\x.dll".into()],
            ..Plan::default()
        };
        for n in 0..7 {
            p.skipped.push(skip(
                &format!("ruido {n}"),
                "es ruido (Windows u otro programa lo cambió solo); usa --sin-filtro para incluirlo",
            ));
        }
        let v = plan_lines(&p);
        let texts: Vec<(i32, &str, bool)> = v
            .iter()
            .map(|l| (l.kind, l.text.as_str(), l.admin))
            .collect();
        assert_eq!(texts[0], (5, "Usa su desinstalador", false));
        assert_eq!(texts[1], (0, "SE HARÁ (2)", false));
        assert!(texts[2].2);
        assert!(!texts[3].2);
        assert_eq!(texts[4], (0, "NO SE TOCARÁ (7)", false));
        assert_eq!(texts[9], (2, "ruido 4", false));
        assert_eq!(texts[10], (2, "… y 2 más", false));
        assert_eq!(
            texts[11],
            (
                3,
                "es ruido (Windows u otro programa lo cambió solo)",
                false
            )
        );
        assert_eq!(texts[12], (0, "NO SE PUEDE DESHACER (1)", false));
        assert_eq!(texts.len(), 14);
    }

    #[test]
    fn reasons_point_at_the_checkbox() {
        assert_eq!(
            why("clave que existía y se borró; para recrearla usa --incluir-cambios"),
            "clave que existía y se borró; para recrearla marca «Incluir cambios en claves que ya existían»"
        );
    }

    #[test]
    fn outcome_lines_list_each_group_with_reasons() {
        let o = Outcome {
            done: vec!["a".into()],
            skipped: vec![skip("b", "necesita permisos de administrador")],
            failed: vec![skip("c", "acceso denegado")],
        };
        let v = outcome_lines(&o);
        assert_eq!(v.len(), 6);
        assert_eq!(v[0].text, "HECHO (1)");
        assert_eq!(v[3].note, "necesita permisos de administrador");
        assert_eq!(v[5].kind, 7);
        assert_eq!(outcome_summary(&o), "Hecho: 1 · omitidos: 1 · con error: 1");
        assert_eq!(outcome_lines(&Outcome::default())[0].kind, 3);
    }
}
