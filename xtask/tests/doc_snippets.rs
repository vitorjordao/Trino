//! The code in the guides is the project's own code, and stays so.
//!
//! A fenced block in a Markdown page under `docs/` (or the top-level
//! `README.md`) that sits right under a marker line
//!
//! ```text
//! <!-- snippet: examples/castle64/src/lib.rs#camera-light -->
//! ```
//!
//! must equal, after trimming the common indentation, the lines between
//! `// snippet: camera-light` and `// snippet: end` in that file. And every
//! such marker in the sources (`examples/`, `templates/`, `crates/`) must be
//! shown by at least one page, so a marker never outlives its snippet.
//!
//! Fix a failure by copying the source's lines into the page again (the
//! message prints them), or by moving the markers in the source when the
//! code they wrapped moved. The markers are plain comments: free on every
//! target.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const START: &str = "// snippet: ";
const END: &str = "// snippet: end";
const DOC_MARK: &str = "<!-- snippet:";

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// A block a page shows: where, which source and marker, and its text.
#[derive(Debug)]
struct DocSnippet {
    page: String,
    line: usize,
    file: String,
    name: String,
    text: String,
}

/// Trim the lines' common indentation and the blank lines around them.
fn dedent(lines: &[&str]) -> String {
    let mut lines: Vec<&str> = lines.iter().map(|l| l.trim_end()).collect();
    while lines.first().is_some_and(|l| l.is_empty()) {
        lines.remove(0);
    }
    while lines.last().is_some_and(|l| l.is_empty()) {
        lines.pop();
    }
    let indent = lines
        .iter()
        .filter(|l| !l.is_empty())
        .map(|l| l.len() - l.trim_start().len())
        .min()
        .unwrap_or(0);
    lines
        .iter()
        .map(|l| if l.is_empty() { "" } else { &l[indent..] })
        .collect::<Vec<_>>()
        .join("\n")
}

/// The marked blocks of one Markdown page. A marker must be followed
/// directly by a fence.
fn doc_snippets(page: &str, text: &str) -> Result<Vec<DocSnippet>, String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let t = lines[i].trim();
        if !(t.starts_with(DOC_MARK) && t.ends_with("-->")) {
            i += 1;
            continue;
        }
        let spec = t[DOC_MARK.len()..t.len() - 3].trim();
        let (file, name) = spec
            .split_once('#')
            .ok_or_else(|| format!("{page}:{}: `{spec}` is not <path>#<name>", i + 1))?;
        let fence = lines.get(i + 1).map(|l| l.trim()).unwrap_or("");
        if !fence.starts_with("```") {
            return Err(format!(
                "{page}:{}: a snippet marker must be followed by a ``` fence",
                i + 1
            ));
        }
        let mut j = i + 2;
        while j < lines.len() && lines[j].trim() != "```" {
            j += 1;
        }
        if j == lines.len() {
            return Err(format!("{page}:{}: the fence never closes", i + 2));
        }
        out.push(DocSnippet {
            page: page.to_string(),
            line: i + 1,
            file: file.trim().to_string(),
            name: name.trim().to_string(),
            text: dedent(&lines[i + 2..j]),
        });
        i = j + 1;
    }
    Ok(out)
}

/// The marked regions of one source file, by name.
fn source_snippets(file: &str, text: &str) -> Result<BTreeMap<String, String>, String> {
    let lines: Vec<&str> = text.lines().collect();
    let mut out = BTreeMap::new();
    let mut open: Option<(String, usize)> = None;
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim();
        if t == END {
            let (name, from) = open
                .take()
                .ok_or_else(|| format!("{file}:{}: `{END}` without a start", i + 1))?;
            if out.insert(name.clone(), dedent(&lines[from..i])).is_some() {
                return Err(format!("{file}:{}: snippet `{name}` twice", i + 1));
            }
        } else if let Some(name) = t.strip_prefix(START) {
            if let Some((other, _)) = &open {
                return Err(format!(
                    "{file}:{}: snippet `{name}` starts inside `{other}`",
                    i + 1
                ));
            }
            open = Some((name.trim().to_string(), i + 1));
        }
    }
    match open {
        Some((name, _)) => Err(format!("{file}: snippet `{name}` never ends")),
        None => Ok(out),
    }
}

fn walk(dir: &Path, ext: &str, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let p = e.path();
        let name = e.file_name();
        let name = name.to_string_lossy();
        if p.is_dir() {
            if name != "target" && !name.starts_with('.') && name != "node_modules" {
                walk(&p, ext, out);
            }
        } else if p.extension().is_some_and(|x| x == ext) {
            out.push(p);
        }
    }
}

fn rel(p: &Path) -> String {
    p.strip_prefix(root())
        .unwrap_or(p)
        .to_string_lossy()
        .replace('\\', "/")
}

/// Every page's blocks.
fn all_doc_snippets() -> Vec<DocSnippet> {
    let mut pages = vec![root().join("README.md")];
    walk(&root().join("docs"), "md", &mut pages);
    let mut out = Vec::new();
    for p in pages {
        let text = std::fs::read_to_string(&p).unwrap();
        out.extend(doc_snippets(&rel(&p), &text).unwrap_or_else(|e| panic!("{e}")));
    }
    out
}

/// Every marked region in the sources, by `(file, name)`.
fn all_source_snippets() -> BTreeMap<(String, String), String> {
    let mut files = Vec::new();
    for dir in ["examples", "templates", "crates"] {
        walk(&root().join(dir), "rs", &mut files);
    }
    let mut out = BTreeMap::new();
    for p in files {
        let text = std::fs::read_to_string(&p).unwrap();
        if !text.contains(START) {
            continue;
        }
        let file = rel(&p);
        for (name, body) in source_snippets(&file, &text).unwrap_or_else(|e| panic!("{e}")) {
            out.insert((file.clone(), name), body);
        }
    }
    out
}

/// The differences, one message per block.
fn mismatches(
    docs: &[DocSnippet],
    sources: &BTreeMap<(String, String), String>,
    read: &dyn Fn(&str) -> Option<String>,
) -> Vec<String> {
    let mut errors = Vec::new();
    for d in docs {
        let key = (d.file.clone(), d.name.clone());
        let want = match sources.get(&key) {
            Some(w) => w.clone(),
            None => match read(&d.file) {
                None => {
                    errors.push(format!("{}:{}: no file {}", d.page, d.line, d.file));
                    continue;
                }
                Some(text) => match source_snippets(&d.file, &text) {
                    Ok(map) => match map.get(&d.name) {
                        Some(w) => w.clone(),
                        None => {
                            errors.push(format!(
                                "{}:{}: {} has no `{START}{}` region",
                                d.page, d.line, d.file, d.name
                            ));
                            continue;
                        }
                    },
                    Err(e) => {
                        errors.push(e);
                        continue;
                    }
                },
            },
        };
        if d.text != want {
            errors.push(format!(
                "{}:{}: the block differs from {}#{}; the source says:\n{want}\n",
                d.page, d.line, d.file, d.name
            ));
        }
    }
    errors
}

#[test]
fn every_doc_snippet_equals_its_source() {
    let docs = all_doc_snippets();
    assert!(
        docs.len() >= 10,
        "the cookbook's snippets went missing ({} found)",
        docs.len()
    );
    let sources = all_source_snippets();
    let read = |f: &str| std::fs::read_to_string(root().join(f)).ok();
    let errors = mismatches(&docs, &sources, &read);
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}

#[test]
fn every_source_snippet_is_shown_by_a_page() {
    let used: BTreeSet<(String, String)> = all_doc_snippets()
        .into_iter()
        .map(|d| (d.file, d.name))
        .collect();
    let unused: Vec<String> = all_source_snippets()
        .into_keys()
        .filter(|k| !used.contains(k))
        .map(|(f, n)| format!("{f}#{n}"))
        .collect();
    assert!(
        unused.is_empty(),
        "markers no page shows (remove them, or show them): {unused:?}"
    );
}

#[test]
fn the_checker_catches_drift_and_broken_markers() {
    let source = "fn f() {\n    // snippet: demo\n    let a = 1;\n    let b = a + 1;\n    // snippet: end\n}\n";
    let sources = BTreeMap::from([(
        ("x.rs".to_string(), "demo".to_string()),
        source_snippets("x.rs", source).unwrap()["demo"].clone(),
    )]);
    let none = |_: &str| None;
    let page = "<!-- snippet: x.rs#demo -->\n```rust\nlet a = 1;\nlet b = a + 1;\n```\n";
    let docs = doc_snippets("p.md", page).unwrap();
    assert!(mismatches(&docs, &sources, &none).is_empty(), "equal");
    let drifted = page.replace("a + 1", "a + 2");
    let docs = doc_snippets("p.md", &drifted).unwrap();
    assert_eq!(mismatches(&docs, &sources, &none).len(), 1, "drift");
    let wrong_name = page.replace("#demo", "#other");
    let docs = doc_snippets("p.md", &wrong_name).unwrap();
    assert_eq!(mismatches(&docs, &sources, &none).len(), 1, "no region");
    assert!(doc_snippets("p.md", "<!-- snippet: x.rs#demo -->\ntext\n").is_err());
    assert!(
        source_snippets("x.rs", "// snippet: a\n").is_err(),
        "unclosed"
    );
    assert!(
        source_snippets("x.rs", "// snippet: end\n").is_err(),
        "no start"
    );
    assert!(
        source_snippets("x.rs", "// snippet: a\n// snippet: b\n// snippet: end\n").is_err(),
        "nested"
    );
}
