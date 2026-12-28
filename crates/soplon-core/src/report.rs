//! Turning raw changes into a report a person can read: grouped by what
//! they mean (a new service, a new startup entry…) and described in Spanish.

use crate::Error;
use crate::diff::{Change, diff};
use crate::filter::Filter;
use crate::model::{Meta, Records, RootKind, Value, leaf, parent};
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Category {
    Services,
    Startup,
    Tasks,
    Firewall,
    Programs,
    Shortcuts,
    ProgramFiles,
    System,
    SharedData,
    UserData,
    Classes,
    Registry,
    Files,
}

impl Category {
    pub fn title(self) -> &'static str {
        match self {
            Category::Services => "Servicios y drivers",
            Category::Startup => "Arranque con Windows",
            Category::Tasks => "Tareas programadas",
            Category::Firewall => "Reglas del firewall",
            Category::Programs => "Programas instalados",
            Category::Shortcuts => "Accesos directos",
            Category::ProgramFiles => "Archivos de programa",
            Category::System => "Carpetas de Windows",
            Category::SharedData => "Datos compartidos (ProgramData)",
            Category::UserData => "Datos del usuario (AppData)",
            Category::Classes => "Clases COM y asociaciones de archivos",
            Category::Registry => "Otras claves del registro",
            Category::Files => "Otros archivos",
        }
    }

    /// Categories that change how the system behaves, worth reading first.
    pub fn important(self) -> bool {
        matches!(
            self,
            Category::Services
                | Category::Startup
                | Category::Tasks
                | Category::Firewall
                | Category::Programs
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Added,
    Removed,
    Changed,
}

impl Kind {
    pub fn sign(self) -> char {
        match self {
            Kind::Added => '+',
            Kind::Removed => '-',
            Kind::Changed => '~',
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Item {
    pub category: Category,
    pub kind: Kind,
    /// One line saying what happened.
    pub summary: String,
    /// Extra lines: the command it runs, its start type…
    pub details: Vec<String>,
    /// Whether the noise filter considers it something Windows or a running
    /// app changed by itself, not the program being watched.
    pub noise: bool,
    pub change: Change,
}

#[derive(Debug, Clone, Serialize)]
pub struct Report {
    pub before: String,
    pub after: String,
    /// Whether both photos were taken as administrator; without it some
    /// places (scheduled tasks, some services) are not compared.
    pub admin: bool,
    pub items: Vec<Item>,
}

impl Report {
    /// Items in a category that are not noise.
    pub fn count(&self, c: Category) -> usize {
        self.shown().filter(|i| i.category == c).count()
    }

    /// The items that are not noise.
    pub fn shown(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(|i| !i.noise)
    }

    /// How many items the noise filter hid.
    pub fn hidden(&self) -> usize {
        self.items.iter().filter(|i| i.noise).count()
    }

    /// Categories with items that are not noise, most important first.
    pub fn categories(&self) -> Vec<Category> {
        let mut v: Vec<Category> = self.shown().map(|i| i.category).collect();
        v.sort();
        v.dedup();
        v
    }
}

/// Builds the report, marking noise with the built-in rules.
pub fn build(before: &dyn Records, after: &dyn Records) -> Result<Report, Error> {
    build_with(before, after, &Filter::builtin())
}

/// Builds the report, marking noise with `filter` (`Filter::none()` marks
/// nothing).
pub fn build_with(
    before: &dyn Records,
    after: &dyn Records,
    filter: &Filter,
) -> Result<Report, Error> {
    let (b, a) = (before.meta(), after.meta());
    let bound = filter.bind(&[a, b]);
    let mut items: Vec<Item> = diff(before, after)?
        .into_iter()
        .map(|c| {
            let mut item = describe(c, b, a);
            item.noise = bound.is_noise(&item.change, item.category);
            item
        })
        .collect();
    items.sort_by(|a, b| {
        let k = |i: &Item| {
            (
                i.category,
                !i.change.is_registry(),
                i.change.path().to_ascii_lowercase(),
            )
        };
        k(a).cmp(&k(b))
    });
    Ok(Report {
        before: b.taken.clone(),
        after: a.taken.clone(),
        admin: b.admin && a.admin,
        items,
    })
}

const RUN_KEYS: [&str; 4] = [
    "\\microsoft\\windows\\currentversion\\run",
    "\\microsoft\\windows\\currentversion\\runonce",
    "\\microsoft\\windows\\currentversion\\policies\\explorer\\run",
    "\\microsoft\\windows\\currentversion\\explorer\\startupapproved",
];

fn category(change: &Change, snap: &Meta) -> Category {
    let path = change.path();
    let p = path.to_ascii_lowercase();
    if change.is_registry() {
        if p.contains("\\firewallpolicy\\firewallrules") {
            Category::Firewall
        } else if p.starts_with("hklm\\system\\currentcontrolset\\services\\") {
            if service_state(change, &p) {
                Category::Registry
            } else {
                Category::Services
            }
        } else if RUN_KEYS
            .iter()
            .any(|k| p.ends_with(k) || p.contains(&format!("{k}\\")))
        {
            Category::Startup
        } else if p.contains("\\schedule\\taskcache\\") {
            // DynamicInfo is when a task last ran, rewritten on every run.
            if matches!(change, Change::ValueChanged { .. })
                && change.name().eq_ignore_ascii_case("DynamicInfo")
            {
                Category::Registry
            } else {
                Category::Tasks
            }
        } else if p.contains("\\currentversion\\uninstall\\") {
            Category::Programs
        } else if p.contains("\\classes\\") || p.ends_with("\\classes") {
            Category::Classes
        } else {
            Category::Registry
        }
    } else if p.contains("\\start menu\\programs\\startup") {
        Category::Startup
    } else if p.contains("\\start menu\\programs") {
        Category::Shortcuts
    } else {
        match snap.root_of(path).map(|r| r.kind) {
            Some(RootKind::Tasks) => Category::Tasks,
            Some(RootKind::ProgramFiles | RootKind::ProgramFilesX86) => Category::ProgramFiles,
            Some(RootKind::ProgramData) => Category::SharedData,
            Some(RootKind::RoamingAppData | RootKind::LocalAppData) => Category::UserData,
            Some(RootKind::UserDesktop | RootKind::PublicDesktop) => Category::Shortcuts,
            Some(RootKind::Drivers | RootKind::System32 | RootKind::SysWow64) => Category::System,
            None => Category::Files,
        }
    }
}

/// Whether a change under `Services` is a service's own running state rather
/// than what the service is. Keys appearing or disappearing, and values of a
/// service's own key or of its `Parameters` key (where `ServiceDll` lives),
/// define the service and stay under services. Values deeper down (W32Time's
/// `SecureTimeLimits`, `bam\State`, network interface leases…) are state
/// Windows rewrites constantly, so they go with the rest of the registry.
fn service_state(change: &Change, lower: &str) -> bool {
    if !matches!(
        change,
        Change::ValueAdded { .. } | Change::ValueRemoved { .. } | Change::ValueChanged { .. }
    ) {
        return false;
    }
    let rest = &lower["hklm\\system\\currentcontrolset\\services\\".len()..];
    let mut parts = rest.split('\\');
    let _service = parts.next();
    !matches!(
        (parts.next(), parts.next()),
        (None, _) | (Some("parameters"), None)
    )
}

fn describe(change: Change, before: &Meta, after: &Meta) -> Item {
    // Look things up in the photo where the thing exists.
    let snap = match &change {
        Change::KeyRemoved { .. }
        | Change::ValueRemoved { .. }
        | Change::DirRemoved { .. }
        | Change::FileRemoved { .. } => before,
        _ => after,
    };
    let category = category(&change, snap);
    let kind = match &change {
        Change::KeyAdded { .. }
        | Change::ValueAdded { .. }
        | Change::DirAdded { .. }
        | Change::FileAdded { .. } => Kind::Added,
        Change::KeyRemoved { .. }
        | Change::ValueRemoved { .. }
        | Change::DirRemoved { .. }
        | Change::FileRemoved { .. } => Kind::Removed,
        _ => Kind::Changed,
    };
    let verb = |added: &str, removed: &str| {
        if kind == Kind::Added {
            added.to_string()
        } else {
            removed.to_string()
        }
    };
    let mut details = Vec::new();

    let summary = match (&change, category) {
        (
            Change::KeyAdded { path, own, .. } | Change::KeyRemoved { path, own, .. },
            Category::Services,
        ) if is_child_of(path, "services") => {
            let get = |n: &str| {
                own.iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(n))
                    .map(|(_, v)| v)
            };
            let driver = get("Type")
                .and_then(Value::as_number)
                .is_some_and(|t| t & 0x3 != 0);
            if let Some(d) = get("DisplayName").and_then(Value::as_text) {
                details.push(format!("Nombre: {d}"));
            }
            if let Some(img) = get("ImagePath").and_then(Value::as_text) {
                details.push(format!("Ejecuta: {img}"));
            }
            if let Some(s) = get("Start").and_then(Value::as_number) {
                details.push(format!("Inicio: {}", start_type(s)));
            }
            let what = if driver { "Driver" } else { "Servicio" };
            format!("{what} {}: {}", verb("nuevo", "eliminado"), leaf(path))
        }
        (
            Change::KeyAdded { path, own, .. } | Change::KeyRemoved { path, own, .. },
            Category::Programs,
        ) if is_child_of(path, "uninstall") => {
            let get = |n: &str| {
                own.iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(n))
                    .and_then(|(_, v)| v.as_text())
            };
            let name = get("DisplayName").unwrap_or_else(|| leaf(path).to_string());
            if let Some(ver) = get("DisplayVersion") {
                details.push(format!("Versión: {ver}"));
            }
            if let Some(p) = get("Publisher") {
                details.push(format!("Editor: {p}"));
            }
            if let Some(u) = get("UninstallString") {
                details.push(format!("Desinstalar: {u}"));
            }
            format!("Programa {}: {name}", verb("registrado", "quitado"))
        }
        (
            Change::ValueAdded { name, value, .. } | Change::ValueRemoved { name, value, .. },
            Category::Firewall,
        ) => {
            let rule = value.as_text().unwrap_or_default();
            let field = |f: &str| {
                rule.split('|').find_map(|kv| {
                    kv.split_once('=')
                        .filter(|(k, _)| k.eq_ignore_ascii_case(f))
                        .map(|(_, v)| v.to_string())
                })
            };
            for (f, label) in [
                ("Action", "Acción"),
                ("Dir", "Dirección"),
                ("App", "Programa"),
                ("LPort", "Puerto"),
            ] {
                if let Some(v) = field(f) {
                    details.push(format!("{label}: {v}"));
                }
            }
            let title = field("Name")
                .filter(|n| !n.starts_with('@'))
                .unwrap_or_else(|| name.clone());
            format!("Regla {}: {title}", verb("nueva", "eliminada"))
        }
        (
            Change::ValueAdded { key, name, value } | Change::ValueRemoved { key, name, value },
            Category::Startup,
        ) => {
            details.push(format!("Ejecuta: {}", value.display()));
            details.push(format!("En: {key}"));
            format!(
                "{} al arranque: {}",
                verb("Se añade", "Se quita"),
                shown(name)
            )
        }
        (Change::FileAdded { path, .. } | Change::FileRemoved { path, .. }, Category::Startup) => {
            if let Some(folder) = parent(path) {
                details.push(format!("En: {folder}"));
            }
            format!(
                "{} al arranque: {}",
                verb("Se añade", "Se quita"),
                leaf(path)
            )
        }
        (Change::FileAdded { path, .. } | Change::FileRemoved { path, .. }, Category::Tasks) => {
            let task = snap.root_of(path).map_or(path.as_str(), |r| {
                path[r.path.len()..].trim_start_matches('\\')
            });
            format!("Tarea {}: {task}", verb("nueva", "eliminada"))
        }
        (
            Change::KeyAdded {
                path, keys, values, ..
            },
            _,
        ) => {
            if *keys + *values > 0 {
                details.push(format!(
                    "{}, {}",
                    count(*keys, "subclave", "subclaves"),
                    count(*values, "valor", "valores")
                ));
            }
            format!("Clave nueva: {path}")
        }
        (
            Change::KeyRemoved {
                path, keys, values, ..
            },
            _,
        ) => {
            if *keys + *values > 0 {
                details.push(format!(
                    "{}, {}",
                    count(*keys, "subclave", "subclaves"),
                    count(*values, "valor", "valores")
                ));
            }
            format!("Clave eliminada: {path}")
        }
        (Change::ValueAdded { key, name, value }, _) => {
            details.push(format!("= {}", value.display()));
            format!("Valor nuevo: {key} → {}", shown(name))
        }
        (Change::ValueRemoved { key, name, value }, _) => {
            details.push(format!("era {}", value.display()));
            format!("Valor eliminado: {key} → {}", shown(name))
        }
        (
            Change::ValueChanged {
                key,
                name,
                before,
                after,
            },
            _,
        ) => {
            details.push(format!("{} → {}", before.display(), after.display()));
            format!("Valor cambiado: {key} → {}", shown(name))
        }
        (Change::DirAdded { path, files, bytes }, _) => {
            details.push(format!(
                "{}, {}",
                count(*files, "archivo", "archivos"),
                size(*bytes)
            ));
            format!("Carpeta nueva: {path}")
        }
        (Change::DirRemoved { path, files, bytes }, _) => {
            details.push(format!(
                "{}, {}",
                count(*files, "archivo", "archivos"),
                size(*bytes)
            ));
            format!("Carpeta eliminada: {path}")
        }
        (Change::FileAdded { path, size: s }, _) => format!("Archivo nuevo: {path} ({})", size(*s)),
        (Change::FileRemoved { path, size: s }, _) => {
            format!("Archivo eliminado: {path} ({})", size(*s))
        }
        (
            Change::FileChanged {
                path,
                before: b,
                after: a,
            },
            _,
        ) => {
            if b == a {
                format!("Archivo modificado: {path} ({})", size(*a))
            } else {
                format!("Archivo modificado: {path} ({} → {})", size(*b), size(*a))
            }
        }
    };
    Item {
        category,
        kind,
        summary,
        details,
        noise: false,
        change,
    }
}

fn is_child_of(path: &str, parent_name: &str) -> bool {
    parent(path).is_some_and(|p| leaf(p).eq_ignore_ascii_case(parent_name))
}

fn shown(name: &str) -> &str {
    if name.is_empty() {
        "(predeterminado)"
    } else {
        name
    }
}

fn start_type(n: u64) -> &'static str {
    match n {
        0 => "con el arranque del sistema (boot)",
        1 => "con el núcleo (system)",
        2 => "automático",
        3 => "manual",
        4 => "deshabilitado",
        _ => "desconocido",
    }
}

/// "1 archivo", "3 archivos".
pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// A size in bytes, as "85,3 MB".
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = bytes as f64;
    let mut u = 0;
    while v >= 1024.0 && u < UNITS.len() - 1 {
        v /= 1024.0;
        u += 1;
    }
    if u == 0 {
        format!("{bytes} B")
    } else {
        format!("{v:.1} {}", UNITS[u]).replace('.', ",")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::tests::snap;
    use crate::model::{MemPhoto, Root, RootKind};

    fn system() -> MemPhoto {
        let mut s = snap();
        s.meta
            .reg_roots
            .push("HKLM\\SYSTEM\\CurrentControlSet\\Services".into());
        s.meta.reg_roots.push("HKCU\\Software".into());
        s.meta.file_roots.push(Root {
            kind: RootKind::Tasks,
            path: "C:\\Windows\\System32\\Tasks".into(),
            shallow: false,
        });
        s.meta.file_roots.push(Root {
            kind: RootKind::RoamingAppData,
            path: "C:\\Users\\u\\AppData\\Roaming".into(),
            shallow: false,
        });
        s.key("HKLM\\SYSTEM\\CurrentControlSet\\Services", &[]);
        s.key(
            "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run",
            &[],
        );
        s.key(
            "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
            &[],
        );
        s.key("HKLM\\SYSTEM\\CurrentControlSet\\Services\\SharedAccess\\Parameters\\FirewallPolicy\\FirewallRules",
            &[],
        );
        s.dir("C:\\Windows\\System32\\Tasks");
        s.dir("C:\\Users\\u\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs\\Startup");
        s.dir("C:\\Program Files");
        s
    }

    #[test]
    fn windows_own_churn_is_hidden_but_an_installer_footprint_is_not() {
        let mut a = system();
        s_key(
            &mut a,
            "HKLM\\SYSTEM\\CurrentControlSet\\Services\\W32Time\\SecureTimeLimits",
            1,
        );
        s_key(
            &mut a,
            "HKLM\\SYSTEM\\CurrentControlSet\\Services\\bam\\State\\UserSettings\\S-1",
            1,
        );
        s_key(
            &mut a,
            "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\UserAssist\\{G}\\Count",
            1,
        );
        a.file("C:\\Users\\u\\AppData\\Roaming\\Discord\\Cache\\data_1", 10);
        a.dir("C:\\Users\\u\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs\\Startup");
        let mut b = a.clone();
        s_key(
            &mut b,
            "HKLM\\SYSTEM\\CurrentControlSet\\Services\\W32Time\\SecureTimeLimits",
            2,
        );
        s_key(
            &mut b,
            "HKLM\\SYSTEM\\CurrentControlSet\\Services\\bam\\State\\UserSettings\\S-1",
            2,
        );
        s_key(
            &mut b,
            "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\UserAssist\\{G}\\Count",
            2,
        );
        b.file("C:\\Users\\u\\AppData\\Roaming\\Discord\\Cache\\data_1", 20);
        // The real footprint, including a service hidden in a Cache-looking
        // folder name and a startup entry: none of it may be hidden.
        b.key(
            "HKLM\\SYSTEM\\CurrentControlSet\\Services\\Cache",
            &[("ImagePath", Value::string("x.exe"))],
        );
        b.key(
            "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run",
            &[("Foo", Value::string("foo.exe"))],
        );
        b.file("C:\\Users\\u\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs\\Startup\\x.log", 1);

        let r = build(&a, &b).unwrap();
        let shown: Vec<&str> = r.shown().map(|i| i.summary.as_str()).collect();
        assert_eq!(
            shown,
            vec![
                "Servicio nuevo: Cache",
                "Se añade al arranque: Foo",
                "Se añade al arranque: x.log"
            ]
        );
        assert_eq!(r.hidden(), 4);
        // Nothing is hidden without rules.
        let all = build_with(&a, &b, &Filter::none()).unwrap();
        assert_eq!(all.hidden(), 0);
        assert_eq!(all.items.len(), 7);
        // The service-definition values of an existing service stay services.
        let mut c = a.clone();
        c.key(
            "HKLM\\SYSTEM\\CurrentControlSet\\Services\\W32Time",
            &[("ImagePath", Value::string("old.exe"))],
        );
        let mut d = c.clone();
        d.key(
            "HKLM\\SYSTEM\\CurrentControlSet\\Services\\W32Time",
            &[("ImagePath", Value::string("evil.exe"))],
        );
        let r = build_with(&c, &d, &Filter::parse("ruido **").unwrap()).unwrap();
        assert_eq!(r.shown().count(), 1);
        assert_eq!(r.items[0].category, Category::Services);
    }

    fn s_key(s: &mut MemPhoto, path: &str, n: u32) {
        s.key(path, &[("v", Value::dword(n))]);
    }

    #[test]
    fn an_installer_footprint_reads_as_what_it_means() {
        let a = system();
        let mut b = a.clone();
        b.meta.taken = "2026-12-27 10:05:00".into();
        b.key(
            "HKLM\\SYSTEM\\CurrentControlSet\\Services\\FooUpdate",
            &[
                (
                    "ImagePath",
                    Value::string("\"C:\\Program Files\\Foo\\update.exe\""),
                ),
                ("Start", Value::dword(2)),
                ("Type", Value::dword(0x10)),
                ("DisplayName", Value::string("Foo Update Service")),
            ],
        );
        b.key(
            "HKCU\\Software\\Microsoft\\Windows\\CurrentVersion\\Run",
            &[("Foo", Value::string("C:\\Foo\\tray.exe --min"))],
        );
        b.key(
            "HKLM\\SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{F00}",
            &[
                ("DisplayName", Value::string("Foo Suite")),
                ("DisplayVersion", Value::string("3.1")),
            ],
        );
        b.key("HKLM\\SYSTEM\\CurrentControlSet\\Services\\SharedAccess\\Parameters\\FirewallPolicy\\FirewallRules",
            &[(
                "{R1}",
                Value::string(
                    "v2.31|Action=Allow|Active=TRUE|Dir=In|App=C:\\Foo\\foo.exe|Name=Foo Server|",
                ),
            )],
        );
        b.file("C:\\Windows\\System32\\Tasks\\FooUpdateTask", 3000);
        b.file("C:\\Users\\u\\AppData\\Roaming\\Microsoft\\Windows\\Start Menu\\Programs\\Startup\\Foo.lnk",
            900,
        );
        b.dir("C:\\Program Files\\Foo");
        b.file("C:\\Program Files\\Foo\\foo.exe", 3 * 1024 * 1024);

        let r = build(&a, &b).unwrap();
        let lines: Vec<(Category, &str)> = r
            .items
            .iter()
            .map(|i| (i.category, i.summary.as_str()))
            .collect();
        assert_eq!(
            lines,
            vec![
                (Category::Services, "Servicio nuevo: FooUpdate"),
                (Category::Startup, "Se añade al arranque: Foo"),
                (Category::Startup, "Se añade al arranque: Foo.lnk"),
                (Category::Tasks, "Tarea nueva: FooUpdateTask"),
                (Category::Firewall, "Regla nueva: Foo Server"),
                (Category::Programs, "Programa registrado: Foo Suite"),
                (
                    Category::ProgramFiles,
                    "Carpeta nueva: C:\\Program Files\\Foo"
                ),
            ]
        );
        let service = &r.items[0].details;
        assert!(service.contains(&"Ejecuta: \"C:\\Program Files\\Foo\\update.exe\"".to_string()));
        assert!(service.contains(&"Inicio: automático".to_string()));
        assert_eq!(
            r.items[1].details[0],
            "Ejecuta: \"C:\\Foo\\tray.exe --min\""
        );
        assert!(r.items[4].details.contains(&"Acción: Allow".to_string()));
        assert_eq!(r.items[6].details, vec!["1 archivo, 3,0 MB".to_string()]);
        assert!(r.categories().iter().take(5).all(|c| c.important()));
    }

    #[test]
    fn a_removed_service_is_described_from_the_photo_before() {
        let mut a = system();
        a.key(
            "HKLM\\SYSTEM\\CurrentControlSet\\Services\\foodrv",
            &[("Type", Value::dword(1)), ("Start", Value::dword(0))],
        );
        let b = system();
        let r = build(&a, &b).unwrap();
        assert_eq!(r.items.len(), 1);
        assert_eq!(r.items[0].summary, "Driver eliminado: foodrv");
        assert_eq!(r.items[0].kind, Kind::Removed);
        assert_eq!(
            r.items[0].details,
            vec!["Inicio: con el arranque del sistema (boot)".to_string()]
        );
    }

    #[test]
    fn sizes_read_naturally() {
        assert_eq!(size(512), "512 B");
        assert_eq!(size(1536), "1,5 KB");
        assert_eq!(size(85 * 1024 * 1024 + 300 * 1024), "85,3 MB");
    }
}
