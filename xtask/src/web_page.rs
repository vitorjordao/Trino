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
            let text = resolve(&project.root, &path)
                .and_then(|real| read(&real))
                .map_err(|e| format!("[web] template: {e}"))?;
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

/// The file or folder `path` really is, its links followed: an error when
/// that is outside the project at `root`.
fn resolve(root: &Path, path: &Path) -> Result<PathBuf, String> {
    let real = |p: &Path| {
        p.canonicalize()
            .map_err(|e| format!("{}: {e}", p.display()))
    };
    let (root, to) = (real(root)?, real(path)?);
    if to.starts_with(&root) {
        Ok(to)
    } else {
        Err(format!(
            "{} is a link out of the project, to {}",
            path.display(),
            to.display()
        ))
    }
}

/// Copy the project's loose files to the root of the build at `out`. None may
/// take the place of a file the build writes, or come from outside the
/// project. Names that start with a dot (`.env`, `.git`) stay behind: they are
/// returned, for the caller to say so.
pub fn copy_files(project: &Project, out: &Path) -> Result<Vec<PathBuf>, String> {
    let mut hidden = Vec::new();
    let Some(rel) = &project.web_files else {
        return Ok(hidden);
    };
    let from = project.root.join(rel);
    if !from.is_dir() {
        return Err(format!("[web] files: {} is not a folder", from.display()));
    }
    let real = resolve(&project.root, &from).map_err(|e| format!("[web] files: {e}"))?;
    if out.canonicalize().is_ok_and(|o| o.starts_with(&real)) {
        return Err(format!(
            "[web] files: {} holds the build itself",
            from.display()
        ));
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
    }
    let mut copy = Copy {
        root: &project.root,
        real_root: resolve(&project.root, &project.root)?,
        files: real.clone(),
        inside: vec![real],
        hidden: &mut hidden,
    };
    copy.folder(&from, out)
        .map_err(|e| format!("[web] files: {e}"))?;
    hidden.sort();
    Ok(hidden)
}

struct Copy<'a> {
    root: &'a Path,
    real_root: PathBuf,
    /// The folder `[web] files` names.
    files: PathBuf,
    /// The folders being copied, outermost first.
    inside: Vec<PathBuf>,
    hidden: &'a mut Vec<PathBuf>,
}

impl Copy<'_> {
    fn folder(&mut self, from: &Path, to: &Path) -> Result<(), String> {
        let fail = |e: std::io::Error| format!("{}: {e}", from.display());
        std::fs::create_dir_all(to).map_err(fail)?;
        for entry in std::fs::read_dir(from).map_err(fail)? {
            let name = entry.map_err(fail)?.file_name();
            let (path, to) = (from.join(&name), to.join(&name));
            if dotted(Path::new(&name)) {
                self.hidden.push(path);
                continue;
            }
            let real = resolve(self.root, &path)?;
            // A link may also reach a hidden name elsewhere in the project.
            let below = real
                .strip_prefix(&self.files)
                .or_else(|_| real.strip_prefix(&self.real_root));
            if below.is_ok_and(dotted) {
                self.hidden.push(path);
            } else if !real.is_dir() {
                std::fs::copy(&real, &to).map_err(|e| format!("{}: {e}", path.display()))?;
            } else if self.inside.contains(&real) {
                return Err(format!("{} links to a folder it is in", path.display()));
            } else {
                self.inside.push(real);
                self.folder(&path, &to)?;
                self.inside.pop();
            }
        }
        Ok(())
    }
}

/// Whether a name in `path` starts with a dot.
fn dotted(path: &Path) -> bool {
    path.components()
        .any(|c| matches!(c, Component::Normal(n) if n.to_string_lossy().starts_with('.')))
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

    #[test]
    fn hidden_names_stay_behind_and_are_named() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = project("files = \"web/files\"", "T", "d");
        p.root = dir.path().into();
        let (files, out) = (dir.path().join("web/files"), dir.path().join("out"));
        for d in [files.join(".git"), files.join("art"), out.clone()] {
            std::fs::create_dir_all(d).unwrap();
        }
        for f in [".env", ".git/HEAD", "art/.secret", "art/a.png"] {
            std::fs::write(files.join(f), "x").unwrap();
        }
        let left = copy_files(&p, &out).unwrap();
        let want = [".env", ".git", "art/.secret"].map(|f| files.join(f));
        assert_eq!(left, want);
        assert!(out.join("art/a.png").is_file());
        for f in [".env", ".git", "art/.secret"] {
            assert!(!out.join(f).exists(), "{f} was copied");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_link_never_brings_in_what_is_outside_the_project_or_hidden() {
        use std::os::unix::fs::symlink;
        let dir = tempfile::tempdir().unwrap();
        let (root, outside) = (dir.path().join("game"), dir.path().join("private"));
        let (files, out) = (root.join("web/files"), root.join("out"));
        for d in [&files, &outside, &out, &root.join("art")] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(outside.join("key.html"), "{{TITLE}}{{CANVAS_ID}}").unwrap();
        std::fs::write(root.join("art/a.png"), "a").unwrap();
        std::fs::write(root.join(".env"), "secret").unwrap();
        let mut p = project(
            "files = \"web/files\"\ntemplate = \"web/page.html\"",
            "T",
            "d",
        );
        p.root = root.clone();

        // A link inside the project is followed; one to a hidden file is not.
        symlink(root.join("art"), files.join("art")).unwrap();
        symlink(root.join(".env"), files.join("env.txt")).unwrap();
        assert_eq!(copy_files(&p, &out).unwrap(), [files.join("env.txt")]);
        assert!(out.join("art/a.png").is_file() && !out.join("env.txt").exists());

        for target in [outside.clone(), outside.join("key.html")] {
            symlink(&target, files.join("link")).unwrap();
            let e = copy_files(&p, &out).unwrap_err();
            assert!(
                e.contains("out of the project") && e.contains("link"),
                "{e}"
            );
            assert!(!out.join("link").exists());
            std::fs::remove_file(files.join("link")).unwrap();
        }
        symlink(&files, files.join("again")).unwrap();
        let e = copy_files(&p, &out).unwrap_err();
        assert!(e.contains("a folder it is in"), "{e}");

        symlink(outside.join("key.html"), root.join("web/page.html")).unwrap();
        let e = render(&p, &Facts::default()).unwrap_err();
        assert!(
            e.contains("[web] template") && e.contains("out of the project"),
            "{e}"
        );
        // The folder itself may be the link.
        std::fs::rename(&files, root.join("web/old")).unwrap();
        symlink(&outside, &files).unwrap();
        let e = copy_files(&p, &out).unwrap_err();
        assert!(
            e.contains("[web] files") && e.contains("out of the project"),
            "{e}"
        );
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
