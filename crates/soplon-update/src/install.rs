//! Putting the new executables in place of the running ones.
//!
//! Windows does not let a running program be overwritten, but it does let it
//! be renamed: each `X.exe` becomes `X.exe.old`, the new one takes its name,
//! and the `.old` files are removed at the next start ([`cleanup_old`]).

use crate::{Downloaded, Error, MAX_ZIP, Release, zip};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// The executables an update replaces.
pub const EXES: [&str; 2] = ["soplon.exe", "soplon-app.exe"];

/// What [`install`] did.
#[derive(Debug, Clone)]
pub struct Installed {
    /// The folder the executables were put in.
    pub dir: PathBuf,
    /// The version installed, such as `0.2.0`.
    pub version: String,
}

/// The folder of the running executable, where an update goes.
pub fn target_dir() -> Result<PathBuf, Error> {
    let exe = std::env::current_exe().map_err(|e| Error::io("no se sabe dónde está Soplón", e))?;
    exe.parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| Error::io("no se sabe dónde está Soplón", ErrorKind::NotFound.into()))
}

/// Fails with [`Error::NotWritable`] if files cannot be created in `dir`.
/// Worth calling before downloading anything.
pub fn check_writable(dir: &Path) -> Result<(), Error> {
    let probe = dir.join(".soplon-prueba-escritura");
    match std::fs::write(&probe, b"") {
        Ok(()) => {
            let _ = std::fs::remove_file(&probe);
            Ok(())
        }
        Err(e) if e.kind() == ErrorKind::PermissionDenied => {
            Err(Error::NotWritable(dir.to_path_buf()))
        }
        Err(e) => Err(Error::io(
            format!("no se puede escribir en {}", dir.display()),
            e,
        )),
    }
}

/// Installs a downloaded release next to the running executable. Blocking;
/// local disk only. The new version runs the next time Soplón is opened.
pub fn install(release: &Release, downloaded: &Downloaded) -> Result<Installed, Error> {
    let dir = target_dir()?;
    install_into(&downloaded.zip, &release.folder(), &dir)?;
    Ok(Installed {
        dir,
        version: release.version.clone(),
    })
}

/// Takes [`EXES`] from `folder/` inside the zip and puts them in `dir`,
/// keeping the current ones as `.old`. On any failure, `dir` is left as it was.
pub fn install_into(zip_path: &Path, folder: &str, dir: &Path) -> Result<(), Error> {
    let data = std::fs::read(zip_path)
        .map_err(|e| Error::io(format!("no se pudo leer {}", zip_path.display()), e))?;
    let entries = zip::entries(&data)?;
    let mut new = Vec::with_capacity(EXES.len());
    for exe in EXES {
        let want = format!("{folder}/{exe}");
        let entry = entries
            .iter()
            .find(|e| e.name == want)
            .ok_or_else(|| Error::MissingFile(want.clone()))?;
        let bytes = zip::read(&data, entry, MAX_ZIP)?;
        if !bytes.starts_with(b"MZ") {
            return Err(Error::Zip(format!("{want} no es un ejecutable")));
        }
        new.push((exe, bytes));
    }
    drop(data);

    // Write every new file first, so a full disk fails before touching anything.
    let staged = staged_paths(dir);
    for ((_, bytes), path) in new.iter().zip(&staged) {
        if let Err(e) = std::fs::write(path, bytes) {
            remove_all(&staged);
            return Err(write_error(dir, path, e));
        }
    }
    drop(new);

    let mut done: Vec<Step> = Vec::new();
    for (exe, path) in EXES.iter().zip(&staged) {
        if let Err(e) = swap(dir, exe, path, &mut done) {
            roll_back(&done);
            remove_all(&staged);
            return Err(e);
        }
    }
    Ok(())
}

/// One thing [`swap`] did, to undo it.
enum Step {
    /// `current` was renamed to `old`.
    Kept { current: PathBuf, old: PathBuf },
    /// The new file was put at this path.
    Placed(PathBuf),
}

fn swap(dir: &Path, exe: &str, staged: &Path, done: &mut Vec<Step>) -> Result<(), Error> {
    let current = dir.join(exe);
    let old = dir.join(format!("{exe}.old"));
    match std::fs::remove_file(&old) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => {
            return Err(Error::io(
                format!(
                    "no se pudo borrar {} (¿sigue abierta una versión anterior? Ciérrala y vuelve a probar)",
                    old.display()
                ),
                e,
            ));
        }
    }
    if current.exists() {
        std::fs::rename(&current, &old).map_err(|e| write_error(dir, &current, e))?;
        done.push(Step::Kept {
            current: current.clone(),
            old,
        });
    }
    std::fs::rename(staged, &current).map_err(|e| write_error(dir, &current, e))?;
    done.push(Step::Placed(current));
    Ok(())
}

fn roll_back(done: &[Step]) {
    for step in done.iter().rev() {
        match step {
            Step::Placed(path) => {
                let _ = std::fs::remove_file(path);
            }
            Step::Kept { current, old } => {
                let _ = std::fs::rename(old, current);
            }
        }
    }
}

fn write_error(dir: &Path, path: &Path, e: std::io::Error) -> Error {
    if e.kind() == ErrorKind::PermissionDenied {
        Error::NotWritable(dir.to_path_buf())
    } else {
        Error::io(format!("no se pudo escribir {}", path.display()), e)
    }
}

fn staged_paths(dir: &Path) -> Vec<PathBuf> {
    EXES.iter().map(|e| dir.join(format!("{e}.new"))).collect()
}

fn remove_all(paths: &[PathBuf]) {
    for p in paths {
        let _ = std::fs::remove_file(p);
    }
}

/// Removes the `.old` (and stray `.new`) files a previous update left next to
/// the running executable. Local, quick and silent; returns how many it
/// removed. Call it at startup.
pub fn cleanup_old() -> usize {
    target_dir().map(|d| cleanup_old_in(&d)).unwrap_or(0)
}

/// [`cleanup_old`] in a given folder.
pub fn cleanup_old_in(dir: &Path) -> usize {
    let mut removed = 0;
    for exe in EXES {
        for ext in ["old", "new"] {
            // A `.old` of a program still running cannot be removed; next time.
            if std::fs::remove_file(dir.join(format!("{exe}.{ext}"))).is_ok() {
                removed += 1;
            }
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::zip::build;

    const FOLDER: &str = "soplon-v0.2.0-windows-x64";

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("soplon-install-test-{name}"));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn release_zip(dir: &Path, files: &[(&str, &[u8])]) -> PathBuf {
        let path = dir.join("r.zip");
        std::fs::write(&path, build::zip(files, true)).unwrap();
        path
    }

    fn good_zip(dir: &Path) -> PathBuf {
        release_zip(
            dir,
            &[
                (&format!("{FOLDER}/LICENSE"), b"MIT"),
                (&format!("{FOLDER}/soplon.exe"), b"MZ nuevo cli"),
                (&format!("{FOLDER}/soplon-app.exe"), b"MZ nueva app"),
            ],
        )
    }

    fn read(p: PathBuf) -> Vec<u8> {
        std::fs::read(p).unwrap()
    }

    #[test]
    fn replaces_and_keeps_old_copies() {
        let base = temp("ok");
        let bin = base.join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::fs::write(bin.join("soplon.exe"), b"MZ viejo cli").unwrap();
        std::fs::write(bin.join("soplon-app.exe"), b"MZ vieja app").unwrap();
        let z = good_zip(&base);
        install_into(&z, FOLDER, &bin).unwrap();
        assert_eq!(read(bin.join("soplon.exe")), b"MZ nuevo cli");
        assert_eq!(read(bin.join("soplon-app.exe")), b"MZ nueva app");
        assert_eq!(read(bin.join("soplon.exe.old")), b"MZ viejo cli");
        assert_eq!(read(bin.join("soplon-app.exe.old")), b"MZ vieja app");
        assert!(!bin.join("LICENSE").exists());
        assert!(!bin.join("soplon.exe.new").exists());
        assert_eq!(cleanup_old_in(&bin), 2);
        assert!(!bin.join("soplon.exe.old").exists());
        assert_eq!(cleanup_old_in(&bin), 0);
        // A second update over the first works too.
        install_into(&z, FOLDER, &bin).unwrap();
        assert_eq!(read(bin.join("soplon.exe.old")), b"MZ nuevo cli");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn rolls_back_when_a_step_fails() {
        let base = temp("vuelta");
        let bin = base.join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::fs::write(bin.join("soplon.exe"), b"MZ viejo cli").unwrap();
        std::fs::write(bin.join("soplon-app.exe"), b"MZ vieja app").unwrap();
        // A folder where the app's .old should go cannot be removed: the
        // second swap fails after the first has been done.
        std::fs::create_dir_all(bin.join("soplon-app.exe.old").join("x")).unwrap();
        let z = good_zip(&base);
        assert!(install_into(&z, FOLDER, &bin).is_err());
        assert_eq!(read(bin.join("soplon.exe")), b"MZ viejo cli");
        assert_eq!(read(bin.join("soplon-app.exe")), b"MZ vieja app");
        assert!(!bin.join("soplon.exe.old").exists());
        assert!(!bin.join("soplon.exe.new").exists());
        assert!(!bin.join("soplon-app.exe.new").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn works_in_an_empty_folder() {
        let base = temp("vacia");
        let bin = base.join("bin");
        std::fs::create_dir(&bin).unwrap();
        install_into(&good_zip(&base), FOLDER, &bin).unwrap();
        assert_eq!(read(bin.join("soplon.exe")), b"MZ nuevo cli");
        assert!(!bin.join("soplon.exe.old").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn takes_only_the_expected_folder() {
        let base = temp("carpeta");
        let bin = base.join("bin");
        std::fs::create_dir(&bin).unwrap();
        std::fs::write(bin.join("soplon.exe"), b"MZ viejo cli").unwrap();
        let z = release_zip(
            &base,
            &[
                ("otra/soplon.exe", b"MZ intruso"),
                ("soplon-app.exe", b"MZ intrusa"),
                (&format!("{FOLDER}/soplon.exe"), b"MZ nuevo cli"),
            ],
        );
        let err = install_into(&z, FOLDER, &bin).unwrap_err();
        assert!(matches!(err, Error::MissingFile(_)), "{err}");
        assert_eq!(read(bin.join("soplon.exe")), b"MZ viejo cli");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn refuses_traversal_and_non_executables() {
        let base = temp("trampa");
        let bin = base.join("bin");
        std::fs::create_dir(&bin).unwrap();
        let z = release_zip(
            &base,
            &[
                (&format!("{FOLDER}/soplon.exe"), b"MZ nuevo cli"),
                (&format!("{FOLDER}/soplon-app.exe"), b"MZ nueva app"),
                (&format!("{FOLDER}/../../soplon.exe"), b"MZ malo"),
            ],
        );
        let err = install_into(&z, FOLDER, &bin).unwrap_err();
        assert!(matches!(err, Error::UnsafePath(_)), "{err}");
        assert!(!bin.join("soplon.exe").exists());
        let z = release_zip(
            &base,
            &[
                (&format!("{FOLDER}/soplon.exe"), b"no soy un exe"),
                (&format!("{FOLDER}/soplon-app.exe"), b"MZ nueva app"),
            ],
        );
        assert!(install_into(&z, FOLDER, &bin).is_err());
        assert!(!bin.join("soplon.exe").exists());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn writable_check() {
        let base = temp("escribir");
        check_writable(&base).unwrap();
        assert!(check_writable(&base.join("no-existe")).is_err());
        let _ = std::fs::remove_dir_all(&base);
    }
}

/// Installs a real release zip into a temporary folder:
/// `SOPLON_ZIP=ruta\soplon-v0.1.0-windows-x64.zip cargo test -p soplon-update -- --ignored`
#[cfg(test)]
#[test]
#[ignore]
fn real_release_zip() {
    let zip = PathBuf::from(std::env::var("SOPLON_ZIP").expect("SOPLON_ZIP"));
    let name = zip.file_name().unwrap().to_string_lossy().into_owned();
    let folder = name.strip_suffix(".zip").unwrap();
    let dir = std::env::temp_dir().join("soplon-install-test-real");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    install_into(&zip, folder, &dir).unwrap();
    for exe in EXES {
        assert!(std::fs::metadata(dir.join(exe)).unwrap().len() > 100_000);
    }
    let _ = std::fs::remove_dir_all(&dir);
}
