//! SCRATCH (issue #361, the PC budget): what each High setting and each part of the content
//! costs on the old street. Not committed; kept in reports/perf/budget/.
//! ROOTS="name=dir;..." OUT=dir cargo test --release -p xtask --features trino-core/trace
//!   --test step_cost <bake|cost> -- --ignored --nocapture

use std::cell::RefCell;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Instant;

use trino_asset_pipeline::{Manifest, Platform};
use trino_core::trace::{TracePlatform, track};
use std::collections::HashMap;

use trino_core::{
    AoQuality, AoSetting, Color, DebugView, LightPicker, LightView, Mat34, ModelId, NodeAccess,
    PostSettings, QualitySettings, Renderer, ShadowSetting, ShadowSettings, SurfaceSetting, Vec2,
    Vec3,
};
use trino_platform_pc::trace_host::TraceHost;
use trino_platform_pc::{PcRenderer, SimProfile};
use trino_scene::{Library, Resolved, Scene, Target};

const SCENE: &str = "scenes/old-street.scene.ron";
const ARMS: [&str; 20] = [
    "high", "msaa1", "aniso4", "aniso1", "scale90", "scale70", "ao8", "noao", "taps2", "map1024",
    "dist40", "noshadow", "surf_low", "lod08", "bits16", "nobloom", "hide:cobbles", "hide:ground",
    "hide:sky", "nobands",
];
const CAMERAS: [&str; 4] = ["street", "wall", "threshold", "inside"];
const GROUPS: [&str; 2] = ["old_street", "old_street_room"];
const DOOR_OPEN: [&str; 2] = ["threshold", "inside"];
const SWING: f32 = -96.0;
const SIZE: (u32, u32) = (1920, 1080);

fn roots() -> Vec<(String, PathBuf)> {
    let s = std::env::var("ROOTS").expect("ROOTS=name=dir;...");
    s.split(';')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (n, d) = p.split_once('=').unwrap();
            (n.to_string(), PathBuf::from(d))
        })
        .collect()
}

fn baked(root: &Path) -> PathBuf {
    root.join("target/assets/post-pc")
}

fn bake(root: &Path) {
    trino_asset_pipeline::bake_if_stale(&root.join("assets"), Platform::Pc, &baked(root))
        .unwrap_or_else(|e| panic!("{e}"));
}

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

struct Street {
    r: PcRenderer,
    scene: Scene,
    lib: Library,
    res: Resolved,
    names: HashMap<u32, String>,
    masks: Vec<Option<u32>>,
}

impl Street {
    fn open(root: &Path) -> Street {
        let mut r = pollster::block_on(PcRenderer::new_headless(SimProfile::Native)).expect("a GPU");
        bake(root);
        let assets = trino_asset_pipeline::load_dir(&baked(root), Some(&street_ids(root))).unwrap();
        for s in &assets.sprites {
            trino_runner_pc::upload_sprite(&mut r, s, Platform::Pc);
        }
        let mut names = HashMap::new();
        for m in assets.models {
            let id = ModelId(m.id);
            names.insert(m.id, m.logical.clone());
            r.name_model(id, &m.logical);
            let tmdl = trino_runner_pc::model_for(&r, m);
            r.upload_mesh(id, tmdl);
        }
        r.set_internal_size(SIZE.0, SIZE.1);
        r.apply_quality(&QualitySettings::HIGH);
        let scene = Scene::load(&root.join(SCENE)).unwrap_or_else(|e| panic!("{e}"));
        let mut lib = Library::load(root);
        trino_asset_pipeline::manifest_model_facts(&root.join("assets")).fill(&mut lib);
        let mut res = trino_scene::resolve_for(&scene, &lib, 0.0, Target::Pc);
        for w in &res.warnings {
            println!("{}: {w}", root.display());
        }
        // The scene's products (marks, static pieces), as the scene player makes them.
        let mut masks = Vec::new();
        if trino_asset_pipeline::products::wanted(&res) {
            use trino_asset_pipeline::products::{self, DirMeshes, Request, Stages};
            let manifest = Manifest::load(&root.join("assets/manifest.toml")).unwrap();
            let meshes = DirMeshes::read(&baked(root), root).unwrap_or_else(|e| panic!("{e}"));
            let made = products::generate(
                &res,
                &Request {
                    scene: products::scene_name(&manifest, SCENE),
                    target: Target::Pc,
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
            let mut mask_bytes = (0, 0);
            for b in made.blobs.iter().filter(|b| b.format == "TPNM") {
                r.upload_mask(b.id, &b.bytes);
                mask_bytes = (mask_bytes.0 + 1, mask_bytes.1 + b.bytes.len());
            }
            let mesh_bytes: usize = made.models.iter().map(|m| m.tmdl.len()).sum();
            println!(
                "products: {} models {} bytes, {} masks {} bytes; {} items",
                made.models.len(),
                mesh_bytes,
                mask_bytes.0,
                mask_bytes.1,
                res.items.len()
            );
            masks = products::apply_with_masks(&mut res, &made);
        }
        Street { r, scene, lib, res, names, masks }
    }
    /// The renderer's settings for `arm`, from High.
    fn set(&mut self, arm: &str) {
        let mut q = if arm.starts_with("medium") {
            QualitySettings::MEDIUM
        } else if arm.starts_with("low") {
            QualitySettings::LOW
        } else {
            QualitySettings::HIGH
        };
        // Medium and Low move their own render scale; these pin it.
        if let Some(p) = arm.strip_prefix("medium").or_else(|| arm.strip_prefix("low")) {
            let pin = p.trim_end_matches("_soft").parse::<f32>();
            if let Ok(pct) = pin {
                q.dynamic_resolution = None;
                q.render_scale = pct / 100.0;
            }
            if p.ends_with("_soft") {
                q.sharpen = 0.0;
            }
        }
        match arm {
            "msaa1" => q.msaa = 1,
            "aniso4" => q.anisotropy = 4,
            "aniso1" => q.anisotropy = 1,
            "scale90" => q.render_scale = 0.9,
            "nopost90" => q.render_scale = 0.9,
            "scale90_soft" | "nopost90_soft" => {
                q.render_scale = 0.9;
                q.sharpen = 0.0;
            }
            "scale70" => q.render_scale = 0.7,
            "noao" => q.ao = AoSetting::Off,
            "taps2" | "combo_q" | "combo_qb" => q.shadows = ShadowSetting::Low,
            "surf_low" => q.surface = SurfaceSetting::Low,
            "lod08" => q.lod_bias = 0.8,
            _ => {}
        }
        self.r.apply_quality(&q);
        self.r.set_opaque_bands(arm != "nobands");
    }

    /// One frame from the entity `camera`, as the scene player draws it, with
    /// `arm`'s changes; `keep` says which models are drawn.
    fn frame(&mut self, camera: &str, arm: &str, still: bool, keep: &dyn Fn(&str) -> bool) {
        let open_doors = true;
        let hidden = arm.strip_prefix("hide:").map(|h| format!("models/street_{h}"));
        let resolved = &self.res;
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
        let open = open_doors && DOOR_OPEN.contains(&camera);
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
        let mut ao = env.core_ao();
        if let Some(ao) = ao.as_mut().filter(|_| arm == "ao8" || arm.starts_with("combo_")) {
            ao.quality = AoQuality::Low;
        }
        r.set_ambient_occlusion(ao.as_ref());
        r.set_linear_light(env.core_linear_light().as_ref());
        r.set_linear_blend(env.core_linear_blend().as_ref());
        let mut post = resolved.post;
        if let Some(post) = post.as_mut() {
            post.exposure *= room.exposure.exp2();
        }
        if let Some(post) = post.as_mut() {
            if arm == "bits16" {
                post.precision = PostSettings::DEFAULT.precision;
            }
            if arm == "nobloom" || arm == "combo_qb" || arm == "combo_sb" {
                post.bloom = None;
            }
            if still {
                post.grain = 0.0;
            }
        }
        r.set_post(post.as_ref().filter(|_| !arm.starts_with("nopost")));
        let mut shadows: Option<ShadowSettings> = resolved.shadows;
        if let Some(s) = shadows.as_mut() {
            match arm {
                "map1024" | "combo_scene" | "combo_q" | "combo_qb" | "combo_sb" | "combo_late" => {
                    s.map_size = 1024
                }
                "dist40" => s.distance = 40.0,
                _ => {}
            }
        }
        r.set_shadows(shadows.as_ref().filter(|_| arm != "noshadow"));
        r.set_shadow_receivers(&resolved.receivers());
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
        // `late:a+b`: these models after the other opaque draws, which is what a
        // sort by their own distance would do.
        let late: Vec<String> = match arm {
            "combo_late" => Some("far+ground+sky"),
            _ => arm.strip_prefix("late:"),
        }
        .map(|l| l.split('+').map(|n| format!("models/street_{n}")).collect())
        .unwrap_or_default();
        for (i, item) in resolved.items.iter().enumerate() {
            // A doorway's stand-in is drawn while its room loads, which never is here.
            if !trino_core::vis::in_view(item.cell, visible)
                || item.stand_in()
                || !item.shown_by(from, &view, &self.lib.model_bounds)
            {
                continue;
            }
            let bias = if arm == "nolod" { 1.0e6 } else { r.lod_bias() };
            let Some(id) = item.lod_from_biased(cam.eye, bias).model() else {
                continue;
            };
            let name = self.names.get(&id.0).map_or("", String::as_str);
            if !keep(name) || hidden.as_ref().is_some_and(|h| name.starts_with(h.as_str())) {
                continue;
            }
            // An open door stands swung: the street's face of it, about its hinge. The
            // room's face, which would stand inside it, is not drawn.
            let mut matrix = item.matrix;
            if let Some(d) = resolved.leaf_of(item).filter(|_| open) {
                if item.cell != resolved.items[resolved.doors[d].item as usize].cell {
                    continue;
                }
                matrix = matrix.mul(&swing(id));
            }
            let params = if late.iter().any(|l| name.starts_with(l.as_str())) {
                item.params.with_order(1)
            } else {
                item.params
            };
            r.set_draw_mask(self.masks.get(i).copied().flatten());
            if arm == "fade" && !item.lod.is_empty() {
                // Every levelled item as a change of level draws it.
                for out in [true, false] {
                    r.set_lod_fade(Some(trino_core::LodFade { amount: 128, out }));
                    item.draw_with(r, id, &matrix, &params, &access);
                }
                r.set_lod_fade(None);
                continue;
            }
            item.draw_with(r, id, &matrix, &params, &access);
        }
        r.end_frame();
    }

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


fn median(v: &mut [f64]) -> f64 {
    v.sort_by(f64::total_cmp);
    if v.is_empty() { f64::NAN } else { v[v.len() / 2] }
}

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


fn env_list(k: &str, d: &[&str]) -> Vec<String> {
    match std::env::var(k) {
        Ok(s) => s.split(',').map(str::to_string).collect(),
        Err(_) => d.iter().map(|s| s.to_string()).collect(),
    }
}

fn root() -> PathBuf {
    PathBuf::from(std::env::var("ROOT").expect("ROOT=<content root>"))
}

fn out() -> PathBuf {
    let out = PathBuf::from(std::env::var("OUT").expect("OUT=<dir>"));
    std::fs::create_dir_all(&out).unwrap();
    out
}

fn all(_: &str) -> bool {
    true
}

#[test]
#[ignore = "bakes"]
fn bake_root() {
    bake(&root());
}

/// Every arm at every camera, alternated: the order is turned and rotated each round.
#[test]
#[ignore = "a measurement"]
fn cost() {
    assert!(trino_core::trace::ENABLED, "build with --features trino-core/trace");
    let var = |k: &str, d: usize| std::env::var(k).ok().and_then(|s| s.parse().ok()).unwrap_or(d);
    let (rounds, warm, frames) = (var("ROUNDS", 8), var("WARM", 8), var("FRAMES", 16));
    let arms = env_list("ARMS", &ARMS);
    let mut csv = std::fs::File::create(out().join("cost.csv")).unwrap();
    writeln!(csv, "round,camera,variant,what,value").unwrap();
    let mut s = Street::open(&root());
    println!("{}", s.r.adapter_info());
    // Every arm's pipelines and targets once, outside the measurement.
    for arm in &arms {
        s.set(arm);
        for camera in CAMERAS {
            s.frame(camera, arm, false, &all);
        }
        s.r.wait_gpu();
    }
    let t0 = Instant::now();
    for round in 0..rounds {
        for camera in CAMERAS {
            for k in 0..arms.len() {
                let k = (k + round * 7) % arms.len();
                let k = if round % 2 == 0 { k } else { arms.len() - 1 - k };
                let arm = &arms[k];
                s.set(arm);
                for _ in 0..warm {
                    s.frame(camera, arm, false, &all);
                    s.r.wait_gpu();
                }
                let lines = Rc::new(RefCell::new(String::new()));
                let sink = lines.clone();
                let mut host = TraceHost::start(
                    TracePlatform::Pc,
                    "street",
                    Box::new(move |l: &str| {
                        sink.borrow_mut().push_str(l);
                        sink.borrow_mut().push('\n');
                    }),
                )
                .unwrap();
                let (mut wall, mut cpu, mut mhz) = (Vec::new(), Vec::new(), Vec::new());
                for _ in 0..frames {
                    let t = Instant::now();
                    s.frame(camera, arm, false, &all);
                    cpu.push(t.elapsed().as_secs_f64() * 1e3);
                    mhz.extend(gpu_mhz().map(|m| m as f64));
                    s.r.wait_gpu();
                    wall.push(t.elapsed().as_secs_f64() * 1e3);
                    host.frame();
                }
                host.finish();
                let mut put = |what: &str, v: f64| {
                    writeln!(csv, "{round},{camera},{arm},{what},{v:.4}").unwrap()
                };
                put("wall", median(&mut wall));
                put("cpu", median(&mut cpu));
                put("mhz", median(&mut mhz));
                put("scale", s.r.render_scale() as f64);
                put("draw_calls", s.r.frame_times().draw_calls as f64);
                put("models", s.r.stats().models as f64);
                put("pc_gpu_draws", s.r.stats().tnl.pc_gpu_draws as f64);
                put("pc_gpu_tris", s.r.stats().tnl.pc_gpu_tris as f64);
                put("tris", s.r.stats().tris as f64);
                let text = lines.borrow();
                let tr = trino_trace::collect(&text).unwrap();
                let Some(ses) = tr.session("street") else { continue };
                let mut zones: Vec<(String, Vec<f64>)> = Vec::new();
                for z in ses.zones.iter().filter(|z| z.track == track::GPU) {
                    let name = format!("gpu:{}", ses.name_of(z.name));
                    let ms = z.dur as f64 / 1e3;
                    match zones.iter_mut().find(|(n, _)| *n == name) {
                        Some((_, l)) => l.push(ms),
                        None => zones.push((name, vec![ms])),
                    }
                }
                for (n, mut l) in zones {
                    put(&n, median(&mut l));
                }
            }
        }
        csv.flush().unwrap();
        println!("round {round} done at {:.0} s", t0.elapsed().as_secs_f64());
    }
}

/// One still picture (no grain) per arm and camera.
#[test]
#[ignore = "pictures"]
fn pictures() {
    let arms = env_list("ARMS", &ARMS);
    let mut s = Street::open(&root());
    for arm in &arms {
        let dir = out().join(arm.replace(':', "-"));
        std::fs::create_dir_all(&dir).unwrap();
        s.set(arm);
        for camera in CAMERAS {
            for _ in 0..4 {
                s.frame(camera, arm, true, &all);
            }
            let (w, h) = s.r.internal_size();
            let rgba = s.r.read_offscreen();
            let file = std::fs::File::create(dir.join(format!("{camera}.png"))).unwrap();
            let mut png = png::Encoder::new(std::io::BufWriter::new(file), w, h);
            png.set_color(png::ColorType::Rgba);
            png.set_depth(png::BitDepth::Eight);
            png.write_header().unwrap().write_image_data(&rgba).unwrap();
        }
    }
}

/// The overdraw view: the whole frame's shaded fragments per pixel, then each
/// model drawn alone (its own fragments, nothing in front of it), with its
/// triangles.
#[test]
#[ignore = "a measurement"]
fn content() {
    let mut s = Street::open(&root());
    s.set("high");
    let mut names: Vec<String> = s.names.values().cloned().collect();
    names.sort();
    let mut csv = std::fs::File::create(out().join("content.csv")).unwrap();
    writeln!(csv, "camera,model,fragments_per_pixel,pixels_covered,tris,draws").unwrap();
    assert!(s.r.set_debug_view(DebugView::Overdraw));
    let measure = |s: &mut Street, camera: &str, keep: &dyn Fn(&str) -> bool| {
        s.frame(camera, "high", false, keep);
        s.frame(camera, "high", false, keep);
        // (A model this camera draws nothing of leaves no view to read.)
        let v = s.r.read_view_values().unwrap_or_default();
        let n = v.len().max(1) as f64;
        let sum: f64 = v.iter().map(|p| if p[3] > 0.0 { p[0] as f64 } else { 0.0 }).sum();
        let covered = v.iter().filter(|p| p[3] > 0.0).count() as f64;
        (sum / n, covered / n, s.r.stats().tris, s.r.frame_times().draw_calls)
    };
    for camera in CAMERAS {
        let (f, c, t, d) = measure(&mut s, camera, &all);
        writeln!(csv, "{camera},ALL,{f:.4},{c:.4},{t},{d}").unwrap();
        for name in &names {
            let (f, c, t, d) = measure(&mut s, camera, &|m| m == name);
            if f > 0.0005 {
                writeln!(csv, "{camera},{name},{f:.4},{c:.4},{t},{d}").unwrap();
            }
        }
    }
}

/// High's scene pass before and after each arm has been on, in one process:
/// an arm that leaves High slower shows here.
#[test]
#[ignore = "a diagnosis"]
fn sticky() {
    let arms = env_list("ARMS", &ARMS);
    let mut s = Street::open(&root());
    let camera = "street";
    let measure = |s: &mut Street, arm: &str| {
        s.set(arm);
        for _ in 0..8 {
            s.frame(camera, arm, false, &all);
            s.r.wait_gpu();
        }
        let lines = Rc::new(RefCell::new(String::new()));
        let sink = lines.clone();
        let mut host = TraceHost::start(TracePlatform::Pc, "street", Box::new(move |l: &str| {
            sink.borrow_mut().push_str(l);
            sink.borrow_mut().push('\n');
        }))
        .unwrap();
        for _ in 0..16 {
            s.frame(camera, arm, false, &all);
            s.r.wait_gpu();
            host.frame();
        }
        host.finish();
        let tr = trino_trace::collect(&lines.borrow()).unwrap();
        let ses = tr.session("street").unwrap();
        let of = |zone: &str| {
            let mut v: Vec<f64> = ses.zones.iter().filter(|z| z.track == track::GPU && ses.name_of(z.name) == zone).map(|z| z.dur as f64 / 1e3).collect();
            median(&mut v)
        };
        format!("frame {:.2} scene {:.2}", of("gpu frame"), of("scene"))
    };
    println!("STICKY start: {}", measure(&mut s, "high"));
    for arm in &arms {
        let during = measure(&mut s, arm);
        println!("STICKY {arm}: {during}; then high {}", measure(&mut s, "high"));
    }
}

/// Per model in the composed frame: the fragments it adds to the overdraw in
/// the engine's draw order (all, less all without it), and the share of the
/// picture that changes without it (what shows, its shadows included).
#[test]
#[ignore = "a measurement"]
fn waste() {
    let mut s = Street::open(&root());
    s.set("high");
    let mut names: Vec<String> = s.names.values().cloned().collect();
    names.sort();
    let mut csv = std::fs::File::create(out().join("waste.csv")).unwrap();
    writeln!(csv, "camera,model,fragments_added,visible").unwrap();
    let picture = |s: &mut Street, camera: &str, keep: &dyn Fn(&str) -> bool| {
        assert!(s.r.set_debug_view(DebugView::Off));
        for _ in 0..3 {
            s.frame(camera, "high", true, keep);
        }
        s.r.read_offscreen()
    };
    let count = |s: &mut Street, camera: &str, keep: &dyn Fn(&str) -> bool| {
        assert!(s.r.set_debug_view(DebugView::Overdraw));
        s.frame(camera, "high", false, keep);
        s.frame(camera, "high", false, keep);
        let v = s.r.read_view_values().unwrap_or_default();
        let sum: f64 = v.iter().map(|p| if p[3] > 0.0 { p[0] as f64 } else { 0.0 }).sum();
        sum / v.len().max(1) as f64
    };
    for camera in CAMERAS {
        let all_frags = count(&mut s, camera, &all);
        let all_picture = picture(&mut s, camera, &all);
        writeln!(csv, "{camera},ALL,{all_frags:.4},1").unwrap();
        for name in &names {
            let without = |m: &str| m != name.as_str();
            let added = all_frags - count(&mut s, camera, &without);
            if added.abs() < 0.01 {
                continue;
            }
            let other = picture(&mut s, camera, &without);
            let (a, _) = all_picture.as_chunks::<4>();
            let (b, _) = other.as_chunks::<4>();
            let changed = a.iter().zip(b).filter(|(a, b)| (0..3).any(|i| a[i].abs_diff(b[i]) > 3)).count();
            writeln!(csv, "{camera},{name},{added:.4},{:.4}", changed as f64 / a.len() as f64).unwrap();
        }
    }
}

// TEMPORARY (measurement): the two games, what their opaque order costs.
#[test]
#[ignore]
fn games() {
    struct Mute;
    impl trino_core::Audio for Mute {
        fn play_sound(&mut self, _: trino_core::SoundId) {}
        fn play_music(&mut self, _: trino_core::MusicId, _: bool) {}
        fn stop_music(&mut self) {}
        fn set_master_volume(&mut self, _: f32) {}
    }
    use trino_core::{Game, InputState};
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let dir = out();
    for name in ["castle64", "solid-eleven"] {
        let assets = if name == "castle64" { "assets" } else { "examples/solid-eleven/assets" };
        let baked = repo.join(format!("target/assets/bench-{}/pc", assets.replace('/', "-")));
        trino_asset_pipeline::bake_all(&repo.join(assets), trino_asset_pipeline::Platform::Pc, &baked)
            .unwrap();
        let loaded = trino_asset_pipeline::load_dir(&baked, None).unwrap();
        let mut r =
            pollster::block_on(PcRenderer::new_headless(SimProfile::Native)).expect("a GPU");
        r.set_internal_size(SIZE.0, SIZE.1);
        r.apply_quality(&QualitySettings::HIGH);
        for s in loaded.sprites {
            r.upload_sprite(trino_core::SpriteId(s.id), s.width, s.height, &s.rgba);
        }
        for m in loaded.models {
            r.upload_mesh(ModelId(m.id), m.tmdl);
        }
        for f in loaded.fonts {
            r.upload_font(trino_core::FontId(f.id), f.table);
        }
        let screen = Vec2::new(SIZE.0 as f32, SIZE.1 as f32);
        let mut c64;
        let mut se;
        let (mut update, mut render): (Box<dyn FnMut()>, Box<dyn FnMut(&mut PcRenderer)>);
        if name == "castle64" {
            c64 = std::rc::Rc::new(RefCell::new(castle64::perf::scene_game(
                &castle64::perf::SCENES[0],
                screen,
                &mut Mute,
            )));
            let g = c64.clone();
            update = Box::new(move || {
                g.borrow_mut().update(&InputState::default(), &mut Mute, castle64::perf::DT)
            });
            render = Box::new(move |r| c64.borrow_mut().render(r));
        } else {
            se = std::rc::Rc::new(RefCell::new(solid_eleven::SolidElevenGame::exhibition(
                screen,
                0,
                1,
                7,
                [false, false],
                solid_eleven::render::Sky::Day,
            )));
            let g = se.clone();
            update =
                Box::new(move || g.borrow_mut().update(&InputState::default(), &mut Mute, 1.0 / 60.0));
            render = Box::new(move |r| se.borrow_mut().render(r));
        }
        let (mut frags, mut times) = (Vec::new(), Vec::new());
        for f in 0..480 {
            update();
            let t = Instant::now();
            render(&mut r);
            r.wait_gpu();
            if f >= 30 {
                times.push(t.elapsed().as_secs_f64() * 1e3);
            }
            if f % 60 == 59 {
                assert!(r.set_debug_view(DebugView::Overdraw));
                render(&mut r);
                render(&mut r);
                let v = r.read_view_values().unwrap_or_default();
                let sum: f64 = v.iter().map(|p| if p[3] > 0.0 { p[0] as f64 } else { 0.0 }).sum();
                frags.push(sum / v.len().max(1) as f64);
                assert!(r.set_debug_view(DebugView::Off));
                render(&mut r);
                render(&mut r);
                std::fs::write(dir.join(format!("{name}-{f}.rgba")), r.read_offscreen()).unwrap();
            }
        }
        let overdraw = frags.iter().sum::<f64>() / frags.len() as f64;
        println!("GAME {name} overdraw {overdraw:.4} frame_ms {:.3}", median(&mut times));
    }
}
