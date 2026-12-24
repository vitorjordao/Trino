//! The bake record (issue #224): a second bake runs only what something
//! changed for, and the baked folder is always, byte for byte, the one a
//! clean bake writes. Each edit names the units it must bake again: no
//! fewer (a stale file) and no more (a slow start).

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use common::*;
use trino_asset_pipeline::record::record_path;
use trino_asset_pipeline::{BakeMode, BakeReport, Platform, bake_all, bake_recorded};

const MANIFEST: &str = r#"version = 1

[sprites.a]
file = "sprites/a.png"
formats = { n64 = "RGBA5551" }

[sprites.b]
file = "sprites/b.png"
formats = { pc = "BC1", n64 = "RGBA5551" }
groups = ["level"]

[sounds.beep]
file = "sounds/beep.wav"

[music.theme]
file = "sounds/theme.wav"

[fonts.small]
file = "fonts/grid.png"
cell = [4, 6]
chars = "AB?"

[fonts.wide]
file = "fonts/grid.png"
cell = [4, 6]
chars = "AB?"
spacing = 3

[models.tri]
file = "models/tri.gltf"
collision = "visual"
groups = ["level"]

[models.graded]
file = "models/plain.gltf"
grading = "luts/warm"

[models.strider]
file = "models/strider.glb"
anim_fps = 10

[blobs.raw]
file = "data/raw.bin"

[luts.warm]
file = "luts/warm.png"

[scenes.main]
file = "scenes/main.scene.ron"

[groups.level]
"#;

struct Project {
    dir: tempfile::TempDir,
    platform: Platform,
    clean: std::cell::Cell<u32>,
}

/// A 2-texel LUT strip whose red is `r`.
fn write_lut(path: &Path, r: u8) {
    write_png_with(path, 4, 2, |x, y| {
        [(x % 2) as u8 * r, y as u8 * 255, (x / 2) as u8 * 255, 255]
    });
}

fn write_grid(path: &Path, seed: u32) {
    write_png_with(path, 12, 6, |x, y| {
        if (x + y + seed).is_multiple_of(3) {
            [255; 4]
        } else {
            [0; 4]
        }
    });
}

/// `models/tri.gltf` with its buffer in `tri.bin` beside it.
fn write_external_triangle(models: &Path, size: f32) {
    let mut bin = Vec::new();
    let positions = [[0.0, 0.0, 0.0], [size, 0.0, 0.0], [0.0, size, 0.0]];
    for v in positions.iter().chain(&[[0.0f32, 0.0, 1.0]; 3]) {
        bin.extend(v.iter().flat_map(|c| c.to_le_bytes()));
    }
    std::fs::write(models.join("tri.bin"), &bin).unwrap();
    // The box is the accessor's to declare; it is not what is tested.
    std::fs::write(
        models.join("tri.gltf"),
        r#"{"asset": {"version": "2.0"}, "scene": 0, "scenes": [{"nodes": [0]}],
"nodes": [{"mesh": 0}],
"meshes": [{"primitives": [{"attributes": {"POSITION": 0, "NORMAL": 1}}]}],
"buffers": [{"uri": "tri.bin", "byteLength": 72}],
"bufferViews": [{"buffer": 0, "byteOffset": 0, "byteLength": 36},
                {"buffer": 0, "byteOffset": 36, "byteLength": 36}],
"accessors": [
 {"bufferView": 0, "componentType": 5126, "count": 3, "type": "VEC3", "min": [0, 0, 0], "max": [9, 9, 0]},
 {"bufferView": 1, "componentType": 5126, "count": 3, "type": "VEC3"}]}"#,
    )
    .unwrap();
}

fn write_scene(path: &Path, x: f32) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(
        path,
        format!(
            r#"(version: 2, name: "main", entities: [(name: "start", transform: (pos: ({x:?}, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)))])"#
        ),
    )
    .unwrap();
}

fn tone(step: f32) -> Vec<i16> {
    (0..4000)
        .map(|n| ((n as f32 * step).sin() * 12000.0) as i16)
        .collect()
}

impl Project {
    fn new(platform: Platform) -> Project {
        let dir = tempfile::tempdir().unwrap();
        let p = Project {
            dir,
            platform,
            clean: Default::default(),
        };
        let shared = p.assets().join("shared");
        write_png_with(&shared.join("sprites/a.png"), 16, 16, |x, y| {
            [x as u8 * 16, y as u8 * 16, 40, 255]
        });
        write_png(&shared.join("sprites/b.png"), 16, 16, [200, 30, 30, 255]);
        write_wav_i16(&shared.join("sounds/beep.wav"), 22050, 1, &tone(0.1));
        write_wav_i16(&shared.join("sounds/theme.wav"), 22050, 1, &tone(0.03));
        write_grid(&shared.join("fonts/grid.png"), 0);
        write_triangle_gltf(&shared.join("models/plain.gltf"));
        write_external_triangle(&shared.join("models"), 1.0);
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .join("../../assets/shared/models/showcase/strider.glb"),
            shared.join("models/strider.glb"),
        )
        .unwrap();
        write_lut(&shared.join("luts/warm.png"), 200);
        p.put("assets/shared/data/raw.bin", "raw");
        p.put("assets/manifest.toml", MANIFEST);
        p.put("trino.toml", "[project]\nname = \"recorded\"\n");
        p.put("assets/anim/walker.anim.ron", &graph(0.2));
        write_scene(&p.path("scenes/main.scene.ron"), 0.0);
        p
    }

    fn path(&self, rel: &str) -> PathBuf {
        self.dir.path().join(rel)
    }

    fn assets(&self) -> PathBuf {
        self.path("assets")
    }

    fn out(&self) -> PathBuf {
        self.path("target/assets/baked")
    }

    fn put(&self, rel: &str, text: &str) {
        let p = self.path(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    /// Replace `a` by `b` in the manifest.
    fn manifest(&self, a: &str, b: &str) {
        let path = self.assets().join("manifest.toml");
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains(a), "{a}");
        std::fs::write(path, text.replacen(a, b, 1)).unwrap();
    }

    fn bake(&self, mode: BakeMode) -> BakeReport {
        bake_recorded(&self.assets(), self.platform, &self.out(), 4, mode)
            .unwrap_or_else(|e| panic!("{e}"))
    }

    /// Bake what changed: exactly `units` ran, the folder is a clean
    /// bake's, the report names the assets whose files changed, and the
    /// next bake has nothing to do.
    fn check(&self, what: &str, units: &[&str]) {
        let before = tree(&self.out());
        let report = self.bake(BakeMode::Changed);
        let want: BTreeSet<&str> = units.iter().copied().collect();
        let ran: BTreeSet<&str> = report.rebaked.iter().map(String::as_str).collect();
        assert_eq!(ran, want, "{:?}: {what}", self.platform);
        let after = tree(&self.out());
        self.same_as_clean(what);

        let changed: BTreeSet<u32> = report.changed_ids().into_iter().collect();
        for (file, bytes) in &after {
            let Some(id) = file
                .split_once('.')
                .and_then(|(id, _)| u32::from_str_radix(id, 16).ok())
            else {
                continue;
            };
            if before.get(file) != Some(bytes) {
                assert!(changed.contains(&id), "{what}: {file} changed, unreported");
            }
        }
        for e in report.entries.iter().filter(|e| e.changed) {
            let prefix = format!("{:08x}.", e.id);
            let of = |t: &BTreeMap<String, Vec<u8>>| -> Vec<(String, Vec<u8>)> {
                t.iter()
                    .filter(|(f, _)| f.starts_with(&prefix))
                    .map(|(f, b)| (f.clone(), b.clone()))
                    .collect()
            };
            // An N64 format alone also counts (GitHub #125).
            assert!(
                of(&before) != of(&after) || before.get("index.toml") != after.get("index.toml"),
                "{what}: {} reported, unchanged",
                e.logical
            );
        }

        let again = self.bake(BakeMode::Changed);
        assert_eq!(again.rebaked, [""; 0], "{what}, once more");
        assert!(again.changed_ids().is_empty(), "{what}, once more");
        assert_eq!(tree(&self.out()), after, "{what}, once more");
    }

    fn same_as_clean(&self, what: &str) {
        let n = self.clean.get();
        self.clean.set(n + 1);
        let clean = self.path(&format!("clean-{n}"));
        bake_all(&self.assets(), self.platform, &clean).unwrap_or_else(|e| panic!("{e}"));
        let (mine, clean) = (tree(&self.out()), tree(&clean));
        let names = |t: &BTreeMap<String, Vec<u8>>| t.keys().cloned().collect::<Vec<_>>();
        assert_eq!(names(&mine), names(&clean), "{:?}: {what}", self.platform);
        for (file, bytes) in &clean {
            assert!(
                mine[file] == *bytes,
                "{:?}: {what}: {file} is not a clean bake's",
                self.platform
            );
        }
    }
}

fn graph(blend: f32) -> String {
    format!(
        r#"AnimGraph(model: "models/strider", params: {{"moving": Bool(false)}},
    states: {{"idle": Clip(clip: "idle"), "walk": Clip(clip: "walk")}},
    transitions: [(from: "idle", to: "walk", when: Param("moving"), blend: {blend})])"#
    )
}

/// Every file under `dir`, by its path.
fn tree(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fn walk(dir: &Path, name: &str, out: &mut BTreeMap<String, Vec<u8>>) {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let child = format!("{name}{}", e.file_name().to_string_lossy());
            if e.path().is_dir() {
                walk(&e.path(), &format!("{child}/"), out);
            } else {
                out.insert(child, std::fs::read(e.path()).unwrap());
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(dir, "", &mut out);
    out
}

const ALL: [&str; 12] = [
    "anim/walker",
    "blobs/raw",
    "collision/tri",
    "fonts/small",
    "fonts/wide",
    "groups/level",
    "models/graded",
    "models/strider",
    "models/tri",
    "music/theme",
    "sounds/beep",
    "sprites/a",
];

fn all() -> Vec<&'static str> {
    ALL.iter().copied().chain(["sprites/b"]).collect()
}

/// Every kind of edit, one after the other, on `platform`.
fn edits(platform: Platform) {
    let p = Project::new(platform);
    let (pc, web) = (platform == Platform::Pc, platform == Platform::Web);
    let shared = p.assets().join("shared");
    p.check("no record", &all());
    p.check("nothing changed", &[]);

    write_png(&shared.join("sprites/a.png"), 16, 16, [1, 2, 3, 255]);
    p.check("a master edited", &["sprites/a"]);
    write_png(&shared.join("sprites/b.png"), 16, 16, [9, 200, 3, 255]);
    p.check("a grouped master edited", &["sprites/b", "groups/level"]);
    write_wav_i16(&shared.join("sounds/beep.wav"), 22050, 1, &tone(0.2));
    p.check("a sound edited", &["sounds/beep"]);
    p.put("assets/shared/data/raw.bin", "RAW");
    p.check("a raw blob edited, same size", &["blobs/raw"]);

    // Settings.
    p.manifest("[sounds.beep]", "[sounds.beep]\nsample_rate = 11025");
    p.check("a sound's setting", &["sounds/beep"]);
    p.manifest("spacing = 3", "spacing = 2");
    p.check("one of two fonts' setting", &["fonts/wide"]);
    p.manifest("[models.strider]", "[models.strider]\nonce = [\"idle\"]");
    p.check("a model's setting", &["models/strider", "anim/walker"]);
    // The BCn file of a texture that is RGBA8 now goes away.
    p.manifest("pc = \"BC1\"", "pc = \"RGBA8\", web = \"RGBA8\"");
    p.check(
        "a texture's format",
        if pc || web {
            &["sprites/b", "groups/level"]
        } else {
            &["sprites/b"]
        },
    );

    // Shared inputs.
    write_grid(&shared.join("fonts/grid.png"), 1);
    p.check("a font two entries share", &["fonts/small", "fonts/wide"]);
    write_lut(&shared.join("luts/warm.png"), 90);
    p.check("a LUT", if web { &[] } else { &["models/graded"] });
    write_external_triangle(&shared.join("models"), 2.0);
    p.check(
        "a glTF's buffer",
        &["models/tri", "collision/tri", "groups/level"],
    );
    p.put("assets/anim/walker.anim.ron", &graph(0.4));
    p.check("a graph", &["anim/walker"]);

    // An override that appears, changes and disappears.
    for (over, sees) in [
        ("pc", pc || web),
        ("web", web),
        ("n64", pc || platform == Platform::N64),
        ("3ds", platform == Platform::N3ds),
    ] {
        let file = p.assets().join(over).join("sprites/a.png");
        let units: &[&str] = if sees { &["sprites/a"] } else { &[] };
        write_png(&file, 16, 16, [90, 90, 90, 255]);
        p.check(&format!("a {over} override appeared"), units);
        // The Web has its own now: the PC's is out of its sight.
        write_png(&file, 16, 16, [90, 90, 91, 255]);
        p.check(&format!("a {over} override edited"), units);
        std::fs::remove_file(&file).unwrap();
        p.check(&format!("a {over} override left"), units);
    }
    // One more specific override hides the edit of another.
    if web {
        write_png(&p.path("assets/web/sprites/a.png"), 16, 16, [7; 4]);
        p.check("the Web's own", &["sprites/a"]);
        write_png(&p.path("assets/pc/sprites/a.png"), 16, 16, [8; 4]);
        p.check("a PC override behind the Web's", &[]);
        std::fs::remove_file(p.path("assets/web/sprites/a.png")).unwrap();
        p.check("back to the PC's", &["sprites/a"]);
    }

    // What bakes every time still lands, and only it is reported.
    write_scene(&p.path("scenes/main.scene.ron"), 2.0);
    p.check("a scene", &[]);
    p.put("assets/audio.toml", "version = 1\n\n[buses]\nmusic = 0.5\n");
    p.check("the mix appeared", &[]);
    std::fs::remove_file(p.path("assets/audio.toml")).unwrap();
    p.check("the mix left", &[]);

    // Entries and groups that come and go.
    p.manifest(
        "[sprites.b]",
        "[sprites.c]\nfile = \"sprites/a.png\"\nformats = { n64 = \"I8\" }\n\n[sprites.b]",
    );
    p.check("an entry added", &["sprites/c"]);
    p.manifest(
        "[sprites.c]\nfile = \"sprites/a.png\"\nformats = { n64 = \"I8\" }\n\n",
        "",
    );
    p.check("an entry removed", &[]);
    p.manifest("[groups.level]", "[groups.level]\ncompression = \"none\"");
    p.check("a group's compression", &["groups/level"]);

    // Every output, damaged in place (the size kept) and deleted.
    let files: Vec<String> = tree(&p.out()).into_keys().collect();
    for file in files {
        let path = p.out().join(&file);
        let mut bytes = std::fs::read(&path).unwrap();
        *bytes.last_mut().unwrap() ^= 0x55;
        std::fs::write(&path, &bytes).unwrap();
        p.bake(BakeMode::Changed);
        p.same_as_clean(&format!("{file} damaged"));
        std::fs::remove_file(&path).unwrap();
        p.bake(BakeMode::Changed);
        p.same_as_clean(&format!("{file} deleted"));
    }
    p.check("after the repairs", &[]);
}

#[test]
fn every_edit_bakes_what_depends_on_it_pc() {
    edits(Platform::Pc);
}

#[test]
fn every_edit_bakes_what_depends_on_it_web() {
    edits(Platform::Web);
}

#[test]
fn every_edit_bakes_what_depends_on_it_n64() {
    edits(Platform::N64);
}

#[test]
fn every_edit_bakes_what_depends_on_it_3ds() {
    edits(Platform::N3ds);
}

#[test]
fn a_missing_damaged_or_foreign_record_means_a_full_bake() {
    let p = Project::new(Platform::Pc);
    p.check("no record", &all());
    let record = record_path(&p.out());
    let text = std::fs::read_to_string(&record).unwrap();

    std::fs::remove_file(&record).unwrap();
    p.check("the record is gone", &all());
    for (what, damaged) in [
        ("empty", String::new()),
        ("cut short", text[..text.len() / 2].to_string()),
        (
            "one letter changed",
            text.replacen("sprites/a", "sprites/z", 1),
        ),
        ("another file", "something else\n".to_string()),
    ] {
        std::fs::write(&record, damaged).unwrap();
        p.check(what, &all());
    }
    std::fs::write(&record, [0xff, 0xfe, 0]).unwrap();
    p.check("not text", &all());

    // The same folder baked for another platform.
    let web = bake_recorded(&p.assets(), Platform::Web, &p.out(), 4, BakeMode::Changed).unwrap();
    assert_eq!(
        web.rebaked.len(),
        all().len(),
        "the PC's record is not the Web's"
    );
    p.check("back to the PC", &all());
}

#[test]
fn a_full_bake_ignores_the_record_and_renews_it() {
    let p = Project::new(Platform::Pc);
    p.check("no record", &all());
    let report = p.bake(BakeMode::Full);
    assert_eq!(report.rebaked.len(), all().len());
    assert!(report.changed_ids().is_empty(), "the same bytes");
    p.check("its record is current", &[]);
}

/// Size and times are a shortcut: a file they can't tell apart from the
/// recorded one is still told by its content.
#[test]
fn an_edit_that_keeps_the_size_and_the_time_is_seen() {
    let p = Project::new(Platform::Pc);
    let raw = p.path("assets/shared/data/raw.bin");
    let old = SystemTime::now() - Duration::from_secs(3600);
    let set = |text: &str| {
        std::fs::write(&raw, text).unwrap();
        let f = std::fs::File::options().write(true).open(&raw).unwrap();
        f.set_modified(old).unwrap();
    };
    set("one");
    p.check("no record", &all());
    set("two");
    // Unix also has the change time, which nothing can set back; elsewhere
    // an edit that restores the time is the tool's own doing.
    if cfg!(unix) {
        p.check("same size, same time", &["blobs/raw"]);
    }
    // Written again with the same bytes: read, and nothing to do.
    std::fs::write(&raw, "two").unwrap();
    p.check("only the time changed", &[]);
}

#[test]
fn a_failed_bake_keeps_what_it_did_and_the_fix_bakes_alone() {
    let p = Project::new(Platform::Pc);
    p.check("no record", &all());
    let shared = p.assets().join("shared");
    let good = std::fs::read(shared.join("sprites/a.png")).unwrap();
    std::fs::write(shared.join("sprites/a.png"), b"\x89PNG broken").unwrap();
    write_wav_i16(&shared.join("sounds/beep.wav"), 22050, 1, &tone(0.3));
    for _ in 0..2 {
        let e = bake_recorded(&p.assets(), p.platform, &p.out(), 4, BakeMode::Changed)
            .unwrap_err()
            .to_string();
        assert!(e.contains("a.png"), "{e}");
    }
    write_png(&shared.join("sprites/a.png"), 16, 16, [4, 5, 6, 255]);
    p.check("the sprite fixed, the sound was baked", &["sprites/a"]);
    std::fs::write(shared.join("sprites/a.png"), good).unwrap();
    p.check("and back", &["sprites/a"]);
}

/// An escaped `uri` is the importer's to read: such a model is never kept.
#[test]
fn a_model_whose_files_cannot_be_told_bakes_every_time() {
    let p = Project::new(Platform::Pc);
    let models = p.path("assets/shared/models");
    std::fs::rename(models.join("tri.bin"), models.join("my tri.bin")).unwrap();
    let text = std::fs::read_to_string(models.join("tri.gltf")).unwrap();
    std::fs::write(
        models.join("tri.gltf"),
        text.replace("tri.bin", "my%20tri.bin"),
    )
    .unwrap();
    p.bake(BakeMode::Changed);
    let again = p.bake(BakeMode::Changed);
    assert_eq!(again.rebaked, ["collision/tri", "models/tri"]);
    p.same_as_clean("an escaped uri");
}

/// A plain bake into the folder leaves the record as it is: the baked
/// files' own hashes say what still holds.
#[test]
fn a_plain_bake_in_between_is_never_taken_for_the_recorded_one() {
    let p = Project::new(Platform::Pc);
    p.check("no record", &all());
    let shared = p.assets().join("shared/sprites/a.png");
    let good = std::fs::read(&shared).unwrap();
    write_png(&shared, 16, 16, [4, 5, 6, 255]);
    bake_all(&p.assets(), p.platform, &p.out()).unwrap();
    std::fs::write(&shared, good).unwrap();
    p.check("the master is back, its bake is not", &["sprites/a"]);
}
