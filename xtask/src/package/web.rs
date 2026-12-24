//! `cargo xtask package web [--itch] [--out <dir>] [--json]` (issue #201, ADR
//! 0071): the release build of the browser game as one zip with `index.html`
//! at its root, what itch.io and any static host take.
//!
//! The build goes to a folder of its own, so nothing of an older build gets
//! in. `wasm-opt` shrinks the module when the machine has it (`$TRINO_WASM_OPT`,
//! else `PATH`); it is never installed. `--itch` prints the `butler` line for
//! the `html5` channel and never runs it.

use std::path::{Path, PathBuf};

use serde_json::json;

use super::{build_date, commit, crate_info, say, zip};
use crate::project::{Project, Target};
use crate::web::{BuildOptions, WasmOpt};

/// One file of the package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub path: String,
    pub bytes: u64,
    /// Deflated, about what a compressing host sends.
    pub zipped: u64,
}

/// `package web`.
pub fn web(
    project: &Project,
    out: Option<PathBuf>,
    itch: bool,
    json: bool,
) -> Result<serde_json::Value, String> {
    project.require(Target::Web)?;
    let krate = crate_info(project, &project.web_package, "[web] package")?;
    let version = project
        .ship
        .version
        .clone()
        .unwrap_or_else(|| krate.version.clone());
    let (commit, date) = (commit(&project.root), build_date());
    let out = out.unwrap_or_else(|| project.root.join("dist"));
    let stem = format!("{}{}-{version}-web", project.name, project.profile_suffix());
    say(
        json,
        &format!(
            "[package] {} {version} ({commit}) for the Web",
            project.name
        ),
    );

    // The folder is this command's own: emptied, then built.
    let folder = krate.target_dir.join("package").join("web");
    let _ = std::fs::remove_dir_all(&folder);
    let mut wasm_opt = WasmOpt::NotFound;
    let built = crate::web::build_with(
        project,
        &BuildOptions {
            release: true,
            out: Some(folder.clone()),
            env: vec![
                ("TRINO_GAME_VERSION".into(), version.clone()),
                ("TRINO_GIT_COMMIT".into(), commit.clone()),
                ("TRINO_BUILD_DATE".into(), date.clone()),
            ],
            quiet: json,
        },
        |wasm| {
            wasm_opt = crate::web::wasm_opt(wasm)?;
            Ok(())
        },
    )?;
    say(json, &format!("[package] wasm-opt: {}", wasm_opt.line()));

    project.audit(&built)?;
    std::fs::create_dir_all(&out).map_err(|e| format!("{}: {e}", out.display()))?;
    let archive = out.join(format!("{stem}.zip"));
    zip::zip_dir(&built, "", &archive)?;
    let bytes = std::fs::read(&archive).map_err(|e| format!("{}: {e}", archive.display()))?;
    let files = table(&bytes)?;
    let total: u64 = files.iter().map(|f| f.bytes).sum();
    for f in &files {
        say(
            json,
            &format!("{:>12} {:>12}  {}", f.bytes, f.zipped, f.path),
        );
    }
    say(
        json,
        &format!(
            "[package] {}: {} files, {total} bytes, {} zipped",
            archive.display(),
            files.len(),
            bytes.len()
        ),
    );
    let push = itch.then(|| push_line(project, &archive, &version));
    if let Some(p) = &push {
        say(json, &format!("[package] itch.io, to run yourself: {p}"));
    }
    Ok(json!({
        "platform": "web",
        "name": project.name,
        "version": version,
        "commit": commit,
        "date": date,
        "folder": built,
        "zip": archive,
        "zip_bytes": bytes.len(),
        "bytes": total,
        "wasm_opt": wasm_opt.json(),
        "files": files
            .iter()
            .map(|f| json!({ "path": f.path, "bytes": f.bytes, "zipped": f.zipped }))
            .collect::<Vec<_>>(),
        "profile": project.active.as_ref().map(|a| a.json()),
        "itch": push.map(|p| json!({ "push": p })),
    }))
}

/// The zip's files, biggest first. An archive a host can't open as a page is
/// an error: `index.html` and what it starts sit at the root.
pub fn table(archive: &[u8]) -> Result<Vec<Row>, String> {
    let mut rows = zip::sizes(archive)?;
    for want in ["index.html", "trino.js", "trino.wasm", "assets/trino.pak"] {
        if !rows.iter().any(|r| r.path == want) {
            let at = rows.iter().find(|r| r.path.ends_with(&format!("/{want}")));
            return Err(format!(
                "the zip has no {want} at its root{}",
                at.map_or(String::new(), |r| format!(" (it is at {})", r.path))
            ));
        }
    }
    rows.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
    Ok(rows)
}

/// The upload, for a person to run.
fn push_line(project: &Project, archive: &Path, version: &str) -> String {
    let target = project.itch_target.as_deref().unwrap_or("<user>/<game>");
    format!(
        "butler push {} {target}:html5 --userversion {version}",
        archive.display()
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build(dir: &Path) {
        for (f, len) in [
            ("index.html", 100),
            ("trino.js", 200),
            ("trino.wasm", 5000),
            ("assets/trino.pak", 900),
        ] {
            let p = dir.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, vec![7u8; len]).unwrap();
        }
    }

    #[test]
    fn the_page_is_at_the_zips_root_and_every_file_is_in_the_table() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("build");
        build(&dir);
        let archive = tmp.path().join("g.zip");
        zip::zip_dir(&dir, "", &archive).unwrap();
        let rows = table(&std::fs::read(&archive).unwrap()).unwrap();
        let named: Vec<_> = rows.iter().map(|r| (r.path.as_str(), r.bytes)).collect();
        assert_eq!(
            named,
            [
                ("trino.wasm", 5000),
                ("assets/trino.pak", 900),
                ("trino.js", 200),
                ("index.html", 100)
            ]
        );
        assert!(rows.iter().all(|r| r.zipped > 0 && r.zipped < r.bytes));
    }

    #[test]
    fn a_folder_at_the_zips_root_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("build");
        build(&dir);
        let archive = tmp.path().join("g.zip");
        zip::zip_dir(&dir, "my-game", &archive).unwrap();
        let e = table(&std::fs::read(&archive).unwrap()).unwrap_err();
        assert!(
            e.contains("no index.html at its root") && e.contains("my-game/index.html"),
            "{e}"
        );
    }

    #[test]
    fn the_butler_line_names_the_html5_channel() {
        let text = "[project]\nname = \"g\"\ntitle = \"G\"\nplatforms = [\"web\"]\n[itch]\ntarget = \"me/g\"\n";
        let p = Project::parse(text, "/g".into(), "/e".into()).unwrap();
        assert_eq!(
            push_line(&p, Path::new("dist/g.zip"), "1.2.0"),
            "butler push dist/g.zip me/g:html5 --userversion 1.2.0"
        );
    }
}
