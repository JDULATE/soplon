//! `soplon deshacer`, `soplon restaura` and `soplon papeleras`.

use soplon_core::filter::Filter;
use soplon_core::store::Photo;
use soplon_core::undo::{self, Journal, Outcome, Plan};
use std::io::{BufRead, Write};
use std::path::PathBuf;

/// `--si` skips the question (for scripts); `--simular` only shows the plan.
fn options(args: &mut Vec<String>) -> (bool, bool) {
    (
        crate::take_flag(args, "--si"),
        crate::take_flag(args, "--simular"),
    )
}

pub(crate) fn confirm(question: &str) -> Result<bool, String> {
    print!("{question} Escribe «si» para continuar: ");
    let _ = std::io::stdout().flush();
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    Ok(matches!(line.trim().to_lowercase().as_str(), "si" | "sí"))
}

pub fn deshacer(args: &[String], filter: &Filter, all: bool) -> Result<(), String> {
    let mut args = args.to_vec();
    let (yes, simulate) = options(&mut args);
    let incluir = crate::take_flag(&mut args, "--incluir-cambios");
    let [first, second] = args.as_slice() else {
        return Err(
            "hacen falta las dos fotos, la de antes y la de después. Uso: soplon deshacer <antes> <después> [--incluir-cambios] [--simular] [--si]"
                .into(),
        );
    };
    let before = Photo::open(&crate::resolve(first)?).map_err(|e| e.to_string())?;
    let after = Photo::open(&crate::resolve(second)?).map_err(|e| e.to_string())?;
    plan_and_run(&before, &after, filter, incluir, all, yes, simulate)
}

fn plan_and_run(
    before: &Photo,
    after: &Photo,
    filter: &Filter,
    incluir: bool,
    all: bool,
    yes: bool,
    simulate: bool,
) -> Result<(), String> {
    let plan =
        undo::plan_with_options(before, after, filter, incluir).map_err(|e| e.to_string())?;
    show_plan(&plan, all);
    if plan.steps.is_empty() {
        println!("\nNo hay nada que deshacer.");
        return Ok(());
    }
    if simulate {
        println!("\nSimulación: no se ha cambiado nada.");
        return Ok(());
    }
    if !yes && !confirm(&format!("\n¿Deshacer estos {} cambios?", plan.steps.len()))? {
        println!("No se ha cambiado nada.");
        return Ok(());
    }
    run(&plan)
}

#[cfg(windows)]
fn run(plan: &Plan) -> Result<(), String> {
    let now = soplon_core::collect::local_time();
    let pap = undo::default_dir().join(undo::folder_name(&now));
    let mut sys = undo::win::WinSystem::new();
    let out = undo::execute(plan, &mut sys, &pap, &now).map_err(|e| e.to_string())?;
    show_outcome(&out);
    println!("\nCopia de seguridad en {}", pap.display());
    if !out.done.is_empty() {
        println!(
            "Para volver a dejarlo como estaba: soplon restaura {}",
            pap.file_name().and_then(|n| n.to_str()).unwrap_or("ultima")
        );
    }
    Ok(())
}

#[cfg(not(windows))]
fn run(_: &Plan) -> Result<(), String> {
    Err("solo funciona en Windows".into())
}

/// How many skipped items of each reason the plan lists without `--todo`.
const SKIPPED_SHOWN: usize = 5;

fn show_plan(p: &Plan, all: bool) {
    println!(
        "\nSoplón · deshacer los cambios entre {} y {}",
        p.before, p.after
    );
    for a in &p.advice {
        println!("\n! {a}");
    }
    println!("\nSE HARÁ ({})", p.steps.len());
    for s in &p.steps {
        let admin = if s.needs_admin() { "  [admin]" } else { "" };
        println!("  • {}{admin}", s.describe());
    }
    if !p.skipped.is_empty() {
        println!("\nNO SE TOCARÁ ({})", p.skipped.len());
        // Grouped by reason: noise alone can be thousands of cache files.
        let mut reasons: Vec<&str> = Vec::new();
        for s in &p.skipped {
            if !reasons.contains(&s.why.as_str()) {
                reasons.push(&s.why);
            }
        }
        for why in reasons {
            let same: Vec<_> = p.skipped.iter().filter(|s| s.why == why).collect();
            let shown = if all {
                same.len()
            } else {
                same.len().min(SKIPPED_SHOWN)
            };
            for s in &same[..shown] {
                println!("  - {}", s.what);
            }
            if shown < same.len() {
                println!("  … y {} más", same.len() - shown);
            }
            println!("      {why}");
        }
        if !all && p.skipped.len() > SKIPPED_SHOWN {
            println!("  (--todo enseña la lista entera)");
        }
    }
    if !p.lost.is_empty() {
        println!("\nNO SE PUEDE DESHACER ({})", p.lost.len());
        for l in &p.lost {
            println!("  × {l}");
        }
    }
}

fn show_outcome(o: &Outcome) {
    println!();
    for d in &o.done {
        println!("  ✓ {d}");
    }
    for s in &o.skipped {
        println!("  - {} — {}", s.what, s.why);
    }
    for f in &o.failed {
        println!("  ✗ {} — {}", f.what, f.why);
    }
    println!(
        "\nHecho: {} · omitidos: {} · con error: {}",
        o.done.len(),
        o.skipped.len(),
        o.failed.len()
    );
}

fn find(arg: &str) -> Result<PathBuf, String> {
    let as_path = PathBuf::from(arg);
    if as_path.join(undo::JOURNAL).is_file() {
        return Ok(as_path);
    }
    let all = undo::list(&undo::default_dir());
    if matches!(arg, "ultima" | "última") {
        return all
            .last()
            .cloned()
            .ok_or_else(|| "no hay papeleras".to_string());
    }
    all.into_iter()
        .find(|p| p.file_name().and_then(|n| n.to_str()) == Some(arg))
        .ok_or_else(|| {
            format!("no encuentro la papelera «{arg}». Mira las que hay con: soplon papeleras")
        })
}

/// Takes every `--excluir <texto>` out of `args`.
fn take_excluir(args: &mut Vec<String>) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    while let Some(i) = args.iter().position(|a| a == "--excluir") {
        args.remove(i);
        if i >= args.len() {
            return Err("--excluir necesita un texto".into());
        }
        out.push(args.remove(i));
    }
    Ok(out)
}

pub fn restaura(args: &[String]) -> Result<(), String> {
    let mut args = args.to_vec();
    let (yes, simulate) = options(&mut args);
    let exclude = take_excluir(&mut args)?;
    let Some(arg) = args.first() else {
        return Err("di qué papelera restaurar (o «ultima»). Uso: soplon restaura <papelera> [--excluir <texto>]… [--simular] [--si]".into());
    };
    let pap = find(arg)?;
    let j = Journal::load(&pap).map_err(|e| e.to_string())?;
    if j.restored {
        println!("Esa papelera ya se restauró.");
        return Ok(());
    }
    println!(
        "\nSoplón · volver a dejar lo que se deshizo el {}",
        j.created
    );
    let low: Vec<String> = exclude.iter().map(|e| e.to_lowercase()).collect();
    let excluded = |what: &str| {
        let w = what.to_lowercase();
        low.iter().any(|e| w.contains(e))
    };
    let pending: Vec<_> = j.done.iter().rev().filter(|d| !d.restored).collect();
    let already = j.done.len() - pending.len();
    let (out, todo): (Vec<&undo::Done>, Vec<&undo::Done>) =
        pending.into_iter().partition(|d| excluded(&d.what));
    if already > 0 {
        println!("\nYa restaurado antes: {already}");
    }
    println!(
        "\nSE HARÁ ({}), si cada cosa sigue como la dejó el deshacer",
        todo.len()
    );
    for d in &todo {
        println!("  • Revertir: {}", d.what);
    }
    if !out.is_empty() {
        println!("\nNO SE TOCARÁ ({}), excluido con --excluir", out.len());
        for d in &out {
            println!("  • {}", d.what);
        }
    }
    if simulate || todo.is_empty() {
        println!("\nNo se ha cambiado nada.");
        return Ok(());
    }
    if !yes && !confirm("\n¿Restaurar?")? {
        println!("No se ha cambiado nada.");
        return Ok(());
    }
    restore(&pap, &exclude)
}

#[cfg(windows)]
fn restore(pap: &std::path::Path, exclude: &[String]) -> Result<(), String> {
    let mut sys = undo::win::WinSystem::new();
    let out = undo::restore_with(pap, &mut sys, exclude).map_err(|e| e.to_string())?;
    show_outcome(&out);
    if !out.skipped.is_empty() || !out.failed.is_empty() {
        println!(
            "\nLo que quedó sin restaurar sigue en la papelera: vuelve a ejecutar «soplon restaura» para intentarlo otra vez."
        );
    }
    Ok(())
}

#[cfg(not(windows))]
fn restore(_: &std::path::Path, _: &[String]) -> Result<(), String> {
    Err("solo funciona en Windows".into())
}

pub fn papeleras() -> Result<(), String> {
    let all = undo::list(&undo::default_dir());
    if all.is_empty() {
        println!("No hay papeleras: todavía no se ha deshecho nada.");
        return Ok(());
    }
    for p in &all {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("?");
        match Journal::load(p) {
            Ok(j) => println!(
                "{name:<20} {:>3} cambios deshechos{}",
                j.done.len(),
                if j.restored { " · restaurada" } else { "" }
            ),
            Err(e) => println!("{name:<20} (no se puede leer: {e})"),
        }
    }
    println!(
        "\n{} papeleras en {}",
        all.len(),
        undo::default_dir().display()
    );
    Ok(())
}
