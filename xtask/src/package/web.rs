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

use super::{build_date, commit, crate_info, say, weights, zip};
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
    let user_files = project.web_files.as_ref().map(|rel| project.root.join(rel));
    audit_web_assets(&built, user_files.as_deref())?;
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
    let index = project.root.join("target/assets/web/index.toml");
    let kinds = weights::by_kind(&files, &built, "", "assets", &weights::names(&index))?;
    for line in weights::lines(&kinds) {
        say(json, &line);
    }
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
        "kinds": weights::json(&kinds),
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

/// Check that a Web package holds no 3DS, N64 or PC-only files: `assets/`
/// contains only `.pak` and `.tbnd` (with no 3DS preview, BCn or
/// console-graded entries inside), and no console/PC-only artifacts appear
/// outside the project's own `[web] files` folder (issue #283).
pub fn audit_web_assets(root: &Path, user_files: Option<&Path>) -> Result<(), String> {
    let mut allowed_user = std::collections::BTreeSet::new();
    if let Some(dir) = user_files
        && dir.is_dir()
    {
        collect_rel_files(dir, dir, &mut allowed_user);
    }
    audit_web_dir(root, root, &allowed_user)
}

fn collect_rel_files(base: &Path, dir: &Path, out: &mut std::collections::BTreeSet<String>) {
    if let Ok(read) = std::fs::read_dir(dir) {
        for e in read.flatten() {
            let p = e.path();
            if p.is_dir() {
                collect_rel_files(base, &p, out);
            } else if let Ok(rel) = p.strip_prefix(base) {
                out.insert(rel.to_string_lossy().replace('\\', "/"));
            }
        }
    }
}

fn audit_web_dir(
    root: &Path,
    dir: &Path,
    user_files: &std::collections::BTreeSet<String>,
) -> Result<(), String> {
    let read = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    for entry in read.flatten() {
        let path = entry.path();
        let rel = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .to_string_lossy()
            .replace('\\', "/");
        if path.is_dir() {
            audit_web_dir(root, &path, user_files)?;
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        if rel.starts_with("assets/") {
            let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
            if ext != "pak" && ext != "tbnd" {
                return Err(format!(
                    "Web package assets: unexpected file `{rel}` (only `.pak` and `.tbnd` are \
                     read under `assets/`; remove it or rebuild into a clean output folder)"
                ));
            }
            if ext == "tbnd" {
                let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
                let bundle = trino_core::bundle::Bundle::parse(&bytes)
                    .map_err(|e| format!("{rel}: {e:?}"))?;
                let mut masters = std::collections::BTreeSet::new();
                for e in bundle.entries() {
                    use trino_core::bundle::EntryKind as K;
                    if e.kind == K::Sprite {
                        masters.insert(e.id);
                    }
                    if e.kind == K::SpriteKtx2 && masters.contains(&e.id) {
                        return Err(format!(
                            "Web package assets: `{rel}` holds the texture {:08x} twice, as KTX2 \
                             and as its RGBA8 master, which no browser reads (re-bake the Web \
                             assets)",
                            e.id
                        ));
                    }
                    if matches!(e.kind, K::SpritePreview3ds | K::SpriteBc | K::ModelGraded) {
                        return Err(format!(
                            "Web package assets: `{rel}` holds non-Web entry `{}` (re-bake Web \
                             assets cleanly with `Platform::Web`)",
                            e.kind.label()
                        ));
                    }
                }
            }
            continue;
        }
        // Loose files explicitly published via `[web] files` belong to the project.
        if user_files.contains(&rel) {
            continue;
        }
        for forbidden in [
            ".3ds.sprite",
            ".graded.model",
            ".3ds.model",
            ".graded.sprite",
            ".t3x",
            ".wav64",
            ".z64",
            ".3dsx",
            ".cia",
            ".cxi",
            ".smdh",
            ".bc",
        ] {
            if name.ends_with(forbidden) {
                return Err(format!(
                    "Web package: console/PC-only file `{rel}` is not read on the Web \
                     (remove it or rebuild into a clean output folder; project files belong \
                     under `[web] files`)"
                ));
            }
        }
    }
    Ok(())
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

    #[test]
    fn audit_web_assets_rejects_console_and_pc_only_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("out");
        build(&dir);
        let mut b = trino_asset_pipeline::groups::BundleBuilder::new(
            "level1",
            trino_asset_pipeline::groups::Compression::None,
        );
        b.add_inline(trino_core::bundle::EntryKind::SpriteKtx2, 1, None, b"k");
        std::fs::write(dir.join("assets/trino.level1.tbnd"), b.finish()).unwrap();
        audit_web_assets(&dir, None).unwrap();

        // One texture twice, as KTX2 and as pixels (issue #309). Another
        // texture's pixels in front of it are not that.
        let twice = |ids: [u32; 2]| {
            let mut b = trino_asset_pipeline::groups::BundleBuilder::new(
                "level1",
                trino_asset_pipeline::groups::Compression::None,
            );
            b.add_inline(trino_core::bundle::EntryKind::Sprite, ids[0], None, b"s");
            b.add_inline(
                trino_core::bundle::EntryKind::SpriteKtx2,
                ids[1],
                None,
                b"k",
            );
            std::fs::write(dir.join("assets/trino.level1.tbnd"), b.finish()).unwrap();
            audit_web_assets(&dir, None)
        };
        twice([1, 2]).unwrap();
        let e = twice([1, 1]).unwrap_err();
        assert!(
            e.contains("trino.level1.tbnd` holds the texture 00000001 twice"),
            "{e}"
        );
        twice([2, 1]).unwrap();

        // A file intentionally published via `[web] files` is allowed even
        // if its extension resembles a console/PC one.
        let user_dir = tmp.path().join("user-files");
        std::fs::create_dir_all(&user_dir).unwrap();
        std::fs::write(user_dir.join("note.bc"), b"custom").unwrap();
        std::fs::write(dir.join("note.bc"), b"custom").unwrap();
        audit_web_assets(&dir, Some(&user_dir)).unwrap();
        assert!(audit_web_assets(&dir, None).is_err());
        std::fs::remove_file(dir.join("note.bc")).unwrap();

        for bad in [
            "assets/00000001.3ds.sprite",
            "assets/00000001.t3x",
            "assets/00000001.bc",
            "00000001.graded.model",
            "00000001.3ds.model",
            "00000001.wav64",
        ] {
            let p = dir.join(bad);
            std::fs::write(&p, b"x").unwrap();
            assert!(audit_web_assets(&dir, None).is_err(), "{bad}");
            std::fs::remove_file(&p).unwrap();
        }

        let mut bad_b = trino_asset_pipeline::groups::BundleBuilder::new(
            "level1",
            trino_asset_pipeline::groups::Compression::None,
        );
        bad_b.add_inline(
            trino_core::bundle::EntryKind::SpritePreview3ds,
            1,
            None,
            b"p",
        );
        std::fs::write(dir.join("assets/trino.level1.tbnd"), bad_b.finish()).unwrap();
        assert!(audit_web_assets(&dir, None).is_err());
    }
}
