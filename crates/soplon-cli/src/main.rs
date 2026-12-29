//! `soplon`: the command line.

use soplon_core::Meta;
use soplon_core::Records;
use soplon_core::filter::Filter;
use soplon_core::report::{self, Item, Report};
use soplon_core::store::{self, Photo};
use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::ExitCode;

mod undo;
mod update;

const HELP: &str = "\
Soplón — te cuenta qué le hizo un programa a tu Windows

Uso:
  soplon vigila [-- programa [args…]]   Foto antes, instalas (o lo ejecuta), foto después e informe
  soplon foto [nombre]                   Toma una foto del sistema y la guarda
  soplon fotos                           Lista las fotos guardadas
  soplon compara <antes> [<después>]     Compara dos fotos (sin <después>, con el sistema ahora)
  soplon borra <foto>… | --todas         Borra fotos guardadas
  soplon deshacer <antes> <después>      Deshace lo que instaló el programa entre las dos fotos
  soplon restaura <papelera>|ultima      Vuelve a dejar lo que se deshizo (--excluir <texto>)
  soplon papeleras                       Lista las copias de seguridad de cada deshacer
  soplon actualiza [--comprobar] [--si]  Busca en GitHub una versión nueva y la instala

Opciones del informe:
  --todo        Muestra todos los cambios (si no, hasta 10 por categoría)
  --ruido       Muestra también lo que parece ruido (cambios que Windows y otras apps hacen solos)
  --sin-filtro  No aplica ninguna regla de ruido
  --html <archivo>  Guarda también el informe como página HTML
  --json        Escribe el informe en JSON (cada cambio lleva \"noise\": true o false)

Reglas de ruido propias: %LOCALAPPDATA%\\soplon\\ruido.txt (una por línea:
«ruido <patrón>» para ocultar, «mostrar <patrón>» para no ocultar nunca).

Opciones de deshacer y restaura:
  --simular  Solo enseña lo que haría
  --si       No pregunta (para scripts)
  --todo     (deshacer) Enseña entera la lista de lo que no se toca
  --incluir-cambios  (deshacer) Devuelve también valores cambiados o borrados en
                     claves que ya existían, y recrea claves borradas
  --excluir <texto>  (restaura) Deja fuera lo que contenga ese texto; se puede repetir

Restaura solo devuelve lo que sigue como lo dejó el deshacer: lo que cambió
después no se toca. Si queda algo, se puede volver a ejecutar.

Soplón solo se conecta a internet con «soplon actualiza» (o el botón de la app):
--comprobar solo dice si hay versión nueva; sin él, la descarga, comprueba su
SHA-256 y cambia los ejecutables, después de preguntar (salvo con --si).

Una foto se nombra por su ruta, su nombre (como 20261227-103105-antes) o «ultima».
Las fotos se guardan en %LOCALAPPDATA%\\soplon\\fotos.
Como administrador se ven también las tareas programadas y algunas claves protegidas.";

struct Flags {
    all: bool,
    json: bool,
    /// Show noise items as well.
    noise: bool,
    /// Apply no noise rules at all.
    unfiltered: bool,
    html: Option<PathBuf>,
}

fn main() -> ExitCode {
    // Leftovers of a previous update; local, no network.
    soplon_update::cleanup_old();
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // Everything after "--" belongs to the program being watched.
    let program: Vec<String> = match args.iter().position(|a| a == "--") {
        Some(i) => {
            let rest = args.split_off(i);
            rest[1..].to_vec()
        }
        None => Vec::new(),
    };
    let html = match take_value(&mut args, "--html") {
        Ok(v) => v.map(PathBuf::from),
        Err(e) => {
            eprintln!("soplon: {e}");
            return ExitCode::FAILURE;
        }
    };
    let flags = Flags {
        all: take_flag(&mut args, "--todo"),
        json: take_flag(&mut args, "--json"),
        noise: take_flag(&mut args, "--ruido"),
        unfiltered: take_flag(&mut args, "--sin-filtro"),
        html,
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
        Some("deshacer") => {
            noise_filter(flags.unfiltered).and_then(|f| undo::deshacer(&args[1..], &f, flags.all))
        }
        Some("restaura") => undo::restaura(&args[1..]),
        Some("papeleras") => undo::papeleras(),
        Some("actualiza") => update::actualiza(&args[1..]),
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

/// Removes `flag <value>` from the arguments and returns the value.
fn take_value(args: &mut Vec<String>, flag: &str) -> Result<Option<String>, String> {
    let Some(i) = args.iter().position(|a| a == flag) else {
        return Ok(None);
    };
    if i + 1 >= args.len() {
        return Err(format!(
            "{flag} necesita un archivo, como {flag} informe.html"
        ));
    }
    let v = args.remove(i + 1);
    args.remove(i);
    Ok(Some(v))
}

fn take_flag(args: &mut Vec<String>, flag: &str) -> bool {
    let before = args.len();
    args.retain(|a| a != flag);
    args.len() != before
}

fn dir() -> PathBuf {
    store::default_dir()
}

/// Takes a photo of the system into `path`.
#[cfg(windows)]
fn snapshot(path: &std::path::Path) -> Result<Meta, String> {
    soplon_core::collect::take(&soplon_core::collect::Options::default(), path)
        .map_err(|e| e.to_string())
}

#[cfg(not(windows))]
fn snapshot(_: &std::path::Path) -> Result<Meta, String> {
    Err("solo funciona en Windows".into())
}

#[cfg(windows)]
fn now() -> String {
    soplon_core::collect::local_time()
}

#[cfg(not(windows))]
fn now() -> String {
    String::new()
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
fn photo(label: Option<&str>) -> Result<Photo, String> {
    let path = dir().join(store::file_name(&now(), label));
    shoot(&path)?;
    eprintln!("  {}", path.display());
    Photo::open(&path).map_err(|e| e.to_string())
}

/// Takes a photo into `path`, saying how it went.
fn shoot(path: &std::path::Path) -> Result<Meta, String> {
    eprint!("Tomando la foto…");
    let _ = std::io::stderr().flush();
    let meta = snapshot(path)?;
    let bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    eprintln!(
        " lista en {:.1} s: {} claves, {} valores y {} archivos y carpetas ({}).",
        meta.millis as f64 / 1000.0,
        thousands(meta.keys),
        thousands(meta.values),
        thousands(meta.files),
        report::size(bytes),
    );
    Ok(meta)
}

fn watch(program: &[String], flags: &Flags) -> Result<(), String> {
    warn_admin();
    let before = photo(Some("antes"))?;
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
    let after = photo(Some("despues"))?;
    let r = make_report(&before, &after, flags)?;
    print_report(&r, flags);
    Ok(())
}

fn list() -> Result<(), String> {
    let photos = store::list(&dir());
    if photos.is_empty() {
        println!("No hay fotos guardadas. Toma una con: soplon foto");
        return Ok(());
    }
    println!(
        "{:<34} {:<19} {:>9} {:>11} {:>9}",
        "FOTO", "TOMADA", "CLAVES", "ARCHIVOS", "TAMAÑO"
    );
    for p in &photos {
        let name = p.file_stem().and_then(|s| s.to_str()).unwrap_or("?");
        match Photo::open(p) {
            Ok(ph) => println!(
                "{name:<34} {:<19} {:>9} {:>11} {:>9}",
                ph.meta.taken,
                thousands(ph.meta.keys),
                thousands(ph.meta.files),
                report::size(ph.size()),
            ),
            Err(e) => println!("{name:<34} (no se puede leer: {e})"),
        }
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
    let before = Photo::open(&resolve(first)?).map_err(|e| e.to_string())?;
    let after = match args.get(1) {
        Some(second) => Photo::open(&resolve(second)?).map_err(|e| e.to_string())?,
        None => {
            warn_admin();
            // A temporary photo, in the temp folder that photos leave out.
            let tmp =
                std::env::temp_dir().join(format!("soplon-ahora-{}.snap", std::process::id()));
            let taken = shoot(&tmp).and_then(|_| Photo::open(&tmp).map_err(|e| e.to_string()));
            let report = taken.and_then(|now| make_report(&before, &now, flags));
            let _ = std::fs::remove_file(&tmp);
            print_report(&report?, flags);
            return Ok(());
        }
    };
    let r = make_report(&before, &after, flags)?;
    print_report(&r, flags);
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

/// The user's own noise rules: %LOCALAPPDATA%\soplon\ruido.txt.
fn rules_file() -> PathBuf {
    let photos = dir();
    photos
        .parent()
        .map_or(photos.clone(), PathBuf::from)
        .join("ruido.txt")
}

/// The built-in noise rules plus the user's own, or none with --sin-filtro.
fn noise_filter(unfiltered: bool) -> Result<Filter, String> {
    if unfiltered {
        Ok(Filter::none())
    } else {
        Filter::with_user_file(&rules_file())
    }
}

fn make_report(before: &dyn Records, after: &dyn Records, flags: &Flags) -> Result<Report, String> {
    report::build_with(before, after, &noise_filter(flags.unfiltered)?).map_err(|e| e.to_string())
}

fn print_report(r: &Report, flags: &Flags) {
    if let Some(path) = &flags.html {
        match std::fs::write(path, soplon_core::html::render(r)) {
            Ok(()) => eprintln!("Informe HTML guardado en {}", path.display()),
            Err(e) => eprintln!("soplon: no se pudo guardar {}: {e}", path.display()),
        }
    }
    if flags.json {
        println!(
            "{}",
            serde_json::to_string_pretty(r).expect("a report serializes")
        );
        return;
    }
    let out = &mut std::io::stdout().lock();
    let _ = render(out, r, flags.all, flags.noise);
}

fn render(out: &mut impl Write, r: &Report, all: bool, noise: bool) -> std::io::Result<()> {
    writeln!(out)?;
    writeln!(out, "Soplón · cambios entre {} y {}", r.before, r.after)?;
    let shown = r.shown().count();
    let hidden = r.hidden();
    if shown == 0 && (hidden == 0 || !noise) {
        writeln!(out, "\nNo cambió nada en lo que Soplón vigila.")?;
        if hidden > 0 {
            writeln!(out, "{}", hidden_line(hidden))?;
        }
        return Ok(());
    }
    if shown > 0 {
        let cats = r.categories();
        let summary: Vec<String> = cats
            .iter()
            .map(|c| format!("{} {}", r.count(*c), c.title().to_lowercase()))
            .collect();
        writeln!(
            out,
            "{}: {}",
            report::count(shown, "cambio", "cambios"),
            summary.join(" · ")
        )?;
    }
    if hidden > 0 && !noise {
        writeln!(out, "{}", hidden_line(hidden))?;
    }
    if !r.admin {
        writeln!(
            out,
            "(Sin administrador: las tareas programadas no se compararon.)"
        )?;
    }
    for c in r.categories() {
        let items: Vec<&Item> = r.shown().filter(|i| i.category == c).collect();
        let mark = if c.important() { "■" } else { "□" };
        section(
            out,
            &format!("{mark} {}", c.title().to_uppercase()),
            &items,
            all,
        )?;
    }
    if noise && hidden > 0 {
        let items: Vec<&Item> = r.items.iter().filter(|i| i.noise).collect();
        section(
            out,
            "· RUIDO (cambios que Windows y otras apps hacen solos)",
            &items,
            all,
        )?;
    }
    Ok(())
}

fn hidden_line(hidden: usize) -> String {
    format!(
        "{} como ruido (usa --ruido para verlos).",
        report::count(hidden, "cambio oculto", "cambios ocultos")
    )
}

fn section(out: &mut impl Write, title: &str, items: &[&Item], all: bool) -> std::io::Result<()> {
    writeln!(out)?;
    writeln!(out, "{title} ({})", items.len())?;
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
    Ok(())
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
    fn a_flag_value_is_taken_out() {
        let mut a: Vec<String> = ["compara", "--html", "r.html", "x"]
            .map(String::from)
            .to_vec();
        assert_eq!(take_value(&mut a, "--html"), Ok(Some("r.html".into())));
        assert_eq!(a, ["compara", "x"]);
        assert_eq!(take_value(&mut a, "--html"), Ok(None));
        let mut b: Vec<String> = vec!["compara".into(), "--html".into()];
        assert!(take_value(&mut b, "--html").is_err());
    }

    #[test]
    fn thousands_use_dots() {
        assert_eq!(thousands(7), "7");
        assert_eq!(thousands(1234), "1.234");
        assert_eq!(thousands(1234567), "1.234.567");
    }
}
