//! Issue #51 phase 6: the PC native profile's frame time with every draw on
//! the CPU T&L (`set_hw_tnl(false)`, `TRINO_PC_TNL=cpu`) against the GPU
//! T&L path, on three scenes — castle64's hub, a Solid Eleven match and a
//! stress scene of 2000 animated robots in one instanced call — at 1080p
//! and 4K, with the runner's 4x MSAA (and the games' SSAO). Each frame is
//! the game's update, its render and the GPU's work (`wait_gpu`). A
//! measurement for ADR 0016 and the PR, not a gate:
//!
//! ```sh
//! cargo test --release -p xtask --test pc_tnl_bench -- --ignored --nocapture
//! TRINO_POWER=low cargo test --release ...   # the iGPU of a two-GPU machine
//! TRINO_POWER=high cargo test --release ...  # the discrete GPU
//! ```
//!
//! `TRINO_BENCH_FRAMES` (default 240) sets the measured frames per row. The
//! table is also written to `target/evidence/pc-gpu-tnl/bench-<adapter>.md`, and
//! each scene's last 1080p GPU frame to `scene-<name>.png` beside it.

use std::path::{Path, PathBuf};
use std::time::Instant;

use trino_core::render3d::{Camera3, DEFAULT_LIGHT};
use trino_core::{
    AnimRef, ClipId, Color, Game, InputState, Instance, Material, ModelId, ModelParams, Renderer,
    Transform3, Vec2, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};

struct Mute;
impl trino_core::Audio for Mute {
    fn play_sound(&mut self, _: trino_core::SoundId) {}
    fn play_music(&mut self, _: trino_core::MusicId, _: bool) {}
    fn stop_music(&mut self) {}
    fn set_master_volume(&mut self, _: f32) {}
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// A native-profile renderer at `size` with `assets` (a project's asset
/// folder) baked and uploaded, MSAA on like `trino-runner-pc`.
fn renderer(assets: &str, size: (u32, u32)) -> PcRenderer {
    let baked = root().join(format!(
        "target/assets/bench-{}/pc",
        assets.replace('/', "-")
    ));
    trino_asset_pipeline::bake_all(
        &root().join(assets),
        trino_asset_pipeline::Platform::Pc,
        &baked,
    )
    .unwrap_or_else(|e| panic!("{e}"));
    let loaded = trino_asset_pipeline::load_dir(&baked, None).unwrap();
    let mut r = pollster::block_on(PcRenderer::new_headless(SimProfile::Native))
        .unwrap_or_else(|e| panic!("no adapter: {e}"));
    r.set_internal_size(size.0, size.1);
    r.set_msaa(std::env::var("TRINO_MSAA").as_deref() != Ok("0"));
    for s in loaded.sprites {
        r.upload_sprite(trino_core::SpriteId(s.id), s.width, s.height, &s.rgba);
    }
    for m in loaded.models {
        r.upload_mesh(ModelId(m.id), m.tmdl);
    }
    for f in loaded.fonts {
        r.upload_font(trino_core::FontId(f.id), f.table);
    }
    r
}

/// What one row measured.
struct Row {
    scene: &'static str,
    size: (u32, u32),
    gpu_path: bool,
    avg_ms: f64,
    p99_ms: f64,
    tnl_ms: f64,
    draws: u32,
    gpu_draws: u32,
    draw_calls: u32,
}

/// A scene: one frame (update + render) per call.
type Frame<'a> = Box<dyn FnMut(&mut PcRenderer) + 'a>;

fn measure(scene: &'static str, r: &mut PcRenderer, gpu_path: bool, mut frame: Frame) -> Row {
    let frames: usize = std::env::var("TRINO_BENCH_FRAMES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(240);
    r.set_hw_tnl(gpu_path);
    let (mut times, mut tnl) = (Vec::new(), 0u64);
    for f in 0..frames + 30 {
        let t = Instant::now();
        frame(r);
        r.wait_gpu();
        if f >= 30 {
            times.push(t.elapsed().as_secs_f64() * 1000.0);
            tnl += r.frame_times().tnl_us as u64;
        }
    }
    times.sort_by(|a, b| a.total_cmp(b));
    let stats = r.stats();
    // The GPU path's last 1080p frame, as evidence.
    if gpu_path && r.internal_size().0 == 1920 {
        let (w, h) = r.internal_size();
        let slug: String = scene
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == ' ')
            .map(|c| {
                if c == ' ' {
                    '-'
                } else {
                    c.to_ascii_lowercase()
                }
            })
            .collect();
        let path = root().join(format!("target/evidence/pc-gpu-tnl/scene-{slug}.png"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let mut e = png::Encoder::new(std::fs::File::create(&path).unwrap(), w, h);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.write_header()
            .unwrap()
            .write_image_data(&r.read_offscreen())
            .unwrap();
    }
    Row {
        scene,
        size: r.internal_size(),
        gpu_path,
        avg_ms: times.iter().sum::<f64>() / times.len() as f64,
        p99_ms: times[times.len() * 99 / 100],
        tnl_ms: tnl as f64 / 1000.0 / times.len() as f64,
        draws: stats.models,
        gpu_draws: stats.tnl.pc_gpu_draws,
        draw_calls: r.frame_times().draw_calls,
    }
}

fn castle64_hub(r: &mut PcRenderer, gpu_path: bool) -> Row {
    let (w, h) = r.internal_size();
    let scene = &castle64::perf::SCENES[0];
    let mut g = castle64::perf::scene_game(scene, Vec2::new(w as f32, h as f32), &mut Mute);
    measure(
        "castle64 hub",
        r,
        gpu_path,
        Box::new(move |r| {
            g.update(&InputState::default(), &mut Mute, castle64::perf::DT);
            g.render(r);
        }),
    )
}

fn solid_eleven_match(r: &mut PcRenderer, gpu_path: bool) -> Row {
    let (w, h) = r.internal_size();
    let mut g = solid_eleven::SolidElevenGame::exhibition(
        Vec2::new(w as f32, h as f32),
        0,
        1,
        7,
        [false, false],
        solid_eleven::render::Sky::Day,
    );
    measure(
        "Solid Eleven match",
        r,
        gpu_path,
        Box::new(move |r| {
            g.update(&InputState::default(), &mut Mute, 1.0 / 60.0);
            g.render(r);
        }),
    )
}

/// 2000 robots walking in one `draw_model_instances` call (one pose, a
/// tint each) on a floor: the instancing and skinning stress.
fn robots(r: &mut PcRenderer, gpu_path: bool) -> Row {
    const ROBOT: ModelId = ModelId::from_path("models/robot");
    const FLOOR: ModelId = ModelId::from_path("models/c64_block_grass");
    let copies: Vec<Instance> = (0..2000)
        .map(|i| {
            let (x, z) = ((i % 50) as f32 - 24.5, (i / 50) as f32);
            Instance {
                tint: Color::rgb(160 + (i * 29 % 96) as u8, 200, 160 + (i * 53 % 96) as u8),
                ..Instance::new(
                    Transform3 {
                        position: Vec3::new(x * 1.2, 0.0, z * 1.2),
                        rotation: Vec3::new(0.0, std::f32::consts::PI + (i % 7) as f32 * 0.2, 0.0),
                        ..Transform3::default()
                    }
                    .matrix(),
                )
            }
        })
        .collect();
    let mut t = 0.0f32;
    measure(
        "2000 robots (instanced)",
        r,
        gpu_path,
        Box::new(move |r| {
            t += 1.0 / 60.0;
            r.begin_frame(Color::rgb(120, 160, 210));
            r.set_camera(&Camera3 {
                eye: Vec3::new(0.0, 9.0, -14.0),
                target: Vec3::new(0.0, 0.0, 18.0),
                fov_y: 60f32.to_radians(),
                ..Camera3::DEFAULT
            });
            r.set_light(&DEFAULT_LIGHT);
            r.draw_model(
                FLOOR,
                &Transform3 {
                    position: Vec3::new(0.0, -1.0, 24.0),
                    scale: Vec3::new(64.0, 1.0, 64.0),
                    ..Transform3::default()
                },
                Material::VertexLit,
                &ModelParams::DEFAULT,
            );
            r.draw_model_instances(
                ROBOT,
                &copies,
                &ModelParams {
                    anim: Some(AnimRef::new(ClipId::from_name("walk"), t)),
                    ..ModelParams::DEFAULT
                },
            );
            r.end_frame();
        }),
    )
}

#[test]
#[ignore = "a measurement: run with --release --ignored --nocapture"]
fn cpu_vs_gpu_tnl_frame_times() {
    let mut rows = Vec::new();
    let mut adapter = String::new();
    for size in [(1920, 1080), (3840, 2160)] {
        let mut r = renderer("assets", size);
        adapter = r.adapter_info();
        for gpu in [false, true] {
            rows.push(castle64_hub(&mut r, gpu));
            rows.push(robots(&mut r, gpu));
        }
        let mut r = renderer("examples/solid-eleven/assets", size);
        for gpu in [false, true] {
            rows.push(solid_eleven_match(&mut r, gpu));
        }
    }
    let mut out = format!(
        "Adapter: {adapter}, {}x MSAA, {} measured frames per row (update + render + GPU)\n\n\
         | Scene | Size | T&L | Frame avg (ms) | p99 (ms) | CPU T&L (ms) | Draws | On GPU | Draw calls |\n\
         |---|---|---|---:|---:|---:|---:|---:|---:|\n",
        if std::env::var("TRINO_MSAA").as_deref() == Ok("0") {
            1
        } else {
            4
        },
        std::env::var("TRINO_BENCH_FRAMES").unwrap_or("240".into()),
    );
    for name in [
        "castle64 hub",
        "Solid Eleven match",
        "2000 robots (instanced)",
    ] {
        for row in rows.iter().filter(|r| r.scene == name) {
            out += &format!(
                "| {} | {}x{} | {} | {:.2} | {:.2} | {:.2} | {} | {} | {} |\n",
                row.scene,
                row.size.0,
                row.size.1,
                if row.gpu_path { "GPU" } else { "CPU" },
                row.avg_ms,
                row.p99_ms,
                row.tnl_ms,
                row.draws,
                row.gpu_draws,
                row.draw_calls
            );
        }
    }
    println!("{out}");
    let slug: String = adapter
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect();
    let path = root().join(format!("target/evidence/pc-gpu-tnl/bench-{slug}.md"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, out).unwrap();
    println!("written to {}", path.display());
}

/// Issue #226: a big mesh drawn `PASSES` times with `Blend::Add`, light
/// piling up on it — the showcase's robot as it ships and an engine
/// sphere of growing size. `tnl` and `frame` are CPU milliseconds
/// (recording and the T&L; the GPU's work is waited for outside).
#[test]
#[ignore = "a measurement; run it in release"]
fn additive_passes() {
    const PASSES: usize = 8;
    let mut r = renderer("assets", (1280, 720));
    let ball = |segments: u32| {
        trino_asset_pipeline::primitive::Primitive {
            shape: trino_asset_pipeline::primitive::Shape::Sphere { radius: 3.0 },
            color: [60, 40, 20, 255],
            segments,
            ..Default::default()
        }
        .build()
        .encode()
        .unwrap()
    };
    let robot = ModelId::from_path("models/robot");
    let mut rows = vec![("showcase robot", robot)];
    for (name, segments) in [("sphere, 12", 12), ("sphere, 24", 24), ("sphere, 48", 48)] {
        let id = ModelId(9000 + segments);
        r.upload_mesh(id, ball(segments));
        rows.push((name, id));
    }
    println!("| Mesh x {PASSES} additive passes | Triangles | GPU draws | T&L ms | CPU frame ms |");
    println!("|---|---|---|---|---|");
    for (name, id) in rows {
        let (mut cpu, mut tnl) = (Vec::new(), Vec::new());
        for f in 0..150 {
            let t = Instant::now();
            r.begin_frame(Color::rgb(10, 10, 20));
            r.set_camera(&Camera3 {
                eye: Vec3::new(0.0, 6.0, -12.0),
                target: Vec3::ZERO,
                ..Camera3::DEFAULT
            });
            r.set_light(&DEFAULT_LIGHT);
            for k in 0..PASSES {
                r.draw_model(
                    id,
                    &Transform3 {
                        position: Vec3::new(0.0, k as f32 * 0.02, 0.0),
                        ..Transform3::default()
                    },
                    Material::VertexLit,
                    &ModelParams {
                        blend: trino_core::Blend::Add,
                        ..ModelParams::tinted(Color::rgb(40, 40, 40))
                    },
                );
            }
            r.end_frame();
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            r.wait_gpu();
            if f >= 30 {
                cpu.push(ms);
                tnl.push(r.frame_times().tnl_us as f64 / 1000.0);
            }
        }
        let median = |v: &mut Vec<f64>| {
            v.sort_by(|a, b| a.total_cmp(b));
            v[v.len() / 2]
        };
        let s = r.stats().tnl;
        println!(
            "| {name} | {} | {} | {:.2} | {:.2} |",
            s.tris_in.max(s.pc_gpu_tris),
            s.pc_gpu_draws,
            median(&mut tnl),
            median(&mut cpu)
        );
        assert!(s.tris_in.max(s.pc_gpu_tris) > 0, "{name} drew nothing");
    }
}

/// Issue #398: cutout hair cards (`alpha_cutoff = 0.5`) vs solid locks
/// (`hair_tools.hair`, `short`, `full`, `seed = 1`) at 0.5 m and 10 m, 1080p,
/// on the PC native profile with 4x MSAA. Reports GPU timestamp microseconds
/// when the adapter supports `TIMESTAMP_QUERY` alongside full frame wall time.
#[test]
#[ignore = "a measurement: needs Blender and a GPU"]
fn cutout_hair_cost() {
    use std::process::Command;
    use trino_asset_pipeline::{ModelOptions, Platform, SkinBudget, bake_model};
    use trino_core::SpriteId;

    let find_blender = || -> Option<PathBuf> {
        let exe = format!("blender{}", std::env::consts::EXE_SUFFIX);
        let mut at: Vec<PathBuf> = std::env::var_os("TRINO_BLENDER")
            .map(PathBuf::from)
            .into_iter()
            .collect();
        if let Some(path) = std::env::var_os("PATH") {
            at.extend(std::env::split_paths(&path).map(|d| d.join(&exe)));
        }
        if let Some(home) = std::env::var_os("HOME")
            && let Ok(entries) = std::fs::read_dir(Path::new(&home).join(".local/opt"))
        {
            for e in entries.flatten() {
                let p = e.path();
                if p.file_name()
                    .is_some_and(|n| n.to_string_lossy().starts_with("blender"))
                {
                    at.push(p.join(&exe));
                }
            }
        }
        at.into_iter().find(|p| p.is_file())
    };
    let Some(blender) = find_blender() else {
        eprintln!("skipped: no Blender (set TRINO_BLENDER)");
        return;
    };

    let tmp = tempfile::tempdir().unwrap();
    let py = r#"
import os, sys, bpy
repo, out_dir = sys.argv[-2], sys.argv[-1]
ns = {"__name__": "trino_tools", "REPO": repo}
for f in ("body_tools.py", "hair_tools.py", "trino_export.py"):
    exec(open(os.path.join(repo, "tools", "blender", f), encoding="utf-8").read(), ns)
for kind in ("locks", "cards"):
    for o in list(bpy.data.objects):
        bpy.data.objects.remove(o, do_unlink=True)
    t = ns["proportions"]("adult")
    b = ns["body"](t, "full")
    h = ns["hair"](b, t, "short", tier="full", seed=1, kind=kind, name=f"hair_{kind}")
    at = h.data.color_attributes.new("Col", "FLOAT_COLOR", "CORNER")
    h.data.color_attributes.active_color = at
    shade = h.data.color_attributes.get("Shade")
    for p in h.data.polygons:
        for li in p.loop_indices:
            vi = h.data.loops[li].vertex_index
            s = shade.data[vi].color[0] if shade else 1.0
            at.data[li].color = (0.34 * s, 0.08 * s, 0.03 * s, 1.0)
    ns["export_glb"]([h.name], os.path.join(out_dir, f"hair_{kind}.glb"), animations=False)
"#;
    let st = Command::new(&blender)
        .args([
            "--background",
            "--factory-startup",
            "--python-expr",
            py,
            "--",
        ])
        .arg(root())
        .arg(tmp.path())
        .status()
        .expect("spawn blender");
    assert!(st.success(), "blender hair export failed");

    let mut r = match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(r) => r,
        Err(e) => {
            eprintln!("skipped: no GPU adapter ({e})");
            return;
        }
    };
    r.set_internal_size(1920, 1080);
    let msaa = if std::env::var("TRINO_MSAA").as_deref() == Ok("0") {
        1
    } else {
        4
    };
    // Lock scale at 1.0 while enabling the renderer's GPU timestamp query pass.
    r.apply_quality(&trino_core::QualitySettings {
        render_scale: 1.0,
        dynamic_resolution: Some(trino_core::DynRes {
            min_scale: 1.0,
            max_scale: 1.0,
            ..trino_core::DynRes::DEFAULT
        }),
        msaa,
        ..trino_core::QualitySettings::HIGH
    });
    r.set_hw_tnl(true);

    // Deterministic 256x256 4-column cutout strand atlas (~57% opaque, ~43% discarded alpha).
    let (aw, ah) = (256u32, 256u32);
    let mut atlas = vec![0u8; (aw * ah * 4) as usize];
    let mut opaque_px = 0usize;
    for y in 0..ah {
        let v = y as f32 / (ah - 1) as f32;
        for x in 0..aw {
            let col = (x * 4) / aw;
            let u = ((x * 4) % aw) as f32 / aw as f32;
            let cx = (u - 0.5).abs() * 2.0;
            let taper = (1.0 - 0.72 * v.powf(1.3)).max(0.12);
            let strand = 0.5 + 0.5 * ((u * 5.0 + col as f32 * 0.37) * std::f32::consts::TAU).sin();
            let alpha = if cx < taper && (v < 0.45 || strand > 0.45 * (v - 0.25)) {
                opaque_px += 1;
                255u8
            } else {
                0u8
            };
            let tone = 0.78 + 0.22 * strand;
            let off = ((y * aw + x) * 4) as usize;
            atlas[off] = (158.0 * tone) as u8;
            atlas[off + 1] = (74.0 * tone) as u8;
            atlas[off + 2] = (44.0 * tone) as u8;
            atlas[off + 3] = alpha;
        }
    }
    let atlas_id = SpriteId::from_path("sprites/hair_bench_atlas");
    r.upload_sprite(atlas_id, aw, ah, &atlas);

    let locks_opts = ModelOptions {
        mirror_x: true,
        budget: SkinBudget::of(Platform::Pc),
        ..ModelOptions::default()
    };
    let cards_opts = ModelOptions {
        mirror_x: true,
        texture: Some("sprites/hair_bench_atlas".into()),
        budget: SkinBudget::of(Platform::Pc),
        ..ModelOptions::default()
    };
    let locks_tmdl = bake_model(&tmp.path().join("hair_locks.glb"), &locks_opts).unwrap();
    let cards_tmdl = bake_model(&tmp.path().join("hair_cards.glb"), &cards_opts).unwrap();
    let locks_tris = trino_core::Mesh::from_tmdl(&locks_tmdl)
        .unwrap()
        .index_count
        / 3;
    let cards_tris = trino_core::Mesh::from_tmdl(&cards_tmdl)
        .unwrap()
        .index_count
        / 3;
    let locks_id = ModelId(9101);
    let cards_id = ModelId(9102);
    r.upload_mesh(locks_id, locks_tmdl);
    r.upload_mesh(cards_id, cards_tmdl);

    let frames: usize = std::env::var("TRINO_BENCH_FRAMES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(240);
    let has_timer = r.has_gpu_timer();
    println!(
        "Adapter: {}, 1920x1080, {}x MSAA, gpu_timer={}, atlas_opaque={:.1}%, frames={frames}",
        r.adapter_info(),
        if std::env::var("TRINO_MSAA").as_deref() == Ok("0") {
            1
        } else {
            4
        },
        has_timer,
        opaque_px as f64 / (aw * ah) as f64 * 100.0
    );
    println!(
        "| Kind | Distance | Tris | GPU median (us) | GPU p95 (us) | Wall avg (ms) | Wall p99 (ms) | Covered px |"
    );
    println!("|---|---:|---:|---:|---:|---:|---:|---:|");

    let target = Vec3::new(0.0, 1.62, 0.0);
    let bg = Color::rgb(12, 16, 22);
    for dist in [0.5f32, 10.0] {
        for (label, id, tris, cutout) in [
            ("solid locks", locks_id, locks_tris, false),
            ("cutout cards (0.5)", cards_id, cards_tris, true),
        ] {
            let mut wall_ms = Vec::with_capacity(frames);
            let mut gpu_us = Vec::with_capacity(frames);
            let params = if cutout {
                ModelParams {
                    texture: Some(atlas_id),
                    double_sided: true,
                    ..ModelParams::DEFAULT
                }
            } else {
                ModelParams::DEFAULT
            };
            for f in 0..frames + 40 {
                let t0 = Instant::now();
                r.begin_frame(bg);
                r.set_camera(&Camera3 {
                    eye: Vec3::new(0.0, target.y, target.z - dist),
                    target,
                    fov_y: 45f32.to_radians(),
                    ..Camera3::DEFAULT
                });
                r.set_light(&DEFAULT_LIGHT);
                if cutout {
                    r.set_alpha_cutoff(Some(0.5));
                }
                r.draw_model(id, &Transform3::default(), Material::VertexLit, &params);
                if cutout {
                    r.set_alpha_cutoff(None);
                }
                r.end_frame();
                r.wait_gpu();
                if f >= 40 {
                    wall_ms.push(t0.elapsed().as_secs_f64() * 1000.0);
                    let g = r.gpu_frame_us();
                    if g > 0 {
                        gpu_us.push(g);
                    }
                }
            }
            let covered = r
                .read_offscreen()
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|px| px[0] != bg.r || px[1] != bg.g || px[2] != bg.b)
                .count();
            assert!(covered > 20, "{label} at {dist} m drew nothing");
            wall_ms.sort_by(|a, b| a.total_cmp(b));
            gpu_us.sort_unstable();
            let avg_ms = wall_ms.iter().sum::<f64>() / wall_ms.len() as f64;
            let p99_ms = wall_ms[wall_ms.len() * 99 / 100];
            let g_med = if gpu_us.is_empty() {
                "-".into()
            } else {
                format!("{}", gpu_us[gpu_us.len() / 2])
            };
            let g_p95 = if gpu_us.is_empty() {
                "-".into()
            } else {
                format!("{}", gpu_us[gpu_us.len() * 95 / 100])
            };
            println!(
                "| {label} | {dist:.1} m | {tris} | {g_med} | {g_p95} | {avg_ms:.3} | {p99_ms:.3} | {covered} |"
            );
        }
    }
}
