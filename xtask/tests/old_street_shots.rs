//! The reference street of the environment art epic (issue #361,
//! `docs/OLD_STREET.md`): its pictures, its numbers and its goldens.
//!
//! ```sh
//! cargo test -p xtask --test old_street_shots -- --ignored --nocapture
//! ```
//!
//! writes into `target/evidence/old-street/`:
//! - `pictures`: the scene's six cameras on the PC's native profile and on its
//!   N64 and 3DS looks (`<platform>_<camera>.png`), and `draws.md`: draws and
//!   triangles. For one picture while working: `TRINO_STREET=pc:street,wall`
//!   and `TRINO_STREET_SIZE=960x540`. `TRINO_STREET` takes any camera of the
//!   scene, a new house's own too. It prints the textures' bytes and how
//!   long the bake and the load took;
//! - `numbers`: `times.md`, the frame's time at 1080p on the High preset, of
//!   the six cameras or of `TRINO_STREET=pc:street,<camera>`;
//! - `bake_cost`: `bakes.md`, the CPU time and the bytes of a clean bake with
//!   the street and without it, for the PC and the Web (minutes of CPU).
//!
//! A frame here is the scene player's: the runner's textures (blocks, mip
//! chains), cells and portals, 4x MSAA, materials per range. `scene shot`
//! has none of these four.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Instant;

use trino_asset_pipeline::products::{self, DirMeshes, Products, Request, Stages};
use trino_asset_pipeline::profile::{Profile, select};
use trino_asset_pipeline::{Manifest, Platform, bake_all};
use trino_core::foliage::{Foliage, FoliageView};
use trino_core::{
    Color, DynRes, LightPicker, LightView, Mat34, ModelId, NodeAccess, QualitySettings, Renderer,
    Vec2, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};
use trino_runner_pc::golden::{Goldens, Tolerance};
use trino_scene::{Library, Scene, Target};

const SCENE: &str = "scenes/old-street.scene.ron";
const CAMERAS: [&str; 6] = ["street", "wall", "roof", "threshold", "inside", "birdseye"];
/// The street's asset groups: its own, house A's room (issue #377) and the marks on
/// the walls (issue #373; without them the decals draw as white patches).
const GROUPS: [&str; 3] = ["old_street", "old_street_room", "decal_marks"];
/// The cameras that look through house A's doorway, drawn with its door open.
const DOOR_OPEN: [&str; 2] = ["threshold", "inside"];
/// How far an open leaf stands swung into the room, as a game swings it: the
/// scene player only hides a door's leaves (ADR 0133).
const SWING: f32 = -96.0;

/// Two tests would bake into one folder: they take turns.
static BAKE: Mutex<()> = Mutex::new(());

/// The repository; or, to measure `numbers` on another content, the folder in
/// `TRINO_STREET_ROOT` (`assets/`, `scenes/`, `prefabs/`).
fn root() -> PathBuf {
    if let Some(dir) = std::env::var_os("TRINO_STREET_ROOT").filter(|d| !d.is_empty()) {
        return PathBuf::from(dir);
    }
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .canonicalize()
        .unwrap()
}

/// The handles of the groups' models and sprites.
fn street_ids(root: &Path) -> Vec<u32> {
    let m = Manifest::load(&root.join("assets/manifest.toml")).unwrap();
    let mine = |groups: &[String]| groups.iter().any(|g| GROUPS.contains(&g.as_str()));
    let models = m.models.iter().filter(|(_, d)| mine(&d.groups));
    let sprites = m.sprites.iter().filter(|(_, d)| mine(&d.groups));
    let names = models.map(|(n, _)| format!("models/{n}"));
    names
        .chain(sprites.map(|(n, _)| format!("sprites/{n}")))
        .map(|n| trino_core::asset_id(&n))
        .collect()
}

/// A platform's row of the table: its name, bake, look and variants.
struct Look {
    name: &'static str,
    platform: Platform,
    profile: SimProfile,
    target: Target,
    /// The picture, `None` where the profile has its own.
    size: Option<(u32, u32)>,
}

const LOOKS: [Look; 3] = [
    Look {
        name: "pc",
        platform: Platform::Pc,
        profile: SimProfile::Native,
        target: Target::Pc,
        size: Some((1280, 720)),
    },
    Look {
        name: "3ds",
        platform: Platform::N3ds,
        profile: SimProfile::N3ds,
        target: Target::N3ds,
        size: None,
    },
    Look {
        name: "n64",
        platform: Platform::N64,
        profile: SimProfile::N64,
        target: Target::N64,
        size: None,
    },
];

/// The street on one platform: a renderer with its assets, and the scene.
struct Street {
    r: PcRenderer,
    scene: Scene,
    lib: Library,
    target: Target,
    /// The scene's products (issue #381), and the mask each item draws with.
    made: Option<Products>,
    masks: Vec<Option<u32>>,
    /// Milliseconds the bake took, and the upload.
    bake_ms: u128,
    upload_ms: u128,
}

impl Street {
    /// `None` when this machine has no GPU adapter.
    fn open(look: &Look, size: Option<(u32, u32)>) -> Option<Street> {
        let mut r = match pollster::block_on(PcRenderer::new_headless(look.profile)) {
            Ok(r) => r,
            Err(e) => {
                assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
                eprintln!("no GPU adapter ({e}): skipped");
                return None;
            }
        };
        let root = root();
        let t = Instant::now();
        // `scene shot`'s folder, which other goldens bake into too: once for all.
        let baked = root
            .join("target/assets")
            .join(format!("post-{}", look.name));
        trino_asset_pipeline::bake_if_stale(&root.join("assets"), look.platform, &baked)
            .unwrap_or_else(|e| panic!("{e}"));
        let bake_ms = t.elapsed().as_millis();
        let t = Instant::now();
        let assets = trino_asset_pipeline::load_dir(&baked, Some(&street_ids(&root))).unwrap();
        for s in &assets.sprites {
            trino_runner_pc::upload_sprite(&mut r, s, look.platform);
        }
        for m in assets.models {
            let id = ModelId(m.id);
            r.name_model(id, &m.logical);
            let tmdl = trino_runner_pc::model_for(&r, m);
            r.upload_mesh(id, tmdl);
        }
        if look.profile.is_native() {
            let (w, h) = size.or(look.size).unwrap();
            r.set_internal_size(w, h);
            r.apply_quality(&QualitySettings::HIGH);
        }
        let scene = Scene::load(&root.join(SCENE)).unwrap_or_else(|e| panic!("{e}"));
        let mut lib = Library::load(&root);
        trino_asset_pipeline::manifest_model_facts(&root.join("assets")).fill(&mut lib);
        // The scene's products (the marks on the walls), as the scene player makes
        // them: without them the pictures and the draws are not the game's.
        let resolved = trino_scene::resolve_for(&scene, &lib, 0.0, look.target);
        let made = products::wanted(&resolved).then(|| {
            let manifest = Manifest::load(&root.join("assets/manifest.toml")).unwrap();
            let meshes = DirMeshes::read(&baked, &root).unwrap_or_else(|e| panic!("{e}"));
            let made = products::generate(
                &resolved,
                &Request {
                    scene: products::scene_name(&manifest, SCENE),
                    target: look.target,
                    lib: &lib,
                    manifest: &manifest,
                    meshes: &meshes,
                    stages: Stages::ALL,
                    cancel: None,
                },
            );
            assert!(made.problems.is_empty(), "{:?}", made.problems);
            for m in &made.models {
                r.upload_mesh(m.id, m.tmdl.clone());
            }
            for b in made.blobs.iter().filter(|b| b.format == "TPNM") {
                r.upload_mask(b.id, &b.bytes);
            }
            made
        });
        Some(Street {
            r,
            scene,
            lib,
            target: look.target,
            made,
            masks: Vec::new(),
            bake_ms,
            upload_ms: t.elapsed().as_millis(),
        })
    }

    fn resolved(&mut self) -> trino_scene::Resolved {
        let mut r = trino_scene::resolve_for(&self.scene, &self.lib, 0.0, self.target);
        assert!(r.warnings.is_empty(), "{}", r.warnings.join("\n"));
        if let Some(made) = &self.made {
            self.masks = products::apply_with_masks(&mut r, made);
        }
        r
    }

    /// One frame from the entity `camera`, as the scene player draws it.
    fn frame(&mut self, resolved: &trino_scene::Resolved, camera: &str) {
        let r = &mut self.r;
        let env = &self.scene.environment;
        let (from, view) = resolved.camera(camera).unwrap_or_else(|e| panic!("{e}"));
        let cam = view.at(&from.matrix);
        let (w, h) = r.internal_size();
        let screen = Vec2::new(w as f32, h as f32);
        let c = env.clear;
        r.begin_frame(Color::rgb(c[0], c[1], c[2]));
        r.set_camera(&cam);
        // The doors, shut but on the cameras that look through them, and the room the
        // camera is in, as the scene player sets them (issue #377).
        let open = DOOR_OPEN.contains(&camera);
        let mut cells = resolved.cells();
        if open {
            for door in &resolved.doors {
                cells.set_open(door.portal, 1.0);
            }
        }
        let room = resolved.env_in(&cells, &env.cell_env(), cam.eye, 1.0);
        r.set_light(&trino_core::Light {
            ambient: room.ambient,
            ambient_color: room.ambient_color,
            fog: room.fog,
            ..env.core_light()
        });
        r.set_ambient_occlusion(env.core_ao().as_ref());
        r.set_linear_light(env.core_linear_light().as_ref());
        r.set_linear_blend(env.core_linear_blend().as_ref());
        let mut post = resolved.post;
        if let Some(post) = post.as_mut() {
            post.exposure *= room.exposure.exp2();
        }
        r.set_post(post.as_ref());
        r.set_shadows(resolved.shadows.as_ref());
        r.set_shadow_receivers(&resolved.receivers());
        // The wind (issue #374), caught at time 0.
        r.set_wind(0.0, env.core_wind().as_ref());
        let visible = cells.visible(&cam, screen);
        let mut lamps = LightPicker::new();
        let sources = resolved.light_sources(visible);
        lamps.pick(
            &LightView::new(&cam, screen),
            r.caps(),
            f32::INFINITY,
            sources,
        );
        lamps.apply(r);
        let access = NodeAccess::NONE;
        for (i, item) in resolved.items.iter().enumerate() {
            // A doorway's stand-in is drawn while its room loads, which never is here.
            if !trino_core::vis::in_view(item.cell, visible)
                || item.stand_in()
                || !item.shown_by(from, &view, &self.lib.model_bounds)
            {
                continue;
            }
            let Some(id) = item.lod_from_biased(cam.eye, r.lod_bias()).model() else {
                continue;
            };
            // An open door stands swung: the street's face of it, about its hinge. The
            // room's face, which would stand inside it, is not drawn.
            let mut matrix = item.matrix;
            if let Some(d) = resolved.leaf_of(item).filter(|_| open) {
                if item.cell != resolved.items[resolved.doors[d].item as usize].cell {
                    continue;
                }
                matrix = matrix.mul(&swing(id));
            }
            r.set_draw_mask(self.masks.get(i).copied().flatten());
            item.draw_with(r, id, &matrix, &item.params, &access);
        }
        r.set_draw_mask(None);
        // The lawn, as the scene player draws it.
        if resolved.plants_seen(visible) {
            let plants = FoliageView::with_quality(cam.eye, &QualitySettings::HIGH);
            for blob in self.made.iter().flat_map(|m| &m.blobs) {
                if blob.format == "TFOL" {
                    let lawn = Foliage::parse(&blob.bytes).unwrap_or_else(|e| panic!("{e:?}"));
                    lawn.draw(r, &plants);
                }
            }
        }
        r.end_frame();
    }

    /// The draws of the last frame as the budgets of issue #361 count them:
    /// the PC's calls after instancing, and a console's models one by one
    /// (the PC renderer merges those of its console looks into a few
    /// batches, which no console does).
    fn draws(&self) -> u32 {
        match self.target {
            Target::Pc => self.r.frame_times().draw_calls,
            _ => self.r.stats().models,
        }
    }

    fn picture(&mut self, camera: &str) -> (u32, u32, Vec<u8>) {
        let resolved = self.resolved();
        for _ in 0..2 {
            self.frame(&resolved, camera);
        }
        let (w, h) = self.r.internal_size();
        (w, h, self.r.read_offscreen())
    }
}

/// A picture at half its size, each pixel the mean of four. Relief, grain and
/// thin grass move single pixels from one driver to the next, which is no
/// change of the street: of a picture drawn at the golden's own size that was
/// up to 2.1 of 255 on average.
fn halved((w, h, rgba): (u32, u32, Vec<u8>)) -> (u32, u32, Vec<u8>) {
    let (out_w, out_h) = (w / 2, h / 2);
    let at = |x: u32, y: u32, c: u32| u32::from(rgba[((y * w + x) * 4 + c) as usize]);
    let mut out = Vec::with_capacity((out_w * out_h * 4) as usize);
    for y in 0..out_h {
        for x in 0..out_w {
            let (x, y) = (x * 2, y * 2);
            out.extend((0..4).map(|c| {
                let sum = at(x, y, c) + at(x + 1, y, c) + at(x, y + 1, c) + at(x + 1, y + 1, c);
                ((sum + 2) / 4) as u8
            }));
        }
    }
    (out_w, out_h, out)
}

/// The swing of an open leaf in its own frame: the PC's has its origin at the
/// hinge, the consoles' at the doorway's middle.
fn swing(model: ModelId) -> Mat34 {
    let half = if model.0 == trino_core::asset_id("models/street_door_low") {
        0.6
    } else {
        0.0
    };
    let hinge = Vec3::new(-half, 0.0, 0.0);
    let turn = Vec3::new(0.0, SWING.to_radians(), 0.0);
    let one = Vec3::new(1.0, 1.0, 1.0);
    let about = Mat34::from_rotation_scale_translation(turn, one, Vec3::ZERO);
    let back = about.transform_point(hinge);
    Mat34::from_rotation_scale_translation(turn, one, hinge - back)
}

fn parse_size(s: &str) -> (u32, u32) {
    let (w, h) = s.split_once('x').expect("WxH");
    (w.parse().unwrap(), h.parse().unwrap())
}

/// What `TRINO_STREET` asks for: `pc`, `pc:street,wall`, or everything. A
/// camera named there may be any of the scene's.
fn wanted(look: &Look) -> Vec<String> {
    asked(std::env::var("TRINO_STREET").ok().as_deref(), look.name)
}

fn asked(ask: Option<&str>, look: &str) -> Vec<String> {
    let all = || CAMERAS.map(String::from).to_vec();
    let Some(ask) = ask.filter(|a| !a.is_empty()) else {
        return all();
    };
    let mut out = Vec::new();
    for part in ask.split(';') {
        match part.split_once(':').unwrap_or((part, "")) {
            (name, "") if name == look => out.extend(all()),
            (name, cameras) if name == look => {
                out.extend(cameras.split(',').map(String::from));
            }
            _ => {}
        }
    }
    out
}

#[test]
fn trino_street_names_the_cameras() {
    assert_eq!(asked(None, "pc"), CAMERAS);
    assert_eq!(asked(Some("pc"), "pc"), CAMERAS);
    assert!(asked(Some("pc"), "n64").is_empty());
    assert_eq!(
        asked(Some("pc:street,candle-door;n64:street"), "pc"),
        ["street", "candle-door"]
    );
}

/// Every picture of `docs/OLD_STREET.md`, and the draws behind each.
#[test]
#[ignore = "writes evidence: run with --ignored --nocapture"]
fn pictures() {
    let _turn = BAKE.lock().unwrap_or_else(|e| e.into_inner());
    let dir = root().join("target/evidence/old-street");
    std::fs::create_dir_all(&dir).unwrap();
    let size = std::env::var("TRINO_STREET_SIZE")
        .ok()
        .map(|s| parse_size(&s));
    let mut table = String::from(
        "| Target | Camera | Models asked | Draws | Triangles | On the GPU path | Shadow draws |\n|---|---|---|---|---|---|---|\n",
    );
    for look in &LOOKS {
        let cameras = wanted(look);
        if cameras.is_empty() {
            continue;
        }
        let Some(mut street) = Street::open(look, size) else {
            return;
        };
        for camera in &cameras {
            let (w, h, rgba) = street.picture(camera);
            let file = dir.join(format!("{}_{camera}.png", look.name));
            trino_runner_pc::write_png(&file, w, h, &rgba).unwrap();
            let (s, t) = (street.r.stats(), street.r.frame_times());
            writeln!(
                table,
                "| {} | {camera} | {} | {} | {} | {} | {} |",
                look.name,
                s.models,
                street.draws(),
                s.tris,
                s.tnl.pc_gpu_draws,
                t.caster_draws,
            )
            .unwrap();
        }
        let m = street.r.sprite_memory();
        println!(
            "{}: bake {} ms, load and upload {} ms; {} textures, {} bytes ({} in blocks); off the GPU path {:?}",
            look.name,
            street.bake_ms,
            street.upload_ms,
            m.textures,
            m.bytes,
            m.compressed_bytes,
            street.r.pc_gpu_rejects(),
        );
    }
    println!("{table}");
    std::fs::write(dir.join("draws.md"), table).unwrap();
}

/// The street as it was the last time somebody looked: the PC's close
/// cameras, and the street itself as the consoles' looks draw it (the PC
/// renderer's, not ares or Azahar frames). The PC's are drawn at twice the
/// golden's size ([`halved`]). Not the bird's eye: its
/// cut-out leaves are a pixel or two wide, and a software adapter draws them
/// past the drivers' tolerance (mean 1.22 of 1).
#[test]
fn the_street_matches_its_goldens() {
    let _turn = BAKE.lock().unwrap_or_else(|e| e.into_inner());
    // Over `Tolerance::DRIVERS`: the lavapipe of Ubuntu 24.04 filters this much
    // fine stone 1.22 of 255 off RADV, with 0.11% of pixels far. Grass drawn
    // elsewhere, the smallest change made to the street, was 1.0% far.
    let goldens = Goldens::new(root(), "pc").tolerance(Tolerance {
        mean: 1.5,
        far: 0.002,
    });
    let mut failures = Vec::new();
    for look in &LOOKS {
        let Some(mut street) = Street::open(look, Some((640, 360))) else {
            return;
        };
        let (cameras, most_draws) = match look.target {
            Target::Pc => (&CAMERAS[..5], 300),
            _ => (&CAMERAS[..1], 60),
        };
        for camera in cameras {
            let picture = street.picture(camera);
            let picture = match look.target {
                Target::Pc => halved(picture),
                _ => picture,
            };
            // The budget of issue #361, for the view of the whole street.
            let draws = street.draws();
            assert!(
                *camera != "street" || draws <= most_draws,
                "{}: {draws} draws of at most {most_draws}",
                look.name
            );
            let name = format!("old_street_{camera}_{}", look.name);
            if let Err(e) = goldens.check(&name, &picture) {
                failures.push(e.to_string());
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The GPU's clock while it works: a laptop's moves with heat and load, and
/// the times with it. Only amdgpu tells it (`None` elsewhere).
fn gpu_mhz() -> Option<u64> {
    let cards = std::fs::read_dir("/sys/class/drm").ok()?;
    let mut monitors = cards.flatten().filter_map(|card| {
        let hwmon = std::fs::read_dir(card.path().join("device/hwmon")).ok()?;
        let clock = hwmon.flatten().next()?.path().join("freq1_input");
        let hz: u64 = std::fs::read_to_string(clock).ok()?.trim().parse().ok()?;
        Some(hz / 1_000_000)
    });
    monitors.next()
}

/// What a frame costs at 1080p on the High preset, each camera (GPU MHz 0:
/// the driver does not say).
#[test]
#[ignore = "a measurement: run alone on the machine with --ignored --nocapture"]
fn numbers() {
    let _turn = BAKE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(mut street) = Street::open(&LOOKS[0], Some((1920, 1080))) else {
        return;
    };
    let resolved = street.resolved();
    // Dynamic resolution held at a scale of 1: the renderer times the GPU then.
    street.r.apply_quality(&QualitySettings {
        dynamic_resolution: Some(DynRes {
            target_us: 1,
            min_scale: 1.0,
            max_scale: 1.0,
        }),
        ..QualitySettings::HIGH
    });
    let mut table = format!(
        "{} at 1920x1080, High\n\n| Camera | Mean ms | Worst ms | CPU ms of it | GPU ms, median | GPU MHz |\n|---|---|---|---|---|---|\n",
        street.r.adapter_info()
    );
    for camera in &wanted(&LOOKS[0]) {
        for _ in 0..20 {
            street.frame(&resolved, camera);
            street.r.wait_gpu();
        }
        let (mut sum, mut worst, mut cpu) = (0.0f64, 0.0f64, 0.0f64);
        let mut clock = Vec::new();
        let mut gpu = Vec::new();
        const FRAMES: u32 = 120;
        for _ in 0..FRAMES {
            let t = Instant::now();
            street.frame(&resolved, camera);
            cpu += t.elapsed().as_secs_f64() * 1e3;
            clock.extend(gpu_mhz());
            street.r.wait_gpu();
            gpu.push(street.r.gpu_frame_us());
            let ms = t.elapsed().as_secs_f64() * 1e3;
            sum += ms;
            worst = worst.max(ms);
        }
        let n = f64::from(FRAMES);
        gpu.sort_unstable();
        writeln!(
            table,
            "| {camera} | {:.2} | {worst:.2} | {:.2} | {:.2} | {} |",
            sum / n,
            cpu / n,
            f64::from(gpu[gpu.len() / 2]) / 1e3,
            clock.iter().sum::<u64>() / (clock.len() as u64).max(1)
        )
        .unwrap();
    }
    println!("{table}");
    let dir = root().join("target/evidence/old-street");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("times.md"), table).unwrap();
}

/// What the street adds to a clean bake, and to the folder it writes.
#[test]
#[ignore = "a measurement, minutes of CPU: run with --ignored --nocapture"]
fn bake_cost() {
    let _turn = BAKE.lock().unwrap_or_else(|e| e.into_inner());
    let assets = root().join("assets");
    let mut others = Manifest::load(&assets.join("manifest.toml"))
        .unwrap()
        .group_names();
    others.retain(|g| !GROUPS.contains(&g.as_str()));
    let without = Profile {
        name: "no-street".into(),
        groups: others,
    };
    let mut table = String::from(
        "| Clean bake | CPU s | Wall s | Folder MB | The street's bundle MB |\n|---|---|---|---|---|\n",
    );
    for platform in [Platform::Pc, Platform::Web] {
        for (name, profile) in [("without the street", Some(&without)), ("everything", None)] {
            let out = Path::new(env!("CARGO_TARGET_TMPDIR")).join("old-street-bake");
            let _ = std::fs::remove_dir_all(&out);
            select(profile.cloned());
            let (cpu, wall) = (cpu_seconds(), Instant::now());
            bake_all(&assets, platform, &out).unwrap_or_else(|e| panic!("{e}"));
            let (cpu, wall) = (cpu_seconds() - cpu, wall.elapsed().as_secs_f64());
            select(None);
            let bundles: u64 = GROUPS
                .iter()
                .map(|g| {
                    std::fs::metadata(out.join(format!("groups/{g}.tbnd"))).map_or(0, |m| m.len())
                })
                .sum();
            writeln!(
                table,
                "| {}, {name} | {cpu:.1} | {wall:.1} | {:.1} | {:.1} |",
                platform.key(),
                bytes_in(&out) as f64 / 1e6,
                bundles as f64 / 1e6,
            )
            .unwrap();
            std::fs::remove_dir_all(&out).unwrap();
        }
    }
    println!("{table}");
    let dir = root().join("target/evidence/old-street");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("bakes.md"), table).unwrap();
}

fn bytes_in(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .unwrap()
        .flatten()
        .map(|f| match f.path().is_dir() {
            true => bytes_in(&f.path()),
            false => f.metadata().unwrap().len(),
        })
        .sum()
}

/// The CPU time of this process and of the children it waited for (Linux:
/// 100 ticks a second; 0 elsewhere).
fn cpu_seconds() -> f64 {
    let stat = std::fs::read_to_string("/proc/self/stat").unwrap_or_default();
    let ticks: u64 = stat
        .rsplit_once(')')
        .map_or("", |(_, fields)| fields)
        .split_whitespace()
        .skip(11)
        .take(4)
        .filter_map(|n| n.parse::<u64>().ok())
        .sum();
    ticks as f64 / 100.0
}
