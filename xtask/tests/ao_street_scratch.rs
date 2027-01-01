//! SCRATCH (issue #310): the street's occlusion by GPU zone, before and after.
//! Not committed; kept in reports/ao/ao_street.rs.
//! ROOT=<street root> OUT=<dir> LABEL=<name> [SHOTS=1] [MSAA=4,1] [CAMERAS=..] [AOQ=low]

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use trino_asset_pipeline::{Manifest, Platform};
use trino_core::trace::{TracePlatform, track};
use trino_core::{
    AoQuality, Color, LightPicker, LightView, ModelId, NodeAccess, QualitySettings, Renderer, Vec2,
};
use trino_platform_pc::trace_host::TraceHost;
use trino_platform_pc::{AoView, PcRenderer, SimProfile};
use trino_scene::{DrawItem, Library, Resolved, Scene, Target};

fn var(k: &str, d: &str) -> String {
    std::env::var(k).unwrap_or_else(|_| d.into())
}

struct Street {
    r: PcRenderer,
    scene: Scene,
    lib: Library,
    res: Resolved,
}

fn open(root: &std::path::Path, size: (u32, u32)) -> Street {
    let mut r = pollster::block_on(PcRenderer::new_headless(SimProfile::Native)).expect("a GPU");
    let m = Manifest::load(&root.join("assets/manifest.toml")).unwrap();
    let mine = |g: &[String]| g.iter().any(|g| g == "old_street");
    let ids: Vec<u32> = (m.models.iter().filter(|(_, d)| mine(&d.groups)))
        .map(|(n, _)| format!("models/{n}"))
        .chain(
            (m.sprites.iter().filter(|(_, d)| mine(&d.groups)))
                .map(|(n, _)| format!("sprites/{n}")),
        )
        .map(|n| trino_core::asset_id(&n))
        .collect();
    let baked = root.join("target/assets/post-pc");
    trino_asset_pipeline::bake_if_stale(&root.join("assets"), Platform::Pc, &baked).unwrap();
    let assets = trino_asset_pipeline::load_dir(&baked, Some(&ids)).unwrap();
    for s in &assets.sprites {
        trino_runner_pc::upload_sprite(&mut r, s, Platform::Pc);
    }
    for m in assets.models {
        let id = ModelId(m.id);
        r.name_model(id, &m.logical);
        let tmdl = trino_runner_pc::model_for(&r, m);
        r.upload_mesh(id, tmdl);
    }
    r.set_internal_size(size.0, size.1);
    r.apply_quality(&QualitySettings::HIGH);
    let scene = Scene::load(&root.join("scenes/old-street.scene.ron")).unwrap();
    let mut lib = Library::load(root);
    (lib.model_bounds, lib.model_submeshes) =
        trino_asset_pipeline::manifest_model_facts(&root.join("assets"));
    let res = trino_scene::resolve_for(&scene, &lib, 0.0, Target::Pc);
    Street { r, scene, lib, res }
}

impl Street {
    fn frame(&mut self, size: (u32, u32), items: &[DrawItem], camera: &str, quality: Option<AoQuality>) {
        let (r, res) = (&mut self.r, &self.res);
        let env = &self.scene.environment;
        let (from, view) = res.camera(camera).unwrap();
        let cam = view.at(&from.matrix);
        let screen = Vec2::new(size.0 as f32, size.1 as f32);
        let c = env.clear;
        r.begin_frame(Color::rgb(c[0], c[1], c[2]));
        r.set_camera(&cam);
        r.set_light(&env.core_light());
        let ao = env.core_ao().map(|mut a| {
            if let Some(q) = quality {
                a.quality = q;
            }
            a
        });
        r.set_ambient_occlusion(ao.as_ref());
        r.set_linear_light(env.core_linear_light().as_ref());
        r.set_linear_blend(env.core_linear_blend().as_ref());
        // The grain's seed counts frames: off for pictures compared pixel by pixel.
        let mut post = res.post;
        if std::env::var("SHOTS").is_ok() && let Some(p) = &mut post {
            p.grain = 0.0;
        }
        r.set_post(post.as_ref());
        r.set_shadows(res.shadows.as_ref());
        r.set_shadow_receivers(&res.receivers());
        let visible = res.visible_cells(&cam, screen);
        let mut lamps = LightPicker::new();
        lamps.pick(
            &LightView::new(&cam, screen),
            r.caps(),
            f32::INFINITY,
            res.light_sources(visible),
        );
        lamps.apply(r);
        for item in items {
            if !trino_core::vis::in_view(item.cell, visible)
                || !item.shown_by(from, &view, &self.lib.model_bounds)
            {
                continue;
            }
            if let Some(id) = item.lod_from_biased(cam.eye, r.lod_bias()).model() {
                item.draw_with(r, id, &item.matrix, &item.params, &NodeAccess::NONE);
            }
        }
        r.end_frame();
    }
}

fn clock() -> String {
    std::fs::read_dir("/sys/class/drm/card1/device/hwmon")
        .ok()
        .and_then(|mut d| Some(d.next()?.ok()?.path().join("freq1_input")))
        .and_then(|f| std::fs::read_to_string(f).ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .map(|hz| (hz / 1_000_000).to_string())
        .unwrap_or_default()
}

#[test]
#[ignore = "a measurement"]
fn ao_street() {
    let root = PathBuf::from(var("ROOT", "."));
    let out = PathBuf::from(var("OUT", "."));
    let label = var("LABEL", "x");
    let frames: usize = var("FRAMES", "16").parse().unwrap();
    let warm: usize = var("WARM", "16").parse().unwrap();
    let size = (1920, 1080);
    let quality = match var("AOQ", "").as_str() {
        "low" => Some(AoQuality::Low),
        "medium" => Some(AoQuality::Medium),
        "high" => Some(AoQuality::High),
        _ => None,
    };
    let shots = std::env::var("SHOTS").is_ok();
    let cameras = var("CAMERAS", "street,inside,birdseye");
    let mut s = open(&root, size);
    let items = s.res.items.clone();
    for msaa in var("MSAA", "4,1").split(',').map(|m| m.parse::<u8>().unwrap()) {
        let mut q = QualitySettings::HIGH;
        q.msaa = msaa;
        s.r.apply_quality(&q);
        for camera in cameras.split(',') {
            // The clock up before the timing.
            let t = std::time::Instant::now();
            let mut n = 0;
            while n < warm || t.elapsed().as_millis() < 1500 {
                s.frame(size, &items, camera, quality);
                s.r.wait_gpu();
                n += 1;
            }
            if shots {
                for (view, tag) in [(AoView::Game, "game"), (AoView::Mask, "mask"), (AoView::Off, "off")] {
                    s.r.set_ao_view(view);
                    for _ in 0..2 {
                        s.frame(size, &items, camera, quality);
                    }
                    let p = s.r.read_offscreen();
                    trino_runner_pc::write_png(
                        &out.join(format!("{label}_{camera}_{msaa}x_{tag}.png")),
                        size.0,
                        size.1,
                        &p,
                    )
                    .unwrap();
                }
                s.r.set_ao_view(AoView::Game);
                let p = s.r.pipeline_counts().render_thread;
                println!("CSV,{label},{msaa},{camera},pipes,{p}");
                continue;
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
            let mut mhz = Vec::new();
            for _ in 0..frames {
                s.frame(size, &items, camera, quality);
                mhz.push(clock().parse::<f64>().unwrap_or(0.0));
                s.r.wait_gpu();
                host.frame();
            }
            host.finish();
            mhz.sort_by(f64::total_cmp);
            println!("CSV,{label},{msaa},{camera},mhz,{}", mhz[mhz.len() / 2]);
            let tr = trino_trace::collect(&lines.borrow()).unwrap();
            let ses = tr.session("street").unwrap();
            let mut zones: Vec<(String, Vec<f64>)> = Vec::new();
            for z in ses.zones.iter().filter(|z| z.track == track::GPU) {
                let name = ses.name_of(z.name).to_string();
                let ms = z.dur as f64 / 1e3;
                match zones.iter_mut().find(|(n, _)| *n == name) {
                    Some((_, l)) => l.push(ms),
                    None => zones.push((name, vec![ms])),
                }
            }
            for (n, mut l) in zones {
                l.sort_by(f64::total_cmp);
                println!("CSV,{label},{msaa},{camera},{n},{:.4}", l[l.len() / 2]);
            }
        }
    }
}
