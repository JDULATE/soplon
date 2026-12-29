//! Telling apart what a program did from what Windows, browsers and other
//! running apps change by themselves ("ruido").
//!
//! Rules are plain text, one per line, so the built-in list and the user's
//! own file read the same way:
//!
//! ```text
//! # comentario
//! ruido    %LOCALAPPDATA%\**\User Data\**\GPUCache
//! ruido    HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\UserAssist
//! ruido    HKCU\Software\Foo @ Last*        (solo valores cuyo nombre encaja)
//! mostrar  %APPDATA%\MiApp\logs              (nunca es ruido, gana a todo)
//! ```
//!
//! A pattern covers the path it names and everything under it. Segments are
//! separated by `\`; `*` and `?` match inside one segment and `**` matches any
//! number of segments. Matching ignores case. Folder placeholders
//! (`%LOCALAPPDATA%`, `%APPDATA%`, `%PROGRAMDATA%`, `%PROGRAMFILES%`,
//! `%PROGRAMFILES(X86)%`, `%USERPROFILE%`, `%SYSTEMROOT%`) are taken from the
//! photos themselves, so a rule never names a user's own folders.
//!
//! The filter is applied when a report is built, never when a photo is taken:
//! photos keep everything, and a better rule explains old photos too.
//!
//! Some changes are never noise, whatever the rules say: anything about
//! services and drivers, startup entries, scheduled tasks, firewall rules,
//! installed programs, Program Files and shortcuts.

use crate::diff::Change;
use crate::model::{Meta, RootKind, parent};
use crate::report::Category;

/// The built-in rules, from idle photo pairs on real machines.
pub const BUILTIN: &str = include_str!("ruido.txt");

#[derive(Debug, Clone, PartialEq, Eq)]
enum Seg {
    /// `**`: any number of segments, none included.
    Any,
    /// A lowercased segment glob.
    Glob(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Rule {
    noise: bool,
    /// The pattern as written (placeholders unexpanded).
    pattern: String,
    /// Lowercased value-name glob, for registry rules written with `@`.
    name: Option<String>,
}

/// A set of rules, built-in and from the user.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Filter {
    rules: Vec<Rule>,
}

/// The user's own noise rules: `ruido.txt` next to the photos folder.
pub fn user_file() -> std::path::PathBuf {
    let photos = crate::store::default_dir();
    photos
        .parent()
        .map_or(photos.clone(), std::path::Path::to_path_buf)
        .join("ruido.txt")
}

impl Filter {
    /// No rules: nothing is noise.
    pub fn none() -> Filter {
        Filter::default()
    }

    /// The built-in rules.
    pub fn builtin() -> Filter {
        Filter::parse(BUILTIN).expect("the built-in rules parse")
    }

    /// Parses rules. Errors name the line, counted from 1.
    pub fn parse(text: &str) -> Result<Filter, String> {
        let mut rules = Vec::new();
        for (n, line) in text.lines().enumerate() {
            let line = line.split_once('#').map_or(line, |(l, _)| l).trim();
            if line.is_empty() {
                continue;
            }
            let (word, rest) = line
                .split_once(char::is_whitespace)
                .ok_or_else(|| format!("línea {}: falta el patrón tras «{line}»", n + 1))?;
            let noise = match word.to_lowercase().as_str() {
                "ruido" => true,
                "mostrar" => false,
                other => {
                    return Err(format!(
                        "línea {}: «{other}» no es una orden; usa «ruido» o «mostrar»",
                        n + 1
                    ));
                }
            };
            let (pattern, name) = match rest.split_once(" @ ") {
                Some((p, v)) => (p.trim(), Some(v.trim().to_lowercase())),
                None => (rest.trim(), None),
            };
            if pattern.is_empty() {
                return Err(format!("línea {}: falta el patrón", n + 1));
            }
            rules.push(Rule {
                noise,
                pattern: pattern.trim_end_matches('\\').to_string(),
                name,
            });
        }
        Ok(Filter { rules })
    }

    /// Adds `other`'s rules after these ones.
    pub fn extend(&mut self, other: Filter) {
        self.rules.extend(other.rules);
    }

    pub fn len(&self) -> usize {
        self.rules.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// The built-in rules plus the user's file, when it exists.
    pub fn with_user_file(path: &std::path::Path) -> Result<Filter, String> {
        let mut f = Filter::builtin();
        match std::fs::read_to_string(path) {
            Ok(text) => {
                f.extend(Filter::parse(&text).map_err(|e| format!("{}: {e}", path.display()))?)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("{}: {e}", path.display())),
        }
        Ok(f)
    }

    /// The built-in rules plus the user's own in [`user_file`]: what the
    /// CLI and the app use unless told not to filter.
    pub fn user() -> Result<Filter, String> {
        Filter::with_user_file(&user_file())
    }

    /// Resolves placeholders against the folders of the photos compared.
    pub fn bind<'a>(&'a self, metas: &[&Meta]) -> Bound<'a> {
        let places = places(metas);
        let rules = self
            .rules
            .iter()
            .filter_map(|r| {
                let path = expand(&r.pattern, &places)?;
                Some(BoundRule {
                    rule: r,
                    segs: segments(&path),
                })
            })
            .collect();
        Bound { rules }
    }
}

struct BoundRule<'a> {
    rule: &'a Rule,
    segs: Vec<Seg>,
}

/// Rules ready to test paths of one comparison.
pub struct Bound<'a> {
    rules: Vec<BoundRule<'a>>,
}

impl Bound<'_> {
    /// Whether a change is noise. `mostrar` rules win over `ruido` rules,
    /// and protected categories are never noise.
    pub fn is_noise(&self, change: &Change, category: Category) -> bool {
        if protected(category) {
            return false;
        }
        let path: Vec<String> = change.path().split('\\').map(str::to_lowercase).collect();
        let path: Vec<&str> = path.iter().map(String::as_str).collect();
        let name = change.name().to_lowercase();
        let mut noise = false;
        for r in &self.rules {
            if let Some(n) = &r.rule.name {
                let is_value = matches!(
                    change,
                    Change::ValueAdded { .. }
                        | Change::ValueRemoved { .. }
                        | Change::ValueChanged { .. }
                );
                if !is_value || !glob(n, &name) {
                    continue;
                }
            }
            if covers(&r.segs, &path) {
                if !r.rule.noise {
                    return false;
                }
                noise = true;
            }
        }
        noise
    }
}

/// Categories whose changes always reach the report.
pub fn protected(c: Category) -> bool {
    matches!(
        c,
        Category::Services
            | Category::Startup
            | Category::Tasks
            | Category::Firewall
            | Category::Programs
            | Category::ProgramFiles
            | Category::Shortcuts
    )
}

fn places(metas: &[&Meta]) -> Vec<(&'static str, String)> {
    let mut out: Vec<(&'static str, String)> = Vec::new();
    let mut put = |name: &'static str, path: String| {
        if !out.iter().any(|(n, _)| *n == name) {
            out.push((name, path));
        }
    };
    for m in metas {
        for r in &m.file_roots {
            match r.kind {
                RootKind::LocalAppData => put("%LOCALAPPDATA%", r.path.clone()),
                RootKind::RoamingAppData => {
                    put("%APPDATA%", r.path.clone());
                    // ...\Users\name\AppData\Roaming
                    if let Some(profile) = parent(&r.path).and_then(parent) {
                        put("%USERPROFILE%", profile.to_string());
                    }
                }
                RootKind::ProgramData => put("%PROGRAMDATA%", r.path.clone()),
                RootKind::ProgramFiles => put("%PROGRAMFILES%", r.path.clone()),
                RootKind::ProgramFilesX86 => put("%PROGRAMFILES(X86)%", r.path.clone()),
                RootKind::System32 => {
                    if let Some(win) = parent(&r.path) {
                        put("%SYSTEMROOT%", win.to_string());
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// Replaces a leading placeholder; `None` when the photos lack that folder.
fn expand(pattern: &str, places: &[(&'static str, String)]) -> Option<String> {
    if !pattern.starts_with('%') {
        return Some(pattern.to_string());
    }
    let end = pattern[1..].find('%')? + 2;
    let (ph, rest) = pattern.split_at(end);
    let place = places.iter().find(|(n, _)| n.eq_ignore_ascii_case(ph))?;
    Some(format!("{}{rest}", place.1))
}

fn segments(path: &str) -> Vec<Seg> {
    path.split('\\')
        .filter(|s| !s.is_empty())
        .map(|s| {
            if s == "**" {
                Seg::Any
            } else {
                Seg::Glob(s.to_lowercase())
            }
        })
        .collect()
}

/// Whether the pattern matches `path` or one of its ancestors.
fn covers(pat: &[Seg], path: &[&str]) -> bool {
    match pat.split_first() {
        None => true,
        Some((Seg::Any, rest)) => (0..=path.len()).any(|i| covers(rest, &path[i..])),
        Some((Seg::Glob(g), rest)) => match path.split_first() {
            Some((first, tail)) => glob(g, first) && covers(rest, tail),
            None => false,
        },
    }
}

/// `*` and `?` glob over one (lowercased) segment.
fn glob(pat: &str, s: &str) -> bool {
    let p: Vec<char> = pat.chars().collect();
    let s: Vec<char> = s.chars().collect();
    let (mut pi, mut si) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while si < s.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == s[si]) {
            pi += 1;
            si += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = si;
            pi += 1;
        } else if let Some(st) = star {
            pi = st + 1;
            mark += 1;
            si = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Root, Value};

    #[test]
    fn the_user_file_sits_next_to_the_photos_folder() {
        let f = user_file();
        assert_eq!(f.file_name().unwrap(), "ruido.txt");
        assert_eq!(f.parent(), crate::store::default_dir().parent());
    }

    fn meta() -> Meta {
        let root = |kind, path: &str, shallow| Root {
            kind,
            path: path.into(),
            shallow,
        };
        Meta {
            file_roots: vec![
                root(
                    RootKind::LocalAppData,
                    "C:\\Users\\u\\AppData\\Local",
                    false,
                ),
                root(
                    RootKind::RoamingAppData,
                    "C:\\Users\\u\\AppData\\Roaming",
                    false,
                ),
                root(RootKind::ProgramData, "C:\\ProgramData", false),
                root(RootKind::System32, "C:\\Windows\\System32", true),
            ],
            ..Meta::default()
        }
    }

    fn file(path: &str) -> Change {
        Change::FileChanged {
            path: path.into(),
            before: 1,
            after: 2,
        }
    }

    fn value(key: &str, name: &str) -> Change {
        Change::ValueChanged {
            key: key.into(),
            name: name.into(),
            before: Value::dword(1),
            after: Value::dword(2),
        }
    }

    #[test]
    fn globs_match_inside_one_segment() {
        assert!(glob("*.log", "debug.log"));
        assert!(glob("log", "log"));
        assert!(!glob("*.log", "debug.log.old"));
        assert!(glob("*.log*", "debug.log.old"));
        assert!(glob("manifest-??????", "manifest-000123"));
        assert!(glob("*", ""));
        assert!(!glob("a*b", "ac"));
    }

    #[test]
    fn a_pattern_covers_its_path_and_everything_under_it() {
        let p = segments("c:\\x\\**\\cache");
        assert!(covers(&p, &["c:", "x", "cache"]));
        assert!(covers(&p, &["c:", "x", "a", "b", "cache", "f_0001"]));
        assert!(!covers(&p, &["c:", "x", "cachefoo"]));
        assert!(!covers(&p, &["c:", "y", "cache"]));
        assert!(!covers(&segments("c:\\x\\y"), &["c:", "x"]));
    }

    #[test]
    fn placeholders_come_from_the_photos() {
        let f = Filter::parse("ruido %LOCALAPPDATA%\\**\\GPUCache\nruido %USERPROFILE%\\NTUSER.DAT*\nruido %SYSTEMROOT%\\System32\\*.log").unwrap();
        let m = meta();
        let b = f.bind(&[&m]);
        assert!(b.is_noise(&file("C:\\Users\\u\\AppData\\Local\\BraveSoftware\\Brave-Browser\\User Data\\Default\\GPUCache\\data_1"), Category::UserData));
        assert!(b.is_noise(&file("C:\\Users\\u\\NTUSER.DAT.LOG1"), Category::Files));
        assert!(b.is_noise(
            &file("C:\\WINDOWS\\system32\\setupact.log"),
            Category::System
        ));
        assert!(!b.is_noise(
            &file("C:\\Users\\u\\AppData\\Roaming\\Foo\\GPUCache\\x"),
            Category::UserData
        ));
        // A placeholder the photos lack disables the rule instead of guessing.
        let f = Filter::parse("ruido %PROGRAMFILES%\\x").unwrap();
        assert_eq!(f.bind(&[&m]).rules.len(), 0);
    }

    #[test]
    fn value_name_rules_only_hide_matching_values() {
        let f = Filter::parse("ruido HKCU\\Software\\Foo @ Last*").unwrap();
        let m = meta();
        let b = f.bind(&[&m]);
        assert!(b.is_noise(&value("HKCU\\Software\\Foo", "LastRun"), Category::Registry));
        assert!(b.is_noise(
            &value("HKCU\\Software\\Foo\\Sub", "lastseen"),
            Category::Registry
        ));
        assert!(!b.is_noise(&value("HKCU\\Software\\Foo", "Path"), Category::Registry));
        let key = Change::KeyAdded {
            path: "HKCU\\Software\\Foo\\New".into(),
            keys: 0,
            values: 0,
            own: vec![],
        };
        assert!(!b.is_noise(&key, Category::Registry));
    }

    #[test]
    fn show_rules_win_over_noise_rules() {
        let f = Filter::parse("ruido %APPDATA%\\**\\logs\nmostrar %APPDATA%\\MiApp").unwrap();
        let m = meta();
        let b = f.bind(&[&m]);
        assert!(b.is_noise(
            &file("C:\\Users\\u\\AppData\\Roaming\\Otra\\logs\\a.txt"),
            Category::UserData
        ));
        assert!(!b.is_noise(
            &file("C:\\Users\\u\\AppData\\Roaming\\MiApp\\logs\\a.txt"),
            Category::UserData
        ));
    }

    #[test]
    fn protected_categories_are_never_noise() {
        let f = Filter::parse("ruido **").unwrap();
        let m = meta();
        let b = f.bind(&[&m]);
        let c = value(
            "HKLM\\SYSTEM\\CurrentControlSet\\Services\\Foo",
            "ImagePath",
        );
        for cat in [
            Category::Services,
            Category::Startup,
            Category::Tasks,
            Category::Firewall,
            Category::Programs,
            Category::ProgramFiles,
            Category::Shortcuts,
        ] {
            assert!(!b.is_noise(&c, cat), "{cat:?}");
        }
        assert!(b.is_noise(&c, Category::Registry));
    }

    #[test]
    fn bad_lines_are_reported_with_their_number() {
        assert_eq!(Filter::parse("# solo comentario\n\n").unwrap().len(), 0);
        let e = Filter::parse("ruido a\nesconde b").unwrap_err();
        assert!(e.starts_with("línea 2:"), "{e}");
        assert!(Filter::parse("ruido").unwrap_err().starts_with("línea 1:"));
    }

    #[test]
    fn the_noise_seen_after_a_real_undo_is_builtin() {
        let f = Filter::builtin();
        let m = meta();
        let b = f.bind(&[&m]);
        for (key, name) in [
            (
                "HKCU\\Software\\Microsoft\\IdentityCRL\\Immersive\\production\\Token",
                "x",
            ),
            (
                "HKLM\\SOFTWARE\\Microsoft\\IdentityCRL\\StoredIdentities",
                "x",
            ),
            (
                "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\AAD\\Storage\\https://login.microsoftonline.com",
                "x",
            ),
            (
                "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\TokenBroker\\Cache",
                "x",
            ),
            (
                "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\IrisService\\Cache",
                "x",
            ),
            (
                "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\AppListBackup",
                "x",
            ),
            (
                "HKLM\\SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion\\ProfileService\\References\\S-1-5-21",
                "RefCount",
            ),
            (
                "HKLM\\SOFTWARE\\Microsoft\\Windows Security Health\\Health Advisor",
                "LastHeartbeat",
            ),
            (
                "HKLM\\SOFTWARE\\WOW6432Node\\BraveSoftware\\Update\\UsageStats\\Daily",
                "x",
            ),
            (
                "HKLM\\SOFTWARE\\WOW6432Node\\Microsoft\\EdgeUpdate",
                "LastStartedAU",
            ),
            (
                "HKLM\\SOFTWARE\\WOW6432Node\\Google\\Update",
                "LastStartedAU",
            ),
            (
                "HKCU\\Software\\Microsoft\\Windows\\Windows Error Reporting\\TermReason\\1234",
                "x",
            ),
        ] {
            assert!(
                b.is_noise(&value(key, name), Category::Registry),
                "{key} @ {name}"
            );
        }
        // The updater's own settings are not noise.
        assert!(!b.is_noise(
            &value("HKLM\\SOFTWARE\\WOW6432Node\\Google\\Update", "path"),
            Category::Registry
        ));
    }

    #[test]
    fn the_builtin_rules_parse() {
        assert!(Filter::builtin().len() > 20);
        // No rule may name a real user's folders.
        assert!(!BUILTIN.to_lowercase().contains("\\users\\"));
    }
}
