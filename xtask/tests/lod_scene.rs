//! What levels of detail made by the bake save in a scene (issue #376, ADR
//! 0132): each of its cameras drawn on the PC at 1080 lines without them and
//! with them, each level from where `lod: Auto` puts it.
//!
//! ```sh
//! TRINO_LOD_PROJECT=<folder> TRINO_LOD_SCENE=scenes/x.scene.ron \
//!     cargo test -p xtask --test lod_scene -- --ignored --nocapture
//! ```
//!
//! The models whose manifest entry has `lods` get their levels, whatever the
//! scene says of them; the others are drawn as they are. Pictures and table
//! go to `target/evidence/lod-scene/`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use trino_asset_pipeline::Platform;
use trino_core::{Color, LodPick, ModelId, NodeAccess, QualitySettings, Renderer, Vec2};
use trino_platform_pc::{PcRenderer, SimProfile};
use trino_scene::{DrawItem, Library, Resolved, Scene, Target, auto_levels, resolve_for};

const SIZE: (u32, u32) = (1920, 1080);

/// Each item with the levels its model has.
fn with_levels(lib: &Library, resolved: &Resolved) -> Vec<DrawItem> {
    let auto = trino_scene::Auto {
        pixels: 1.0,
        cull: None,
        impostor: None,
    };
    let mut items = resolved.items.clone();
    for item in &mut items {
        let Some((_, path)) = &item.model else {
            continue;
        };
        if lib.model_lods.contains_key(path) {
            let say = |w| panic!("{w}");
            item.lod = auto_levels(lib, Target::Pc, path, &item.matrix, &auto, say);
        }
    }
    items
}

/// One frame from the entity `camera`, as the scene player draws it: how many
/// items took a level of their own model.
fn frame(
    r: &mut PcRenderer,
    (scene, lib, resolved): (&Scene, &Library, &Resolved),
    items: &[DrawItem],
    camera: &str,
) -> usize {
    let env = &scene.environment;
    let (from, view) = resolved.camera(camera).unwrap_or_else(|e| panic!("{e}"));
    let cam = view.at(&from.matrix);
    let c = env.clear;
    r.begin_frame(Color::rgb(c[0], c[1], c[2]));
    r.set_camera(&cam);
    r.set_light(&env.core_light());
    r.set_ambient_occlusion(env.core_ao().as_ref());
    r.set_linear_light(env.core_linear_light().as_ref());
    r.set_post(resolved.post.as_ref());
    r.set_shadows(resolved.shadows.as_ref());
    r.set_shadow_receivers(&resolved.receivers());
    let visible = resolved.visible_cells(&cam, Vec2::new(SIZE.0 as f32, SIZE.1 as f32));
    let scales = (r.lod_bias(), r.lod_view());
    let mut lighter = 0;
    for item in items {
        if !trino_core::vis::in_view(item.cell, visible)
            || !item.shown_by(from, &view, &lib.model_bounds)
        {
            continue;
        }
        let now = item.lod_step(None, cam.eye, scales, false);
        lighter += (now.level > 0 && matches!(now.pick, LodPick::Model(_))) as usize;
        item.draw_lod(
            r,
            &now,
            &item.matrix,
            cam.eye,
            &item.params,
            &NodeAccess::NONE,
        );
    }
    r.end_frame();
    lighter
}

/// The mean difference of two pictures of 255, and how many of their pixels
/// are more than 24 away.
fn apart(a: &[u8], b: &[u8]) -> (f64, usize) {
    let (mut sum, mut far) = (0u64, 0);
    for (p, q) in a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0) {
        let d = [0, 1, 2].map(|c| p[c].abs_diff(q[c]));
        sum += d.iter().map(|d| u64::from(*d)).sum::<u64>();
        far += (d.into_iter().max() > Some(24)) as usize;
    }
    (sum as f64 / (a.len() / 4 * 3) as f64, far)
}

#[test]
#[ignore = "a measurement of the scene TRINO_LOD_SCENE names"]
fn what_the_levels_save_in_a_scene() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let var = |name: &str| std::env::var(name).ok();
    let project = var("TRINO_LOD_PROJECT").map_or(root.clone(), PathBuf::from);
    let file = var("TRINO_LOD_SCENE").expect("TRINO_LOD_SCENE=scenes/x.scene.ron");
    let mut r = pollster::block_on(PcRenderer::new_headless(SimProfile::Native)).expect("a GPU");
    let dir = root.join("target/evidence/lod-scene");
    std::fs::create_dir_all(&dir).unwrap();
    let baked = dir.join("assets");
    let assets = project.join("assets");
    trino_asset_pipeline::bake_if_stale(&assets, Platform::Pc, &baked).unwrap();
    let loaded = trino_asset_pipeline::load_dir(&baked, None).unwrap();
    for s in &loaded.sprites {
        trino_runner_pc::upload_sprite(&mut r, s, Platform::Pc);
    }
    for m in loaded.models {
        let id = ModelId(m.id);
        let tmdl = trino_runner_pc::model_for(&r, m);
        r.upload_mesh(id, tmdl);
    }
    r.set_internal_size(SIZE.0, SIZE.1);
    r.apply_quality(&QualitySettings::HIGH);

    let scene = Scene::load(&project.join(&file)).unwrap();
    let mut lib = Library::load(&project);
    trino_asset_pipeline::manifest_model_facts(&assets).fill(&mut lib);
    assert!(!lib.model_lods.is_empty(), "no model with `lods`");
    let resolved = resolve_for(&scene, &lib, 0.0, Target::Pc);
    let items = with_levels(&lib, &resolved);
    let cameras: Vec<String> = (resolved.items.iter())
        .filter(|i| i.camera.is_some())
        .map(|i| i.name.clone())
        .collect();
    let mut table = String::from(
        "| Camera | Triangles without | with | Draws of a level | Mean apart (of 255) | Pixels over 24 |\n|---|---|---|---|---|---|\n",
    );
    for camera in &cameras {
        let of = (&scene, &lib, &resolved);
        let mut shot = |items: &[DrawItem], name: &str| {
            frame(&mut r, of, items, camera);
            let lighter = frame(&mut r, of, items, camera);
            let px = r.read_offscreen();
            let out = dir.join(format!("{camera}-{name}.png"));
            trino_runner_pc::write_png(&out, SIZE.0, SIZE.1, &px).unwrap();
            (r.stats().tris, lighter, px)
        };
        let (before, _, one) = shot(&resolved.items, "full");
        let (after, lighter, two) = shot(&items, "levels");
        let (mean, far) = apart(&one, &two);
        writeln!(
            table,
            "| {camera} | {before} | {after} ({:.0} %) | {lighter} | {mean:.2} | {:.2} % |",
            f64::from(after) / f64::from(before.max(1)) * 100.0,
            far as f64 / (SIZE.0 * SIZE.1) as f64 * 100.0
        )
        .unwrap();
    }
    println!("{table}");
    std::fs::write(dir.join("triangles.md"), table).unwrap();
}
