//! `soplon`: the command line.

use soplon_core::report::{self, Report};
use soplon_core::{Snapshot, store};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;

const HELP: &str = "\
Soplón — te cuenta qué le hizo un programa a tu Windows

Uso:
  soplon vigila [-- programa [args…]]   Foto antes, instalas (o lo ejecuta), foto después e informe
  soplon foto [nombre]                   Toma una foto del sistema y la guarda
  soplon fotos                           Lista las fotos guardadas
  soplon compara <antes> [<después>]     Compara dos fotos (sin <después>, con el sistema ahora)
  soplon borra <foto>… | --todas         Borra fotos guardadas

Opciones del informe:
  --todo    Muestra todos los cambios (si no, hasta 10 por categoría)
  --json    Escribe el informe en JSON

Una foto se nombra por su ruta, su nombre (como 20261227-103105-antes) o «ultima».
Las fotos se guardan en %LOCALAPPDATA%\\soplon\\fotos.
Como administrador se ven también las tareas programadas y algunas claves protegidas.";

struct Flags {
    all: bool,
    json: bool,
}

fn main() -> ExitCode {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // Everything after "--" belongs to the program being watched.
    let program: Vec<String> = match args.iter().position(|a| a == "--") {
        Some(i) => {
            let rest = args.split_off(i);
            rest[1..].to_vec()
        }
        None => Vec::new(),
    };
    let flags = Flags {
        all: take_flag(&mut args, "--todo"),
        json: take_flag(&mut args, "--json"),
    };
    let result = match args.first().map(String::as_str) {
        None | Some("-h" | "--help" | "ayuda") => {
            println!("{HELP}");
            Ok(())
        }
        Some("-V" | "--version") => {
            println!("soplon {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some("vigila") => watch(&program, &flags),
        Some("foto") => photo(args.get(1).map(String::as_str)).map(|_| ()),
        Some("fotos") => list(),
        Some("compara") => compare(&args[1..], &flags),
        Some("borra") => remove(&args[1..]),
        Some(other) => Err(format!(
            "no conozco la orden «{other}». Prueba: soplon --help"
        )),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("soplon: {e}");
            ExitCode::FAILURE
        }
    }
}

fn take_flag(args: &mut Vec<String>, flag: &str) -> bool {
    let before = args.len();
    args.retain(|a| a != flag);
    args.len() != before
}

fn dir() -> PathBuf {
    store::default_dir()
}

#[cfg(windows)]
fn snapshot() -> Snapshot {
    soplon_core::collect::take(&soplon_core::collect::Options::default())
}

#[cfg(not(windows))]
fn snapshot() -> Snapshot {
    eprintln!("soplon: solo funciona en Windows");
    std::process::exit(1);
}

#[cfg(windows)]
fn admin() -> bool {
    soplon_core::collect::is_admin()
}

#[cfg(not(windows))]
fn admin() -> bool {
    false
}

fn warn_admin() {
    if !admin() {
        eprintln!(
            "Aviso: sin permisos de administrador no se ven las tareas programadas ni algunas claves.\n\
             Para un informe completo, abre la terminal como administrador.\n"
        );
    }
}

/// Takes and saves a photo, saying what it holds.
fn photo(label: Option<&str>) -> Result<(Snapshot, PathBuf), String> {
    eprint!("Tomando la foto…");
    let _ = std::io::stderr().flush();
    let snap = snapshot();
    let path = dir().join(store::file_name(&snap.taken, label));
    let bytes = store::save(&snap, &path).map_err(|e| e.to_string())?;
    eprintln!(
        " lista en {:.1} s: {} claves, {} valores y {} archivos y carpetas ({}).",
        snap.millis as f64 / 1000.0,
        thousands(snap.reg.len()),
        thousands(snap.values()),
        thousands(snap.files.len()),
        report::size(bytes),
    );
    eprintln!("  {}", path.display());
    Ok((snap, path))
}

fn watch(program: &[String], flags: &Flags) -> Result<(), String> {
    warn_admin();
    let (before, _) = photo(Some("antes"))?;
    if let Some((cmd, args)) = program.split_first() {
        eprintln!("\nEjecutando {cmd}…");
        let status = std::process::Command::new(cmd)
            .args(args)
            .status()
            .map_err(|e| format!("no se pudo ejecutar {cmd}: {e}"))?;
        eprintln!("El programa terminó ({status}).");
        eprintln!("Si dejó otra ventana del instalador abierta, termínala y luego pulsa Enter.");
    } else {
        eprintln!("\nInstala o cambia lo que quieras. Cuando termine, pulsa Enter.");
    }
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|e| e.to_string())?;
    let (after, _) = photo(Some("despues"))?;
    print_report(&report::build(&before, &after), flags);
    Ok(())
}

fn list() -> Result<(), String> {
    let photos = store::list(&dir());
    if photos.is_empty() {
        println!("No hay fotos guardadas. Toma una con: soplon foto");
        return Ok(());
    }
    for p in &photos {
        let size = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        let name = p.file_stem().and_then(|s| s.to_str()).unwrap_or("?");
        println!("{name:<40} {:>9}", report::size(size));
    }
    println!("\n{} fotos en {}", photos.len(), dir().display());
    Ok(())
}

/// Finds a photo by path, name, part of a name, or "ultima".
fn resolve(arg: &str) -> Result<PathBuf, String> {
    let as_path = PathBuf::from(arg);
    if as_path.is_file() {
        return Ok(as_path);
    }
    let photos = store::list(&dir());
    if matches!(arg, "ultima" | "última") {
        return photos
            .last()
            .cloned()
            .ok_or_else(|| "no hay fotos guardadas".to_string());
    }
    let stem = |p: &PathBuf| {
        p.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string()
    };
    if let Some(p) = photos.iter().find(|p| stem(p) == arg) {
        return Ok(p.clone());
    }
    let hits: Vec<&PathBuf> = photos.iter().filter(|p| stem(p).contains(arg)).collect();
    match hits.as_slice() {
        [one] => Ok((*one).clone()),
        [] => Err(format!(
            "no encuentro la foto «{arg}». Mira las que hay con: soplon fotos"
        )),
        many => Err(format!(
            "«{arg}» coincide con {} fotos: {}",
            many.len(),
            many.iter().map(|p| stem(p)).collect::<Vec<_>>().join(", ")
        )),
    }
}

fn compare(args: &[String], flags: &Flags) -> Result<(), String> {
    let Some(first) = args.first() else {
        return Err("falta la foto de antes. Uso: soplon compara <antes> [<después>]".into());
    };
    let before = store::load(&resolve(first)?).map_err(|e| e.to_string())?;
    let after = match args.get(1) {
        Some(second) => store::load(&resolve(second)?).map_err(|e| e.to_string())?,
        None => {
            warn_admin();
            eprint!("Tomando una foto del sistema ahora…");
            let s = snapshot();
            eprintln!(" lista en {:.1} s.", s.millis as f64 / 1000.0);
            s
        }
    };
    print_report(&report::build(&before, &after), flags);
    Ok(())
}

fn remove(args: &[String]) -> Result<(), String> {
    let targets: Vec<PathBuf> = if args.iter().any(|a| a == "--todas") {
        store::list(&dir())
    } else if args.is_empty() {
        return Err("di qué foto borrar, o --todas".into());
    } else {
        args.iter().map(|a| resolve(a)).collect::<Result<_, _>>()?
    };
    for p in &targets {
        std::fs::remove_file(p).map_err(|e| format!("{}: {e}", p.display()))?;
        println!("Borrada {}", p.display());
    }
    if targets.is_empty() {
        println!("No había fotos que borrar.");
    }
    Ok(())
}

const PER_CATEGORY: usize = 10;

fn print_report(r: &Report, flags: &Flags) {
    if flags.json {
        println!(
            "{}",
            serde_json::to_string_pretty(r).expect("a report serializes")
        );
        return;
    }
    let out = &mut std::io::stdout().lock();
    let _ = render(out, r, flags.all);
}

fn render(out: &mut impl Write, r: &Report, all: bool) -> std::io::Result<()> {
    writeln!(out)?;
    writeln!(out, "Soplón · cambios entre {} y {}", r.before, r.after)?;
    if r.items.is_empty() {
        writeln!(out, "\nNo cambió nada en lo que Soplón vigila.")?;
        return Ok(());
    }
    let cats = r.categories();
    let summary: Vec<String> = cats
        .iter()
        .map(|c| format!("{} {}", r.count(*c), c.title().to_lowercase()))
        .collect();
    writeln!(out, "{} cambios: {}", r.items.len(), summary.join(" · "))?;
    if !r.admin {
        writeln!(
            out,
            "(Sin administrador: las tareas programadas no se compararon.)"
        )?;
    }
    for c in cats {
        let items: Vec<_> = r.items.iter().filter(|i| i.category == c).collect();
        writeln!(out)?;
        let mark = if c.important() { "■" } else { "□" };
        writeln!(out, "{mark} {} ({})", c.title().to_uppercase(), items.len())?;
        let shown = if all {
            items.len()
        } else {
            items.len().min(PER_CATEGORY)
        };
        for i in &items[..shown] {
            writeln!(out, "  {} {}", i.kind.sign(), i.summary)?;
            for d in &i.details {
                writeln!(out, "      {d}")?;
            }
        }
        if shown < items.len() {
            writeln!(
                out,
                "  … y {} más (usa --todo para verlos)",
                items.len() - shown
            )?;
        }
    }
    Ok(())
}

fn thousands(n: usize) -> String {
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
    fn thousands_use_dots() {
        assert_eq!(thousands(7), "7");
        assert_eq!(thousands(1234), "1.234");
        assert_eq!(thousands(1234567), "1.234.567");
    }
}
