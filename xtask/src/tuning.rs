//! `cargo xtask tuning <check|export|diff>`: the tuning tables of the
//! selected project (`[tuning.*]` in its manifest, issue #184, ADR 0087).
//!
//! - `check` reads every table (types, unknown and missing fields, each with
//!   its file and line) and says whose constants are out of date.
//! - `export` writes the constants that are. `build`, `run` and `watch` do it
//!   first by themselves ([`refresh`]).
//! - `diff <rev> [<rev>]` prints what changed since a revision (or between
//!   two) as Markdown, for a pull request.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::process::{Command, ExitCode};

use trino_asset_pipeline::Manifest;
use trino_asset_pipeline::tuning::{decls, export, stale};
use trino_scene::tuning::{TuningDef, diff, report};

const USAGE: &str = "xtask: usage:
  cargo xtask tuning check
  cargo xtask tuning export
  cargo xtask tuning diff <rev> [<rev>]";

pub fn run(project: &Path, args: &[&str]) -> ExitCode {
    let done = match args {
        ["check"] => check(project),
        ["export"] => manifest(project).and_then(|m| {
            let written = export(&m, project)?;
            if written.is_empty() {
                println!("{} table(s), nothing to write", m.tuning.len());
            }
            written
                .iter()
                .for_each(|f| println!("wrote {}", f.display()));
            Ok(())
        }),
        ["diff", old] => compare(project, old, None),
        ["diff", old, new] => compare(project, old, Some(new)),
        _ => Err(USAGE.to_string()),
    };
    match done {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}

fn manifest(project: &Path) -> Result<Manifest, String> {
    Manifest::load(&project.join("assets/manifest.toml"))
}

fn check(project: &Path) -> Result<(), String> {
    let m = manifest(project)?;
    let old = stale(&m, project)?;
    for (name, decl) in &m.tuning {
        let def = decl.load(&project.join("assets"))?.def;
        println!(
            "ok  tuning/{name}: version {}, {} table(s), {} value(s){}",
            def.version,
            def.tables.len(),
            def.flat().len(),
            if decl.live { ", live on the PC" } else { "" }
        );
    }
    if old.is_empty() {
        return Ok(());
    }
    let list: Vec<String> = old
        .iter()
        .map(|s| {
            let decl = &m.tuning[&s.name];
            format!(
                "{}: not the constants of {}: run `cargo xtask tuning export`",
                decl.rust,
                decl.path()
            )
        })
        .collect();
    Err(list.join("\n"))
}

/// Write the constants a build is about to compile, when a table changed.
/// A project without tables, or without a manifest, is none of its business.
pub fn refresh(project: &Path) -> Result<(), String> {
    let path = project.join("assets/manifest.toml");
    let tables = std::fs::read_to_string(&path)
        .ok()
        .and_then(|t| decls(&t).ok());
    if tables.is_none_or(|t| t.is_empty()) {
        return Ok(());
    }
    for f in export(&manifest(project)?, project)? {
        println!("xtask tuning: wrote {}", f.display());
    }
    Ok(())
}

fn git(project: &Path, args: &[&str]) -> Result<String, String> {
    let out = Command::new("git")
        .args(args)
        .current_dir(project)
        .output()
        .map_err(|e| format!("git: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    String::from_utf8(out.stdout).map_err(|e| format!("git {}: {e}", args.join(" ")))
}

/// A project file at `rev`, or on disk; `None` when it isn't there.
fn read(project: &Path, rev: Option<&str>, file: &str) -> Result<Option<String>, String> {
    let Some(rev) = rev else {
        return match std::fs::read_to_string(project.join(file)) {
            Ok(t) => Ok(Some(t)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("{file}: {e}")),
        };
    };
    if git(project, &["ls-tree", "--name-only", rev, "--", file])?.is_empty() {
        return Ok(None);
    }
    // `./`: from the project's folder, which may not be the repository's.
    git(project, &["show", &format!("{rev}:./{file}")]).map(Some)
}

/// The tables at `rev`, or on disk. One of a revision that can't be read goes
/// to `unread` with why, and the others are still compared; one on disk is an
/// error, to be fixed.
fn tables(
    project: &Path,
    rev: Option<&str>,
    unread: &mut BTreeMap<String, String>,
) -> Result<BTreeMap<String, TuningDef>, String> {
    let at = rev.map(|r| format!("{r}:")).unwrap_or_default();
    let file = "assets/manifest.toml";
    let Some(text) = read(project, rev, file)? else {
        return Ok(BTreeMap::new());
    };
    let mut out = BTreeMap::new();
    for (name, decl) in decls(&text).map_err(|e| format!("{at}{file}: {e}"))? {
        let path = decl.path();
        let def = read(project, rev, &path)?
            .ok_or_else(|| format!("{at}{path}: no such file"))
            .and_then(|t| TuningDef::from_ron(&t).map_err(|p| report(&format!("{at}{path}"), &p)));
        match def {
            Ok(def) => {
                out.insert(name, def);
            }
            Err(e) if rev.is_some() => {
                unread.insert(name, e);
            }
            Err(e) => return Err(e),
        }
    }
    Ok(out)
}

fn compare(project: &Path, old: &str, new: Option<&str>) -> Result<(), String> {
    let commit = |rev: &str| {
        git(
            project,
            &[
                "rev-parse",
                "--verify",
                "--quiet",
                "--end-of-options",
                &format!("{rev}^{{commit}}"),
            ],
        )
        .map(|hash| hash.trim().to_string())
        .map_err(|_| format!("`{rev}` is not a revision of this repository"))
    };
    let mut unread = BTreeMap::new();
    let before = tables(project, Some(&commit(old)?), &mut unread)?;
    let after = match new {
        Some(rev) => tables(project, Some(&commit(rev)?), &mut unread)?,
        None => tables(project, None, &mut unread)?,
    };
    let mut names: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    names.extend(unread.keys());
    let parts: Vec<String> = names
        .into_iter()
        .filter_map(|n| match unread.get(n) {
            // In the table's place: what is pasted in a PR says it, too.
            Some(why) => Some(format!(
                "### `tuning/{n}` (not compared)\n\n```\n{why}\n```\n"
            )),
            None => diff(n, before.get(n), after.get(n)),
        })
        .collect();
    if parts.is_empty() {
        println!("No tuning value changed.");
    } else {
        print!("{}", parts.join("\n"));
    }
    Ok(())
}
