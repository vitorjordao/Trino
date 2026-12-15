//! A bake that would change nothing is skipped (`bake_if_stale`): the
//! editor used to rebake a whole project, a minute of work, on every start.
//! The stamp must never hide a change: every input the bake reads, every
//! baked file and every failure brings the bake back.

mod common;

use std::path::{Path, PathBuf};

use common::*;
use trino_asset_pipeline::stamp::stamp_path;
use trino_asset_pipeline::{Baked, Platform, bake_and_stamp, bake_if_stale};

/// A project: `assets/` with two sprites and a blob, `ui/`, `trino.toml`.
fn project(root: &Path) -> (PathBuf, PathBuf) {
    let assets = root.join("assets");
    write_png(&assets.join("shared/sprites/a.png"), 8, 8, [255, 0, 0, 255]);
    write_png(&assets.join("shared/sprites/b.png"), 8, 8, [0, 255, 0, 255]);
    std::fs::create_dir_all(assets.join("shared/data")).unwrap();
    std::fs::write(assets.join("shared/data/level.bin"), b"level").unwrap();
    std::fs::write(
        assets.join("manifest.toml"),
        "version = 1\n\n[sprites.a]\nfile = \"sprites/a.png\"\n\n[sprites.b]\nfile = \"sprites/b.png\"\n\
         \n[blobs.level]\nfile = \"data/level.bin\"\n",
    )
    .unwrap();
    std::fs::write(root.join("trino.toml"), "[project]\nname = \"stamped\"\n").unwrap();
    (assets, root.join("target/assets/pc"))
}

fn rebuilt(assets: &Path, out: &Path) -> bool {
    match bake_if_stale(assets, Platform::Pc, out).unwrap() {
        Baked::Rebuilt(_) => true,
        Baked::UpToDate { files } => {
            assert!(files > 0, "an up-to-date folder holds baked files");
            false
        }
    }
}

/// Rewrite a file with other bytes (another size, so the change shows even
/// on a file system whose clock is coarse).
fn grow(path: &Path) {
    let mut bytes = std::fs::read(path).unwrap_or_default();
    bytes.extend_from_slice(b"\n# changed\n");
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn a_second_bake_of_an_unchanged_project_is_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let (assets, out) = project(tmp.path());
    assert!(rebuilt(&assets, &out), "no stamp yet: the bake runs");
    assert!(
        stamp_path(&out).is_file(),
        "a successful bake leaves a stamp"
    );
    let baked = std::fs::read(out.join("index.toml")).unwrap();
    assert!(!rebuilt(&assets, &out), "nothing changed");
    assert!(!rebuilt(&assets, &out), "and still nothing");
    assert_eq!(std::fs::read(out.join("index.toml")).unwrap(), baked);
}

#[test]
fn every_input_the_bake_reads_brings_it_back() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let (assets, out) = project(root);
    assert!(rebuilt(&assets, &out));
    assert!(!rebuilt(&assets, &out));

    // A master's pixels.
    write_png(
        &assets.join("shared/sprites/a.png"),
        8,
        16,
        [0, 0, 255, 255],
    );
    assert!(rebuilt(&assets, &out), "a master changed");
    assert!(!rebuilt(&assets, &out));

    // The manifest.
    grow(&assets.join("manifest.toml"));
    assert!(rebuilt(&assets, &out), "the manifest changed");
    assert!(!rebuilt(&assets, &out));

    // A new file in assets/ (a platform override shadows a shared master).
    write_png(&assets.join("pc/sprites/b.png"), 8, 8, [9, 9, 9, 255]);
    assert!(rebuilt(&assets, &out), "an override appeared");
    assert!(!rebuilt(&assets, &out));

    // trino.toml ([players], [net], [pc.quality] reach the baked folder).
    grow(&root.join("trino.toml"));
    assert!(rebuilt(&assets, &out), "trino.toml changed");
    assert!(!rebuilt(&assets, &out));

    // A UI screen (baked from ui/, outside assets/).
    std::fs::create_dir_all(root.join("ui")).unwrap();
    std::fs::write(
        root.join("ui/title.ui.ron"),
        "(version: 1, reference: (320, 240), root: Overlay(children: []))",
    )
    .unwrap();
    // The screen may not bake (the point is that the stamp saw the file).
    let _ = bake_if_stale(&assets, Platform::Pc, &out);
    std::fs::remove_dir_all(root.join("ui")).unwrap();
    assert!(rebuilt(&assets, &out), "a file left ui/");
    assert!(!rebuilt(&assets, &out));
}

#[test]
fn a_touched_baked_folder_or_a_missing_stamp_brings_it_back() {
    let tmp = tempfile::tempdir().unwrap();
    let (assets, out) = project(tmp.path());
    assert!(rebuilt(&assets, &out));
    assert!(!rebuilt(&assets, &out));

    // Another tool rewrote a baked file.
    let index = out.join("index.toml");
    grow(&index);
    assert!(rebuilt(&assets, &out), "a baked file changed");
    assert!(!rebuilt(&assets, &out));

    // A baked file is gone.
    let sprite = std::fs::read_dir(&out)
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.extension().is_some_and(|e| e == "sprite"))
        .expect("a baked sprite");
    std::fs::remove_file(&sprite).unwrap();
    assert!(rebuilt(&assets, &out), "a baked file is missing");
    assert!(sprite.is_file(), "and the bake wrote it again");
    assert!(!rebuilt(&assets, &out));

    // The stamp is gone, or is another tool's file of the same name.
    std::fs::remove_file(stamp_path(&out)).unwrap();
    assert!(rebuilt(&assets, &out), "no stamp");
    std::fs::write(stamp_path(&out), "something else").unwrap();
    assert!(rebuilt(&assets, &out), "a stamp that is not ours");
    assert!(!rebuilt(&assets, &out));

    // The baked folder is gone, the stamp stayed.
    std::fs::remove_dir_all(&out).unwrap();
    assert!(rebuilt(&assets, &out), "no baked folder");
}

#[test]
fn a_failed_bake_leaves_no_stamp_and_is_reported_every_time() {
    let tmp = tempfile::tempdir().unwrap();
    let (assets, out) = project(tmp.path());
    assert!(rebuilt(&assets, &out));
    std::fs::remove_file(assets.join("shared/sprites/b.png")).unwrap();
    for _ in 0..2 {
        let e = bake_if_stale(&assets, Platform::Pc, &out).unwrap_err();
        assert!(format!("{e}").contains("sprites/b"), "{e}");
        assert!(!stamp_path(&out).exists(), "a failed bake leaves no stamp");
    }
    // A manifest that doesn't parse: the bake's own error, never a skip.
    std::fs::write(assets.join("manifest.toml"), "version = ").unwrap();
    assert!(bake_if_stale(&assets, Platform::Pc, &out).is_err());
    assert!(bake_if_stale(&assets, Platform::Pc, &out).is_err());
}

#[test]
fn a_master_outside_the_project_is_never_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let (assets, out) = project(tmp.path());
    // The blob now lives beside the project: the listing can't see it.
    std::fs::create_dir_all(tmp.path().join("assets/shared/x")).unwrap();
    let manifest = std::fs::read_to_string(assets.join("manifest.toml")).unwrap();
    std::fs::write(
        assets.join("manifest.toml"),
        manifest.replace("\"data/level.bin\"", "\"../shared/data/level.bin\""),
    )
    .unwrap();
    assert!(rebuilt(&assets, &out));
    assert!(rebuilt(&assets, &out), "a path with `..`: always bake");
    assert!(!stamp_path(&out).exists());
    // A `..` step in the middle of a path leaves `assets/` as well
    // (`assets/shared/data/../../../outside/level.bin`).
    std::fs::create_dir_all(tmp.path().join("outside")).unwrap();
    std::fs::copy(
        assets.join("shared/data/level.bin"),
        tmp.path().join("outside/level.bin"),
    )
    .unwrap();
    std::fs::write(
        assets.join("manifest.toml"),
        manifest.replace("\"data/level.bin\"", "\"data/../../../outside/level.bin\""),
    )
    .unwrap();
    assert!(rebuilt(&assets, &out));
    assert!(rebuilt(&assets, &out), "`..` inside a path: always bake");
    assert!(!stamp_path(&out).exists());
}

#[test]
fn scenes_count_only_for_a_project_that_bakes_them() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let (assets, out) = project(root);
    std::fs::create_dir_all(root.join("scenes")).unwrap();
    std::fs::create_dir_all(assets.join("materials")).unwrap();
    assert!(rebuilt(&assets, &out));
    // No `[scenes.*]`: a scene or a material edited in the editor is not a
    // bake input (the watcher's rule), so the next start stays fast.
    std::fs::write(root.join("scenes/main.scene.ron"), "(version: 8)").unwrap();
    std::fs::write(assets.join("materials/m.material.ron"), "()").unwrap();
    assert!(!rebuilt(&assets, &out), "no baked scenes: not an input");
}

#[test]
fn a_forced_bake_runs_and_keeps_the_stamp_current() {
    let tmp = tempfile::tempdir().unwrap();
    let (assets, out) = project(tmp.path());
    assert!(rebuilt(&assets, &out));
    // What the watcher and a Re-bake button call: always a bake.
    let report = bake_and_stamp(&assets, Platform::Pc, &out).unwrap();
    assert_eq!(report.entries.len(), 3);
    assert!(report.changed_ids().is_empty(), "same masters, same bytes");
    assert!(
        !rebuilt(&assets, &out),
        "the stamp followed the forced bake"
    );
    // A master saved, then the watcher's rebake: the next start is current.
    write_png(&assets.join("shared/sprites/a.png"), 16, 8, [1, 2, 3, 255]);
    let report = bake_and_stamp(&assets, Platform::Pc, &out).unwrap();
    assert_eq!(report.changed_ids().len(), 1);
    assert!(!rebuilt(&assets, &out));
}
