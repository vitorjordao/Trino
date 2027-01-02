//! Skipping a bake that would change nothing.
//!
//! A bake reads every master and measures every texture format: a project
//! with a few hundred assets takes a minute, and it took that minute on
//! every start of the editor although nothing had changed. [`bake_if_stale`]
//! keeps a stamp beside the baked folder (`<out>.trino-stamp`): what the last
//! successful bake read (each input file's path, size and modification
//! time), what it wrote (the same for the baked folder) and the program that
//! ran it. With all three unchanged, the baked folder is what a bake would
//! write again, so it is left as it is.
//!
//! The rule is "skip only when sure": a manifest that doesn't load, a path
//! that leaves the project, a file that can't be read or a missing stamp
//! all mean a bake, of the assets the bake record ([`crate::record`]) says
//! something changed for. [`bake_and_stamp`] bakes everything and records the
//! stamp (a Re-bake button), [`bake_changed_and_stamp`] what changed (the
//! watcher's rebakes).
//!
//! Two things the listing can't see, both answered by a forced bake (the
//! editor's Assets › Reimport All): a `.gltf` whose own `uri` points outside
//! `assets/` (the manifest's paths are checked, a model's references are
//! not), and a file rewritten with the same size inside one tick of a
//! coarse clock (2 s on FAT, 1 s on some network mounts).

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;

use crate::bake::{BakeError, BakeReport, bake_recorded_until};
use crate::manifest::{Manifest, Platform};
use crate::record::BakeMode;

/// What [`bake_if_stale`] did.
#[derive(Debug)]
pub enum Baked {
    /// Nothing the bake reads or writes changed since this program's last
    /// successful bake: the `files` baked files were left as they are.
    UpToDate { files: usize },
    /// The bake ran.
    Rebuilt(BakeReport),
}

/// The stamp file of a baked folder (`target/assets/pc` →
/// `target/assets/pc.trino-stamp`).
pub fn stamp_path(out_dir: &Path) -> PathBuf {
    let mut name = out_dir
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".trino-stamp");
    out_dir.with_file_name(name)
}

/// A bake of what changed ([`crate::record`]), unless the stamp says the
/// baked folder is already what it would write.
pub fn bake_if_stale(
    assets_root: &Path,
    platform: Platform,
    out_dir: &Path,
) -> Result<Baked, BakeError> {
    let threads = crate::par::default_threads();
    bake_if_stale_on(assets_root, platform, out_dir, threads)
}

/// [`bake_if_stale`] on `threads` workers (a command's `--threads`).
pub fn bake_if_stale_on(
    assets_root: &Path,
    platform: Platform,
    out_dir: &Path,
    threads: u32,
) -> Result<Baked, BakeError> {
    let before = inputs(assets_root);
    if let Some(inputs) = &before
        && let Some(outputs) = Listing::of_dir(out_dir)
        && outputs.count > 0
        && let Ok(saved) = std::fs::read_to_string(stamp_path(out_dir))
        && saved == text(platform, inputs, &outputs)
    {
        return Ok(Baked::UpToDate {
            files: outputs.count,
        });
    }
    stamped(
        assets_root,
        platform,
        out_dir,
        before,
        (BakeMode::Changed, None),
        threads,
    )
    .map(Baked::Rebuilt)
}

/// A full bake, recording the stamp when it succeeds.
pub fn bake_and_stamp(
    assets_root: &Path,
    platform: Platform,
    out_dir: &Path,
) -> Result<BakeReport, BakeError> {
    let before = inputs(assets_root);
    let threads = crate::par::default_threads();
    stamped(
        assets_root,
        platform,
        out_dir,
        before,
        (BakeMode::Full, None),
        threads,
    )
}

/// [`bake_and_stamp`] for what changed only (the watcher's rebakes): the
/// bake record decides, never the stamp.
pub fn bake_changed_and_stamp(
    assets_root: &Path,
    platform: Platform,
    out_dir: &Path,
) -> Result<BakeReport, BakeError> {
    bake_changed_until(assets_root, platform, out_dir, None)
}

/// [`bake_changed_and_stamp`] that ends early, with an error and no stamp,
/// once `stop` is raised ([`crate::bake::bake_recorded_until`]).
pub(crate) fn bake_changed_until(
    assets_root: &Path,
    platform: Platform,
    out_dir: &Path,
    stop: Option<&AtomicBool>,
) -> Result<BakeReport, BakeError> {
    let before = inputs(assets_root);
    let threads = crate::par::default_threads();
    stamped(
        assets_root,
        platform,
        out_dir,
        before,
        (BakeMode::Changed, stop),
        threads,
    )
}

/// The bake, between an input listing taken before it and an output listing
/// taken after it: a file saved while the bake runs differs from the
/// listing, so the next start bakes again.
fn stamped(
    assets_root: &Path,
    platform: Platform,
    out_dir: &Path,
    before: Option<Listing>,
    (mode, stop): (BakeMode, Option<&AtomicBool>),
    threads: u32,
) -> Result<BakeReport, BakeError> {
    let stamp = stamp_path(out_dir);
    // A failed or interrupted bake leaves no stamp behind.
    let _ = std::fs::remove_file(&stamp);
    let report = bake_recorded_until(assets_root, platform, out_dir, threads, mode, stop)?;
    if let Some(inputs) = before
        && let Some(outputs) = Listing::of_dir(out_dir)
    {
        // Best effort: without the stamp the next start only bakes again.
        let _ = std::fs::write(&stamp, text(platform, &inputs, &outputs));
    }
    Ok(report)
}

fn text(platform: Platform, inputs: &Listing, outputs: &Listing) -> String {
    let tool = tool();
    format!(
        "trino bake stamp v1\nplatform {}\ntool {} {}\ninputs {} {:016x}\noutputs {} {:016x}\n",
        platform.key(),
        tool.0,
        tool.1,
        inputs.count,
        inputs.hash,
        outputs.count,
        outputs.hash,
    )
}

/// The running program's size and modification time: a rebuilt or updated
/// tool may bake other bytes from the same masters.
pub(crate) fn tool() -> (u64, u128) {
    std::env::current_exe()
        .ok()
        .and_then(|p| std::fs::metadata(p).ok())
        .map(|m| (m.len(), mtime(&m)))
        .unwrap_or((0, 0))
}

fn mtime(m: &std::fs::Metadata) -> u128 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos())
}

/// Everything a bake of `assets_root` reads, or `None` when that can't be
/// told (then the bake runs). The set is the watcher's: `assets/`, the
/// project's `ui/` and `trino.toml`, and for a project that bakes scenes
/// (`[scenes.*]`) its `scenes/`, `prefabs/` and materials too.
fn inputs(assets_root: &Path) -> Option<Listing> {
    let manifest_file = assets_root.join("manifest.toml");
    let manifest_text = std::fs::read_to_string(&manifest_file).ok()?;
    // A master outside the project's folders is not in the listing: a path
    // with a `..` step anywhere (`"../x"`, but `"sprites/../../../art/x"`
    // leaves `assets/` too), an absolute one, a home folder. (The text is
    // searched, comments and all: a false alarm only costs a bake.)
    if ["../", "..\\", "\"/", "\"~", ":\\"]
        .iter()
        .any(|p| manifest_text.contains(p))
    {
        return None;
    }
    let manifest = Manifest::load(&manifest_file).ok()?;
    let project = assets_root.parent().unwrap_or(Path::new(""));
    let scenes = !manifest.scenes.is_empty();
    // A model's relief edges read a material too.
    let materials_read = scenes || manifest.has_relief_edges();
    let mut list = Listing::default();
    let materials = assets_root.join("materials");
    list.walk(assets_root, "assets", &|p| {
        materials_read || !p.starts_with(&materials)
    })?;
    list.walk(&project.join(crate::ui::UI_DIR), "ui", &|_| true)?;
    list.walk(
        &project.join(trino_scene::story::STORY_DIR),
        "stories",
        &|_| true,
    )?;
    // What the scenes' products read beside the meshes (issue #381).
    for dir in ["paint", "kits"] {
        list.walk(&project.join(dir), dir, &|_| true)?;
    }
    list.file(&project.join("trino.toml"), "trino.toml");
    // The quality presets may live anywhere in the project.
    let quality = crate::quality::ProjectQuality::load(project).ok()?;
    list.file(&project.join(&quality.presets), "quality");
    if scenes {
        list.walk(&project.join("scenes"), "scenes", &|_| true)?;
        list.walk(&project.join("prefabs"), "prefabs", &|_| true)?;
        // A scene's runs are expanded from their kits (issue #370).
        let kits = trino_scene::kit::KITS_DIR;
        list.walk(&project.join(kits), kits, &|_| true)?;
        for (name, decl) in &manifest.scenes {
            let file = project.join(&decl.file);
            list.file(&file, &format!("scene:{name}"));
            // (The parts of a level outside `scenes/` are not in the walk.)
            if !file.starts_with(project.join("scenes")) {
                for (_, parts) in trino_scene::level::parts_of(&[file]) {
                    for (i, part) in parts.iter().enumerate() {
                        list.file(part, &format!("scene:{name}:{i}"));
                    }
                }
            }
        }
    }
    Some(list.finish())
}

/// A set of files as (name, size, modification time), hashed in name order.
#[derive(Default)]
struct Listing {
    entries: Vec<(String, u64, u128)>,
    count: usize,
    hash: u64,
}

/// A walk that meets more files than this gives up (a link loop, a folder
/// that is not a project's).
const MAX_FILES: usize = 200_000;
const MAX_DEPTH: usize = 24;

impl Listing {
    /// The baked folder's listing (`None`: it is not there).
    fn of_dir(dir: &Path) -> Option<Listing> {
        if !dir.is_dir() {
            return None;
        }
        let mut list = Listing::default();
        list.walk(dir, "", &|_| true)?;
        Some(list.finish())
    }

    /// One file (a missing one is listed as missing, so creating it shows).
    fn file(&mut self, path: &Path, name: &str) {
        match std::fs::metadata(path) {
            Ok(m) if m.is_file() => self.entries.push((name.to_string(), m.len(), mtime(&m))),
            _ => self.entries.push((format!("{name} (none)"), 0, 0)),
        }
    }

    /// Every file under `dir` that `keep` accepts (a missing folder lists
    /// nothing). `None`: unreadable, or too big to be a project's.
    fn walk(&mut self, dir: &Path, name: &str, keep: &dyn Fn(&Path) -> bool) -> Option<()> {
        self.walk_at(dir, name, keep, 0)
    }

    fn walk_at(
        &mut self,
        dir: &Path,
        name: &str,
        keep: &dyn Fn(&Path) -> bool,
        depth: usize,
    ) -> Option<()> {
        if !dir.is_dir() {
            return Some(());
        }
        if depth > MAX_DEPTH {
            return None;
        }
        for entry in std::fs::read_dir(dir).ok()? {
            let entry = entry.ok()?;
            let path = entry.path();
            if !keep(&path) {
                continue;
            }
            let child = format!("{name}/{}", entry.file_name().to_string_lossy());
            // `metadata` follows links: a linked folder of masters counts.
            let meta = std::fs::metadata(&path).ok()?;
            if meta.is_dir() {
                self.walk_at(&path, &child, keep, depth + 1)?;
            } else {
                if self.entries.len() >= MAX_FILES {
                    return None;
                }
                self.entries.push((child, meta.len(), mtime(&meta)));
            }
        }
        Some(())
    }

    fn finish(mut self) -> Listing {
        self.entries.sort();
        // FNV-1a over the sorted records: a cache key, not a signature.
        let mut h = 0xcbf2_9ce4_8422_2325u64;
        let mut eat = |bytes: &[u8]| {
            for &b in bytes {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0000_0100_0000_01b3);
            }
        };
        for (name, len, time) in &self.entries {
            eat(name.as_bytes());
            eat(&[0]);
            eat(&len.to_le_bytes());
            eat(&time.to_le_bytes());
        }
        self.count = self.entries.len();
        self.hash = h;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_stamp_sits_beside_the_baked_folder() {
        assert_eq!(
            stamp_path(Path::new("target/assets/pc")),
            Path::new("target/assets/pc.trino-stamp")
        );
    }

    #[test]
    fn a_listing_tells_a_changed_size_a_new_file_and_a_missing_one() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("a/b")).unwrap();
        std::fs::write(root.join("a/one.txt"), "1").unwrap();
        std::fs::write(root.join("a/b/two.txt"), "22").unwrap();
        let list = |root: &Path| {
            let mut l = Listing::default();
            l.walk(&root.join("a"), "a", &|_| true).unwrap();
            l.file(&root.join("trino.toml"), "trino.toml");
            l.finish()
        };
        let first = list(root);
        assert_eq!(first.count, 3, "two files and the missing trino.toml");
        assert_eq!(list(root).hash, first.hash, "the same files hash the same");

        std::fs::write(root.join("a/b/two.txt"), "222").unwrap();
        let grown = list(root);
        assert_ne!(grown.hash, first.hash, "a size changed");

        std::fs::write(root.join("a/three.txt"), "").unwrap();
        let more = list(root);
        assert_eq!(more.count, 4);
        assert_ne!(more.hash, grown.hash, "a file appeared");

        std::fs::write(root.join("trino.toml"), "").unwrap();
        assert_ne!(list(root).hash, more.hash, "the missing file was created");
    }

    #[test]
    fn a_walk_skips_what_the_filter_refuses_and_a_missing_folder() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("assets/materials")).unwrap();
        std::fs::write(root.join("assets/materials/m.ron"), "()").unwrap();
        std::fs::write(root.join("assets/x.png"), "p").unwrap();
        let materials = root.join("assets/materials");
        let mut l = Listing::default();
        l.walk(&root.join("assets"), "assets", &|p| {
            !p.starts_with(&materials)
        })
        .unwrap();
        l.walk(&root.join("nowhere"), "nowhere", &|_| true).unwrap();
        let l = l.finish();
        assert_eq!(l.count, 1);
        assert_eq!(l.entries[0].0, "assets/x.png");
    }

    /// Issue #337: a level's part is an input of its bake, wherever it is.
    #[test]
    fn a_part_of_a_level_is_listed_outside_the_scenes_folder_too() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::create_dir_all(root.join("levels/bay")).unwrap();
        let manifest = "version = 1\n[scenes.bay]\nfile = \"levels/bay.scene.ron\"\n";
        std::fs::write(root.join("assets/manifest.toml"), manifest).unwrap();
        let level =
            "(version: 17, name: \"bay\", parts: [\"bay/north\", \"bay/south\"], entities: [])";
        std::fs::write(root.join("levels/bay.scene.ron"), level).unwrap();
        let part = root.join("levels/bay/north.scene.ron");
        let hash = || inputs(&root.join("assets")).unwrap().hash;
        let gone = hash();
        std::fs::write(&part, "(version: 11, name: \"north\")").unwrap();
        let there = hash();
        assert_ne!(there, gone);
        std::fs::write(&part, "(version: 11, name: \"north 2\")").unwrap();
        let first = hash();
        assert_ne!(first, there);
        assert_eq!(hash(), first);
        // Every part, not the first of the list.
        let second = root.join("levels/bay/south.scene.ron");
        std::fs::write(&second, "(version: 11, name: \"south\")").unwrap();
        let both = hash();
        assert_ne!(both, first);
        std::fs::write(&second, "(version: 11, name: \"south 2\")").unwrap();
        assert_ne!(hash(), both);
    }

    /// Issue #370: a run's pieces come from its kit, so a kit is an input of
    /// a baked scene.
    #[test]
    fn a_kit_is_listed_for_a_project_that_bakes_scenes() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("assets")).unwrap();
        std::fs::create_dir_all(root.join("kits")).unwrap();
        let manifest = "version = 1\n[scenes.bay]\nfile = \"scenes/bay.scene.ron\"\n";
        std::fs::write(root.join("assets/manifest.toml"), manifest).unwrap();
        let hash = || inputs(&root.join("assets")).unwrap().hash;
        let without = hash();
        std::fs::write(root.join("kits/town.kit.ron"), "(a)").unwrap();
        let with = hash();
        assert_ne!(with, without);
        std::fs::write(root.join("kits/town.kit.ron"), "(ab)").unwrap();
        assert_ne!(hash(), with);
    }
}
