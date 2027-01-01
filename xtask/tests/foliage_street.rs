//! Issue #374, ADR 0130, the first part end to end on real content: the
//! engine's lawn rules scattered over a street on a slope with houses on
//! both sides, written as `TFOL`, read back and drawn with the engine's own
//! plants in the wind, on the GPU T&L and on the CPU reference. Evidence in
//! `target/evidence/foliage`. The drawing is GPU-gated like the goldens.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use trino_asset_pipeline::Manifest;
use trino_asset_pipeline::model::bake_model_tmdl;
use trino_core::foliage::Foliage;
use trino_core::render3d::{Camera3, Light};
use trino_core::wind::Wind;
use trino_core::{
    Color, DynVertex, DynamicMesh, Instance, Mat34, Material, ModelId, ModelParams, Renderer, Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile, tnl_oracle};
use trino_scene::foliage::{Area, FoliageRules, Hit, ScatterWorld, encode, rules_path, scatter};

/// Metres of ground along x and z.
const SIDE: f32 = 60.0;
/// The ground rises this much per metre of x.
const SLOPE: f32 = 0.1;
/// Half the road's width.
const ROAD: f32 = 3.0;

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

/// A house: its footprint (min x, min z, max x, max z).
type House = [f32; 4];

/// Five houses on each side of the road, set back from it.
fn houses() -> Vec<House> {
    let mut out = Vec::new();
    for k in 0..5 {
        let x = -26.0 + k as f32 * 11.0;
        out.push([x, ROAD + 3.0, x + 7.0, ROAD + 10.0]);
        out.push([x + 2.0, -ROAD - 9.0, x + 9.0, -ROAD - 2.5]);
    }
    out
}

fn inside(h: &House, p: Vec3, grow: f32) -> bool {
    p.x >= h[0] - grow && p.x <= h[2] + grow && p.z >= h[1] - grow && p.z <= h[3] + grow
}

struct Street {
    houses: Vec<House>,
}

impl ScatterWorld for Street {
    fn ground(&self, x: f32, _z: f32, top: f32, bottom: f32) -> Option<Hit> {
        let y = x * SLOPE;
        (y <= top && y >= bottom).then_some(Hit {
            y,
            normal: Vec3::new(-SLOPE, 1.0, 0.0),
        })
    }

    fn keep_off(&self, p: Vec3, names: &[String], margin: f32) -> bool {
        let named = |n: &str| names.iter().any(|x| x == n);
        (named("road") && p.z.abs() <= ROAD + margin)
            || (named("wall") && self.houses.iter().any(|h| inside(h, p, margin)))
    }

    fn indoors(&self, p: Vec3) -> bool {
        self.houses.iter().any(|h| inside(h, p, 0.0))
    }
}

fn fnv64(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The scatter of the street and its blob.
fn street() -> (FoliageRules, Vec<u8>) {
    let path = rules_path("foliage/lawn").unwrap();
    let text = std::fs::read_to_string(root().join(path)).unwrap();
    let rules = FoliageRules::from_ron(&text).unwrap();
    let world = Street { houses: houses() };
    let area = Area::Box {
        place: Mat34::IDENTITY,
        size: [SIDE, 10.0, SIDE],
    };
    let got = scatter(&rules, &area, 1.0, None, &world, usize::MAX).unwrap();
    for p in &got.plants {
        assert!(p.pos.z.abs() > ROAD, "on the road: {:?}", p.pos);
        assert!(!world.indoors(p.pos), "in a house: {:?}", p.pos);
        assert!((p.pos.y - p.pos.x * SLOPE).abs() < 1e-3, "{:?}", p.pos);
    }
    let blob = encode(&rules, &got.plants);
    (rules, blob)
}

#[test]
fn a_street_on_a_slope_scatters_the_stored_plants() {
    let (_, blob) = street();
    let foliage = Foliage::parse(&blob).unwrap();
    let stored = (foliage.plant_count(), blob.len(), fnv64(&blob));
    eprintln!(
        "street: {} plants in {} patches, {} bytes, fnv {:#x}",
        stored.0,
        foliage.patch_count(),
        stored.1,
        stored.2
    );
    assert!(stored.0 >= 10_000);
    // Update only when a change is meant to move plants.
    assert_eq!(stored, (17533, 285428, 0xc0cc_b425_4171_c789));
}

/// A mesh's TMDL blob.
fn tmdl(v: &[DynVertex], i: &[u16]) -> Vec<u8> {
    let mesh = DynamicMesh::new(v, i);
    let mut b = vec![0; mesh.tmdl_len().unwrap()];
    assert_eq!(mesh.write_tmdl(&mut b), Ok(b.len()));
    b
}

fn quad(v: &mut Vec<DynVertex>, i: &mut Vec<u16>, p: [Vec3; 4], n: Vec3, c: Color) {
    let a = v.len() as u16;
    v.extend(p.map(|p| DynVertex::new(p, n, c)));
    i.extend_from_slice(&[a, a + 1, a + 2, a, a + 2, a + 3]);
}

/// The sloped ground in 2 m cells, the road darker, and the houses as boxes
/// with a roof.
fn world_mesh() -> Vec<u8> {
    let (mut v, mut i) = (Vec::new(), Vec::new());
    let at = |x: f32, y: f32, z: f32| Vec3::new(x, x * SLOPE + y, z);
    let up = Vec3::new(-SLOPE, 1.0, 0.0).normalized();
    let half = SIDE / 2.0;
    let mut z = -half;
    while z < half {
        let mut x = -half;
        while x < half {
            let road = (z + 1.0).abs() < ROAD;
            let c = if road {
                Color::rgb(90, 90, 95)
            } else {
                Color::rgb(110, 95, 60)
            };
            let p = [
                at(x, 0.0, z),
                at(x, 0.0, z + 2.0),
                at(x + 2.0, 0.0, z + 2.0),
                at(x + 2.0, 0.0, z),
            ];
            quad(&mut v, &mut i, p, up, c);
            x += 2.0;
        }
        z += 2.0;
    }
    let wall = Color::rgb(200, 180, 150);
    let roof = Color::rgb(150, 70, 55);
    for [x0, z0, x1, z1] in houses() {
        let top = x1 * SLOPE + 3.5;
        let base = |x: f32, z: f32| at(x, -0.1, z);
        let high = |x: f32, z: f32| Vec3::new(x, top, z);
        for (a, b, n) in [
            ((x0, z0), (x1, z0), Vec3::new(0.0, 0.0, -1.0)),
            ((x1, z0), (x1, z1), Vec3::new(1.0, 0.0, 0.0)),
            ((x1, z1), (x0, z1), Vec3::new(0.0, 0.0, 1.0)),
            ((x0, z1), (x0, z0), Vec3::new(-1.0, 0.0, 0.0)),
        ] {
            let p = [
                base(a.0, a.1),
                high(a.0, a.1),
                high(b.0, b.1),
                base(b.0, b.1),
            ];
            quad(&mut v, &mut i, p, n, wall);
        }
        let p = [high(x0, z0), high(x0, z1), high(x1, z1), high(x1, z0)];
        quad(&mut v, &mut i, p, Vec3::new(0.0, 1.0, 0.0), roof);
    }
    tmdl(&v, &i)
}

const WORLD: ModelId = ModelId(900);

#[test]
fn the_plants_are_drawn_in_the_wind_as_the_cpu_reference_draws_them() {
    let (_, blob) = street();
    let foliage = Foliage::parse(&blob).unwrap();
    let mut r = match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(r) => r,
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            return;
        }
    };
    r.set_internal_size(640, 360);
    r.upload_mesh(WORLD, world_mesh());
    // The engine's plants, by the ids the blob names.
    let assets = root().join("assets");
    let manifest = Manifest::load(&assets.join("manifest.toml")).unwrap();
    for s in 0..foliage.species_count() {
        let id = foliage.species(s).unwrap().model;
        let decl = manifest
            .models
            .iter()
            .find(|(name, _)| trino_core::asset_id(&format!("models/{name}")) == id.0)
            .expect("a manifest model")
            .1;
        let file = assets.join("shared").join(&decl.file);
        r.upload_mesh(id, bake_model_tmdl(&file).unwrap());
    }
    // One call per species: every patch's copies together.
    let mut copies: BTreeMap<u16, Vec<Instance>> = BTreeMap::new();
    for patch in foliage.patches() {
        for run in patch.runs() {
            copies
                .entry(run.species)
                .or_default()
                .extend(run.plants().map(|p| Instance {
                    tint: p.tint,
                    ..Instance::new(p.matrix())
                }));
        }
    }
    let total: usize = copies.values().map(Vec::len).sum();
    assert_eq!(total, foliage.plant_count());

    let frame = |r: &mut PcRenderer, wind: Option<&Wind>| {
        r.begin_frame(Color::rgb(150, 185, 220));
        r.set_camera(&Camera3 {
            eye: Vec3::new(-16.0, 2.2, 0.0),
            target: Vec3::new(0.0, 0.6, 1.5),
            fov_y: 60f32.to_radians(),
            ..Camera3::DEFAULT
        });
        r.set_light(&Light {
            dir: Vec3::new(0.4, -0.8, 0.3).normalized(),
            ..Light::DEFAULT
        });
        r.set_wind(2.0, wind);
        r.draw_model_matrix(
            WORLD,
            &Mat34::IDENTITY,
            Material::VertexLit,
            &ModelParams {
                double_sided: true,
                ..ModelParams::DEFAULT
            },
        );
        let params = ModelParams {
            double_sided: true,
            ..ModelParams::DEFAULT
        };
        for (species, copies) in &copies {
            let s = foliage.species(usize::from(*species)).unwrap();
            r.set_sway(f32::from(s.wind) / 255.0);
            r.draw_model_instances(s.model, copies, &params);
        }
        r.set_sway(0.0);
        r.end_frame();
        r.read_offscreen()
    };
    let still = frame(&mut r, None);
    let diff =
        tnl_oracle::compare(&mut r, |r| frame(r, Some(&Wind::BREEZE))).expect("the GPU path");
    let stats = r.stats();
    eprintln!(
        "street frame: {} copies, mean {:.3}/255, {:.4} far, cpu tris {}",
        total, diff.mean, diff.far_share, stats.tris
    );
    assert_ne!(diff.gpu, still, "the wind moved nothing");
    let (w, h, side) = diff.side_by_side();
    let dir = root().join("target/evidence/foliage");
    std::fs::create_dir_all(&dir).unwrap();
    for (name, w, h, rgba) in [
        ("street_gpu_cpu.png", w, h, side.as_slice()),
        ("street_still.png", 640, 360, still.as_slice()),
    ] {
        let mut e = png::Encoder::new(std::fs::File::create(dir.join(name)).unwrap(), w, h);
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.write_header().unwrap().write_image_data(rgba).unwrap();
    }
    diff.assert_within("the street");
}
