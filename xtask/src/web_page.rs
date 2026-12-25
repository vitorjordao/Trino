//! The Web build's page (issue #201, ADR 0071): the engine's
//! `apps/web/index.html`, or the project's own (`trino.toml` `[web]
//! template`), with its `{{MARKERS}}` filled in, and the project's loose
//! files beside it (`[web] files`: icons, a loading picture).

use std::path::{Component, Path, PathBuf};

use crate::project::Project;

/// The markers a project's page may use, and whether it must.
const MARKERS: [(&str, bool); 5] = [
    ("TITLE", true),
    ("CANVAS_ID", true),
    ("DESCRIPTION", false),
    ("WASM_BYTES", false),
    ("PACK_BYTES", false),
];

/// What the build knows and the page may show.
#[derive(Clone, Debug, Default)]
pub struct Facts {
    /// `trino.wasm` and `assets/trino.pak`, in bytes: a total for the
    /// loading bar where the server gives none.
    pub wasm_bytes: u64,
    pub pack_bytes: u64,
}

/// `text`, the engine's page, filled in.
pub fn engine_page(text: &str, project: &Project) -> String {
    text.replace("{{TITLE}}", &html_escape(&project.web_title))
        .replace("{{CANVAS_ID}}", &project.web_canvas_id)
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Safe in an element's text and in a quoted attribute.
fn attribute_escape(s: &str) -> String {
    html_escape(s).replace('"', "&quot;").replace('\'', "&#39;")
}

/// `text`, a project's page at `path` (named in errors), filled in. Every
/// value goes in once: a marker inside a title stays text.
pub fn project_page(
    text: &str,
    path: &Path,
    project: &Project,
    facts: &Facts,
) -> Result<String, String> {
    let at = path.display();
    let id = &project.web_canvas_id;
    if id.is_empty()
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
        return Err(format!("[web] canvas_id `{id}`: use [A-Za-z0-9_-]"));
    }
    let missing: Vec<String> = MARKERS
        .iter()
        .filter(|(name, required)| *required && !text.contains(&format!("{{{{{name}}}}}")))
        .map(|(name, _)| format!("{{{{{name}}}}}"))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "{at}: the page has no {} (the engine fills it in: apps/web/index.html shows where)",
            missing.join(" and no ")
        ));
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        // Only `{{UPPER_CASE}}` is a marker: a script may nest braces.
        let name = rest[2..].find("}}").map(|end| &rest[2..2 + end]);
        let name =
            name.filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_uppercase() || c == '_'));
        let Some(name) = name else {
            out.push('{');
            rest = &rest[1..];
            continue;
        };
        match name {
            "TITLE" => out.push_str(&attribute_escape(&project.web_title)),
            "DESCRIPTION" => out.push_str(&attribute_escape(&project.description)),
            "CANVAS_ID" => out.push_str(id),
            "WASM_BYTES" => out.push_str(&facts.wasm_bytes.to_string()),
            "PACK_BYTES" => out.push_str(&facts.pack_bytes.to_string()),
            other => {
                let known: Vec<String> = MARKERS
                    .iter()
                    .map(|(n, _)| format!("{{{{{n}}}}}"))
                    .collect();
                return Err(format!(
                    "{at}: unknown marker {{{{{other}}}}} (there are {})",
                    known.join(", ")
                ));
            }
        }
        rest = &rest[name.len() + 4..];
    }
    out.push_str(rest);
    Ok(out)
}

/// The page of `project`'s build.
pub fn render(project: &Project, facts: &Facts) -> Result<String, String> {
    let read = |p: &Path| std::fs::read_to_string(p).map_err(|e| format!("{}: {e}", p.display()));
    match &project.web_template {
        None => {
            let text = read(&project.engine.join("apps/web/index.html"))?;
            Ok(engine_page(&text, project))
        }
        Some(rel) => {
            let path = project.root.join(rel);
            let text = read(&path).map_err(|e| format!("[web] template: {e}"))?;
            project_page(&text, &path, project, facts)
        }
    }
}

/// `[web] {key}` as a path inside the project.
pub fn inside_project(key: &str, value: String) -> Result<PathBuf, String> {
    let path = PathBuf::from(&value);
    let inside = !value.is_empty()
        && !value.contains('\\')
        && path
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir));
    if inside {
        Ok(path)
    } else {
        Err(format!(
            "[web] {key} = \"{value}\": a path inside the project, from its root"
        ))
    }
}

/// Copy the project's loose files to the root of the build at `out`. None may
/// take the place of a file the build writes.
pub fn copy_files(project: &Project, out: &Path) -> Result<(), String> {
    let Some(rel) = &project.web_files else {
        return Ok(());
    };
    let from = project.root.join(rel);
    if !from.is_dir() {
        return Err(format!("[web] files: {} is not a folder", from.display()));
    }
    for entry in std::fs::read_dir(&from).map_err(|e| format!("{}: {e}", from.display()))? {
        let name = entry.map_err(|e| e.to_string())?.file_name();
        let lower = name.to_string_lossy().to_ascii_lowercase();
        let ours = [
            "index.html",
            "trino.js",
            "trino.wasm",
            "assets",
            "basis",
            "snippets",
        ];
        if ours.contains(&lower.as_str()) {
            return Err(format!(
                "[web] files: {} would replace the build's own {lower}",
                from.join(&name).display()
            ));
        }
        copy_tree(&from.join(&name), &out.join(&name))?;
    }
    Ok(())
}

fn copy_tree(from: &Path, to: &Path) -> Result<(), String> {
    let fail = |e: std::io::Error| format!("{}: {e}", from.display());
    if from.is_dir() {
        std::fs::create_dir_all(to).map_err(fail)?;
        for entry in std::fs::read_dir(from).map_err(fail)? {
            let name = entry.map_err(fail)?.file_name();
            copy_tree(&from.join(&name), &to.join(&name))?;
        }
        return Ok(());
    }
    std::fs::copy(from, to).map(|_| ()).map_err(fail)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project(web: &str, title: &str, description: &str) -> Project {
        let text = format!(
            "[project]\nname = \"g\"\ntitle = \"G\"\ndescription = {description:?}\n\
             platforms = [\"web\"]\n[web]\npage_title = {title:?}\n{web}"
        );
        Project::parse(&text, "/g".into(), crate::project::engine_root()).unwrap()
    }

    fn fill(text: &str, p: &Project) -> Result<String, String> {
        let facts = Facts {
            wasm_bytes: 50,
            pack_bytes: 70,
        };
        project_page(text, Path::new("web/index.html"), p, &facts)
    }

    #[test]
    fn without_a_template_the_page_is_the_engines_byte_for_byte() {
        let p = project("", "Tom & \"Jerry\" <3 '", "d");
        let source =
            std::fs::read_to_string(crate::project::engine_root().join("apps/web/index.html"))
                .unwrap();
        let expected = source
            .replace("{{TITLE}}", "Tom &amp; \"Jerry\" &lt;3 '")
            .replace("{{CANVAS_ID}}", "trino-canvas");
        assert_eq!(render(&p, &Facts::default()).unwrap(), expected);
    }

    #[test]
    fn a_forgotten_marker_is_named() {
        let p = project("", "T", "d");
        let e = fill("<title>{{TITLE}}</title>", &p).unwrap_err();
        assert!(
            e.contains("web/index.html") && e.contains("{{CANVAS_ID}}"),
            "{e}"
        );
        assert!(!e.contains("no {{TITLE}}"), "{e}");
        let e = fill("<canvas>", &p).unwrap_err();
        assert!(
            e.contains("{{TITLE}}") && e.contains("{{CANVAS_ID}}"),
            "{e}"
        );
        let e = fill("{{TITLE}}{{CANVAS_ID}}{{TITEL}}", &p).unwrap_err();
        assert!(e.contains("unknown marker {{TITEL}}"), "{e}");
    }

    #[test]
    fn values_are_escaped_and_go_in_once() {
        let p = project(
            "canvas_id = \"stage\"",
            "\"><script>'&{{CANVAS_ID}}",
            "a \"b\" <c>",
        );
        let page = "{{TITLE}}|{{CANVAS_ID}}|{{DESCRIPTION}}|{{WASM_BYTES}}+{{PACK_BYTES}}";
        assert_eq!(
            fill(page, &p).unwrap(),
            "&quot;&gt;&lt;script&gt;&#39;&amp;{{CANVAS_ID}}|stage|a &quot;b&quot; &lt;c&gt;|50+70"
        );
    }

    #[test]
    fn a_scripts_own_braces_are_left_alone() {
        let p = project("", "T", "d");
        let page = "{{TITLE}}{{CANVAS_ID}} f({a:{b:1}}); {{{x}}} {{ y }} {{";
        assert_eq!(
            fill(page, &p).unwrap(),
            "Ttrino-canvas f({a:{b:1}}); {{{x}}} {{ y }} {{"
        );
    }

    #[test]
    fn the_page_and_its_files_are_the_projects_own() {
        for bad in ["/etc/passwd", "../page.html", "a/../../b", "", "..\\x"] {
            let e = inside_project("template", bad.into()).unwrap_err();
            assert!(e.contains("inside the project"), "{bad}: {e}");
        }
        assert!(inside_project("template", "./web/index.html".into()).is_ok());
    }

    #[test]
    fn loose_files_go_beside_the_page_and_never_over_the_build() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = project("files = \"web/files\"", "T", "d");
        p.root = dir.path().into();
        let out = dir.path().join("out");
        std::fs::create_dir_all(&out).unwrap();
        assert!(copy_files(&p, &out).unwrap_err().contains("not a folder"));
        let files = dir.path().join("web/files");
        std::fs::create_dir_all(files.join("art")).unwrap();
        std::fs::write(files.join("icon.png"), "i").unwrap();
        std::fs::write(files.join("art/logo.svg"), "l").unwrap();
        copy_files(&p, &out).unwrap();
        assert_eq!(std::fs::read(out.join("icon.png")).unwrap(), b"i");
        assert_eq!(std::fs::read(out.join("art/logo.svg")).unwrap(), b"l");
        std::fs::write(files.join("Trino.js"), "x").unwrap();
        let e = copy_files(&p, &out).unwrap_err();
        assert!(e.contains("trino.js"), "{e}");
    }

    #[test]
    fn every_name_the_build_writes_is_reserved() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = project("files = \"files\"", "T", "d");
        p.root = dir.path().into();
        let (files, out) = (dir.path().join("files"), dir.path().join("out"));
        std::fs::create_dir_all(&out).unwrap();
        for name in [
            "index.html",
            "trino.js",
            "trino.wasm",
            "assets",
            "basis",
            "snippets",
        ] {
            std::fs::create_dir_all(files.join(name)).unwrap();
            let e = copy_files(&p, &out).unwrap_err();
            assert!(e.contains(&format!("the build's own {name}")), "{e}");
            std::fs::remove_dir(files.join(name)).unwrap();
        }
        copy_files(&p, &out).unwrap();
    }

    /// The page new projects get: every marker, nothing of the engine's
    /// developer page, nothing from the network.
    #[test]
    fn the_starter_page_builds_and_stays_local() {
        let path = crate::project::engine_root().join("templates/standalone/web/index.html");
        let text = std::fs::read_to_string(&path).unwrap();
        let page = fill(&text, &project("", "My Game", "About it")).unwrap();
        assert!(page.contains("<title>My Game</title>"));
        assert!(page.contains("content=\"About it\""));
        assert!(page.contains("viewport-fit=cover"));
        for dev in ["toolbar", "btn-lock", "trino-log"] {
            assert!(!page.contains(dev), "{dev} is the engine's developer page");
        }
        let local = page.replace("http://www.w3.org/2000/svg", "");
        for remote in ["http://", "https://", "src=\"//", "@import"] {
            assert!(!local.contains(remote), "the page asks for {remote}");
        }
    }
}
