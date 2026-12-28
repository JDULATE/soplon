//! The report as one self-contained HTML page: no external files, light and
//! dark themes, sections that open and close without scripts, and a small
//! inline script only for the search box.

use crate::report::{Category, Item, Kind, Report};
use std::fmt::Write;

/// Escapes text for HTML element content and attribute values.
pub fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

const STYLE: &str = r#"
:root{color-scheme:light dark;--bg:#f6f4ef;--panel:#fff;--ink:#1d2228;--muted:#5d6670;--line:#e2ddd2;
--accent:#b5482a;--add:#1f7a4d;--del:#b3261e;--chg:#8a5a00;--chip:#efe9dd}
@media (prefers-color-scheme:dark){:root{--bg:#121417;--panel:#1b1f24;--ink:#e8eaed;--muted:#9aa4ae;
--line:#2c333b;--accent:#ff8a5c;--add:#5cc98f;--del:#ff7b72;--chg:#e3b341;--chip:#262c33}}
*{box-sizing:border-box}
body{margin:0;background:var(--bg);color:var(--ink);font:15px/1.5 "Segoe UI",system-ui,sans-serif}
main{max-width:980px;margin:0 auto;padding:32px 20px 64px}
h1{font-size:28px;margin:0 0 4px}h1 span{color:var(--accent)}
.sub{color:var(--muted);margin:0 0 20px}
.warn{background:var(--chip);border-left:4px solid var(--chg);padding:10px 14px;border-radius:8px;margin:0 0 18px}
.note{color:var(--muted);margin:0 0 14px}
.chips{display:flex;flex-wrap:wrap;gap:8px;margin:0 0 20px;padding:0;list-style:none}
.chips a{display:inline-block;background:var(--panel);border:1px solid var(--line);border-radius:999px;
padding:4px 12px;color:var(--ink);text-decoration:none}
.chips a.imp{border-color:var(--accent)}
.chips b{color:var(--accent)}
label.search{display:block;margin:0 0 20px}
label.search input{width:100%;padding:10px 12px;border-radius:10px;border:1px solid var(--line);
background:var(--panel);color:var(--ink);font:inherit}
details.cat{background:var(--panel);border:1px solid var(--line);border-radius:12px;margin:0 0 12px}
details.cat>summary{cursor:pointer;padding:12px 16px;font-weight:600;list-style-position:inside}
details.cat>summary .n{color:var(--muted);font-weight:400}
details.cat.imp>summary{border-left:4px solid var(--accent);border-radius:12px}
ul.items{list-style:none;margin:0;padding:0 16px 12px}
ul.items li{border-top:1px solid var(--line);padding:8px 0}
.k{display:inline-block;width:1.4em;font-weight:700;text-align:center}
.added .k{color:var(--add)}.removed .k{color:var(--del)}.changed .k{color:var(--chg)}
.s{word-break:break-all}
ul.det{margin:4px 0 0 1.4em;padding:0;list-style:none;color:var(--muted);font-family:Consolas,monospace;
font-size:13px;word-break:break-all}
.empty{background:var(--panel);border:1px solid var(--line);border-radius:12px;padding:24px;text-align:center}
footer{color:var(--muted);font-size:13px;margin-top:32px}
.sr{position:absolute;left:-9999px}
"#;

const SCRIPT: &str = r#"
const q=document.getElementById('q');
q&&q.addEventListener('input',()=>{const t=q.value.toLowerCase();
document.querySelectorAll('ul.items li').forEach(li=>{li.hidden=t&&!li.textContent.toLowerCase().includes(t)});
document.querySelectorAll('details.cat').forEach(d=>{const any=[...d.querySelectorAll('li')].some(li=>!li.hidden);
d.hidden=!any;if(t&&any)d.open=true;});});
"#;

fn kind_class(k: Kind) -> &'static str {
    match k {
        Kind::Added => "added",
        Kind::Removed => "removed",
        Kind::Changed => "changed",
    }
}

fn kind_label(k: Kind) -> &'static str {
    match k {
        Kind::Added => "Añadido",
        Kind::Removed => "Eliminado",
        Kind::Changed => "Cambiado",
    }
}

fn anchor(c: Category) -> String {
    format!("{c:?}").to_lowercase()
}

/// Renders the whole page.
pub fn render(r: &Report) -> String {
    let mut h = String::with_capacity(16 * 1024 + r.items.len() * 256);
    let title = format!("Soplón · cambios entre {} y {}", r.before, r.after);
    let _ = write!(
        h,
        "<!doctype html>\n<html lang=\"es\"><head><meta charset=\"utf-8\">\
         <meta name=\"viewport\" content=\"width=device-width,initial-scale=1\">\
         <title>{}</title><style>{STYLE}</style></head><body><main>",
        escape(&title)
    );
    let _ = write!(
        h,
        "<h1>Soplón<span>.</span></h1><p class=\"sub\">Cambios entre <b>{}</b> y <b>{}</b></p>",
        escape(&r.before),
        escape(&r.after)
    );
    if !r.admin {
        h.push_str(
            "<p class=\"warn\" role=\"note\">Las fotos no se tomaron como administrador: \
             las tareas programadas y algunas claves protegidas no se compararon.</p>",
        );
    }
    let shown = r.shown().count();
    let hidden = r.hidden();
    if hidden > 0 {
        let _ = write!(
            h,
            "<p class=\"note\">{} ocultos como ruido: cambios que Windows y otras apps hacen solos.</p>",
            crate::report::count(hidden, "cambio", "cambios")
        );
    }
    if shown == 0 {
        h.push_str("<p class=\"empty\">No cambió nada en lo que Soplón vigila.</p>");
    } else {
        let cats = r.categories();
        let _ = write!(
            h,
            "<p>{} cambios en {} categorías.</p><nav aria-label=\"Categorías\"><ul class=\"chips\">",
            shown,
            cats.len()
        );
        for c in &cats {
            let _ = write!(
                h,
                "<li><a href=\"#{}\"{}>{} <b>{}</b></a></li>",
                anchor(*c),
                if c.important() { " class=\"imp\"" } else { "" },
                escape(c.title()),
                r.count(*c)
            );
        }
        h.push_str(
            "</ul></nav><label class=\"search\"><span class=\"sr\">Buscar</span>\
             <input id=\"q\" type=\"search\" placeholder=\"Buscar en el informe…\"></label>",
        );
        for c in cats {
            let items: Vec<&Item> = r.shown().filter(|i| i.category == c).collect();
            let _ = write!(
                h,
                "<details class=\"cat{}\" id=\"{}\"{}><summary>{} <span class=\"n\">({})</span></summary><ul class=\"items\">",
                if c.important() { " imp" } else { "" },
                anchor(c),
                if c.important() { " open" } else { "" },
                escape(c.title()),
                items.len()
            );
            for i in items {
                let _ = write!(
                    h,
                    "<li class=\"{}\"><span class=\"k\" title=\"{}\" aria-label=\"{}\">{}</span><span class=\"s\">{}</span>",
                    kind_class(i.kind),
                    kind_label(i.kind),
                    kind_label(i.kind),
                    i.kind.sign(),
                    escape(&i.summary)
                );
                if !i.details.is_empty() {
                    h.push_str("<ul class=\"det\">");
                    for d in &i.details {
                        let _ = write!(h, "<li>{}</li>", escape(d));
                    }
                    h.push_str("</ul>");
                }
                h.push_str("</li>");
            }
            h.push_str("</ul></details>");
        }
    }
    let _ = writeln!(
        h,
        "<footer>Generado por Soplón {}.</footer></main><script>{SCRIPT}</script></body></html>",
        env!("CARGO_PKG_VERSION")
    );
    h
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::Change;

    fn item(category: Category, kind: Kind, summary: &str, details: &[&str]) -> Item {
        Item {
            category,
            kind,
            summary: summary.into(),
            details: details.iter().map(|d| d.to_string()).collect(),
            change: Change::FileAdded {
                path: "C:\\x".into(),
                size: 1,
            },
            noise: false,
        }
    }

    #[test]
    fn text_is_escaped() {
        assert_eq!(
            escape("<a href=\"x\">&'"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;"
        );
        let r = Report {
            before: "<antes>".into(),
            after: "después".into(),
            admin: true,
            items: vec![item(
                Category::Startup,
                Kind::Added,
                "Se añade: <script>alert(1)</script>",
                &["Ejecuta: \"a&b\""],
            )],
        };
        let page = render(&r);
        assert!(!page.contains("<script>alert"));
        assert!(page.contains("&lt;script&gt;alert(1)&lt;/script&gt;"));
        assert!(page.contains("Ejecuta: &quot;a&amp;b&quot;"));
        assert!(page.contains("&lt;antes&gt;"));
    }

    #[test]
    fn important_categories_come_first_and_open() {
        let r = Report {
            before: "a".into(),
            after: "b".into(),
            admin: false,
            items: vec![
                item(
                    Category::Services,
                    Kind::Added,
                    "Servicio nuevo: Foo",
                    &["Inicio: automático"],
                ),
                item(Category::UserData, Kind::Changed, "Archivo modificado", &[]),
                item(Category::UserData, Kind::Removed, "Archivo eliminado", &[]),
            ],
        };
        let page = render(&r);
        let svc = page.find("id=\"services\"").unwrap();
        let usr = page.find("id=\"userdata\"").unwrap();
        assert!(svc < usr);
        assert!(page.contains("class=\"cat imp\" id=\"services\" open"));
        assert!(page.contains("class=\"cat\" id=\"userdata\">"));
        assert!(page.contains("(2)"));
        assert!(page.contains("class=\"warn\""));
        assert!(page.starts_with("<!doctype html>"));
        // Nothing is loaded from elsewhere.
        assert!(!page.contains("http://") && !page.contains("https://"));
    }

    #[test]
    fn an_empty_report_says_so() {
        let r = Report {
            before: "a".into(),
            after: "b".into(),
            admin: true,
            items: vec![],
        };
        assert!(render(&r).contains("No cambió nada"));
    }
}
