//! The per-platform frame estimate (`trino_scene::budget`, the editor's
//! Game-view HUD and `cargo xtask scene budget`) against the real thing:
//! its T&L work equals the PC renderer's counters under the N64 profile for
//! the same scene and camera; a mesh behind the camera shows up as sent for
//! nothing; the N64's RSP split names each rule; variants, LOD levels and
//! impostors change it the way they change the game.

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::Command;

use trino_core::{Camera3, LodPick, Material, Renderer, Vec2, Vec3};
use trino_platform_pc::{PcRenderer, SimProfile};
use trino_scene::budget::{self, FrameBudget, RenderPath};
use trino_scene::{Entity, Library, ModelComponent, Scene, Target, resolve_for};

#[path = "support/two_materials.rs"]
mod two_materials;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// Every model of the repo, baked for the PC, and the library.
fn assets() -> (HashMap<u32, Vec<u8>>, Library) {
    let assets = root().join("assets");
    let manifest = trino_asset_pipeline::Manifest::load(&assets.join("manifest.toml")).unwrap();
    let meshes = manifest
        .models
        .iter()
        .map(|(name, d)| {
            let src = trino_asset_pipeline::resolve_source(
                &assets,
                trino_asset_pipeline::Platform::Pc,
                &d.file,
            )
            .unwrap();
            let blob = trino_asset_pipeline::bake_model(&src, &d.options()).unwrap();
            (trino_core::asset_id(&format!("models/{name}")), blob)
        })
        .collect();
    let mut lib = Library::load(&root());
    lib.model_bounds = trino_asset_pipeline::manifest_model_bounds(&assets);
    lib.impostors = trino_asset_pipeline::impostor::baked(&assets);
    (meshes, lib)
}

fn estimate(
    scene: &Scene,
    lib: &Library,
    meshes: &HashMap<u32, Vec<u8>>,
    t: Target,
) -> FrameBudget {
    let env = &scene.environment;
    budget::estimate(
        &resolve_for(scene, lib, 0.0, t),
        &|id| meshes.get(&id.0).map(Vec::as_slice),
        &env.core_camera(),
        &env.core_light(),
        budget::screen_of(t, Vec2::new(640.0, 480.0)),
        t,
    )
}

#[test]
fn the_estimate_matches_the_pc_renderers_counters_on_the_n64_profile() {
    let mut renderer = match pollster::block_on(PcRenderer::new_headless(SimProfile::N64)) {
        Ok(r) => r,
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            return;
        }
    };
    let (meshes, lib) = assets();
    for (id, blob) in &meshes {
        renderer.upload_mesh(trino_core::ModelId(*id), blob.clone());
    }
    for file in ["scenes/showcase.scene.ron", "scenes/interior.scene.ron"] {
        let scene = Scene::load(&root().join(file)).unwrap();
        let b = estimate(&scene, &lib, &meshes, Target::N64);
        // The renderer draws what the game would, from the same camera.
        let env = &scene.environment;
        let (camera, light) = (env.core_camera(), env.core_light());
        let resolved = resolve_for(&scene, &lib, 0.0, Target::N64);
        let visible = resolved.visible_cells(&camera, Vec2::new(320.0, 240.0));
        renderer.begin_frame(trino_core::Color::BLACK);
        renderer.set_camera(&camera);
        renderer.set_light(&light);
        for item in &resolved.items {
            if !trino_core::vis::in_view(item.cell, visible) {
                continue;
            }
            match item.lod_from(camera.eye) {
                LodPick::Model(id) => {
                    renderer.draw_model_matrix(id, &item.matrix, Material::VertexLit, &item.params)
                }
                LodPick::Impostor(imp) => {
                    imp.draw(&mut renderer, &item.matrix, camera.eye, item.params.tint)
                }
                LodPick::None => {}
            }
        }
        renderer.end_frame();
        let stats = renderer.stats();
        assert_eq!(stats.tnl, b.tnl, "{file}: the same T&L work");
        assert_eq!(stats.models, b.draws, "{file}: the same draws");
        assert!(b.draws > 0, "{file}");
        // The N64 time is the slower of its CPU and RSP halves.
        assert_eq!(b.n64_frame_us(), b.n64_cpu_us().max(b.n64_rsp_us()));
        assert_eq!(b.rsp_draws + b.cpu_draws, b.draws);
        let off: u32 = b.off_rsp.iter().map(|(_, n)| n).sum();
        assert_eq!(off, b.cpu_draws, "{file}: every CPU draw has its reason");
    }
}

fn rock_at(name: &str, pos: [f32; 3]) -> Entity {
    Entity::new(name)
        .at(pos)
        .with_model(ModelComponent::new("models/rock"))
}

#[test]
fn a_mesh_behind_the_camera_is_sent_for_nothing() {
    let (meshes, lib) = assets();
    let mut scene = Scene::new("budget");
    scene.environment.camera.eye = [0.0, 2.0, -8.0];
    scene.environment.camera.target = [0.0, 0.5, 0.0];
    scene.entities.push(rock_at("in-view", [0.0, 0.0, 0.0]));
    scene.entities.push(rock_at("behind", [0.0, 0.0, -20.0]));
    for t in [Target::N64, Target::N3ds, Target::Pc] {
        let b = estimate(&scene, &lib, &meshes, t);
        assert_eq!(b.draws, 2, "{t:?}");
        assert_eq!(b.wasted, ["behind"], "{t:?}");
        assert_eq!(b.tnl.culled, 1);
    }
    // On the N64 it is also off the RSP, as culled work.
    let n64 = estimate(&scene, &lib, &meshes, Target::N64);
    assert!(
        n64.off_rsp
            .iter()
            .any(|(r, _)| *r == trino_core::RspReject::Offscreen),
        "{:?}",
        n64.off_rsp
    );
}

#[test]
fn the_rsp_split_names_each_rule_and_follows_the_scene() {
    let (meshes, lib) = assets();
    let mut scene = Scene::new("rsp");
    scene.environment.camera.eye = [0.0, 2.0, -8.0];
    scene.environment.camera.target = [0.0, 0.5, 0.0];
    scene.environment.light.color = [255, 255, 255];
    scene.environment.light.ambient_color = [255, 255, 255];
    scene.entities.push(rock_at("plain", [0.0, 0.0, 0.0]));
    let mut flat = rock_at("flat", [2.0, 0.0, 0.0]);
    flat.model.as_mut().unwrap().material = Some("materials/stone".into());
    scene.entities.push(flat);
    let mut glass = rock_at("glass", [-2.0, 0.0, 0.0]);
    glass.model.as_mut().unwrap().tint = Some([255, 255, 255, 120]);
    scene.entities.push(glass);
    let b = estimate(&scene, &lib, &meshes, Target::N64);
    assert_eq!(b.draws, 3);
    assert!(
        b.rsp_draws >= 1,
        "the plain rock takes the fast path: {b:?}"
    );
    assert!(
        b.off_rsp
            .iter()
            .any(|(r, _)| *r == trino_core::RspReject::Translucent)
    );
    // Fog: the RSP fogs the rocks per vertex too (their edges are too short
    // for the CPU path to split), so the split stays what it was.
    scene.environment.fog = Some(trino_scene::FogDef {
        color: [0, 0, 0],
        near: 5.0,
        far: 30.0,
    });
    let fog = estimate(&scene, &lib, &meshes, Target::N64);
    assert_eq!(fog.rsp_draws, b.rsp_draws);
    assert_eq!(fog.off_rsp, b.off_rsp);
    // The PC has no RSP: its GPU T&L takes what `pc_gpu_check` accepts
    // (fog included), the translucent rock too (sorted back to front on
    // the GPU since ADR 0016 §13).
    let pc = estimate(&scene, &lib, &meshes, Target::Pc);
    assert_eq!((pc.rsp_draws, pc.pc_gpu_draws, pc.cpu_draws), (0, 3, 0));
    assert!(pc.off_pc_gpu.is_empty(), "{:?}", pc.off_pc_gpu);
    assert!(pc.off_rsp.is_empty());
    // The 3DS splits by its own rules (`gpu_check`): fog is the vertex
    // shader's, the flat and the translucent rock stay on the CPU.
    let n3ds = estimate(&scene, &lib, &meshes, Target::N3ds);
    assert_eq!((n3ds.rsp_draws, n3ds.draws), (0, 3));
    assert_eq!(n3ds.gpu_draws + n3ds.cpu_draws, n3ds.draws, "{n3ds:?}");
    assert!(
        n3ds.gpu_draws >= 1,
        "the plain rock takes the GPU: {n3ds:?}"
    );
    let off: u32 = n3ds.off_gpu.iter().map(|(_, n)| n).sum();
    assert_eq!(off, n3ds.cpu_draws, "every CPU draw has its reason");
    assert!(
        n3ds.off_gpu
            .iter()
            .any(|(r, _)| *r == trino_core::render3d::GpuReject::Translucent),
        "{n3ds:?}"
    );
}

#[test]
fn variants_lod_and_impostors_change_each_platforms_frame() {
    let (meshes, lib) = assets();
    let mut scene = Scene::new("lod");
    scene.environment.camera.eye = [0.0, 3.0, -60.0];
    scene.environment.camera.target = [0.0, 1.0, 0.0];
    let mut boar = Entity::new("boar").with_model(ModelComponent {
        lod: vec![trino_scene::LodDef {
            distance: 20.0,
            impostor: Some("impostors/selftest-boar".into()),
            platforms: trino_scene::LodPlatforms {
                n64: Some(trino_scene::LodAt::Never),
                ..Default::default()
            },
            ..Default::default()
        }]
        .into(),
        ..ModelComponent::new("models/c64_boar")
    });
    boar.platforms.n3ds = Some(trino_scene::Variant {
        disabled: true,
        ..Default::default()
    });
    scene.entities.push(boar);
    let pc = estimate(&scene, &lib, &meshes, Target::Pc);
    assert_eq!(
        (pc.draws, pc.billboards, pc.lod),
        (0, 1, [0, 0, 1, 0]),
        "an impostor far away"
    );
    assert_eq!(pc.tris(), 2);
    let n64 = estimate(&scene, &lib, &meshes, Target::N64);
    assert_eq!(
        (n64.draws, n64.billboards),
        (1, 0),
        "no impostor on the N64: the mesh"
    );
    let n3ds = estimate(&scene, &lib, &meshes, Target::N3ds);
    assert_eq!(
        (n3ds.draws, n3ds.billboards),
        (0, 0),
        "not on the 3DS at all"
    );
    // Up close everyone draws the mesh (the 3DS still has none).
    scene.environment.camera.eye = [0.0, 3.0, -6.0];
    let close = estimate(&scene, &lib, &meshes, Target::Pc);
    assert_eq!(
        (close.draws, close.billboards, close.lod),
        (1, 0, [1, 0, 0, 0])
    );
    let _ = Camera3::default();
    let _ = Vec3::ZERO;
}

/// The PC native profile's GPU T&L split (issue #51, Phase 1: decided and
/// reported): the estimate equals what the PC renderer counts drawing the
/// same scene from the same camera, draws and reasons alike, and the CLI
/// prints it.
#[test]
fn pc_budget_reports_the_gpu_split() {
    let mut renderer = match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(r) => r,
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            return;
        }
    };
    let (meshes, lib) = assets();
    for (id, blob) in &meshes {
        renderer.upload_mesh(trino_core::ModelId(*id), blob.clone());
    }
    for file in ["scenes/showcase.scene.ron", "scenes/interior.scene.ron"] {
        let scene = Scene::load(&root().join(file)).unwrap();
        let b = estimate(&scene, &lib, &meshes, Target::Pc);
        let env = &scene.environment;
        let (camera, light) = (env.core_camera(), env.core_light());
        let resolved = resolve_for(&scene, &lib, 0.0, Target::Pc);
        let visible = resolved.visible_cells(&camera, Vec2::new(640.0, 480.0));
        renderer.begin_frame(trino_core::Color::BLACK);
        renderer.set_camera(&camera);
        renderer.set_light(&light);
        for item in &resolved.items {
            if !trino_core::vis::in_view(item.cell, visible) {
                continue;
            }
            if let LodPick::Model(id) = item.lod_from(camera.eye) {
                renderer.draw_model_matrix(id, &item.matrix, Material::VertexLit, &item.params)
            }
        }
        renderer.end_frame();
        let tnl = renderer.stats().tnl;
        assert!(b.pc_gpu_draws > 0, "{file}: {b:?}");
        assert_eq!(
            (tnl.pc_gpu_draws, tnl.pc_gpu_tris),
            (b.pc_gpu_draws, b.pc_gpu_tris),
            "{file}"
        );
        let mut off: Vec<(trino_core::PcGpuReject, u32)> = trino_core::PcGpuReject::ALL
            .iter()
            .map(|r| (*r, renderer.pc_gpu_rejects()[r.index()]))
            .filter(|(_, n)| *n > 0)
            .collect();
        off.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        assert_eq!(off, b.off_pc_gpu, "{file}: the same reasons");
        let rest: u32 = b.off_pc_gpu.iter().map(|(_, n)| n).sum();
        assert_eq!(b.pc_gpu_draws + rest, b.draws, "{file}");
        // The split is exclusive, like the consoles': the CPU path draws
        // only what the GPU path rejects.
        assert_eq!(b.cpu_draws, b.draws - b.pc_gpu_draws, "{file}");
        // Each drawn entity has its path; the reasons list their entities.
        assert_eq!(b.paths.len() as u32, b.draws, "{file}");
        let hw = b
            .paths
            .iter()
            .filter(|p| p.path == RenderPath::Hardware)
            .count();
        assert_eq!(hw as u32, b.pc_gpu_draws, "{file}");
        for (r, n) in &b.off_pc_gpu {
            assert_eq!(
                b.off_path(r.label()).len() as u32,
                *n,
                "{file}: {}",
                r.label()
            );
        }
        assert!(
            budget::pc_gpu_line(&b)
                .starts_with(&format!("PC GPU {}/{} draws", b.pc_gpu_draws, b.draws))
        );
    }
    let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args([
            "scene",
            "budget",
            "scenes/showcase.scene.ron",
            "--platform",
            "pc",
            "--json",
        ])
        .current_dir(root())
        .env_remove("TRINO_PROJECT")
        .output()
        .unwrap();
    assert!(out.status.success());
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let pc = &v.as_array().unwrap()[0];
    let scene = Scene::load(&root().join("scenes/showcase.scene.ron")).unwrap();
    let b = estimate(&scene, &lib, &meshes, Target::Pc);
    assert_eq!(pc["platform"], "pc");
    assert_eq!(pc["pc_gpu_draws"], b.pc_gpu_draws);
    assert_eq!(pc["pc_gpu_tris"], b.pc_gpu_tris);
    let reasons = pc["off_pc_gpu"].as_array().unwrap();
    assert_eq!(reasons.len(), b.off_pc_gpu.len());
    assert_eq!(reasons[0]["reason"], b.off_pc_gpu[0].0.label());
    let paths = pc["paths"].as_array().unwrap();
    assert_eq!(paths.len(), b.paths.len());
    let river = paths
        .iter()
        .find(|p| p["name"] == "river/piece-0-8")
        .unwrap();
    // Water is on the GPU path since ADR 0016 §13.
    assert_eq!(
        (&river["path"], &river["reason"]),
        (&"gpu".into(), &serde_json::Value::Null)
    );
    assert_eq!(b.path_of("river/piece-0-8"), Some(RenderPath::Hardware));
    let ground = paths
        .iter()
        .find(|p| p["name"] == "ground/tile-4-2-2")
        .unwrap();
    assert_eq!(
        (&ground["path"], &ground["reason"]),
        (&"gpu".into(), &serde_json::Value::Null)
    );
    assert_eq!(RenderPath::Hardware.text(Target::Pc), "GPU");
    assert_eq!(RenderPath::Hardware.text(Target::N64), "RSP");
    assert_eq!(RenderPath::Cpu("fog").text(Target::N64), "CPU: fog");
}

#[test]
fn scene_budget_cli_prints_the_same_numbers() {
    let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["scene", "budget", "scenes/showcase.scene.ron", "--json"])
        .current_dir(root())
        .env_remove("TRINO_PROJECT")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let rows = v.as_array().unwrap();
    assert_eq!(rows.len(), 4);
    let (meshes, lib) = assets();
    let scene = Scene::load(&root().join("scenes/showcase.scene.ron")).unwrap();
    let n64 = rows.iter().find(|r| r["platform"] == "n64").unwrap();
    let b = estimate(&scene, &lib, &meshes, Target::N64);
    assert_eq!(n64["draws"], b.draws);
    assert_eq!(n64["rsp_draws"], b.rsp_draws);
    assert_eq!(n64["n64_frame_us"], b.n64_frame_us());
    assert!(!n64["off_rsp"].as_array().unwrap().is_empty());
    // The Web: the PC's GPU split, plus the calls a browser pays for.
    let web = rows.iter().find(|r| r["platform"] == "web").unwrap();
    let b = estimate(&scene, &lib, &meshes, Target::Web);
    assert_eq!(web["pc_gpu_draws"], b.pc_gpu_draws);
    assert_eq!(web["web_calls"], b.web.calls);
    assert!(b.web.calls > 0 && b.web.calls <= b.draws + b.billboards);
    assert!(b.web.pipelines >= 1);
    assert_eq!(b.web.switches, b.web.calls - 1);
    assert!(web["web_warnings"].as_array().unwrap().is_empty());
    let pc = estimate(&scene, &lib, &meshes, Target::Pc);
    assert_eq!(pc.web, Default::default(), "only the Web counts calls");
    assert_eq!(pc.pc_gpu_draws, b.pc_gpu_draws, "the Web draws like the PC");
    let one = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args([
            "scene",
            "budget",
            "scenes/showcase.scene.ron",
            "--platform",
            "3ds",
        ])
        .current_dir(root())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&one.stdout);
    assert!(text.contains("3ds") && !text.contains("  n64"), "{text}");
    let bad = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["scene", "budget"])
        .current_dir(root())
        .output()
        .unwrap();
    assert!(!bad.status.success());
}

/// `--platform n64_expanded|n3ds_new` (issue #54): a console's estimate on
/// its expanded tier, held to that tier's RAM, cores and scales.
#[test]
fn scene_budget_cli_estimates_the_hardware_tiers() {
    let json = |platform: &str| -> serde_json::Value {
        let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args([
                "scene",
                "budget",
                "scenes/showcase.scene.ron",
                "--platform",
                platform,
                "--json",
            ])
            .current_dir(root())
            .env_remove("TRINO_PROJECT")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{platform}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        v.as_array().unwrap()[0].clone()
    };
    for (tier, console, ram, cores) in [
        ("n64_expanded", "n64", 8u32 << 20, 1),
        ("n3ds_new", "3ds", 64 << 20, 2),
    ] {
        let (x, b) = (json(tier), json(console));
        assert_eq!(
            (&x["platform"], &x["tier"]),
            (&tier.into(), &"expanded".into())
        );
        assert_eq!(b["tier"], "base");
        assert_eq!(
            (&x["ram_bytes"], &x["cpu_cores"]),
            (&ram.into(), &cores.into())
        );
        // The showcase has no tier variants: the console's frame and models.
        for k in ["draws", "tris", "model_bytes"] {
            assert_eq!(x[k], b[k], "{tier} {k}");
        }
        assert!(b["model_bytes"].as_u64().unwrap() > 0);
    }
    assert_eq!(json("3ds")["crowd_scale"], 1.0);
    assert_eq!(json("n3ds_new")["crowd_scale"], 2.0);
    assert_eq!(json("pc")["ram_bytes"], serde_json::Value::Null);
    let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args([
            "scene",
            "budget",
            "scenes/showcase.scene.ron",
            "--platform",
            "n3ds_new",
        ])
        .current_dir(root())
        .env_remove("TRINO_PROJECT")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("New 3DS: 2 cores at 804 MHz, 64 MB RAM, crowds x2, particles x2"),
        "{text}"
    );
    assert!(
        text.contains("New 3DS RAM ") && text.contains("3DS: GPU T&L"),
        "{text}"
    );
}

#[test]
fn the_web_warns_past_a_phones_budget() {
    use trino_scene::budget::{WEB_CALLS_WARN, WEB_TRIS_WARN, WebCalls, web_line, web_warnings};
    let mut b = FrameBudget {
        target: Target::Web,
        web: WebCalls {
            calls: 12,
            pipelines: 3,
            switches: 11,
        },
        ..FrameBudget::default()
    };
    assert_eq!(web_line(&b), "Web 12 calls · 3 pipelines · 11 switches");
    assert!(web_warnings(&b).is_empty());
    b.web.calls = WEB_CALLS_WARN + 1;
    b.pc_gpu_tris = WEB_TRIS_WARN + 1;
    let w = web_warnings(&b);
    assert_eq!(w.len(), 2, "{w:?}");
    assert!(w[0].contains("calls") && w[1].contains("tris"), "{w:?}");
}

/// Shadows (ADR 0025): a floor that receives and rocks that cast. The
/// estimate counts each tier's casters as its renderer plans them (blobs
/// on the N64, the `Mesh` ones past its planar budget casting nothing;
/// projected shapes on the 3DS; the map on the PC), the N64's blobs cost
/// CPU time, the PC renderer's N64 profile counts the same, and `cargo
/// xtask scene budget --json` prints them.
#[test]
fn shadow_casters_are_counted_per_tier_like_the_renderer() {
    use trino_scene::{ShadowCastDef, ShadowComponent, ShadowsDef};
    let (meshes, lib) = assets();
    let mut scene = Scene::new("shadows");
    scene.environment.camera.eye = [0.0, 6.0, -10.0];
    scene.environment.camera.target = [0.0, 0.0, 0.0];
    let mut floor = Entity::new("floor");
    floor.collider = Some(trino_scene::ColliderComponent {
        shape: trino_scene::ShapeDef::Box {
            size: [20.0, 0.2, 20.0],
        },
        offset: [0.0, -0.1, 0.0],
        ..Default::default()
    });
    floor.shadow = Some(ShadowComponent {
        cast: ShadowCastDef::None,
        receive: true,
        ..Default::default()
    });
    scene.entities.push(floor);
    let caster = |name: &str, x: f32, cast| {
        let mut e = rock_at(name, [x, 0.5, 0.0]);
        e.shadow = Some(ShadowComponent {
            cast,
            ..Default::default()
        });
        e
    };
    for (i, x) in [-3.0, -1.0, 1.0].into_iter().enumerate() {
        scene
            .entities
            .push(caster(&format!("auto-{i}"), x, ShadowCastDef::Auto));
    }
    for (i, x) in [3.0, 4.0, 5.0].into_iter().enumerate() {
        scene
            .entities
            .push(caster(&format!("mesh-{i}"), x, ShadowCastDef::Mesh));
    }
    // Off: the casters listed, none drawn, nothing spent.
    let off = estimate(&scene, &lib, &meshes, Target::N64);
    assert_eq!(off.shadows.tier, trino_core::ShadowTier::None);
    assert_eq!(off.shadows.blobs + off.shadows.planar, 0);
    let line = budget::shadow_line(&off).unwrap();
    assert!(
        line.starts_with("shadows: none — 6 casters: 0 blobs"),
        "{line}"
    );
    let mut bare = scene.clone();
    bare.entities.iter_mut().for_each(|e| e.shadow = None);
    assert_eq!(
        budget::shadow_line(&estimate(&bare, &lib, &meshes, Target::N64)),
        None
    );
    scene.environment.shadows = Some(ShadowsDef::default());

    let n64 = estimate(&scene, &lib, &meshes, Target::N64);
    let s = n64.shadows;
    assert_eq!(s.tier, trino_core::ShadowTier::Blob);
    assert_eq!((s.casters, s.blobs, s.planar, s.mapped), (6, 3, 2, 0));
    assert_eq!(s.over_budget, 1, "the N64 projects two meshes a frame");
    assert_eq!(s.receivers, 1);
    assert!(
        n64.n64_cpu_us() >= off.n64_cpu_us() + trino_core::perf::N64_COST.blobs_us(3),
        "{} vs {}",
        n64.n64_cpu_us(),
        off.n64_cpu_us()
    );
    let line = budget::shadow_line(&n64).unwrap();
    assert!(
        line.starts_with("shadows: blob — 6 casters: 3 blobs, 2 planar, 0 in the map")
            && line.contains("1 past the planar budget"),
        "{line}"
    );
    let n3ds = estimate(&scene, &lib, &meshes, Target::N3ds).shadows;
    assert_eq!(n3ds.tier, trino_core::ShadowTier::Planar);
    assert_eq!((n3ds.blobs, n3ds.planar, n3ds.over_budget), (0, 6, 0));
    let pc = estimate(&scene, &lib, &meshes, Target::Pc).shadows;
    assert_eq!(pc.tier, trino_core::ShadowTier::Map);
    assert_eq!((pc.blobs, pc.planar, pc.mapped), (0, 0, 6));
    // `tier_max: Blob` gives every target the N64's look.
    scene.environment.shadows = Some(ShadowsDef {
        tier_max: trino_scene::ShadowTierDef::Blob,
        ..Default::default()
    });
    let capped = estimate(&scene, &lib, &meshes, Target::Pc).shadows;
    assert_eq!(
        (capped.tier, capped.blobs),
        (trino_core::ShadowTier::Blob, 3)
    );
    scene.environment.shadows = Some(ShadowsDef::default());

    // No receiver under them (a slope, a floor that does not receive):
    // nothing is drawn, and nothing is counted as drawn.
    let mut bare_floor = scene.clone();
    bare_floor.entities[0].shadow = None;
    let n64_bare = estimate(&bare_floor, &lib, &meshes, Target::N64);
    let s0 = n64_bare.shadows;
    assert_eq!(
        (s0.casters, s0.blobs, s0.planar, s0.receivers),
        (6, 0, 0, 0)
    );
    assert_eq!((s0.undrawn, s0.over_budget), (5, 1), "{s0:?}");
    let bare_line = budget::shadow_line(&n64_bare).unwrap();
    assert!(
        bare_line.contains("5 with no receiver under them"),
        "{bare_line}"
    );
    let s0 = estimate(&bare_floor, &lib, &meshes, Target::N3ds).shadows;
    assert_eq!((s0.planar, s0.undrawn), (0, 6), "{s0:?}");
    assert_eq!(
        estimate(&bare_floor, &lib, &meshes, Target::Pc)
            .shadows
            .mapped,
        6,
        "the shadow map needs no receiver"
    );
    // One caster below the receiving floor, as on a slope that runs under it.
    let mut slope = scene.clone();
    slope.entities[1].transform.pos[1] = -3.0;
    let s1 = estimate(&slope, &lib, &meshes, Target::N64).shadows;
    assert_eq!((s1.blobs, s1.planar, s1.undrawn), (2, 2, 1), "{s1:?}");

    // The PC renderer's N64 profile plans the same frame.
    if let Ok(mut r) = pollster::block_on(PcRenderer::new_headless(SimProfile::N64)) {
        for (id, blob) in &meshes {
            r.upload_mesh(trino_core::ModelId(*id), blob.clone());
        }
        let resolved = resolve_for(&scene, &lib, 0.0, Target::N64);
        let env = &scene.environment;
        r.begin_frame(trino_core::Color::BLACK);
        r.set_camera(&env.core_camera());
        r.set_light(&env.core_light());
        r.set_shadows(resolved.shadows.as_ref());
        r.set_shadow_receivers(&resolved.receivers());
        for item in &resolved.items {
            if let LodPick::Model(id) = item.lod_from(env.core_camera().eye) {
                r.draw_model_matrix(id, &item.matrix, Material::VertexLit, &item.params);
            }
        }
        r.end_frame();
        let got = r.stats().shadows;
        assert_eq!(
            (got.blobs as u32, got.planar as u32, got.over_budget as u32),
            (s.blobs, s.planar, s.over_budget),
            "{got:?}"
        );
    } else {
        assert!(std::env::var("TRINO_REQUIRE_GPU").is_err());
    }

    // The CLI prints them per platform.
    let dir = root().join("target/test-projects");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("shadow-budget.scene.ron");
    scene.save(&file).unwrap();
    let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["scene", "budget", file.to_str().unwrap(), "--json"])
        .current_dir(root())
        .env_remove("TRINO_PROJECT")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let row = |p: &str| {
        v.as_array()
            .unwrap()
            .iter()
            .find(|r| r["platform"] == p)
            .unwrap()["shadows"]
            .clone()
    };
    let n64_json = row("n64");
    assert_eq!(n64_json["tier"], "blob");
    assert_eq!(n64_json["casters"], 6);
    assert_eq!(n64_json["blobs"], 3);
    assert_eq!(n64_json["over_budget"], 1);
    assert_eq!(n64_json["receivers"], 1);
    assert_eq!(row("3ds")["planar"], 6);
    assert_eq!(row("pc")["mapped"], 6);
    let text = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args(["scene", "budget", file.to_str().unwrap()])
        .current_dir(root())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&text.stdout);
    assert!(text.contains(&line), "{text}");
    std::fs::remove_file(&file).unwrap();
}

/// Stereo 3D (issue #63): on the 3DS each eye pays the mono frame again;
/// the estimate says so where the scene asks for stereo (or under
/// `--stereo`), the PC renderer's 3DS profile draws the same work with the
/// slider up, and the targets without a stereo screen report none.
#[test]
fn the_stereo_budget_is_two_eyes_of_the_3ds_frame() {
    let (meshes, lib) = assets();
    let mut scene = Scene::load(&root().join("scenes/showcase.scene.ron")).unwrap();
    assert!(scene.environment.stereo.is_none());
    assert_eq!(estimate(&scene, &lib, &meshes, Target::N3ds).stereo, None);
    scene.environment.stereo = Some(trino_scene::StereoDef::default());
    let b = estimate(&scene, &lib, &meshes, Target::N3ds);
    let s = b.stereo.expect("the 3DS has a stereo screen");
    assert_eq!(s.eyes, 2);
    assert!(b.tris() > 0 && b.gpu_draws > 0);
    assert_eq!(s.tris, 2 * b.tris());
    assert_eq!(s.gpu_vertex_passes, 2 * b.gpu_draws);
    assert_eq!(
        (s.cpu_draws, s.cpu_verts),
        (2 * b.cpu_draws, 2 * b.cpu_tnl.verts)
    );
    let line = budget::stereo_line(&b).unwrap();
    assert!(
        line.starts_with("stereo: 2 eyes at the full slider"),
        "{line}"
    );
    for t in [Target::N64, Target::Pc, Target::Web] {
        assert_eq!(estimate(&scene, &lib, &meshes, t).stereo, None, "{t:?}");
    }
    assert!(
        estimate(&scene, &lib, &meshes, Target::N3dsNew)
            .stereo
            .is_some()
    );

    // The PC's 3DS profile with the slider up draws both eyes' work.
    if let Ok(mut r) = pollster::block_on(PcRenderer::new_headless(SimProfile::N3ds)) {
        for (id, blob) in &meshes {
            r.upload_mesh(trino_core::ModelId(*id), blob.clone());
        }
        r.set_stereo_view(trino_platform_pc::StereoView::Anaglyph);
        let env = &scene.environment;
        let camera = env.core_camera();
        let resolved = resolve_for(&scene, &lib, 0.0, Target::N3ds);
        let visible = resolved.visible_cells(&camera, Vec2::new(400.0, 240.0));
        r.begin_frame(trino_core::Color::BLACK);
        r.set_stereo(resolved.stereo.as_ref());
        r.set_camera(&camera);
        r.set_light(&env.core_light());
        for item in &resolved.items {
            if !trino_core::vis::in_view(item.cell, visible) {
                continue;
            }
            if let LodPick::Model(id) = item.lod_from(camera.eye) {
                r.draw_model_matrix(id, &item.matrix, Material::VertexLit, &item.params);
            }
        }
        r.end_frame();
        let got = r.stats();
        assert_eq!(got.stereo.eyes, 2);
        assert_eq!(got.models, 2 * b.draws, "each eye draws every model");
    }

    // The CLI: `--stereo` asks for it on a scene without its own.
    let out = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args([
            "scene",
            "budget",
            "scenes/showcase.scene.ron",
            "--stereo",
            "--json",
        ])
        .current_dir(root())
        .env_remove("TRINO_PROJECT")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let rows = v.as_array().unwrap();
    let n3ds = rows.iter().find(|r| r["platform"] == "3ds").unwrap();
    assert_eq!(n3ds["stereo"]["eyes"], 2);
    assert_eq!(n3ds["stereo"]["gpu_vertex_passes"], 2 * b.gpu_draws);
    let n64 = rows.iter().find(|r| r["platform"] == "n64").unwrap();
    assert!(n64["stereo"].is_null());
    let text = Command::new(env!("CARGO_BIN_EXE_xtask"))
        .args([
            "scene",
            "budget",
            "scenes/showcase.scene.ron",
            "--platform",
            "n3ds",
            "--stereo",
        ])
        .current_dir(root())
        .env_remove("TRINO_PROJECT")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&text.stdout);
    assert!(text.contains("stereo: 2 eyes"), "{text}");
}

/// High-contrast outlines and palettes on water in the platform budget
/// (issue #96): each outlined part in view is one more draw, on the N64's
/// RSP (unlit, solid); a palette on a water surface is the one palette
/// that leaves the RSP, and the advice says so, a tint for a single-slot
/// mesh.
#[test]
fn outlines_and_water_palettes_reach_the_budget() {
    let (meshes, lib) = assets();
    let mut scene = Scene::new("budget");
    scene.environment.camera.eye = [0.0, 2.0, -8.0];
    scene.environment.camera.target = [0.0, 0.5, 0.0];
    let mut rock = rock_at("rock", [0.0, 0.0, 0.0]);
    rock.outline = Some(trino_scene::OutlineComponent::default());
    scene.entities.push(rock);
    scene.entities.push(rock_at("plain", [2.0, 0.0, 0.0]));
    let tris = |b: &FrameBudget| b.outlines.tris;
    let n64 = estimate(&scene, &lib, &meshes, Target::N64);
    assert_eq!(
        (n64.outlines.draws, n64.outlines.rsp),
        (1, 1),
        "{:?}",
        n64.outlines
    );
    assert!(tris(&n64) > 0);
    let line = budget::outline_line(&n64).unwrap();
    assert!(
        line.contains("+1 outline draw") && line.contains("(1 on the RSP)"),
        "{line}"
    );
    let pc = estimate(&scene, &lib, &meshes, Target::Pc);
    assert_eq!(pc.outlines.draws, 1);
    assert!(!budget::outline_line(&pc).unwrap().contains("RSP"));
    scene.entities[0].outline = None;
    assert!(budget::outline_line(&estimate(&scene, &lib, &meshes, Target::N64)).is_none());

    // The slotted card under the water material, its slot 1 recolored.
    let mut card = Entity::new("card").with_model(ModelComponent {
        material: Some("materials/water".into()),
        palette: vec![trino_scene::SlotColorDef {
            slot: 1,
            color: trino_scene::SlotColor::Rgb([0, 90, 200]),
        }],
        ..ModelComponent::new("models/selftest_slots")
    });
    card.transform.pos = [0.0, 0.5, 0.0];
    scene.entities.push(card);
    let n64 = estimate(&scene, &lib, &meshes, Target::N64);
    assert_eq!(n64.water_palettes.len(), 1, "{:?}", n64.water_palettes);
    let advice = budget::water_palette_lines(&n64);
    assert!(
        advice[0].starts_with("card: a palette on water leaves the N64's RSP"),
        "{advice:?}"
    );
    // Slots 1 and 4 of the card: a tint can't stand in for both.
    assert!(advice[0].contains("2 slots"), "{advice:?}");
}

/// Submeshes (issue #177): one draw per range on every platform, whether
/// the entity gives each a material or draws the model whole, and the
/// budget agrees with a model baked as one batch only when it is one.
#[test]
fn a_model_with_two_submeshes_is_two_draws_on_every_platform() {
    let dir = tempfile::tempdir().unwrap();
    let file = two_materials::write_two_material_gltf(dir.path());
    let bake = |submeshes: bool| {
        let opts = trino_asset_pipeline::ModelOptions {
            submeshes,
            ..Default::default()
        };
        trino_asset_pipeline::bake_model(&file, &opts).unwrap()
    };
    let id = trino_core::asset_id("models/house");
    let plain: HashMap<u32, Vec<u8>> = HashMap::from([(id, bake(false))]);
    let ranged: HashMap<u32, Vec<u8>> = HashMap::from([(id, bake(true))]);
    let mut lib = Library::default();
    lib.materials
        .insert("materials/a".into(), Default::default());
    lib.materials
        .insert("materials/b".into(), Default::default());
    let mut scene = Scene::new("budget");
    scene.environment.camera.eye = [1.5, 2.0, -6.0];
    scene.environment.camera.target = [1.5, 0.5, 0.0];
    let mut house = Entity::new("house").with_model(ModelComponent::new("models/house"));
    for t in [Target::N64, Target::N3ds, Target::Pc] {
        assert_eq!(
            estimate(&scene_with(&scene, &house), &lib, &plain, t).draws,
            1,
            "{t:?}"
        );
        assert_eq!(
            estimate(&scene_with(&scene, &house), &lib, &ranged, t).draws,
            2,
            "{t:?}"
        );
    }
    house = Entity::new("house").with_model(ModelComponent {
        materials: vec!["materials/a".into(), "materials/b".into()],
        ..ModelComponent::new("models/house")
    });
    for t in [Target::N64, Target::N3ds, Target::Pc] {
        let b = estimate(&scene_with(&scene, &house), &lib, &ranged, t);
        assert_eq!(b.draws, 2, "{t:?}: a draw per range");
        // Every range has its path and, on the N64, its own reason or RSP.
        if t == Target::N64 {
            assert_eq!(b.rsp_draws + b.cpu_draws, 2);
        }
    }
}

fn scene_with(base: &Scene, e: &Entity) -> Scene {
    let mut s = base.clone();
    s.entities.push(e.clone());
    s
}

/// What is off the screen is not lit, and a lamp held in a place to spare that
/// reaches nothing of the picture lights nothing of it (issue #176).
#[test]
fn lights_and_draws_off_the_screen_are_not_counted_as_lit() {
    let (meshes, lib) = assets();
    let mut scene = Scene::new("lamps");
    scene.environment.camera.eye = [0.0, 1.0, -6.0];
    scene.environment.camera.target = [0.0, 1.0, 0.0];
    let lamp = |name: &str, z: f32| {
        let mut e = Entity::new(name).at([0.0, 1.0, z]);
        e.light = Some(trino_scene::LightComponent {
            radius: 3.0,
            shadow: Some(Default::default()),
            ..Default::default()
        });
        e
    };
    let crate_at = |name: &str, z: f32| {
        Entity::new(name)
            .at([0.5, 0.0, z])
            .with_model(ModelComponent::new("models/crate"))
    };
    scene.entities = vec![
        crate_at("seen", 0.5),
        crate_at("behind", -13.0),
        lamp("near", 0.0),
        lamp("back", -13.0),
    ];
    for t in [Target::Pc, Target::Web, Target::N3ds, Target::N64] {
        let b = estimate(&scene, &lib, &meshes, t);
        assert_eq!(b.draws, 2, "{t:?}");
        let l = &b.lights;
        assert_eq!((l.authored, l.draws), (2, 1), "{t:?}: {l:?}");
        assert_eq!((&l.lit[..], l.dark.len()), (&["near".to_string()][..], 0));
        // Its shadow has no map here (no linear light); the other's isn't
        // missed.
        assert_eq!((l.shadowed, l.unshadowed), (0, 1), "{t:?}");
    }
}
