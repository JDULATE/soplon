//! Manual updater for Soplón.
//!
//! Nothing here runs by itself: Soplón only goes online when the person asks
//! (the button in the app, `soplon actualiza` in the terminal). The steps are
//! [`check`], [`download_and_verify`] and [`install`]; [`cleanup_old`] is
//! local and removes what a previous update left behind.
//!
//! [`check`], [`download_and_verify`] and [`install`] block (network and
//! disk): a GUI must call them from a worker thread.

use std::path::{Path, PathBuf};

pub mod http;
mod install;
mod sha;
mod zip;

pub use http::Http;
pub use install::{
    EXES, Installed, check_writable, cleanup_old, cleanup_old_in, install, install_into, target_dir,
};

/// Where the latest release is asked for.
pub const LATEST_URL: &str = "https://api.github.com/repos/JDULATE/soplon/releases/latest";

/// Largest zip accepted.
pub const MAX_ZIP: u64 = 100 * 1024 * 1024;
/// Largest API answer or `.sha256` file accepted.
const MAX_SMALL: u64 = 1024 * 1024;

/// The message for an HTTP error, friendlier for the usual ones.
fn status_message(status: u32, url: &str) -> String {
    match status {
        403 | 429 => "GitHub limita cuántas veces se puede consultar sin cuenta; \
                      espera unos minutos y vuelve a intentarlo"
            .into(),
        404 => format!("GitHub no encontró {url}; puede que la versión se haya retirado"),
        500..=599 => {
            format!("GitHub tiene un problema ahora mismo (código {status}); prueba más tarde")
        }
        _ => format!("GitHub respondió con el código {status} al pedir {url}"),
    }
}

/// What can go wrong; the messages are meant for the person.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("no se pudo conectar con GitHub: {0}")]
    Network(String),
    #[error("{}", status_message(*status, url))]
    Status { status: u32, url: String },
    #[error("GitHub redirigió a una dirección no esperada ({0}); se cancela")]
    Redirect(String),
    #[error("la respuesta de GitHub no se entiende: {0}")]
    Answer(String),
    #[error("la versión {tag} no trae el archivo {name}")]
    MissingAsset { tag: String, name: String },
    #[error("{name} pasa de {limit_mb} MB; se cancela")]
    TooBig { name: String, limit_mb: u64 },
    #[error(
        "{name} no tiene el tamaño que dice GitHub ({expected} bytes, llegaron {got}); se cancela"
    )]
    WrongSize {
        name: String,
        expected: u64,
        got: u64,
    },
    #[error("el archivo .sha256 no se entiende: {0}")]
    BadChecksumFile(String),
    #[error("el archivo .sha256 es de «{found}» y no de «{expected}»; no se instala nada")]
    ChecksumName { expected: String, found: String },
    #[error(
        "la huella SHA-256 del zip no coincide (esperada {expected}, calculada {got}); no se instala nada"
    )]
    ChecksumMismatch { expected: String, got: String },
    #[error("no se pudo calcular la huella SHA-256: {0}")]
    Hash(String),
    #[error("el zip no es válido: {0}")]
    Zip(String),
    #[error("el zip trae una ruta peligrosa («{0}»); no se instala nada")]
    UnsafePath(String),
    #[error("el zip no trae {0}")]
    MissingFile(String),
    #[error(
        "no se puede escribir en {}. Si Soplón está en Archivos de programa, ejecútalo como administrador o cópialo a una carpeta tuya",
        .0.display()
    )]
    NotWritable(PathBuf),
    #[error("{what}: {err}")]
    Io {
        what: String,
        #[source]
        err: std::io::Error,
    },
}

impl Error {
    fn io(what: impl Into<String>, err: std::io::Error) -> Self {
        Error::Io {
            what: what.into(),
            err,
        }
    }
}

/// A file of a release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asset {
    pub name: String,
    pub url: String,
    pub size: u64,
}

/// A newer release than the running one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Release {
    /// The tag, such as `v0.2.0`.
    pub tag: String,
    /// The version without the `v`, such as `0.2.0`.
    pub version: String,
    /// The release notes (Markdown), possibly empty.
    pub notes: String,
    pub zip: Asset,
    pub sha256: Asset,
}

impl Release {
    /// The folder inside the zip, such as `soplon-v0.2.0-windows-x64`.
    pub fn folder(&self) -> String {
        format!("soplon-{}-windows-x64", self.tag)
    }
}

/// Asks GitHub for the latest release and returns it if it is newer than
/// `current` (such as `env!("CARGO_PKG_VERSION")`). Blocking; network.
pub fn check(current: &str) -> Result<Option<Release>, Error> {
    check_with(&http::default_client(current)?, current)
}

/// [`check`] with a given HTTP client.
pub fn check_with(http: &dyn Http, current: &str) -> Result<Option<Release>, Error> {
    let body = http.get(LATEST_URL, "application/vnd.github+json", MAX_SMALL)?;
    let latest = parse_latest(&body)?;
    newer(latest, current)
}

/// The fields of GitHub's answer that matter.
#[derive(serde::Deserialize)]
struct ApiRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<ApiAsset>,
}

#[derive(serde::Deserialize)]
struct ApiAsset {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: u64,
}

fn parse_latest(body: &[u8]) -> Result<ApiRelease, Error> {
    serde_json::from_slice(body).map_err(|e| Error::Answer(e.to_string()))
}

/// Turns GitHub's answer into a [`Release`] if it is a stable version newer
/// than `current`.
fn newer(latest: ApiRelease, current: &str) -> Result<Option<Release>, Error> {
    if latest.draft || latest.prerelease {
        return Ok(None);
    }
    let Some(theirs) = parse_version(&latest.tag_name) else {
        // A tag that is not a plain version (or a pre-release) is not offered.
        return Ok(None);
    };
    let ours = parse_version(current)
        .ok_or_else(|| Error::Answer(format!("la versión actual «{current}» no se entiende")))?;
    if theirs <= ours {
        return Ok(None);
    }
    let tag = latest.tag_name;
    let zip_name = format!("soplon-{tag}-windows-x64.zip");
    let sha_name = format!("{zip_name}.sha256");
    let zip = pick_asset(&latest.assets, &tag, &zip_name)?;
    let sha256 = pick_asset(&latest.assets, &tag, &sha_name)?;
    Ok(Some(Release {
        version: format!("{}.{}.{}", theirs.0, theirs.1, theirs.2),
        tag,
        notes: latest.body.unwrap_or_default(),
        zip,
        sha256,
    }))
}

/// The asset called exactly `name`.
fn pick_asset(assets: &[ApiAsset], tag: &str, name: &str) -> Result<Asset, Error> {
    assets
        .iter()
        .find(|a| a.name == name)
        .map(|a| Asset {
            name: a.name.clone(),
            url: a.browser_download_url.clone(),
            size: a.size,
        })
        .ok_or_else(|| Error::MissingAsset {
            tag: tag.to_owned(),
            name: name.to_owned(),
        })
}

/// Reads `1.2.3` or `v1.2.3` (build metadata after `+` is ignored). A
/// pre-release such as `1.2.3-beta` gives `None`.
pub fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let s = s.trim();
    let s = s.strip_prefix('v').unwrap_or(s);
    let s = s.split('+').next()?;
    if s.contains('-') {
        return None;
    }
    let mut parts = s.split('.');
    let mut next = || -> Option<u64> {
        let p = parts.next()?;
        if p.is_empty() || !p.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        p.parse().ok()
    };
    let v = (next()?, next()?, next()?);
    parts.next().is_none().then_some(v)
}

/// The downloaded and verified zip.
#[derive(Debug, Clone)]
pub struct Downloaded {
    pub zip: PathBuf,
}

/// Downloads the zip and its `.sha256` into `dir`, and checks that the
/// `.sha256` names this zip and that the zip's SHA-256 matches it. On any
/// mismatch the zip is deleted and an error returned. Blocking; network.
pub fn download_and_verify(release: &Release, dir: &Path) -> Result<Downloaded, Error> {
    let current = env!("CARGO_PKG_VERSION");
    download_and_verify_with(&http::default_client(current)?, release, dir)
}

/// [`download_and_verify`] with a given HTTP client.
pub fn download_and_verify_with(
    http: &dyn Http,
    release: &Release,
    dir: &Path,
) -> Result<Downloaded, Error> {
    let sums = fetch(http, &release.sha256, MAX_SMALL)?;
    let (expected, named) = sha::parse_file(&sums)?;
    if named != release.zip.name {
        return Err(Error::ChecksumName {
            expected: release.zip.name.clone(),
            found: named,
        });
    }
    let zip = fetch(http, &release.zip, MAX_ZIP)?;
    let got = sha::hex(&sha::sha256(&zip)?);
    if got != expected {
        return Err(Error::ChecksumMismatch { expected, got });
    }
    std::fs::create_dir_all(dir)
        .map_err(|e| Error::io(format!("no se pudo crear {}", dir.display()), e))?;
    let path = dir.join(&release.zip.name);
    std::fs::write(&path, &zip)
        .map_err(|e| Error::io(format!("no se pudo guardar {}", path.display()), e))?;
    Ok(Downloaded { zip: path })
}

/// Downloads one asset, checking its size against what GitHub announced.
fn fetch(http: &dyn Http, asset: &Asset, limit: u64) -> Result<Vec<u8>, Error> {
    if asset.size > limit {
        return Err(Error::TooBig {
            name: asset.name.clone(),
            limit_mb: limit / (1024 * 1024),
        });
    }
    let data = http.get(&asset.url, "application/octet-stream", limit)?;
    if asset.size != 0 && data.len() as u64 != asset.size {
        return Err(Error::WrongSize {
            name: asset.name.clone(),
            expected: asset.size,
            got: data.len() as u64,
        });
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::HashMap;

    #[test]
    fn rate_limit_has_a_friendly_message() {
        let e = Error::Status {
            status: 429,
            url: "https://api.github.com/x".into(),
        };
        assert!(e.to_string().contains("espera unos minutos"), "{e}");
        let e = Error::Status {
            status: 418,
            url: "u".into(),
        };
        assert!(e.to_string().contains("418"), "{e}");
    }

    #[test]
    fn versions_compare_as_numbers() {
        assert!(parse_version("0.10.0") > parse_version("0.9.0"));
        assert!(parse_version("v1.0.0") > parse_version("0.99.99"));
        assert!(parse_version("0.1.10") > parse_version("0.1.9"));
        assert_eq!(parse_version("v0.2.0"), Some((0, 2, 0)));
        assert_eq!(parse_version("0.2.0+build.5"), Some((0, 2, 0)));
        assert_eq!(parse_version("0.2.0-beta.1"), None);
        assert_eq!(parse_version("0.2"), None);
        assert_eq!(parse_version("0.2.0.1"), None);
        assert_eq!(parse_version("0.x.0"), None);
        assert_eq!(parse_version("0.+1.0"), None);
    }

    fn api(tag: &str, assets: &[&str]) -> String {
        let assets: Vec<String> = assets
            .iter()
            .map(|n| {
                format!(
                    r#"{{"name":"{n}","browser_download_url":"https://github.com/JDULATE/soplon/releases/download/{tag}/{n}","size":0}}"#
                )
            })
            .collect();
        format!(
            r#"{{"tag_name":"{tag}","draft":false,"prerelease":false,"body":"Notas","assets":[{}]}}"#,
            assets.join(",")
        )
    }

    fn full(tag: &str) -> String {
        api(
            tag,
            &[
                "otra-cosa.zip",
                &format!("soplon-{tag}-windows-x64.zip"),
                &format!("soplon-{tag}-windows-x64.zip.sha256"),
            ],
        )
    }

    fn release_of(body: &str, current: &str) -> Result<Option<Release>, Error> {
        newer(parse_latest(body.as_bytes())?, current)
    }

    #[test]
    fn picks_the_right_assets() {
        let r = release_of(&full("v0.10.0"), "0.9.3").unwrap().unwrap();
        assert_eq!(r.version, "0.10.0");
        assert_eq!(r.notes, "Notas");
        assert_eq!(r.zip.name, "soplon-v0.10.0-windows-x64.zip");
        assert_eq!(r.sha256.name, "soplon-v0.10.0-windows-x64.zip.sha256");
        assert!(
            r.zip
                .url
                .ends_with("/v0.10.0/soplon-v0.10.0-windows-x64.zip")
        );
        assert_eq!(r.folder(), "soplon-v0.10.0-windows-x64");
    }

    #[test]
    fn same_or_older_is_up_to_date() {
        assert!(release_of(&full("v0.1.0"), "0.1.0").unwrap().is_none());
        assert!(release_of(&full("v0.1.0"), "0.2.0").unwrap().is_none());
    }

    #[test]
    fn prereleases_and_drafts_are_ignored() {
        assert!(release_of(&full("v0.3.0-rc.1"), "0.1.0").unwrap().is_none());
        let draft = full("v0.3.0").replace(r#""draft":false"#, r#""draft":true"#);
        assert!(release_of(&draft, "0.1.0").unwrap().is_none());
        let pre = full("v0.3.0").replace(r#""prerelease":false"#, r#""prerelease":true"#);
        assert!(release_of(&pre, "0.1.0").unwrap().is_none());
    }

    #[test]
    fn missing_asset_is_an_error() {
        let body = api("v0.2.0", &["soplon-v0.2.0-windows-x64.zip"]);
        let err = release_of(&body, "0.1.0").unwrap_err();
        assert!(matches!(err, Error::MissingAsset { .. }), "{err}");
        assert!(release_of("no es json", "0.1.0").is_err());
    }

    /// Answers from a table instead of the internet.
    struct Fake {
        files: HashMap<String, Vec<u8>>,
        asked: RefCell<Vec<String>>,
    }

    impl Http for Fake {
        fn get(&self, url: &str, _accept: &str, limit: u64) -> Result<Vec<u8>, Error> {
            self.asked.borrow_mut().push(url.to_owned());
            let data = self.files.get(url).cloned().ok_or(Error::Status {
                status: 404,
                url: url.to_owned(),
            })?;
            if data.len() as u64 > limit {
                return Err(Error::TooBig {
                    name: url.to_owned(),
                    limit_mb: limit,
                });
            }
            Ok(data)
        }
    }

    fn fake_release(zip: &[u8], sums: &str) -> (Fake, Release) {
        let body = full("v0.2.0");
        let r = release_of(&body, "0.1.0").unwrap().unwrap();
        let mut files = HashMap::new();
        files.insert(LATEST_URL.to_owned(), body.into_bytes());
        files.insert(r.zip.url.clone(), zip.to_vec());
        files.insert(r.sha256.url.clone(), sums.as_bytes().to_vec());
        (
            Fake {
                files,
                asked: RefCell::new(Vec::new()),
            },
            r,
        )
    }

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("soplon-update-test-{name}"));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn check_goes_through_the_client() {
        let (fake, _) = fake_release(b"", "");
        let r = check_with(&fake, "0.1.0").unwrap().unwrap();
        assert_eq!(r.tag, "v0.2.0");
        assert_eq!(*fake.asked.borrow(), vec![LATEST_URL.to_owned()]);
    }

    #[cfg(windows)]
    #[test]
    fn download_verifies_the_checksum() {
        let zip = b"contenido del zip";
        let hash = sha::hex(&sha::sha256(zip).unwrap());
        let (fake, r) = fake_release(zip, &format!("{hash}  soplon-v0.2.0-windows-x64.zip\n"));
        let dir = temp("ok");
        let d = download_and_verify_with(&fake, &r, &dir).unwrap();
        assert_eq!(std::fs::read(&d.zip).unwrap(), zip);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn download_rejects_a_wrong_checksum() {
        let zip = b"contenido del zip";
        let wrong = "0".repeat(64);
        let (fake, r) = fake_release(zip, &format!("{wrong}  soplon-v0.2.0-windows-x64.zip\n"));
        let dir = temp("mal");
        let err = download_and_verify_with(&fake, &r, &dir).unwrap_err();
        assert!(matches!(err, Error::ChecksumMismatch { .. }), "{err}");
        assert!(!dir.join(&r.zip.name).exists());
    }

    #[test]
    fn download_rejects_a_checksum_of_another_file() {
        let wrong = "0".repeat(64);
        let (fake, r) = fake_release(b"x", &format!("{wrong}  otro.zip\n"));
        let err = download_and_verify_with(&fake, &r, &temp("nombre")).unwrap_err();
        assert!(matches!(err, Error::ChecksumName { .. }), "{err}");
        // The zip is not even downloaded.
        assert_eq!(fake.asked.borrow().len(), 1);
    }

    #[test]
    fn download_rejects_a_size_mismatch_and_huge_files() {
        let hash = "0".repeat(64);
        let (fake, mut r) = fake_release(b"abc", &format!("{hash}  soplon-v0.2.0-windows-x64.zip"));
        r.zip.size = 10;
        let err = download_and_verify_with(&fake, &r, &temp("talla")).unwrap_err();
        assert!(matches!(err, Error::WrongSize { .. }), "{err}");
        r.zip.size = MAX_ZIP + 1;
        let err = download_and_verify_with(&fake, &r, &temp("talla")).unwrap_err();
        assert!(matches!(err, Error::TooBig { .. }), "{err}");
    }
}

/// Downloads and verifies the real latest release into a temporary folder,
/// installing nothing: `cargo test -p soplon-update -- --ignored real_download`
#[cfg(all(test, windows))]
#[test]
#[ignore]
fn real_download() {
    let release = check("0.0.1").unwrap().expect("hay una versión publicada");
    let dir = std::env::temp_dir().join("soplon-update-test-real");
    let _ = std::fs::remove_dir_all(&dir);
    let d = download_and_verify(&release, &dir).unwrap();
    assert!(std::fs::metadata(&d.zip).unwrap().len() > 1_000_000);
    let _ = std::fs::remove_dir_all(&dir);
}
