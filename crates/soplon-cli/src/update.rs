//! `soplon actualiza`: the only command that goes online, and only when run.

const USAGE: &str = "Uso: soplon actualiza [--comprobar] [--si]";

pub fn actualiza(args: &[String]) -> Result<(), String> {
    let mut args = args.to_vec();
    let only_check = crate::take_flag(&mut args, "--comprobar");
    let yes = crate::take_flag(&mut args, "--si");
    if let Some(other) = args.first() {
        return Err(format!("no conozco «{other}». {USAGE}"));
    }
    let current = env!("CARGO_PKG_VERSION");
    eprintln!("Preguntando a GitHub por la última versión…");
    let Some(release) = soplon_update::check(current).map_err(|e| e.to_string())? else {
        println!("Soplón v{current} está al día.");
        return Ok(());
    };
    println!(
        "Hay una versión nueva: v{} (tienes v{current}).",
        release.version
    );
    let notes = release.notes.trim();
    if !notes.is_empty() {
        println!("\n{notes}\n");
    }
    if only_check {
        println!("Para instalarla: soplon actualiza");
        return Ok(());
    }

    let dir = soplon_update::target_dir().map_err(|e| e.to_string())?;
    // Before downloading anything, so a read-only folder is said at once.
    soplon_update::check_writable(&dir).map_err(|e| e.to_string())?;
    println!(
        "Se descargará {} ({:.1} MB) de GitHub, se comprobará su huella SHA-256 y se cambiarán {} en\n  {}\n\
         Las versiones actuales quedan como .old y se borran al volver a abrir Soplón.",
        release.zip.name,
        release.zip.size as f64 / (1024.0 * 1024.0),
        soplon_update::EXES.join(" y "),
        dir.display()
    );
    if !yes && !crate::undo::confirm("¿Actualizar?")? {
        println!("No se ha cambiado nada.");
        return Ok(());
    }

    let tmp = std::env::temp_dir().join("soplon-actualiza");
    let result = (|| {
        eprintln!("Descargando…");
        let downloaded =
            soplon_update::download_and_verify(&release, &tmp).map_err(|e| e.to_string())?;
        eprintln!("Huella SHA-256 correcta. Instalando…");
        soplon_update::install(&release, &downloaded).map_err(|e| e.to_string())
    })();
    let _ = std::fs::remove_dir_all(&tmp);
    let installed = result?;
    println!(
        "Actualizado a v{}. Vuelve a abrir Soplón.",
        installed.version
    );
    Ok(())
}
