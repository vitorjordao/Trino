//! Issue #374: the frame of a 60 x 60 m garden at High, 1080p, on the PC's
//! native profile, and how much of it is the plants: the engine's lawn rules
//! over flat ground in a breeze, seen from one edge and from its middle.
//! Each frame is the draws (CPU) and the wait for the GPU's work; the plants'
//! cost is the frame with them minus the frame without, over rounds run in
//! both orders. A measurement against the issue's 3 ms, not a gate:
//!
//! ```sh
//! TRINO_POWER=low cargo test --release -p xtask --test foliage_bench -- --ignored --nocapture
//! ```

use std::path::{Path, PathBuf};
use std::time::Instant;

use trino_asset_pipeline::Manifest;
use trino_asset_pipeline::model::bake_model_tmdl;
use trino_core::foliage::{Foliage, FoliageView};
use trino_core::render3d::{Camera3, DEFAULT_LIGHT, Mesh};
use trino_core::wind::Wind;
use trino_core::{
    Color, DynVertex, DynamicMesh, Mat34, Material, ModelId, ModelParams, QualitySettings,
    Renderer, ShadowCast, ShadowSettings, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};
use trino_scene::foliage::{Area, FoliageRules, Hit, ScatterWorld, encode, rules_path, scatter};

const SIDE: f32 = 60.0;
const GROUND: ModelId = ModelId(900);
const POST: ModelId = ModelId(901);

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

struct Flat;

impl ScatterWorld for Flat {
    fn ground(&self, _x: f32, _z: f32, top: f32, bottom: f32) -> Option<Hit> {
        (top >= 0.0 && bottom <= 0.0).then_some(Hit {
            y: 0.0,
            normal: Vec3::new(0.0, 1.0, 0.0),
        })
    }

    fn keep_off(&self, _: Vec3, _: &[String], _: f32) -> bool {
        false
    }

    fn indoors(&self, _: Vec3) -> bool {
        false
    }
}

/// The ground in 4 m cells.
fn ground() -> Vec<u8> {
    let (mut v, mut i) = (Vec::new(), Vec::new());
    let cells = (SIDE / 4.0) as i32;
    for z in 0..cells {
        for x in 0..cells {
            let (x0, z0) = (x as f32 * 4.0 - SIDE / 2.0, z as f32 * 4.0 - SIDE / 2.0);
            let first = v.len() as u16;
            for (dx, dz) in [(0.0, 0.0), (0.0, 4.0), (4.0, 4.0), (4.0, 0.0)] {
                v.push(DynVertex::new(
                    Vec3::new(x0 + dx, 0.0, z0 + dz),
                    Vec3::new(0.0, 1.0, 0.0),
                    Color::rgb(110, 95, 60),
                ));
            }
            i.extend([0, 1, 2, 0, 2, 3].map(|k| first + k));
        }
    }
    let mesh = DynamicMesh::new(&v, &i);
    let mut out = vec![0; mesh.tmdl_len().unwrap()];
    assert_eq!(mesh.write_tmdl(&mut out), Ok(out.len()));
    out
}

/// A 2 m wide, 4 m tall post 10 m along the middle view's way.
fn post() -> Vec<u8> {
    let c = Color::rgb(160, 150, 140);
    let corner = |k: u32| {
        let pick = |bit: u32, a: f32, b: f32| if k & bit == 0 { a } else { b };
        Vec3::new(pick(1, -1.0, 1.0), pick(2, 0.0, 4.0), pick(4, 9.0, 11.0))
    };
    let (mut v, mut i) = (Vec::new(), Vec::new());
    let faces: [([u32; 4], [f32; 3]); 5] = [
        ([0, 2, 3, 1], [0.0, 0.0, -1.0]),
        ([5, 7, 6, 4], [0.0, 0.0, 1.0]),
        ([4, 6, 2, 0], [-1.0, 0.0, 0.0]),
        ([1, 3, 7, 5], [1.0, 0.0, 0.0]),
        ([2, 6, 7, 3], [0.0, 1.0, 0.0]),
    ];
    for (quad, [x, y, z]) in faces {
        let first = v.len() as u16;
        v.extend(quad.map(|k| DynVertex::new(corner(k), Vec3::new(x, y, z), c)));
        i.extend([0, 1, 2, 0, 2, 3].map(|k| first + k));
    }
    let mesh = DynamicMesh::new(&v, &i);
    let mut out = vec![0; mesh.tmdl_len().unwrap()];
    assert_eq!(mesh.write_tmdl(&mut out), Ok(out.len()));
    out
}

#[test]
#[ignore = "a measurement: run it with --release --ignored"]
fn a_garden_of_sixty_metres_at_high_in_1080p() {
    let assets = root().join("assets");
    let manifest = Manifest::load(&assets.join("manifest.toml")).unwrap();
    let text = std::fs::read_to_string(root().join(rules_path("foliage/lawn").unwrap())).unwrap();
    let rules = FoliageRules::from_ron(&text).unwrap();
    let mut r = pollster::block_on(PcRenderer::new_headless(SimProfile::Native))
        .unwrap_or_else(|e| panic!("no adapter: {e}"));
    r.set_internal_size(1920, 1080);
    r.upload_mesh(GROUND, ground());
    r.upload_mesh(POST, post());
    let mut radius = Vec::new();
    for species in &rules.species {
        let name = species.model.strip_prefix("models/").unwrap();
        let file = assets.join("shared").join(&manifest.models[name].file);
        let tmdl = bake_model_tmdl(&file).unwrap();
        let (centre, reach) = Mesh::from_tmdl(&tmdl).unwrap().bounds().unwrap();
        radius.push(centre.dot(centre).sqrt() + reach);
        r.upload_mesh(ModelId::from_path(&species.model), tmdl);
    }
    let area = Area::Box {
        place: Mat34::IDENTITY,
        size: [SIDE, 2.0, SIDE],
    };
    let got = scatter(&rules, &area, 1.0, None, &Flat, usize::MAX).unwrap();
    let blob = encode(&rules, &got.plants, &radius);
    let foliage = Foliage::parse(&blob).unwrap();
    println!(
        "adapter: {}; garden: {} plants in {} patches, {} bytes",
        r.adapter_info(),
        foliage.plant_count(),
        foliage.patch_count(),
        blob.len()
    );
    let views = [
        (
            "from an edge",
            Vec3::new(0.0, 1.7, -29.0),
            Vec3::new(0.0, 0.6, 0.0),
        ),
        (
            "from the middle",
            Vec3::new(0.0, 1.7, 0.0),
            Vec3::new(0.0, 0.6, 20.0),
        ),
    ];
    // High as it ships, then what the frame is made of.
    let high = Setting {
        name: "High",
        quality: QualitySettings::HIGH,
        size: (1920, 1080),
        shadows: false,
        far: 60.0,
    };
    let one_sample = QualitySettings {
        msaa: 1,
        ..QualitySettings::HIGH
    };
    let settings = [
        high,
        Setting {
            name: "High, 320 x 180 (the vertex work, hardly a pixel)",
            size: (320, 180),
            ..high
        },
        Setting {
            name: "High, no MSAA",
            quality: one_sample,
            ..high
        },
        Setting {
            name: "High, sun shadows from one post",
            shadows: true,
            ..high
        },
        Setting {
            name: "High, half the plants",
            quality: QualitySettings {
                foliage_density: 0.5,
                ..QualitySettings::HIGH
            },
            ..high
        },
        Setting {
            name: "High, plants to 30 m",
            far: 30.0,
            ..high
        },
        Setting {
            name: "High, half the plants to 30 m",
            quality: QualitySettings {
                foliage_density: 0.5,
                ..QualitySettings::HIGH
            },
            far: 30.0,
            ..high
        },
    ];
    // Every cell once a round, every other round backwards (a clock that
    // drifts reaches both sides of each difference).
    let cells: Vec<(usize, usize, bool)> = (0..settings.len())
        .flat_map(|s| (0..views.len()).flat_map(move |v| [(s, v, false), (s, v, true)]))
        .collect();
    // One frame: CPU (recording and submit), then the wait for the GPU, ms.
    let frame = |r: &mut PcRenderer, (s, v, plants): (usize, usize, bool), t: f32| {
        let (_, eye, target) = views[v];
        let set = settings[s];
        let from = Instant::now();
        r.begin_frame(Color::rgb(150, 185, 220));
        r.set_camera(&Camera3 {
            eye,
            target,
            fov_y: 60f32.to_radians(),
            ..Camera3::DEFAULT
        });
        r.set_light(&DEFAULT_LIGHT);
        r.set_shadows(set.shadows.then_some(&ShadowSettings::DEFAULT));
        r.set_wind(t, Some(&Wind::BREEZE));
        r.draw_model_matrix(
            GROUND,
            &Mat34::IDENTITY,
            Material::VertexLit,
            &ModelParams::DEFAULT,
        );
        // (With no caster there is no map, and nothing to receive.)
        if set.shadows {
            let post = ModelParams {
                shadow: ShadowCast::Auto { blob_radius: 0.0 },
                ..ModelParams::DEFAULT
            };
            r.draw_model_matrix(POST, &Mat34::IDENTITY, Material::VertexLit, &post);
        }
        let mut sent = 0;
        if plants {
            let view = FoliageView {
                far: set.far,
                ..FoliageView::with_quality(eye, &set.quality)
            };
            sent = foliage.draw(r, &view);
        }
        r.end_frame();
        let cpu = from.elapsed().as_secs_f64() * 1000.0;
        r.wait_gpu();
        let all = from.elapsed().as_secs_f64() * 1000.0;
        ([cpu, all - cpu], sent)
    };
    // The clock at full load first: an iGPU at rest times twice as long.
    r.apply_quality(&QualitySettings::HIGH);
    let warm = Instant::now();
    while warm.elapsed().as_secs_f32() < 4.0 {
        frame(&mut r, (0, 0, true), 0.0);
    }
    println!("GPU clock after the warm-up: {}", gpu_clock());
    // Each cell's mean of each round: CPU and GPU.
    let mut means: Vec<Vec<[f64; 2]>> = vec![Vec::new(); cells.len()];
    let mut said = vec![String::new(); cells.len()];
    for round in 0..ROUNDS {
        for k in 0..cells.len() {
            let k = if round % 2 == 0 {
                k
            } else {
                cells.len() - 1 - k
            };
            let set = settings[cells[k].0];
            r.apply_quality(&set.quality);
            r.set_internal_size(set.size.0, set.size.1);
            let mut sent = 0;
            let mut mean = [0.0f64; 2];
            for f in 0..WARM + MEASURED {
                let (ms, n) = frame(&mut r, cells[k], f as f32 / 60.0);
                sent = n;
                if f >= WARM {
                    for (sum, ms) in mean.iter_mut().zip(ms) {
                        *sum += ms / MEASURED as f64;
                    }
                }
            }
            means[k].push(mean);
            let stats = r.stats();
            said[k] = format!(
                "{sent} plants, {} gpu draws, {} draw calls, {} gpu tris",
                stats.tnl.pc_gpu_draws,
                r.frame_times().draw_calls,
                stats.tnl.pc_gpu_tris,
            );
        }
    }
    println!("GPU clock after the rounds: {}", gpu_clock());
    let spread = |v: Vec<f64>| {
        let min = v.iter().copied().fold(f64::MAX, f64::min);
        let max = v.iter().copied().fold(f64::MIN, f64::max);
        let mean = v.iter().sum::<f64>() / ROUNDS as f64;
        format!("{mean:.2} ({min:.2} to {max:.2})")
    };
    for (k, &(s, v, plants)) in cells.iter().enumerate() {
        if !plants {
            continue;
        }
        let (with, without) = (&means[k], &means[k - 1]);
        let of = |part: fn(&[f64; 2]) -> f64, m: &[[f64; 2]]| m.iter().map(part).collect();
        let cost = |part: fn(&[f64; 2]) -> f64| {
            let pairs = with.iter().zip(without);
            pairs.map(|(a, b)| part(a) - part(b)).collect()
        };
        println!(
            "{}, {}: {}\n  frame ms: ground {}, with plants {}\n  plants' cost ms: {}; CPU \
             {}; GPU {}",
            settings[s].name,
            views[v].0,
            said[k],
            spread(of(|m| m[0] + m[1], without)),
            spread(of(|m| m[0] + m[1], with)),
            spread(cost(|m| m[0] + m[1])),
            spread(cost(|m| m[0])),
            spread(cost(|m| m[1])),
        );
    }
}

/// What a bench cell is drawn with.
#[derive(Clone, Copy)]
struct Setting {
    name: &'static str,
    quality: QualitySettings,
    size: (u32, u32),
    shadows: bool,
    far: f32,
}

const ROUNDS: usize = 4;
const WARM: usize = 20;
const MEASURED: usize = 60;

/// The GPU's clock now, where Linux's amdgpu says it.
fn gpu_clock() -> String {
    let said = std::fs::read_dir("/sys/class/drm").into_iter().flatten();
    said.flatten()
        .filter_map(|card| std::fs::read_to_string(card.path().join("device/pp_dpm_sclk")).ok())
        .find_map(|t| t.lines().find(|l| l.ends_with('*')).map(str::to_owned))
        .unwrap_or_else(|| "not said".to_owned())
}
