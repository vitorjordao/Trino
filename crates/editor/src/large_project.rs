//! The editor on a project of thousands of assets (issue #412): a generated
//! project, and the time and the memory of opening it and using its Assets
//! tab, with no window.
//!
//! ```text
//! cargo test --release -p trino-editor large_project_table -- \
//!     --ignored --nocapture --test-threads=1
//! ```
//!
//! `TRINO_LARGE_PROJECT` is how many models to generate (5000), or the folder
//! of a project to measure instead, which is written to as by opening it.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui;
use egui_kittest::Harness;

use crate::app::{App, Cmd, Tab};
use crate::large_scene::busy;
use crate::panels::assets::AssetTab;
use crate::viewport::AssetPayload;

/// How much of each a generated project has.
#[derive(Clone, Copy)]
pub struct Sizes {
    pub models: usize,
    pub sprites: usize,
    pub materials: usize,
    pub prefabs: usize,
}

impl Sizes {
    pub fn of(models: usize) -> Sizes {
        Sizes {
            models,
            sprites: models / 10,
            materials: models / 25,
            prefabs: models / 100,
        }
    }
}

/// The folder an asset of number `i` is in: a hundred to a folder.
pub fn folder(i: usize) -> String {
    format!("set-{:02}", i / 100)
}

pub fn model(i: usize) -> String {
    format!("models/{}/box-{i:04}", folder(i))
}

pub fn sprite(i: usize) -> String {
    format!("sprites/{}/tile-{i:04}", folder(i))
}

/// The models of the group `level`: one in ten.
pub fn in_level(i: usize) -> bool {
    i % 10 == 9
}

const SHAPES: [(&str, [u8; 3]); 4] = [
    ("Box(size: (1.0, 1.0, 1.0))", [176, 124, 78]),
    ("Sphere(radius: 0.6)", [90, 160, 210]),
    ("Cylinder(radius: 0.4, height: 1.4)", [120, 180, 110]),
    ("Torus(radius: 0.5, tube: 0.15)", [230, 190, 70]),
];

fn write(path: &Path, text: impl AsRef<[u8]>) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn png(path: &Path, color: [u8; 3]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let file = std::io::BufWriter::new(std::fs::File::create(path).unwrap());
    let mut enc = png::Encoder::new(file, 32, 32);
    enc.set_color(png::ColorType::Rgba);
    let mut texels = Vec::with_capacity(32 * 32 * 4);
    for i in 0..32 * 32 {
        let dim = if (i % 32 / 8 + i / 32 / 8) % 2 == 0 {
            1
        } else {
            2
        };
        texels.extend(color.map(|c| c / dim));
        texels.push(255);
    }
    enc.write_header()
        .unwrap()
        .write_image_data(&texels)
        .unwrap();
}

/// A project in `dir`: models, sprites, materials and prefabs in folders of a
/// hundred, and a scene `main` with a few of the models.
pub fn generate(dir: &Path, sizes: Sizes) {
    let mut manifest = String::from("version = 1\n\n[groups.level]\n");
    for i in 0..sizes.models {
        let name = model(i).trim_start_matches("models/").to_string();
        let shape = i % SHAPES.len();
        manifest.push_str(&format!(
            "\n[models.\"{name}\"]\nfile = \"models/shape-{shape}.prim.ron\"\n"
        ));
        if in_level(i) {
            manifest.push_str("groups = [\"level\"]\n");
        }
    }
    let shared = dir.join("assets/shared");
    for (i, (shape, [r, g, b])) in SHAPES.iter().enumerate() {
        let text = format!("(shape: {shape}, color: ({r}, {g}, {b}, 255), segments: 10)\n");
        write(&shared.join(format!("models/shape-{i}.prim.ron")), text);
        png(&shared.join(format!("sprites/tile-{i}.png")), [*r, *g, *b]);
    }
    for i in 0..sizes.sprites {
        let name = sprite(i).trim_start_matches("sprites/").to_string();
        let shape = i % SHAPES.len();
        manifest.push_str(&format!(
            "\n[sprites.\"{name}\"]\nfile = \"sprites/tile-{shape}.png\"\n"
        ));
    }
    write(&dir.join("assets/manifest.toml"), manifest);
    for i in 0..sizes.materials {
        let [r, g, b] = SHAPES[i % SHAPES.len()].1;
        let file = format!("assets/materials/{}/paint-{i:04}.material.ron", folder(i));
        let text = format!("(version: 1, tint: ({r}, {g}, {b}, 255), shading: Gouraud)\n");
        write(&dir.join(file), text);
    }
    for i in 0..sizes.prefabs {
        let file = format!("prefabs/{}/thing-{i:04}.prefab.ron", folder(i));
        let text = format!(
            "(version: 2, root: (name: \"thing\", model: Some((path: \"{}\"))))\n",
            model(i)
        );
        write(&dir.join(file), text);
    }
    let mut scene = trino_scene::Scene::new("main");
    for i in 0..4 {
        let mut e = trino_scene::Entity::new(format!("part-{i}")).at([i as f32 * 2.0, 0.0, 0.0]);
        e.model = Some(trino_scene::ModelComponent::new(model(i)));
        scene.entities.push(e);
    }
    write(&dir.join("scenes/main.scene.ron"), scene.to_ron());
}

/// The editor on the project in `dir`, at 1600x1000, four frames in: `None`
/// when there is no GPU adapter (and `TRINO_REQUIRE_GPU` is unset). The
/// working directory is `dir` until [`crate::ui_tests::leave_temp_project`].
pub fn open(dir: &Path, scene: Option<&str>) -> Option<Harness<'static, App>> {
    let repo = repo();
    std::env::set_current_dir(dir).unwrap();
    // SAFETY: --ignored --test-threads=1 only.
    match scene {
        Some(s) => unsafe { std::env::set_var("TRINO_EDITOR_SCENE", s) },
        None => unsafe { std::env::remove_var("TRINO_EDITOR_SCENE") },
    }
    let built = std::panic::catch_unwind(|| {
        Harness::builder()
            .with_size(egui::vec2(1600.0, 1000.0))
            .with_step_dt(1.0 / 60.0)
            .wgpu()
            .build_eframe(|cc| App::new(cc))
    });
    match built {
        Ok(mut h) => {
            h.run_steps(4);
            Some(h)
        }
        Err(e) => {
            std::env::set_current_dir(&repo).unwrap();
            assert!(
                std::env::var("TRINO_REQUIRE_GPU").is_err(),
                "TRINO_REQUIRE_GPU set but the editor could not start"
            );
            eprintln!("skipping editor UI test (no GPU adapter): {e:?}");
            None
        }
    }
}

pub fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}

/// A folder under `target/test-projects/` (the system's temp folder is a RAM
/// disk on some machines).
pub fn temp_dir() -> tempfile::TempDir {
    let base = repo().join("target/test-projects");
    std::fs::create_dir_all(&base).unwrap();
    tempfile::tempdir_in(base).unwrap()
}

/// What this process holds in RAM, in MB (Linux; 0 elsewhere).
fn resident_mb() -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find_map(|l| l.strip_prefix("VmRSS:"));
    let kb = line.and_then(|l| l.split_whitespace().next()?.parse::<u64>().ok());
    kb.unwrap_or(0) / 1024
}

/// The median of 21 frames, `before` each: the clock's and this thread's.
fn frames(h: &mut Harness<'static, App>, mut before: impl FnMut(&mut App, usize)) -> (f64, f64) {
    let (mut wall, mut cpu) = (Vec::new(), Vec::new());
    for i in 0..21 {
        before(h.state_mut(), i);
        let (from, used) = (Instant::now(), busy());
        h.step();
        wall.push(from.elapsed());
        cpu.push(busy() - used);
    }
    wall.sort();
    cpu.sort();
    let ms = |d: Duration| d.as_secs_f64() * 1000.0;
    (ms(wall[10]), ms(cpu[10]))
}

fn pictures(app: &App) -> usize {
    let models = app.project.models.values().filter(|m| m.thumb.is_some());
    let sprites = app.project.sprites.values().filter(|s| s.thumb.is_some());
    models.count() + sprites.count()
}

/// Frames until no picture was made in ten in a row: how long that took, how
/// many frames, and how many pictures there are.
fn settle_pictures(h: &mut Harness<'static, App>) -> (f64, usize, usize) {
    let from = Instant::now();
    let (mut made, mut still, mut count) = (pictures(h.state()), 0, 0);
    let mut last = from.elapsed();
    while still < 10 {
        h.step();
        count += 1;
        let now = pictures(h.state());
        if now == made {
            still += 1;
        } else {
            (made, still, last) = (now, 0, from.elapsed());
        }
    }
    (last.as_secs_f64(), count - still, made)
}

#[test]
#[ignore = "changes cwd/env: run alone with --ignored --test-threads=1"]
fn large_project_table() {
    let asked = std::env::var("TRINO_LARGE_PROJECT").unwrap_or_else(|_| "5000".into());
    let temp;
    let (dir, scene) = match asked.parse() {
        Ok(n) => {
            temp = temp_dir();
            generate(temp.path(), Sizes::of(n));
            (temp.path().to_path_buf(), Some("scenes/main.scene.ron"))
        }
        Err(_) => (PathBuf::from(&asked), None),
    };
    // The first opening bakes: what is measured is one of a bake up to date.
    let from = Instant::now();
    let Some(h) = open(&dir, scene) else { return };
    println!("first open, with the bake: {:.1?}", from.elapsed());
    drop(h);
    let from = Instant::now();
    let Some(mut h) = open(&dir, scene) else {
        return;
    };
    let opened = from.elapsed();
    let app = h.state();
    println!(
        "{} models, {} sprites, {} materials, {} prefabs",
        app.project.models.len(),
        app.project.sprites.len(),
        app.lib.materials.len(),
        app.lib.prefabs.len()
    );
    println!("open, four frames in: {opened:.2?}; {} MB", resident_mb());
    let (took, count, made) = settle_pictures(&mut h);
    println!(
        "pictures: {made} in {count} frames, {took:.1} s; {} MB",
        resident_mb()
    );
    let say = |what: &str, (wall, cpu): (f64, f64)| {
        println!("{what}: {wall:.1} ms ({cpu:.1} ms of the thread)");
    };
    for (what, tab) in [
        ("idle, Models", AssetTab::Models),
        ("idle, Sprites", AssetTab::Sprites),
    ] {
        h.state_mut().assets_tab = tab;
        settle_pictures(&mut h);
        say(what, frames(&mut h, |_, _| ()));
    }
    h.state_mut().assets_tab = AssetTab::Models;
    let first = h.state().project.models.keys().next().unwrap().clone();
    let add = Cmd::AddAsset(AssetPayload::Model(first), None);
    h.state_mut().cmds.push(add);
    h.run_steps(3);
    let path = h.state().doc.sel.active().cloned().unwrap();
    let drag = |a: &mut App, i: usize| {
        let mut e = a.doc.scene.own(&path).unwrap();
        e.transform.pos[0] = i as f32 * 0.25;
    };
    say("drag, Models", frames(&mut h, drag));
    h.state_mut().cmds.push(Cmd::FocusTab(Tab::Console));
    // (What was just selected glows for 0.6 s of the clock, and the view is
    // drawn in every frame of it.)
    std::thread::sleep(Duration::from_millis(700));
    h.run_steps(3);
    say("idle, Console", frames(&mut h, |_, _| ()));
    say("drag, Console", frames(&mut h, drag));
    println!("at the end: {} MB", resident_mb());
    drop(h);
    crate::ui_tests::leave_temp_project(&repo());
}
