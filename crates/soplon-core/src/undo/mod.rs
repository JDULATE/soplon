//! Undoing what a program did, from two photos.
//!
//! [`plan`] turns a comparison into steps (delete this key, put that value
//! back, stop and delete that service…) and lists what it will not touch
//! and why. [`execute`] re-checks every step against the system right now
//! and skips any that changed since the photo; before each step it records
//! how to reverse it in a journal inside a "papelera" folder, and files are
//! moved there instead of deleted. [`restore`] replays a journal backwards.
//!
//! Photos keep registry values whole but not file contents, so files that
//! a program changed or deleted cannot be brought back.

mod listing;
#[cfg(windows)]
pub mod win;

pub use listing::{
    Papelera, RestorePlan, SKIPPED_SHOWN, SkipGroup, Summary, group_skipped, papeleras,
    restore_plan,
};

use crate::Error;
use crate::diff::{Change, diff};
use crate::model::{Meta, Rec, Records, RootKind, Value, leaf, under};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Values of one key, by name.
pub type KeyValues = Vec<(String, Value)>;
/// A key and everything under it, parents before children.
pub type Tree = Vec<(String, KeyValues)>;

/// One thing to do to undo a change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "paso", rename_all = "snake_case")]
pub enum Step {
    /// Stop and delete a service or driver the program added.
    DeleteService { name: String, key: String },
    /// Delete a scheduled task the program added (`task` as "\Carpeta\Nombre").
    DeleteTask { task: String, file: String },
    /// Delete the firewall rules called `name`: exactly the rules `ids`.
    DeleteFirewallRule {
        name: String,
        key: String,
        ids: Vec<String>,
    },
    /// Delete a value the program added, if it still holds `expect`.
    DeleteValue {
        key: String,
        name: String,
        expect: Value,
    },
    /// Put a value back as it was, if it is still `expect` (None: absent).
    RestoreValue {
        key: String,
        name: String,
        value: Value,
        expect: Option<Value>,
    },
    /// Delete a key the program added, with everything under it.
    DeleteKey { path: String, expect: KeyValues },
    /// Recreate a key the program deleted, with its values.
    CreateKey { path: String, values: KeyValues },
    /// Move a file or folder the program added to the papelera.
    Quarantine {
        path: String,
        dir: bool,
        size: Option<u64>,
        admin: bool,
    },
}

impl Step {
    fn rank(&self) -> u8 {
        match self {
            Step::DeleteService { .. } => 0,
            Step::DeleteTask { .. } => 1,
            Step::DeleteFirewallRule { .. } => 2,
            Step::DeleteValue { .. } => 3,
            Step::RestoreValue { .. } => 4,
            Step::DeleteKey { .. } => 5,
            Step::CreateKey { .. } => 6,
            Step::Quarantine { .. } => 7,
        }
    }

    pub fn needs_admin(&self) -> bool {
        match self {
            Step::DeleteService { .. }
            | Step::DeleteTask { .. }
            | Step::DeleteFirewallRule { .. } => true,
            Step::DeleteValue { key, .. } | Step::RestoreValue { key, .. } => is_machine(key),
            Step::DeleteKey { path, .. } | Step::CreateKey { path, .. } => is_machine(path),
            Step::Quarantine { admin, .. } => *admin,
        }
    }

    /// What the step does, in a line.
    pub fn describe(&self) -> String {
        match self {
            Step::DeleteService { name, .. } => format!("Detener y borrar el servicio {name}"),
            Step::DeleteTask { task, .. } => format!("Borrar la tarea programada {task}"),
            Step::DeleteFirewallRule { name, ids, .. } => {
                if ids.len() == 1 {
                    format!("Borrar la regla del firewall «{name}»")
                } else {
                    format!("Borrar las {} reglas del firewall «{name}»", ids.len())
                }
            }
            Step::DeleteValue { key, name, .. } => {
                format!("Borrar el valor {key} → {}", shown(name))
            }
            Step::RestoreValue {
                key,
                name,
                value,
                expect,
            } => match expect {
                Some(_) => format!("Devolver {key} → {} a {}", shown(name), value.display()),
                None => format!(
                    "Recrear el valor {key} → {} = {}",
                    shown(name),
                    value.display()
                ),
            },
            Step::DeleteKey { path, .. } => format!("Borrar la clave {path}"),
            Step::CreateKey { path, values } => {
                format!(
                    "Recrear la clave {path} ({})",
                    plural(values.len(), "valor", "valores")
                )
            }
            Step::Quarantine { path, dir, .. } => {
                let what = if *dir { "la carpeta" } else { "el archivo" };
                format!("Mover a la papelera {what} {path}")
            }
        }
    }
}

/// Something the plan leaves alone, and why.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Skipped {
    pub what: String,
    pub why: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Plan {
    pub before: String,
    pub after: String,
    pub steps: Vec<Step>,
    /// Changes left alone on purpose.
    pub skipped: Vec<Skipped>,
    /// Changes that cannot be undone (file contents are not in photos).
    pub lost: Vec<String>,
    /// Things worth doing first, such as running the program's uninstaller.
    pub advice: Vec<String>,
}

fn is_machine(path: &str) -> bool {
    path.get(..5)
        .is_some_and(|h| h.eq_ignore_ascii_case("HKLM\\"))
}

fn shown(name: &str) -> &str {
    if name.is_empty() {
        "(predeterminado)"
    } else {
        name
    }
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

const SERVICES: &str = "hklm\\system\\currentcontrolset\\services\\";
const FIREWALL: &str = "\\firewallpolicy\\firewallrules";

/// Registry areas the undo never touches, with the reason.
const REGISTRY_RULES: &[(&str, &str)] = &[
    (
        "\\schedule\\taskcache\\",
        "lo gestiona el Programador de tareas; se limpia al borrar la tarea",
    ),
    (
        "\\microsoft\\windows\\currentversion\\installer\\",
        "base de datos de Windows Installer: usa el desinstalador del programa",
    ),
    (
        "\\classes\\installer\\",
        "base de datos de Windows Installer: usa el desinstalador del programa",
    ),
    (
        "\\microsoft\\windows\\currentversion\\shareddlls",
        "contador de DLL compartidas que lleva Windows",
    ),
    (
        "\\explorer\\userassist",
        "parece ruido de Windows (contadores de uso)",
    ),
    (
        "\\explorer\\recentdocs",
        "parece ruido de Windows (documentos recientes)",
    ),
    (
        "\\explorer\\featureusage",
        "parece ruido de Windows (contadores de uso)",
    ),
    (
        "\\explorer\\sessioninfo",
        "parece ruido de Windows (estado de la sesión)",
    ),
    (
        "\\group policy\\",
        "parece ruido de Windows (directivas de grupo)",
    ),
    (
        "\\cloudstore\\",
        "parece ruido de Windows (estado del menú Inicio)",
    ),
    (
        "\\currentversion\\notifications\\",
        "parece ruido de Windows (notificaciones)",
    ),
    ("\\windows defender", "configuración de Microsoft Defender"),
];

/// Folder names that hold caches and logs of running apps.
const NOISE_FOLDERS: &[&str] = &[
    "cache",
    "code cache",
    "gpucache",
    "shadercache",
    "grshadercache",
    "dawncache",
    "dawnwebgpucache",
    "crashpad",
    "crashdumps",
    "temp",
    "tmp",
    "inetcache",
    "service worker",
    "logs",
];

fn registry_rule(path: &str) -> Option<&'static str> {
    let p = path.to_ascii_lowercase();
    if p.starts_with("hklm\\system\\currentcontrolset\\services\\bam") {
        return Some("parece ruido de Windows (actividad de programas)");
    }
    if p.split('\\')
        .any(|seg| seg.ends_with("mru") || seg.contains("mrulist"))
    {
        return Some("parece ruido de Windows (listas de usados recientemente)");
    }
    REGISTRY_RULES
        .iter()
        .find(|(k, _)| p.contains(k))
        .map(|(_, why)| *why)
}

/// Whether a path below its root goes through a cache or log folder.
fn noise_file(path: &str, root: &str) -> bool {
    path.get(root.len()..)
        .unwrap_or("")
        .split('\\')
        .any(|seg| NOISE_FOLDERS.iter().any(|n| seg.eq_ignore_ascii_case(n)))
}

/// A field of a firewall rule string ("v2.31|Action=Allow|Name=Foo|…").
pub fn rule_field(rule: &str, field: &str) -> Option<String> {
    rule.split('|').find_map(|kv| {
        kv.split_once('=')
            .filter(|(k, _)| k.eq_ignore_ascii_case(field))
            .map(|(_, v)| v.to_string())
    })
}

fn rule_name(v: &Value) -> Option<String> {
    v.as_text().and_then(|t| rule_field(&t, "Name"))
}

/// Normalizes a driver ImagePath to a full lowercase path.
fn driver_path(image: &str, windir: &str) -> String {
    let mut p = image.trim().trim_matches('"').to_ascii_lowercase();
    if let Some(rest) = p.strip_prefix("\\??\\") {
        p = rest.to_string();
    }
    let w = windir.to_ascii_lowercase();
    if let Some(rest) = p.strip_prefix("\\systemroot\\") {
        p = format!("{w}\\{rest}");
    } else if let Some(rest) = p.strip_prefix("%systemroot%\\") {
        p = format!("{w}\\{rest}");
    } else if p.starts_with("system32\\") {
        p = format!("{w}\\{p}");
    }
    p
}

/// Builds the undo plan for what changed from `before` to `after`, leaving
/// out what the built-in noise rules recognise.
pub fn plan(before: &dyn Records, after: &dyn Records) -> Result<Plan, Error> {
    plan_with(before, after, &crate::filter::Filter::builtin())
}

/// Registry places where a change or removal is the program's own doing,
/// and so is undone by default: startup entries and installed programs.
/// Services, firewall rules and tasks have their own rules.
const PROTECTED_KEYS: &[&str] = &[
    "\\currentversion\\run",
    "\\currentversion\\policies\\explorer\\run",
    "\\currentversion\\explorer\\startupapproved\\",
    "\\currentversion\\uninstall\\",
    "\\currentversion\\app paths\\",
];

fn protected_key(lower: &str) -> bool {
    PROTECTED_KEYS.iter().any(|p| {
        lower.match_indices(p).any(|(i, _)| {
            // «\Run» must be the whole segment (Run, RunOnce, RunOnceEx).
            let rest = &lower[i + p.len()..];
            p.ends_with('\\')
                || rest.is_empty()
                || rest.starts_with('\\')
                || rest.starts_with("once")
        })
    })
}

/// Why a registry change is left alone by default, if it is.
fn needs_include(c: &Change) -> Option<&'static str> {
    if protected_key(&c.path().to_ascii_lowercase()) {
        return None;
    }
    match c {
        Change::ValueAdded { .. } => {
            Some("valor nuevo en una clave que ya existía; usa --incluir-cambios")
        }
        Change::ValueChanged { .. } | Change::ValueRemoved { .. } => {
            Some("cambio en una clave que ya existía; usa --incluir-cambios")
        }
        Change::KeyRemoved { .. } => {
            Some("clave que existía y se borró; para recrearla usa --incluir-cambios")
        }
        _ => None,
    }
}

/// Builds the undo plan, leaving out what `filter` calls noise: changes
/// Windows or other programs made on their own are never undone. They are
/// listed as skipped so the plan says why.
pub fn plan_with(
    before: &dyn Records,
    after: &dyn Records,
    filter: &crate::filter::Filter,
) -> Result<Plan, Error> {
    plan_with_options(before, after, filter, false)
}

/// Like [`plan_with`]. By default only what the program added is undone,
/// plus changes inside startup entries, installed programs and the
/// program's own services, tasks and firewall rules. With
/// `include_changes`, values changed or removed in keys that existed
/// before are put back too, and removed keys are recreated.
pub fn plan_with_options(
    before: &dyn Records,
    after: &dyn Records,
    filter: &crate::filter::Filter,
    include_changes: bool,
) -> Result<Plan, Error> {
    let report = crate::report::build_with(before, after, filter)?;
    let noise: Vec<_> = report.items.into_iter().filter(|i| i.noise).collect();
    // Keep the comparison's own order, which the plan's steps follow.
    let changes: Vec<Change> = diff(before, after)?
        .into_iter()
        .filter(|c| !noise.iter().any(|n| &n.change == c))
        .collect();
    let mut p = plan_changes_with(&changes, before, after, include_changes)?;
    for i in noise {
        p.skipped.push(Skipped {
            what: i.summary,
            why:
                "es ruido (Windows u otro programa lo cambió solo); usa --sin-filtro para incluirlo"
                    .into(),
        });
    }
    Ok(p)
}

/// Builds the plan for a list of changes already computed between the two
/// photos (the photos are read again for what the changes do not carry).
pub fn plan_changes(
    changes: &[Change],
    before: &dyn Records,
    after: &dyn Records,
) -> Result<Plan, Error> {
    plan_changes_with(changes, before, after, false)
}

/// [`plan_changes`], optionally putting back changes in keys that existed
/// before (see [`plan_with_options`]).
pub fn plan_changes_with(
    changes: &[Change],
    before: &dyn Records,
    after: &dyn Records,
    include_changes: bool,
) -> Result<Plan, Error> {
    let (bm, am) = (before.meta(), after.meta());
    let mut p = Plan {
        before: bm.taken.clone(),
        after: am.taken.clone(),
        ..Plan::default()
    };
    let skip = |p: &mut Plan, what: String, why: &str| {
        p.skipped.push(Skipped {
            what,
            why: why.into(),
        })
    };

    // What the photos must be read again for.
    let removed_keys: Vec<&str> = changes
        .iter()
        .filter_map(|c| match c {
            Change::KeyRemoved { path, .. } => Some(path.as_str()),
            _ => None,
        })
        .collect();
    let task_dirs: Vec<&str> = changes
        .iter()
        .filter_map(|c| match c {
            Change::DirAdded { path, .. } if root_kind(am, path) == Some(RootKind::Tasks) => {
                Some(path.as_str())
            }
            _ => None,
        })
        .collect();
    let any_rule = changes
        .iter()
        .any(|c| c.path().to_ascii_lowercase().ends_with(FIREWALL));

    let mut removed_trees: BTreeMap<String, KeyValues> = BTreeMap::new();
    if !removed_keys.is_empty() {
        before.each(&mut |r| match r {
            Rec::Key { path } if removed_keys.iter().any(|t| under(path, t)) => {
                removed_trees.insert(path.to_string(), Vec::new());
            }
            Rec::Value {
                key,
                name,
                kind,
                data,
            } => {
                if let Some(vals) = removed_trees.get_mut(key) {
                    vals.push((name.to_string(), Value::new(kind, data)));
                }
            }
            _ => {}
        })?;
    }
    let mut task_files: Vec<String> = Vec::new();
    let mut rule_names: HashMap<String, Vec<String>> = HashMap::new();
    if !task_dirs.is_empty() || any_rule {
        after.each(&mut |r| match r {
            Rec::File { path, .. } if task_dirs.iter().any(|d| under(path, d)) => {
                task_files.push(path.to_string())
            }
            Rec::Value {
                key,
                name,
                kind,
                data,
            } if key.to_ascii_lowercase().ends_with(FIREWALL) => {
                if let Some(n) = rule_name(&Value::new(kind, data)) {
                    rule_names.entry(n).or_default().push(name.to_string());
                }
            }
            _ => {}
        })?;
    }

    // Drivers the program added, so their files may be removed.
    let windir = am
        .file_roots
        .iter()
        .find(|r| r.kind == RootKind::Drivers)
        .and_then(|r| r.path.rsplit_once("\\System32").map(|(w, _)| w.to_string()))
        .unwrap_or_else(|| "C:\\Windows".into());
    let mut drivers: HashSet<String> = HashSet::new();
    for c in changes {
        if let Change::KeyAdded { path, own, .. } = c
            && is_service_key(path)
            && let Some((_, img)) = own
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case("ImagePath"))
            && let Some(t) = img.as_text()
        {
            drivers.insert(driver_path(&t, &windir));
        }
    }

    let mut rules: BTreeMap<String, (String, Vec<String>)> = BTreeMap::new();
    for c in changes {
        let path = c.path();
        let lower = path.to_ascii_lowercase();
        if c.is_registry() {
            if lower.ends_with(FIREWALL) {
                match c {
                    Change::ValueAdded { key, name, value } => match rule_name(value) {
                        Some(n) if !n.starts_with('@') && !n.contains('"') && !n.is_empty() => {
                            let e = rules.entry(n).or_insert_with(|| (key.clone(), Vec::new()));
                            e.1.push(name.clone());
                        }
                        _ => skip(
                            &mut p,
                            format!("Regla del firewall {name}"),
                            "su nombre es indirecto o vacío; no se puede borrar sin riesgo",
                        ),
                    },
                    _ => skip(
                        &mut p,
                        describe_change(c),
                        "no se restauran reglas del firewall cambiadas o borradas",
                    ),
                }
                continue;
            }
            if let Some(why) = registry_rule(path) {
                skip(&mut p, describe_change(c), why);
                continue;
            }
            if lower.starts_with(SERVICES) {
                match c {
                    Change::KeyAdded { path, .. } if is_service_key(path) => {
                        p.steps.push(Step::DeleteService {
                            name: leaf(path).to_string(),
                            key: path.clone(),
                        });
                    }
                    _ => skip(
                        &mut p,
                        describe_change(c),
                        "pertenece a un servicio que ya existía antes; no se toca",
                    ),
                }
                continue;
            }
            if !include_changes && let Some(why) = needs_include(c) {
                skip(&mut p, describe_change(c), why);
                continue;
            }
            match c {
                Change::KeyAdded { path, own, .. } => {
                    if lower.contains("\\currentversion\\uninstall\\") {
                        let get = |n: &str| {
                            own.iter()
                                .find(|(k, _)| k.eq_ignore_ascii_case(n))
                                .and_then(|(_, v)| v.as_text())
                        };
                        if let Some(cmd) = get("UninstallString") {
                            let name = get("DisplayName").unwrap_or_else(|| leaf(path).to_string());
                            p.advice.push(format!(
                                "«{name}» tiene su propio desinstalador. Úsalo antes, y luego deshaz lo que deje: {cmd}"
                            ));
                        }
                    }
                    p.steps.push(Step::DeleteKey {
                        path: path.clone(),
                        expect: own.clone(),
                    });
                }
                Change::KeyRemoved { path, .. } => {
                    for (k, values) in removed_trees.iter().filter(|(k, _)| under(k, path)) {
                        p.steps.push(Step::CreateKey {
                            path: k.clone(),
                            values: values.clone(),
                        });
                    }
                }
                Change::ValueAdded { key, name, value } => p.steps.push(Step::DeleteValue {
                    key: key.clone(),
                    name: name.clone(),
                    expect: value.clone(),
                }),
                Change::ValueRemoved { key, name, value } => p.steps.push(Step::RestoreValue {
                    key: key.clone(),
                    name: name.clone(),
                    value: value.clone(),
                    expect: None,
                }),
                Change::ValueChanged {
                    key,
                    name,
                    before,
                    after,
                } => p.steps.push(Step::RestoreValue {
                    key: key.clone(),
                    name: name.clone(),
                    value: before.clone(),
                    expect: Some(after.clone()),
                }),
                _ => {}
            }
            continue;
        }

        // Files.
        match c {
            Change::FileRemoved { path, .. } | Change::DirRemoved { path, .. } => {
                p.lost.push(format!(
                    "{path} (borrado: las fotos no guardan el contenido de los archivos)"
                ));
                continue;
            }
            Change::FileChanged { path, .. } => {
                p.lost.push(format!(
                    "{path} (modificado: las fotos no guardan el contenido de los archivos)"
                ));
                continue;
            }
            _ => {}
        }
        let Some(root) = am.root_of(path) else {
            skip(
                &mut p,
                describe_change(c),
                "está fuera de las carpetas que vigila Soplón",
            );
            continue;
        };
        if root.path.eq_ignore_ascii_case(path) {
            continue;
        }
        let (is_dir, size) = match c {
            Change::DirAdded { .. } => (true, None),
            Change::FileAdded { size, .. } => (false, Some(*size)),
            _ => continue,
        };
        match root.kind {
            RootKind::Tasks => {
                let files: Vec<String> = if is_dir {
                    task_files
                        .iter()
                        .filter(|f| under(f, path))
                        .cloned()
                        .collect()
                } else {
                    vec![path.to_string()]
                };
                for f in files {
                    let task = f[root.path.len()..].to_string();
                    p.steps.push(Step::DeleteTask { task, file: f });
                }
                if is_dir {
                    skip(
                        &mut p,
                        format!("Carpeta de tareas {path}"),
                        "el Programador de tareas no borra carpetas; queda vacía",
                    );
                }
            }
            RootKind::Drivers | RootKind::System32 | RootKind::SysWow64 => {
                if !is_dir && drivers.contains(&path.to_ascii_lowercase()) {
                    p.steps.push(Step::Quarantine {
                        path: path.to_string(),
                        dir: false,
                        size,
                        admin: true,
                    });
                } else {
                    skip(
                        &mut p,
                        describe_change(c),
                        "carpeta de Windows: solo se quitan drivers que el programa registró",
                    );
                }
            }
            kind => {
                if noise_file(path, &root.path) {
                    skip(
                        &mut p,
                        describe_change(c),
                        "parece caché o registro de otra aplicación",
                    );
                    continue;
                }
                let user = matches!(
                    kind,
                    RootKind::RoamingAppData | RootKind::LocalAppData | RootKind::UserDesktop
                );
                p.steps.push(Step::Quarantine {
                    path: path.to_string(),
                    dir: is_dir,
                    size,
                    admin: !user,
                });
            }
        }
    }

    for (name, (key, ids)) in rules {
        let all = rule_names.get(&name).map_or(0, Vec::len);
        if all == ids.len() {
            p.steps.push(Step::DeleteFirewallRule { name, key, ids });
        } else {
            skip(
                &mut p,
                format!("Regla del firewall «{name}»"),
                "hay otra regla con el mismo nombre que ya existía",
            );
        }
    }

    p.steps.sort_by(|a, b| {
        let depth = |s: &Step| match s {
            Step::CreateKey { path, .. } => path.matches('\\').count(),
            _ => 0,
        };
        (a.rank(), depth(a)).cmp(&(b.rank(), depth(b)))
    });
    Ok(p)
}

fn is_service_key(path: &str) -> bool {
    let l = path.to_ascii_lowercase();
    l.starts_with(SERVICES) && !l[SERVICES.len()..].contains('\\') && l.len() > SERVICES.len()
}

fn root_kind(meta: &Meta, path: &str) -> Option<RootKind> {
    meta.root_of(path).map(|r| r.kind)
}

fn describe_change(c: &Change) -> String {
    match c {
        Change::KeyAdded { path, .. } => format!("Clave nueva {path}"),
        Change::KeyRemoved { path, .. } => format!("Clave borrada {path}"),
        Change::ValueAdded { key, name, .. } => format!("Valor nuevo {key} → {}", shown(name)),
        Change::ValueRemoved { key, name, .. } => format!("Valor borrado {key} → {}", shown(name)),
        Change::ValueChanged { key, name, .. } => format!("Valor cambiado {key} → {}", shown(name)),
        Change::DirAdded { path, .. } => format!("Carpeta nueva {path}"),
        Change::FileAdded { path, .. } => format!("Archivo nuevo {path}"),
        other => other.path().to_string(),
    }
}

/// What the undo changes on the system. Files are handled directly.
pub trait System {
    fn admin(&self) -> bool;
    fn value(&self, key: &str, name: &str) -> io::Result<Option<Value>>;
    /// The values of a key, or None if the key does not exist.
    fn values(&self, key: &str) -> io::Result<Option<KeyValues>>;
    /// A key and everything under it, parents first (empty if missing).
    fn tree(&self, key: &str) -> io::Result<Tree>;
    fn set_value(&mut self, key: &str, name: &str, value: &Value) -> io::Result<()>;
    fn delete_value(&mut self, key: &str, name: &str) -> io::Result<()>;
    fn create_key(&mut self, key: &str) -> io::Result<()>;
    fn delete_tree(&mut self, key: &str) -> io::Result<()>;
    fn service_exists(&self, name: &str) -> bool;
    fn delete_service(&mut self, name: &str) -> io::Result<()>;
    /// Recreates a service from the values of its registry key.
    fn create_service(&mut self, name: &str, own: &[(String, Value)]) -> io::Result<()>;
    fn task_exists(&self, task: &str) -> bool;
    fn delete_task(&mut self, task: &str) -> io::Result<()>;
    fn create_task(&mut self, task: &str, xml: &Path) -> io::Result<()>;
    fn delete_firewall_rule(&mut self, name: &str) -> io::Result<()>;
}

/// How to reverse one step that was done.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "accion", rename_all = "snake_case")]
pub enum Undo {
    SetValue {
        key: String,
        name: String,
        value: Value,
    },
    DeleteValue {
        key: String,
        name: String,
    },
    CreateTree {
        keys: Tree,
    },
    DeleteKey {
        path: String,
    },
    /// `from` is relative to the papelera.
    MoveBack {
        from: String,
        to: String,
    },
    CreateService {
        name: String,
        tree: Tree,
    },
    CreateTask {
        task: String,
        xml: String,
    },
    /// Firewall rules are put back as registry values; the firewall reads
    /// them again when its service restarts (or at the next boot).
    SetFirewallValues {
        key: String,
        values: KeyValues,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Done {
    pub what: String,
    pub undo: Undo,
    /// What the undo left in place. A restore only puts the item back if
    /// it is still exactly like this. Journals written before this field
    /// existed have it worked out from `what` and `undo` (see [`Done::left`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<Left>,
    /// Whether a restore already put this one back.
    #[serde(default)]
    pub restored: bool,
}

/// The state an undo step left behind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "estado", rename_all = "snake_case")]
pub enum Left {
    /// The value as the undo left it; None: the undo deleted it.
    Value {
        key: String,
        name: String,
        value: Option<Value>,
    },
    /// Only the value's text is known (old journals).
    ValueShown {
        key: String,
        name: String,
        shown: String,
    },
    KeyAbsent {
        path: String,
    },
    /// A key the undo created, with exactly these values and no subkeys.
    Key {
        path: String,
        values: KeyValues,
    },
    /// A key the undo created; its values are unknown (old journals).
    KeyExists {
        path: String,
    },
    PathAbsent {
        path: String,
    },
    ServiceAbsent {
        name: String,
    },
    TaskAbsent {
        task: String,
    },
    FirewallAbsent {
        key: String,
        ids: Vec<String>,
    },
}

/// What a step leaves behind when it is done.
fn left_of(step: &Step) -> Left {
    match step {
        Step::DeleteService { name, .. } => Left::ServiceAbsent { name: name.clone() },
        Step::DeleteTask { task, .. } => Left::TaskAbsent { task: task.clone() },
        Step::DeleteFirewallRule { key, ids, .. } => Left::FirewallAbsent {
            key: key.clone(),
            ids: ids.clone(),
        },
        Step::DeleteValue { key, name, .. } => Left::Value {
            key: key.clone(),
            name: name.clone(),
            value: None,
        },
        Step::RestoreValue {
            key, name, value, ..
        } => Left::Value {
            key: key.clone(),
            name: name.clone(),
            value: Some(value.clone()),
        },
        Step::DeleteKey { path, .. } => Left::KeyAbsent { path: path.clone() },
        Step::CreateKey { path, values } => Left::Key {
            path: path.clone(),
            values: values.clone(),
        },
        Step::Quarantine { path, .. } => Left::PathAbsent { path: path.clone() },
    }
}

impl Done {
    /// What the undo left, recorded or (for old journals) worked out.
    pub fn left(&self) -> Option<Left> {
        if let Some(l) = &self.left {
            return Some(l.clone());
        }
        Some(match &self.undo {
            Undo::CreateTree { keys } => Left::KeyAbsent {
                path: keys.first()?.0.clone(),
            },
            Undo::DeleteKey { path } => Left::KeyExists { path: path.clone() },
            Undo::MoveBack { to, .. } => Left::PathAbsent { path: to.clone() },
            Undo::CreateService { name, .. } => Left::ServiceAbsent { name: name.clone() },
            Undo::CreateTask { task, .. } => Left::TaskAbsent { task: task.clone() },
            Undo::SetFirewallValues { key, values } => Left::FirewallAbsent {
                key: key.clone(),
                ids: values.iter().map(|(n, _)| n.clone()).collect(),
            },
            Undo::SetValue { key, name, .. } => {
                if self.what.starts_with("Borrar el valor ") {
                    Left::Value {
                        key: key.clone(),
                        name: name.clone(),
                        value: None,
                    }
                } else {
                    let prefix = format!("Devolver {key} → {} a ", shown(name));
                    Left::ValueShown {
                        key: key.clone(),
                        name: name.clone(),
                        shown: self.what.strip_prefix(&prefix)?.to_string(),
                    }
                }
            }
            Undo::DeleteValue { key, name } => {
                let prefix = format!("Recrear el valor {key} → {} = ", shown(name));
                Left::ValueShown {
                    key: key.clone(),
                    name: name.clone(),
                    shown: self.what.strip_prefix(&prefix)?.to_string(),
                }
            }
        })
    }
}

/// Whether the system still holds what the undo left.
fn still_left(left: &Left, sys: &dyn System) -> io::Result<bool> {
    let same_set =
        |a: &KeyValues, b: &KeyValues| a.len() == b.len() && a.iter().all(|x| b.contains(x));
    Ok(match left {
        Left::Value { key, name, value } => sys.value(key, name)? == *value,
        Left::ValueShown { key, name, shown } => {
            sys.value(key, name)?.map(|v| v.display()).as_deref() == Some(shown.as_str())
        }
        Left::KeyAbsent { path } => sys.values(path)?.is_none(),
        Left::Key { path, values } => {
            let tree = sys.tree(path)?;
            tree.len() == 1 && same_set(&tree[0].1, values)
        }
        Left::KeyExists { path } => sys.tree(path)?.len() == 1,
        Left::PathAbsent { path } => fs::symlink_metadata(path).is_err(),
        Left::ServiceAbsent { name } => !sys.service_exists(name),
        Left::TaskAbsent { task } => !sys.task_exists(task),
        Left::FirewallAbsent { key, ids } => {
            let current = sys.values(key)?.unwrap_or_default();
            !current.iter().any(|(n, _)| ids.contains(n))
        }
    })
}

/// The journal kept in a papelera folder.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Journal {
    pub version: u32,
    pub created: String,
    pub before: String,
    pub after: String,
    pub done: Vec<Done>,
    /// Whether every step was put back.
    #[serde(default)]
    pub restored: bool,
}

pub const JOURNAL: &str = "diario.json";
pub const REG_EXPORT: &str = "registro.reg";

impl Journal {
    pub fn load(papelera: &Path) -> Result<Journal, Error> {
        let path = papelera.join(JOURNAL);
        let text = fs::read_to_string(&path)?;
        serde_json::from_str(&text)
            .map_err(|e| Error::Corrupt(path.display().to_string(), e.to_string()))
    }

    /// Writes the journal and the .reg copy of every registry value it
    /// deleted or overwrote, replacing the previous ones atomically.
    pub fn save(&self, papelera: &Path) -> Result<(), Error> {
        fs::create_dir_all(papelera)?;
        let text = serde_json::to_string_pretty(self).map_err(io::Error::other)?;
        write_atomic(&papelera.join(JOURNAL), text.as_bytes())?;
        write_atomic(&papelera.join(REG_EXPORT), &utf16_file(&reg_export(self)))?;
        Ok(())
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let tmp = path.with_extension("tmp");
    fs::write(&tmp, bytes)?;
    fs::rename(&tmp, path)
}

/// .reg files are UTF-16 with a byte order mark and CRLF line ends.
fn utf16_file(text: &str) -> Vec<u8> {
    let mut out = vec![0xff, 0xfe];
    for u in text.replace('\n', "\r\n").encode_utf16() {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

/// Everything the journal can put back in the registry, as a .reg file a
/// person can double-click.
pub fn reg_export(j: &Journal) -> String {
    let mut keys: Vec<(String, KeyValues)> = Vec::new();
    let mut add = |key: &str, vals: KeyValues| match keys.iter_mut().find(|(k, _)| k == key) {
        Some((_, v)) => v.extend(vals),
        None => keys.push((key.to_string(), vals)),
    };
    for d in &j.done {
        match &d.undo {
            Undo::SetValue { key, name, value } => add(key, vec![(name.clone(), value.clone())]),
            Undo::CreateTree { keys: t } | Undo::CreateService { tree: t, .. } => {
                for (k, v) in t {
                    add(k, v.clone());
                }
            }
            Undo::SetFirewallValues { key, values } => add(key, values.clone()),
            _ => {}
        }
    }
    let mut out = String::from("Windows Registry Editor Version 5.00\n");
    for (key, vals) in keys {
        out.push_str(&format!("\n[{}]\n", long_hive(&key)));
        for (name, v) in vals {
            let n = if name.is_empty() {
                "@".to_string()
            } else {
                format!("\"{}\"", escape(&name))
            };
            out.push_str(&format!("{n}={}\n", reg_data(&v)));
        }
    }
    out
}

fn long_hive(key: &str) -> String {
    match key.split_once('\\') {
        Some((h, rest)) if h.eq_ignore_ascii_case("HKLM") => format!("HKEY_LOCAL_MACHINE\\{rest}"),
        Some((h, rest)) if h.eq_ignore_ascii_case("HKCU") => format!("HKEY_CURRENT_USER\\{rest}"),
        _ => key.to_string(),
    }
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

fn reg_data(v: &Value) -> String {
    let hex = |b: &[u8]| {
        b.iter()
            .map(|x| format!("{x:02x}"))
            .collect::<Vec<_>>()
            .join(",")
    };
    match v.kind {
        crate::model::REG_SZ if v.data.len().is_multiple_of(2) && v.data.ends_with(&[0, 0]) => {
            match v.as_text() {
                Some(t) if !t.contains('\n') => format!("\"{}\"", escape(&t)),
                _ => format!("hex(1):{}", hex(&v.data)),
            }
        }
        crate::model::REG_DWORD if v.data.len() == 4 => {
            format!(
                "dword:{:08x}",
                u32::from_le_bytes([v.data[0], v.data[1], v.data[2], v.data[3]])
            )
        }
        crate::model::REG_BINARY => format!("hex:{}", hex(&v.data)),
        k => format!("hex({k:x}):{}", hex(&v.data)),
    }
}

/// How a run went.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outcome {
    pub done: Vec<String>,
    pub skipped: Vec<Skipped>,
    pub failed: Vec<Skipped>,
}

fn not_now(what: String, why: &str) -> Skipped {
    Skipped {
        what,
        why: why.into(),
    }
}

/// Carries out a plan. Every step is checked against the system first and
/// skipped if it no longer matches the photo; what it deletes or
/// overwrites is recorded in `papelera` before it is done.
pub fn execute(
    plan: &Plan,
    sys: &mut dyn System,
    papelera: &Path,
    now: &str,
) -> Result<Outcome, Error> {
    let mut journal = Journal {
        version: 1,
        created: now.into(),
        before: plan.before.clone(),
        after: plan.after.clone(),
        ..Journal::default()
    };
    journal.save(papelera)?;
    let mut out = Outcome::default();
    let admin = sys.admin();
    for (n, step) in plan.steps.iter().enumerate() {
        let what = step.describe();
        if step.needs_admin() && !admin {
            out.skipped
                .push(not_now(what, "necesita permisos de administrador"));
            continue;
        }
        match run_step(step, sys, papelera, n) {
            Ok(Ok(undo)) => {
                journal.done.push(Done {
                    what: what.clone(),
                    undo,
                    left: Some(left_of(step)),
                    restored: false,
                });
                journal.save(papelera)?;
                out.done.push(what);
            }
            Ok(Err(why)) => out.skipped.push(not_now(what, &why)),
            Err(e) => out.failed.push(not_now(what, &e.to_string())),
        }
    }
    Ok(out)
}

/// Checks a step, records how to reverse it and does it. The inner Err is
/// a reason to skip it; the outer one, a failure while doing it.
fn run_step(
    step: &Step,
    sys: &mut dyn System,
    papelera: &Path,
    n: usize,
) -> io::Result<Result<Undo, String>> {
    const CHANGED: &str = "cambió desde la foto; no se toca";
    Ok(Ok(match step {
        Step::DeleteService { name, key } => {
            if !sys.service_exists(name) {
                return Ok(Err("el servicio ya no existe".into()));
            }
            let tree = sys.tree(key)?;
            sys.delete_service(name)?;
            Undo::CreateService {
                name: name.clone(),
                tree,
            }
        }
        Step::DeleteTask { task, file } => {
            let src = Path::new(file);
            if !src.is_file() {
                return Ok(Err("la tarea ya no existe".into()));
            }
            let rel = format!("tareas\\{n}.xml");
            fs::create_dir_all(papelera.join("tareas"))?;
            fs::copy(src, papelera.join(&rel))?;
            sys.delete_task(task)?;
            Undo::CreateTask {
                task: task.clone(),
                xml: rel,
            }
        }
        Step::DeleteFirewallRule { name, key, ids } => {
            let current = sys.values(key)?.unwrap_or_default();
            let same: Vec<&(String, Value)> = current
                .iter()
                .filter(|(_, v)| rule_name(v).as_deref() == Some(name))
                .collect();
            let wanted: HashSet<&str> = ids.iter().map(String::as_str).collect();
            if same.len() != ids.len() || !same.iter().all(|(id, _)| wanted.contains(id.as_str())) {
                return Ok(Err(CHANGED.into()));
            }
            let values: KeyValues = same.into_iter().cloned().collect();
            // netsh only knows the rules the firewall has loaded; one that so
            // far exists only in the registry (as after a restore) is
            // removed from the registry directly. The copy above is kept
            // either way.
            let netsh = sys.delete_firewall_rule(name);
            let leftover: Vec<String> = sys
                .values(key)?
                .unwrap_or_default()
                .into_iter()
                .map(|(n, _)| n)
                .filter(|n| wanted.contains(n.as_str()))
                .collect();
            for id in &leftover {
                sys.delete_value(key, id)?;
            }
            if leftover.is_empty() {
                netsh?;
            }
            Undo::SetFirewallValues {
                key: key.clone(),
                values,
            }
        }
        Step::DeleteValue { key, name, expect } => {
            if sys.value(key, name)?.as_ref() != Some(expect) {
                return Ok(Err(CHANGED.into()));
            }
            sys.delete_value(key, name)?;
            Undo::SetValue {
                key: key.clone(),
                name: name.clone(),
                value: expect.clone(),
            }
        }
        Step::RestoreValue {
            key,
            name,
            value,
            expect,
        } => {
            if sys.value(key, name)? != *expect {
                return Ok(Err(CHANGED.into()));
            }
            sys.set_value(key, name, value)?;
            match expect {
                Some(v) => Undo::SetValue {
                    key: key.clone(),
                    name: name.clone(),
                    value: v.clone(),
                },
                None => Undo::DeleteValue {
                    key: key.clone(),
                    name: name.clone(),
                },
            }
        }
        Step::DeleteKey { path, expect } => {
            let Some(current) = sys.values(path)? else {
                return Ok(Err("la clave ya no existe".into()));
            };
            if !expect.iter().all(|e| current.contains(e)) {
                return Ok(Err(CHANGED.into()));
            }
            let keys = sys.tree(path)?;
            sys.delete_tree(path)?;
            Undo::CreateTree { keys }
        }
        Step::CreateKey { path, values } => {
            if sys.values(path)?.is_some() {
                return Ok(Err("la clave ya existe otra vez".into()));
            }
            sys.create_key(path)?;
            for (name, v) in values {
                sys.set_value(path, name, v)?;
            }
            Undo::DeleteKey { path: path.clone() }
        }
        Step::Quarantine {
            path, dir, size, ..
        } => {
            let src = Path::new(path);
            let Ok(meta) = fs::symlink_metadata(src) else {
                return Ok(Err("ya no existe".into()));
            };
            if meta.is_dir() != *dir || size.is_some_and(|s| meta.len() != s) {
                return Ok(Err(CHANGED.into()));
            }
            let rel = format!("archivos\\{n}\\{}", leaf(path));
            let dest = papelera.join(&rel);
            fs::create_dir_all(dest.parent().expect("has a parent"))?;
            move_path(src, &dest)?;
            Undo::MoveBack {
                from: rel,
                to: path.clone(),
            }
        }
    }))
}

/// Renames, or copies and deletes when the two are on different drives.
fn move_path(from: &Path, to: &Path) -> io::Result<()> {
    match fs::rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if e.raw_os_error() == Some(17) => {
            copy_tree(from, to)?;
            if from.is_dir() {
                fs::remove_dir_all(from)
            } else {
                fs::remove_file(from)
            }
        }
        Err(e) => Err(e),
    }
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    if from.is_dir() {
        fs::create_dir_all(to)?;
        for e in fs::read_dir(from)? {
            let e = e?;
            copy_tree(&e.path(), &to.join(e.file_name()))?;
        }
        Ok(())
    } else {
        fs::copy(from, to).map(|_| ())
    }
}

/// Puts back everything a journal undid, newest first.
pub fn restore(papelera: &Path, sys: &mut dyn System) -> Result<Outcome, Error> {
    restore_with(papelera, sys, &[])
}

/// Like [`restore`], leaving out the steps whose description contains any
/// of `exclude` (ignoring case). Each item is put back only if it is still
/// as the undo left it: anything that changed since (Windows or another
/// program wrote to it again) is left alone. Steps put back are marked in
/// the journal, so running it again does only what is left.
pub fn restore_with(
    papelera: &Path,
    sys: &mut dyn System,
    exclude: &[String],
) -> Result<Outcome, Error> {
    let mut journal = Journal::load(papelera)?;
    let mut out = Outcome::default();
    if journal.restored {
        out.skipped
            .push(not_now(papelera.display().to_string(), "ya se restauró"));
        return Ok(out);
    }
    let exclude: Vec<String> = exclude.iter().map(|e| e.to_lowercase()).collect();
    for i in (0..journal.done.len()).rev() {
        let d = journal.done[i].clone();
        if d.restored {
            continue;
        }
        let what = d.what.to_lowercase();
        if exclude.iter().any(|e| what.contains(e)) {
            out.skipped
                .push(not_now(d.what.clone(), "excluido con --excluir"));
            continue;
        }
        let Some(left) = d.left() else {
            out.skipped.push(not_now(
                d.what.clone(),
                "no se sabe qué dejó el deshacer; no se toca",
            ));
            continue;
        };
        match still_left(&left, sys) {
            Ok(true) => {}
            Ok(false) => {
                out.skipped.push(not_now(
                    d.what.clone(),
                    "cambió desde el deshacer; no se toca",
                ));
                continue;
            }
            Err(e) => {
                out.failed.push(not_now(d.what.clone(), &e.to_string()));
                continue;
            }
        }
        match undo_one(&d.undo, sys, papelera) {
            Ok(()) => {
                journal.done[i].restored = true;
                journal.save(papelera)?;
                out.done.push(d.what.clone());
            }
            Err(e) => out.failed.push(not_now(d.what.clone(), &e.to_string())),
        }
    }
    journal.restored = journal.done.iter().all(|d| d.restored);
    journal.save(papelera)?;
    Ok(out)
}

fn undo_one(u: &Undo, sys: &mut dyn System, papelera: &Path) -> io::Result<()> {
    match u {
        Undo::SetValue { key, name, value } => sys.set_value(key, name, value),
        Undo::DeleteValue { key, name } => sys.delete_value(key, name),
        Undo::CreateTree { keys } => write_tree(sys, keys),
        Undo::DeleteKey { path } => sys.delete_tree(path),
        Undo::MoveBack { from, to } => {
            let to = PathBuf::from(to);
            if to.exists() {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "ya hay algo en esa ruta",
                ));
            }
            if let Some(p) = to.parent() {
                fs::create_dir_all(p)?;
            }
            move_path(&papelera.join(from), &to)
        }
        Undo::CreateService { name, tree } => {
            let own = tree.first().map(|(_, v)| v.as_slice()).unwrap_or(&[]);
            sys.create_service(name, own)?;
            write_tree(sys, tree)
        }
        Undo::CreateTask { task, xml } => sys.create_task(task, &papelera.join(xml)),
        Undo::SetFirewallValues { key, values } => {
            for (n, v) in values {
                sys.set_value(key, n, v)?;
            }
            Ok(())
        }
    }
}

fn write_tree(sys: &mut dyn System, keys: &Tree) -> io::Result<()> {
    for (k, vals) in keys {
        sys.create_key(k)?;
        for (n, v) in vals {
            sys.set_value(k, n, v)?;
        }
    }
    Ok(())
}

/// Where papeleras go: %LOCALAPPDATA%\soplon\papelera.
pub fn default_dir() -> PathBuf {
    crate::store::default_dir()
        .parent()
        .map_or_else(|| PathBuf::from("papelera"), |p| p.join("papelera"))
}

/// A folder name for a papelera made at `now` ("YYYY-MM-DD HH:MM:SS").
pub fn folder_name(now: &str) -> String {
    crate::store::file_name(now, None)
        .trim_end_matches(".snap")
        .to_string()
}

/// Papeleras, oldest first.
pub fn list(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.join(JOURNAL).is_file())
        .collect();
    v.sort();
    v
}

/// A [`System`] in memory, for tests.
#[derive(Debug, Clone, Default)]
pub struct MemSystem {
    pub admin: bool,
    /// Keys by path, case-insensitively unique.
    pub keys: BTreeMap<String, BTreeMap<String, Value>>,
    pub services: HashSet<String>,
    pub tasks: HashSet<String>,
    pub firewall_deleted: Vec<String>,
    pub tasks_created: Vec<String>,
    /// Makes `delete_firewall_rule` fail like netsh does for a rule the
    /// firewall has not loaded.
    pub netsh_fails: bool,
}

impl MemSystem {
    fn find(&self, key: &str) -> Option<&String> {
        self.keys.keys().find(|k| k.eq_ignore_ascii_case(key))
    }
}

impl System for MemSystem {
    fn admin(&self) -> bool {
        self.admin
    }
    fn value(&self, key: &str, name: &str) -> io::Result<Option<Value>> {
        Ok(self.find(key).and_then(|k| self.keys[k].get(name).cloned()))
    }
    fn values(&self, key: &str) -> io::Result<Option<KeyValues>> {
        Ok(self.find(key).map(|k| {
            self.keys[k]
                .iter()
                .map(|(n, v)| (n.clone(), v.clone()))
                .collect()
        }))
    }
    fn tree(&self, key: &str) -> io::Result<Tree> {
        let mut t: Tree = self
            .keys
            .iter()
            .filter(|(k, _)| under(k, key))
            .map(|(k, v)| {
                (
                    k.clone(),
                    v.iter().map(|(n, x)| (n.clone(), x.clone())).collect(),
                )
            })
            .collect();
        t.sort_by_key(|(k, _)| k.matches('\\').count());
        Ok(t)
    }
    fn set_value(&mut self, key: &str, name: &str, value: &Value) -> io::Result<()> {
        self.create_key(key)?;
        let k = self.find(key).cloned().expect("just created");
        self.keys
            .get_mut(&k)
            .expect("exists")
            .insert(name.into(), value.clone());
        Ok(())
    }
    fn delete_value(&mut self, key: &str, name: &str) -> io::Result<()> {
        if let Some(k) = self.find(key).cloned() {
            self.keys.get_mut(&k).expect("exists").remove(name);
        }
        Ok(())
    }
    /// Unlike the real registry, parents are not created: the map stays
    /// comparable with the photo it was built from.
    fn create_key(&mut self, key: &str) -> io::Result<()> {
        if self.find(key).is_none() {
            self.keys.insert(key.to_string(), BTreeMap::new());
        }
        Ok(())
    }
    fn delete_tree(&mut self, key: &str) -> io::Result<()> {
        self.keys.retain(|k, _| !under(k, key));
        Ok(())
    }
    fn service_exists(&self, name: &str) -> bool {
        self.services.contains(name)
    }
    fn delete_service(&mut self, name: &str) -> io::Result<()> {
        self.services.remove(name);
        let key = format!("HKLM\\SYSTEM\\CurrentControlSet\\Services\\{name}");
        self.delete_tree(&key)
    }
    fn create_service(&mut self, name: &str, _own: &[(String, Value)]) -> io::Result<()> {
        self.services.insert(name.into());
        Ok(())
    }
    fn task_exists(&self, task: &str) -> bool {
        self.tasks.contains(task)
    }
    fn delete_task(&mut self, task: &str) -> io::Result<()> {
        self.tasks.remove(task);
        Ok(())
    }
    fn create_task(&mut self, task: &str, xml: &Path) -> io::Result<()> {
        if !xml.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "falta el XML de la tarea",
            ));
        }
        self.tasks.insert(task.into());
        self.tasks_created.push(task.into());
        Ok(())
    }
    fn delete_firewall_rule(&mut self, name: &str) -> io::Result<()> {
        if self.netsh_fails {
            return Err(io::Error::other("netsh: no hay reglas que coincidan"));
        }
        self.firewall_deleted.push(name.into());
        for vals in self.keys.values_mut() {
            vals.retain(|_, v| rule_name(v).as_deref() != Some(name));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;
