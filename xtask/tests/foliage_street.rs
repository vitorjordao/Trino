//! Issue #374, ADR 0130, the first part end to end on real content: the
//! engine's lawn rules scattered over a street on a slope with houses on
//! both sides, written as `TFOL`, read back and drawn with the engine's own
//! plants in the wind, on the GPU T&L and on the CPU reference. Evidence in
//! `target/evidence/foliage`. The drawing is GPU-gated like the goldens.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use trino_asset_pipeline::Manifest;
use trino_asset_pipeline::model::bake_model_tmdl;
use trino_core::debug_view::DebugView;
use trino_core::foliage::{CASTING_PARAMS, Foliage, FoliageView, PLANT_PARAMS};
use trino_core::render3d::Mesh;
use trino_core::render3d::{Camera3, Light};
use trino_core::shadow::{ShadowCast, ShadowSettings};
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
    let blob = encode(&rules, &got.plants, &[]);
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
fn tmdl_of(v: &[DynVertex], i: &[u16]) -> Vec<u8> {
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
    tmdl_of(&v, &i)
}

const WORLD: ModelId = ModelId(900);

#[test]
fn the_plants_are_drawn_in_the_wind_as_the_cpu_reference_draws_them() {
    let (rules, blob) = street();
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
    let mut radius = Vec::new();
    for s in 0..foliage.species_count() {
        let id = foliage.species(s).unwrap().model;
        let decl = manifest
            .models
            .iter()
            .find(|(name, _)| trino_core::asset_id(&format!("models/{name}")) == id.0)
            .expect("a manifest model")
            .1;
        let file = assets.join("shared").join(&decl.file);
        let mut tmdl = bake_model_tmdl(&file).unwrap();
        // A flutter mask on each, so the kept plants carry theirs too.
        let n = Mesh::from_tmdl(&tmdl).unwrap().vertex_count;
        tmdl.extend_from_slice(b"FLUT");
        tmdl.extend_from_slice(&(n as u32).to_le_bytes());
        tmdl.extend((0..n).map(|i| (i * 37 % 255) as u8));
        let (centre, reach) = Mesh::from_tmdl(&tmdl).unwrap().bounds().unwrap();
        radius.push(centre.dot(centre).sqrt() + reach);
        r.upload_mesh(id, tmdl);
    }
    // The same plants with what culls their patches, drawn as a game does.
    let world = Street { houses: houses() };
    let area = Area::Box {
        place: Mat34::IDENTITY,
        size: [SIDE, 10.0, SIDE],
    };
    let got = scatter(&rules, &area, 1.0, None, &world, usize::MAX).unwrap();
    let bounded = encode(&rules, &got.plants, &radius);
    let bounded = Foliage::parse(&bounded).unwrap();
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

    let sent = std::cell::Cell::new(0);
    let frame = |r: &mut PcRenderer, wind: Option<&Wind>, as_a_game: bool| {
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
        if as_a_game {
            // (Every plant, so that only the patches out of view are left out.)
            let eye = Vec3::new(-16.0, 2.2, 0.0);
            let everything = FoliageView {
                near: f32::MAX / 4.0,
                far: f32::MAX / 2.0,
                ..FoliageView::new(eye)
            };
            sent.set(bounded.draw(r, &everything) as usize);
        } else {
            for (species, copies) in &copies {
                let s = foliage.species(usize::from(*species)).unwrap();
                r.set_sway(f32::from(s.wind) / 255.0);
                r.draw_model_instances(s.model, copies, &PLANT_PARAMS);
            }
            r.set_sway(0.0);
        }
        r.end_frame();
        r.read_offscreen()
    };
    let still = frame(&mut r, None, true);
    let first = r.frame_times();
    assert!(
        first.plant_upload_bytes > 0 && first.kept_plants > 0,
        "none kept"
    );
    let all = frame(&mut r, Some(&Wind::BREEZE), false);
    let seen = frame(&mut r, Some(&Wind::BREEZE), true);
    // A run is written once: with the same wind, the next frame writes none.
    frame(&mut r, Some(&Wind::BREEZE), true);
    let again = r.frame_times();
    assert_eq!(again.plant_upload_bytes, 0, "written again");
    assert!(again.kept_plants > 0, "none kept");
    // Dropping the patches out of view changes nothing in the picture, and
    // neither does the renderer keeping them (`draw_plant_runs`) but for the
    // odd pixel of an edge: its view positions round another way.
    let moved = all.iter().zip(&seen).map(|(a, b)| a.abs_diff(*b));
    let (edges, sum) = moved.fold((0u64, 0u64), |(n, s), d| {
        (n + u64::from(d > 1), s + u64::from(d))
    });
    let mean = sum as f64 / all.len() as f64;
    eprintln!("culled and kept: mean {mean:.5}, {edges} channels off");
    assert!(mean < 0.001 && edges < all.len() as u64 / 20_000, "culled");
    let diff =
        tnl_oracle::compare(&mut r, |r| frame(r, Some(&Wind::BREEZE), true)).expect("the GPU path");
    let stats = r.stats();
    let sent = sent.get();
    eprintln!(
        "street frame: {} of {} copies, mean {:.3}/255, {:.4} far, cpu tris {}",
        sent, total, diff.mean, diff.far_share, stats.tris
    );
    assert!(sent > 0 && sent < total * 7 / 8, "{sent} of {total}");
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
    // The views of a surface (issue #362) sway the same plants: the wind
    // moves them there too, and both paths agree.
    for view in [DebugView::Normals, DebugView::Lod, DebugView::Overdraw] {
        assert!(r.set_debug_view(view), "{view:?}");
        let still = frame(&mut r, None, true);
        let diff = tnl_oracle::compare(&mut r, |r| frame(r, Some(&Wind::BREEZE), true))
            .expect("the GPU path");
        assert_ne!(diff.gpu, still, "{view:?}: the wind moved nothing");
        let (w, h, side) = diff.side_by_side();
        let mut e = png::Encoder::new(
            std::fs::File::create(dir.join(format!("view_{}.png", view.key()))).unwrap(),
            w,
            h,
        );
        e.set_color(png::ColorType::Rgba);
        e.set_depth(png::BitDepth::Eight);
        e.write_header().unwrap().write_image_data(&side).unwrap();
        eprintln!(
            "street {}: mean {:.3}/255, {:.4} far",
            view.key(),
            diff.mean,
            diff.far_share
        );
        // (Overdraw counts what each path draws and in which order: the CPU
        // and GPU paths differ there with or without plants or wind.)
        if view != DebugView::Overdraw {
            diff.assert_within(view.key());
        }
    }
    r.set_debug_view(DebugView::Off);
}

/// Bare flat ground for the walk back.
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

/// Issue #374: walking back from a lawn shows no line. The camera zooms as
/// it goes, so the lawn keeps its size on screen and every change in its
/// coverage or colour is the detail's: none of it may come in a step.
#[test]
fn walking_back_from_a_lawn_changes_it_without_a_step() {
    let path = rules_path("foliage/lawn").unwrap();
    let text = std::fs::read_to_string(root().join(path)).unwrap();
    let rules = FoliageRules::from_ron(&text).unwrap();
    let area = Area::Box {
        place: Mat34::IDENTITY,
        size: [12.0, 2.0, 12.0],
    };
    let got = scatter(&rules, &area, 1.0, None, &Flat, usize::MAX).unwrap();
    let blob = encode(&rules, &got.plants, &[]);
    let foliage = Foliage::parse(&blob).unwrap();
    let mut r = match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(r) => r,
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            return;
        }
    };
    r.set_internal_size(320, 240);
    let assets = root().join("assets");
    let manifest = Manifest::load(&assets.join("manifest.toml")).unwrap();
    for id in foliage.models() {
        let decl = manifest
            .models
            .iter()
            .find(|(name, _)| trino_core::asset_id(&format!("models/{name}")) == id.0)
            .expect("a manifest model")
            .1;
        r.upload_mesh(
            id,
            bake_model_tmdl(&assets.join("shared").join(&decl.file)).unwrap(),
        );
    }
    // The share of the middle of the screen that is plant, and its mean.
    let seen = |r: &mut PcRenderer, metres: f32, thin: bool| {
        // (The lawn is seen from 30 degrees up, as wide at every distance.)
        let eye = Vec3::new(0.0, metres * 0.5, -metres * 0.866);
        r.begin_frame(Color::BLACK);
        r.set_camera(&Camera3 {
            eye,
            target: Vec3::ZERO,
            fov_y: 2.0 * (4.0 / metres).atan(),
            ..Camera3::DEFAULT
        });
        r.set_light(&Light::DEFAULT);
        let mut view = FoliageView::new(eye);
        if !thin {
            view.near = f32::MAX / 4.0;
            view.far = f32::MAX / 2.0;
        }
        let plants = foliage.draw(r, &view);
        r.end_frame();
        let rgba = r.read_offscreen();
        let (mut covered, mut sum) = (0u32, [0u32; 3]);
        for p in rgba.chunks(4) {
            if p[..3] != [0, 0, 0] {
                covered += 1;
                for (s, v) in sum.iter_mut().zip(p) {
                    *s += u32::from(*v);
                }
            }
        }
        let share = covered as f32 / (320.0 * 240.0);
        let mean = sum.map(|s| s as f32 / covered.max(1) as f32);
        (plants, share, mean)
    };
    let mut before: Option<(f32, [f32; 3])> = None;
    let (mut worst_share, mut worst_color) = (0.0f32, 0.0f32);
    for step in 8..=65 {
        let metres = step as f32;
        let (plants, share, mean) = seen(&mut r, metres, true);
        let (_, full, _) = seen(&mut r, metres, false);
        // The share of what the whole lawn would cover.
        let kept = share / full;
        // The lawn is all but gone a metre before its end: the last plants
        // shrink away, they don't vanish together.
        if metres == 59.0 {
            assert!(kept < 0.1, "{kept} of the cover pops out at the end");
        }
        // With the whole lawn short of where plants fade out, the thinned and
        // widened ones keep four fifths of its cover.
        if metres <= 40.0 {
            assert!(kept >= 0.8, "{metres} m keeps {kept} of the cover");
        }
        eprintln!(
            "walk {metres:>4} m: {plants:>5} plants, covers {share:.3} of {full:.3}, colour \
             {:.0} {:.0} {:.0}",
            mean[0], mean[1], mean[2]
        );
        if let Some((was, colour)) = before {
            worst_share = worst_share.max((kept - was).abs());
            if plants > 0 && kept > 0.2 {
                for (a, b) in mean.iter().zip(colour) {
                    worst_color = worst_color.max((a - b).abs());
                }
            }
        }
        before = Some((kept, mean));
    }
    eprintln!("walk: worst step {worst_share:.3} of the coverage, {worst_color:.1}/255 of colour");
    assert!(before.is_some_and(|(kept, _)| kept == 0.0), "past the end");
    assert!(worst_share < 0.15, "a step of {worst_share} in coverage");
    assert!(worst_color < 8.0, "a step of {worst_color}/255 in colour");
}

/// Issue #374: a species with `shadow` casts into the map, and a patch behind
/// the camera whose shadows fall into view is still drawn.
#[test]
fn a_casting_species_keeps_its_shadows_from_behind_the_camera() {
    let rules = |shadow: bool| {
        FoliageRules::from_ron(&format!(
            r#"(species: [(model: "models/foliage_bush", per_m2: 0.4, scale: (2.0, 2.0),
                wind: 0.0, shadow: {shadow})], seed: 4)"#
        ))
        .unwrap()
    };
    let mut r = match pollster::block_on(PcRenderer::new_headless(SimProfile::Native)) {
        Ok(r) => r,
        Err(e) => {
            assert!(std::env::var("TRINO_REQUIRE_GPU").is_err(), "{e}");
            eprintln!("skipping: {e}");
            return;
        }
    };
    r.set_internal_size(640, 360);
    let file = root().join("assets/shared/models/foliage/bush.glb");
    let tmdl = bake_model_tmdl(&file).unwrap();
    let (centre, reach) = Mesh::from_tmdl(&tmdl).unwrap().bounds().unwrap();
    let radius = [centre.dot(centre).sqrt() + reach];
    r.upload_mesh(ModelId::from_path("models/foliage_bush"), tmdl);
    let (mut v, mut i) = (Vec::new(), Vec::new());
    let at = |x: f32, z: f32| Vec3::new(x, 0.0, z);
    let floor = [
        at(-20.0, -20.0),
        at(-20.0, 20.0),
        at(20.0, 20.0),
        at(20.0, -20.0),
    ];
    let up = Vec3::new(0.0, 1.0, 0.0);
    quad(&mut v, &mut i, floor, up, Color::rgb(200, 190, 160));
    r.upload_mesh(WORLD, tmdl_of(&v, &i));
    let area = Area::Box {
        place: Mat34::IDENTITY,
        size: [24.0, 2.0, 12.0],
    };
    let blob_of = |shadow: bool| {
        let rules = rules(shadow);
        let got = scatter(&rules, &area, 1.0, None, &Flat, usize::MAX).unwrap();
        encode(&rules, &got.plants, &radius)
    };
    let (casting, plain) = (blob_of(true), blob_of(false));
    let (casting, plain) = (
        Foliage::parse(&casting).unwrap(),
        Foliage::parse(&plain).unwrap(),
    );
    // Looking along +x from past the patch of x 0..8, under a sun so low
    // behind the camera that its shadows reach into view.
    let eye = Vec3::new(12.0, 3.0, 0.0);
    let everything = FoliageView {
        near: f32::MAX / 4.0,
        far: f32::MAX / 2.0,
        ..FoliageView::new(eye)
    };
    let frame = |r: &mut PcRenderer, draw: &dyn Fn(&mut PcRenderer)| {
        r.begin_frame(Color::rgb(150, 185, 220));
        r.set_camera(&Camera3 {
            eye,
            target: Vec3::new(20.0, 0.0, 0.0),
            fov_y: 60f32.to_radians(),
            ..Camera3::DEFAULT
        });
        r.set_light(&Light {
            dir: Vec3::new(0.99, -0.11, 0.03).normalized(),
            ..Light::DEFAULT
        });
        r.set_shadows(Some(&ShadowSettings::default()));
        r.draw_model_matrix(
            WORLD,
            &Mat34::IDENTITY,
            Material::VertexLit,
            &ModelParams::DEFAULT,
        );
        draw(r);
        r.end_frame();
        r.read_offscreen()
    };
    let unshadowed = frame(&mut r, &|r| {
        plain.draw(r, &everything);
    });
    let seen = frame(&mut r, &|r| {
        casting.draw(r, &everything);
    });
    // Every plant, out of view or not.
    let all = frame(&mut r, &|r| {
        for patch in casting.patches() {
            for run in patch.runs() {
                let copies: Vec<Instance> = run
                    .plants()
                    .map(|p| Instance {
                        tint: p.tint,
                        ..Instance::new(p.matrix())
                    })
                    .collect();
                let model = casting.species(run.species.into()).unwrap().model;
                r.draw_model_instances(model, &copies, &CASTING_PARAMS);
            }
        }
    });
    let darker = unshadowed
        .iter()
        .zip(&seen)
        .filter(|(a, b)| a.saturating_sub(**b) > 20);
    assert!(darker.count() > 2000, "no shadows");
    let far = all.iter().zip(&seen).filter(|(a, b)| a.abs_diff(**b) > 8);
    let far = far.count();
    assert!(far < 200, "{far} channels differ from every plant drawn");
}

/// Issue #374, impostors far away: what the far plants of a lawn cost, beside
/// the same copies as two triangles each (the least an impostor could draw,
/// without its atlas) and beside none. Numbers in ADR 0130 §13. Then what
/// casting bushes cost: the same lawn under a sun map with one caster, with
/// and without the bushes casting (ADR 0130 §8).
#[test]
#[ignore = "a benchmark: --release --ignored --nocapture"]
fn the_cost_of_the_far_lawn() {
    let path = rules_path("foliage/lawn").unwrap();
    let text = std::fs::read_to_string(root().join(path)).unwrap();
    let rules = FoliageRules::from_ron(&text).unwrap();
    let area = Area::Box {
        place: Mat34::IDENTITY,
        size: [60.0, 2.0, 60.0],
    };
    let got = scatter(&rules, &area, 1.0, None, &Flat, usize::MAX).unwrap();
    let blob = encode(&rules, &got.plants, &[]);
    let foliage = Foliage::parse(&blob).unwrap();
    let mut casting = rules.clone();
    for s in &mut casting.species {
        s.shadow = s.model.ends_with("bush");
    }
    let blob_casting = encode(&casting, &got.plants, &[]);
    let casting = Foliage::parse(&blob_casting).unwrap();
    let mut r = pollster::block_on(PcRenderer::new_headless(SimProfile::Native)).expect("a GPU");
    r.set_internal_size(1920, 1080);
    let assets = root().join("assets");
    let manifest = Manifest::load(&assets.join("manifest.toml")).unwrap();
    // Two triangles of the size of a tuft, for an impostor's cost.
    let card = {
        let n = Vec3::new(0.0, 0.0, -1.0);
        let c = Color::rgb(90, 160, 60);
        let v = [(-0.15, 0.0), (0.15, 0.0), (0.15, 0.4), (-0.15, 0.4)]
            .map(|(x, y)| DynVertex::new(Vec3::new(x, y, 0.0), n, c));
        let i = [0, 2, 1, 0, 3, 2];
        let mesh = DynamicMesh::new(&v, &i);
        let mut b = vec![0; mesh.tmdl_len().unwrap()];
        mesh.write_tmdl(&mut b).unwrap();
        b
    };
    let post = ModelId::from_path("models/bench_post");
    r.upload_mesh(post, card.clone());
    // (Three rounds: the first of a process is slower than the rest.)
    let round = [
        ("plants", false, true),
        ("cards", true, true),
        ("none", false, false),
        ("one post casting", false, true),
        ("the bushes casting", false, true),
    ];
    for (what, cards, draw) in round.into_iter().cycle().take(15) {
        let shadows = what.ends_with("casting");
        let lawn = match what {
            "the bushes casting" => &casting,
            _ => &foliage,
        };
        for id in foliage.models() {
            let decl = manifest
                .models
                .iter()
                .find(|(name, _)| trino_core::asset_id(&format!("models/{name}")) == id.0)
                .expect("a manifest model")
                .1;
            let tmdl = bake_model_tmdl(&assets.join("shared").join(&decl.file)).unwrap();
            r.upload_mesh(id, if cards { card.clone() } else { tmdl });
        }
        let (mut plants, mut tris) = (0, 0);
        let mut frame = |r: &mut PcRenderer| {
            let eye = Vec3::new(0.0, 8.0, -45.0);
            r.begin_frame(Color::BLACK);
            r.set_camera(&Camera3 {
                eye,
                target: Vec3::new(0.0, 0.0, 5.0),
                ..Camera3::DEFAULT
            });
            r.set_light(&Light::DEFAULT);
            if shadows {
                r.set_shadows(Some(&ShadowSettings::default()));
                let params = ModelParams {
                    shadow: ShadowCast::Mesh,
                    ..ModelParams::DEFAULT
                };
                r.draw_model_instances(post, &[Instance::new(Mat34::IDENTITY)], &params);
            }
            if draw {
                plants = lawn.draw(r, &FoliageView::new(eye));
            }
            r.end_frame();
            tris = r.stats().tnl.pc_gpu_tris;
            r.read_offscreen().len()
        };
        for _ in 0..30 {
            frame(&mut r);
        }
        let mut times: Vec<u128> = (0..200)
            .map(|_| {
                let at = std::time::Instant::now();
                frame(&mut r);
                at.elapsed().as_micros()
            })
            .collect();
        times.sort_unstable();
        eprintln!(
            "far lawn, {what}: {plants} plants, {tris} triangles, median {} us, p90 {} us",
            times[100], times[180]
        );
    }
}
