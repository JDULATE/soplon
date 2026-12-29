//! What the CLI and the app show about undo: the plan's skipped items
//! grouped by reason, what a restore would do, and the papeleras there are.

use super::{Done, Journal, Skipped, list};
use std::path::{Path, PathBuf};

/// How many skipped items of each reason a plan lists by default.
pub const SKIPPED_SHOWN: usize = 5;

/// The skipped items that share a reason.
#[derive(Debug, Clone, PartialEq)]
pub struct SkipGroup {
    pub why: String,
    /// The first ones (all of them if there was no limit).
    pub shown: Vec<String>,
    /// How many more there are.
    pub more: usize,
}

/// Groups skipped items by reason, in the order each reason first shows
/// up, keeping at most `limit` of each (None: all). Noise alone can be
/// thousands of cache files, so lists show a few of each.
pub fn group_skipped(skipped: &[Skipped], limit: Option<usize>) -> Vec<SkipGroup> {
    let mut groups: Vec<SkipGroup> = Vec::new();
    for s in skipped {
        let i = match groups.iter().position(|g| g.why == s.why) {
            Some(i) => i,
            None => {
                groups.push(SkipGroup {
                    why: s.why.clone(),
                    shown: Vec::new(),
                    more: 0,
                });
                groups.len() - 1
            }
        };
        let g = &mut groups[i];
        if limit.is_none_or(|l| g.shown.len() < l) {
            g.shown.push(s.what.clone());
        } else {
            g.more += 1;
        }
    }
    groups
}

/// What restoring a papelera would do, before doing it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RestorePlan {
    /// Steps a previous restore already put back.
    pub already: usize,
    /// What would be put back, newest first, if each is still as the undo
    /// left it.
    pub todo: Vec<String>,
    /// Left out because they contain one of the excluded texts.
    pub excluded: Vec<String>,
}

/// The restore plan for a journal, leaving out the steps whose
/// description contains any of `exclude` (ignoring case), as
/// [`super::restore_with`] does.
pub fn restore_plan(j: &Journal, exclude: &[String]) -> RestorePlan {
    let low: Vec<String> = exclude.iter().map(|e| e.to_lowercase()).collect();
    let excluded = |d: &Done| {
        let w = d.what.to_lowercase();
        low.iter().any(|e| w.contains(e))
    };
    let mut p = RestorePlan::default();
    for d in j.done.iter().rev() {
        if d.restored {
            p.already += 1;
        } else if excluded(d) {
            p.excluded.push(d.what.clone());
        } else {
            p.todo.push(d.what.clone());
        }
    }
    p
}

/// A papelera, as listed.
#[derive(Debug, Clone, PartialEq)]
pub struct Papelera {
    pub path: PathBuf,
    /// The folder's name ("20261227-104010").
    pub name: String,
    /// The journal's summary, or why it cannot be read.
    pub info: Result<Summary, String>,
}

/// The gist of a papelera's journal.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Summary {
    /// When the undo ran.
    pub created: String,
    pub before: String,
    pub after: String,
    /// Changes the undo did.
    pub done: usize,
    /// Of those, how many a restore already put back.
    pub restored_steps: usize,
    /// Whether everything was put back.
    pub restored: bool,
}

impl Summary {
    pub fn of(j: &Journal) -> Summary {
        Summary {
            created: j.created.clone(),
            before: j.before.clone(),
            after: j.after.clone(),
            done: j.done.len(),
            restored_steps: j.done.iter().filter(|d| d.restored).count(),
            restored: j.restored,
        }
    }
}

/// The papeleras in `dir`, oldest first.
pub fn papeleras(dir: &Path) -> Vec<Papelera> {
    list(dir)
        .into_iter()
        .map(|path| Papelera {
            name: path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("?")
                .to_string(),
            info: Journal::load(&path)
                .map(|j| Summary::of(&j))
                .map_err(|e| e.to_string()),
            path,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::undo::Undo;

    fn skip(what: &str, why: &str) -> Skipped {
        Skipped {
            what: what.into(),
            why: why.into(),
        }
    }

    #[test]
    fn skipped_items_are_grouped_by_reason_in_order() {
        let mut s = vec![skip("a", "ruido"), skip("b", "existía")];
        for n in 0..7 {
            s.push(skip(&format!("r{n}"), "ruido"));
        }
        let g = group_skipped(&s, Some(SKIPPED_SHOWN));
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].why, "ruido");
        assert_eq!(g[0].shown, ["a", "r0", "r1", "r2", "r3"]);
        assert_eq!(g[0].more, 3);
        assert_eq!(g[1].why, "existía");
        assert_eq!(g[1].shown, ["b"]);
        assert_eq!(g[1].more, 0);

        let all = group_skipped(&s, None);
        assert_eq!(all[0].shown.len(), 8);
        assert_eq!(all[0].more, 0);
        assert!(group_skipped(&[], Some(5)).is_empty());
    }

    fn done(what: &str, restored: bool) -> Done {
        Done {
            what: what.into(),
            undo: Undo::DeleteKey {
                path: "HKCU\\Software\\X".into(),
            },
            left: None,
            restored,
        }
    }

    fn journal() -> Journal {
        Journal {
            version: 1,
            created: "2026-12-27 10:40:10".into(),
            before: "2026-12-27 10:31:05".into(),
            after: "2026-12-27 10:34:52".into(),
            done: vec![
                done("Borrar la clave HKCU\\Software\\Foo", false),
                done("Mover a la papelera la carpeta C:\\Foo", true),
                done("Borrar la tarea programada \\FooUpdate", false),
            ],
            restored: false,
        }
    }

    #[test]
    fn restore_plan_goes_newest_first_and_honours_exclusions() {
        let j = journal();
        let p = restore_plan(&j, &[]);
        assert_eq!(p.already, 1);
        assert_eq!(
            p.todo,
            [
                "Borrar la tarea programada \\FooUpdate",
                "Borrar la clave HKCU\\Software\\Foo"
            ]
        );
        assert!(p.excluded.is_empty());

        let p = restore_plan(&j, &["TAREA".into()]);
        assert_eq!(p.todo, ["Borrar la clave HKCU\\Software\\Foo"]);
        assert_eq!(p.excluded, ["Borrar la tarea programada \\FooUpdate"]);
    }

    #[test]
    fn papeleras_are_listed_with_their_summary() {
        let dir = std::env::temp_dir().join(format!("soplon-listing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        journal().save(&dir.join("20261227-104010")).unwrap();
        let mut j = journal();
        j.done.iter_mut().for_each(|d| d.restored = true);
        j.restored = true;
        j.save(&dir.join("20261228-090000")).unwrap();
        std::fs::create_dir_all(dir.join("20261228-100000")).unwrap();
        std::fs::write(dir.join("20261228-100000").join(crate::undo::JOURNAL), "{").unwrap();
        std::fs::create_dir_all(dir.join("sin-diario")).unwrap();

        let all = papeleras(&dir);
        let names: Vec<&str> = all.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            ["20261227-104010", "20261228-090000", "20261228-100000"]
        );
        let first = all[0].info.as_ref().unwrap();
        assert_eq!(first.done, 3);
        assert_eq!(first.restored_steps, 1);
        assert!(!first.restored);
        assert_eq!(first.created, "2026-12-27 10:40:10");
        assert!(all[1].info.as_ref().unwrap().restored);
        assert!(all[2].info.is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
