//! Issue #374: the frame of a 60 x 60 m garden at High, 1080p, on the PC's
//! native profile, and how much of it is the plants: the engine's lawn rules
//! over flat ground in a breeze, seen from one edge and from its middle.
//! Each frame is the draws and the GPU's work (`wait_gpu`). A measurement
//! against the issue's 3 ms, not a gate:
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
    Renderer, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};
use trino_scene::foliage::{Area, FoliageRules, Hit, ScatterWorld, encode, rules_path, scatter};

const SIDE: f32 = 60.0;
const GROUND: ModelId = ModelId(900);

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
    // High as it ships, then what the frame is made of: half the plants, and
    // one sample per pixel.
    let half = QualitySettings {
        foliage_density: 0.5,
        ..QualitySettings::HIGH
    };
    let one_sample = QualitySettings {
        msaa: 1,
        ..QualitySettings::HIGH
    };
    let settings = [
        ("High", QualitySettings::HIGH),
        ("High, half the plants", half),
        ("High, no MSAA", one_sample),
    ];
    for ((name, quality), (view, eye, target)) in settings
        .iter()
        .flat_map(|s| views.iter().map(move |v| (*s, *v)))
    {
        r.apply_quality(&quality);
        let frame = |r: &mut PcRenderer, plants: bool, t: f32| {
            r.begin_frame(Color::rgb(150, 185, 220));
            r.set_camera(&Camera3 {
                eye,
                target,
                fov_y: 60f32.to_radians(),
                ..Camera3::DEFAULT
            });
            r.set_light(&DEFAULT_LIGHT);
            r.set_wind(t, Some(&Wind::BREEZE));
            r.draw_model_matrix(
                GROUND,
                &Mat34::IDENTITY,
                Material::VertexLit,
                &ModelParams::DEFAULT,
            );
            let mut sent = 0;
            if plants {
                let see = FoliageView::with_quality(eye, &quality);
                sent = foliage.draw(r, &see);
            }
            r.end_frame();
            sent
        };
        for plants in [false, true] {
            let mut times = Vec::new();
            let mut cpu = Vec::new();
            let mut sent = 0;
            for f in 0..270 {
                let from = Instant::now();
                sent = frame(&mut r, plants, f as f32 / 60.0);
                let encoded = from.elapsed().as_secs_f64() * 1000.0;
                r.wait_gpu();
                if f >= 30 {
                    times.push(from.elapsed().as_secs_f64() * 1000.0);
                    cpu.push(encoded);
                }
            }
            times.sort_by(|a, b| a.total_cmp(b));
            cpu.sort_by(|a, b| a.total_cmp(b));
            let stats = r.stats();
            println!(
                "{name}, {view}, {}: avg {:.2} ms, median {:.2}, p99 {:.2}; cpu median {:.2}; \
                 {sent} plants, {} gpu draws, {} draw calls, {} gpu tris",
                if plants {
                    "with the plants"
                } else {
                    "ground only"
                },
                times.iter().sum::<f64>() / times.len() as f64,
                times[times.len() / 2],
                times[times.len() * 99 / 100],
                cpu[cpu.len() / 2],
                stats.tnl.pc_gpu_draws,
                r.frame_times().draw_calls,
                stats.tnl.pc_gpu_tris,
            );
        }
    }
}
