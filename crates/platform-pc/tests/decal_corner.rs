//! No flicker (issue #373): the corner the `decals` self-test step probes
//! (`scenes/selftest-decals`, its mark cut by the bake) under small camera
//! moves at 1, 10 and 50 m, on both T&L paths and the console profiles.
//! Every pixel whose ray meets the mark on the nearest wall is red: a mark
//! that fought its wall would lose some. GPU-gated like the goldens.

mod common;

use std::path::PathBuf;
use std::sync::Arc;

use common::{headless, model, write_png};
use trino_asset_pipeline::Manifest;
use trino_asset_pipeline::model::MeshData;
use trino_asset_pipeline::products::{self, MeshSource, Request, SourceMeshes, Stages};
use trino_core::render3d::Camera3;
use trino_core::{
    Color, DrawFlags, Mat34, Material, ModelId, ModelParams, Renderer, Shading, SpriteId, Vec2,
    Vec3,
};
use trino_platform_pc::{PcRenderer, SimProfile};
use trino_scene::{Library, Scene, Target, resolve_for};

const WHITE: SpriteId = SpriteId(1);
/// The picture's camera (`castle64::selftest`'s).
const EYE: Vec3 = Vec3::new(0.5, 0.35, 1.7);
const TARGET: Vec3 = Vec3::new(-0.3, -0.2, 0.2);

/// A triangle in the world.
type Tri = [Vec3; 3];

/// One mesh and where it stands.
struct Part {
    model: ModelId,
    tmdl: Vec<u8>,
    at: Mat34,
    tris: Vec<Tri>,
}

fn part(model: ModelId, tmdl: Vec<u8>, at: Mat34) -> Part {
    let mesh = MeshData::from_tmdl(&tmdl).unwrap();
    let place = |i: u32| {
        let p = mesh.positions[i as usize];
        at.transform_point(Vec3::new(p[0], p[1], p[2]))
    };
    let tris = mesh.indices.as_chunks::<3>().0;
    let tris = tris.iter().map(|t| t.map(place)).collect();
    Part {
        model,
        tmdl,
        at,
        tris,
    }
}

/// The three walls and the mark's mesh, as the PC's bake makes them.
fn corner() -> (Vec<Part>, Part) {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..");
    let lib = Library::load(&root);
    let text = std::fs::read_to_string(root.join("scenes/selftest-decals.scene.ron")).unwrap();
    let scene = Scene::from_ron(&text).unwrap();
    let resolved = resolve_for(&scene, &lib, 0.0, Target::Pc);
    let assets = root.join("assets");
    let manifest = Arc::new(Manifest::load(&assets.join("manifest.toml")).unwrap());
    let meshes = SourceMeshes::new(&assets, Target::Pc, manifest.clone());
    let req = Request {
        scene: "selftest_decals",
        target: Target::Pc,
        lib: &lib,
        manifest: &manifest,
        meshes: &meshes,
        stages: Stages::DECALS,
        cancel: None,
    };
    let out = products::generate(&resolved, &req);
    assert!(out.problems.is_empty(), "{:?}", out.problems.len());
    let wall = meshes.tmdl("models/selftest_decal_wall").unwrap();
    let walls = resolved.items.iter().filter(|i| i.model.is_some());
    let walls = walls
        .map(|i| part(model("models/wall"), wall.to_vec(), i.matrix))
        .collect();
    let [node] = &out.nodes[..] else {
        panic!("one mark");
    };
    let mark = &out.models[node.model.unwrap()];
    (
        walls,
        part(model("models/mark"), mark.tmdl.clone(), node.matrix),
    )
}

/// How far along `o + d·t` the triangle is met, from either side.
fn met(o: Vec3, d: Vec3, [a, b, c]: &Tri) -> Option<f32> {
    let (e1, e2) = (*b - *a, *c - *a);
    let p = d.cross(e2);
    let det = e1.dot(p);
    if det.abs() < 1e-12 {
        return None;
    }
    let s = o - *a;
    let u = s.dot(p) / det;
    let q = s.cross(e1);
    let v = d.dot(q) / det;
    let t = e2.dot(q) / det;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 0.0).then_some(t)
}

fn nearest(o: Vec3, d: Vec3, tris: &[Tri]) -> Option<f32> {
    tris.iter()
        .filter_map(|t| met(o, d, t))
        .min_by(f32::total_cmp)
}

/// The pixels the mark is nearest in, off its own edges: a ray through each.
fn marked(camera: &Camera3, (w, h): (u32, u32), walls: &[Part], mark: &Part) -> Vec<bool> {
    // The camera's own axes and focal length, as the engine projects.
    let view = camera.view();
    let [right, up, forward] =
        [0, 1, 2].map(|k| Vec3::new(view.m[k][0], view.m[k][1], view.m[k][2]));
    let (cx, cy) = (w as f32 * 0.5, h as f32 * 0.5);
    let above = camera.eye + forward + up * 0.01;
    let screen = Vec2::new(w as f32, h as f32);
    let above = camera.world_to_screen(above, screen).expect("in front");
    let focal = (cy - above.y) / 0.01;
    let seen: Vec<Option<usize>> = (0..w * h)
        .map(|i| {
            let (x, y) = ((i % w) as f32 + 0.5, (i / w) as f32 + 0.5);
            let d = forward + right * ((x - cx) / focal) + up * ((cy - y) / focal);
            let on = nearest(camera.eye, d, &mark.tris)?;
            let (wall, t) = (walls.iter().enumerate())
                .filter_map(|(k, p)| Some((k, nearest(camera.eye, d, &p.tris)?)))
                .min_by(|a, b| a.1.total_cmp(&b.1))?;
            (on <= t * 1.0005).then_some(wall)
        })
        .collect();
    // (A pixel on an edge is either's: all eight around it see the mark on
    // the same wall. Where it goes on from one wall to another behind it,
    // the pixels of the step are the outline's.)
    let at = |x: i64, y: i64| {
        ((0..i64::from(w)).contains(&x) && (0..i64::from(h)).contains(&y))
            .then(|| seen[(y * i64::from(w) + x) as usize])
            .flatten()
    };
    (0..i64::from(w * h))
        .map(|i| {
            let (x, y) = (i % i64::from(w), i / i64::from(w));
            let own = at(x, y);
            own.is_some() && (-1..=1).all(|dy| (-1..=1).all(|dx| at(x + dx, y + dy) == own))
        })
        .collect()
}

fn frame(
    r: &mut PcRenderer,
    camera: &Camera3,
    walls: &[Part],
    mark: &Part,
    biased: bool,
) -> Vec<u8> {
    let unlit = |tint, flags| ModelParams {
        shading: Shading::Unlit,
        texture: Some(WHITE),
        tint,
        flags,
        ..ModelParams::DEFAULT
    };
    let flags = DrawFlags::CLAMP.with(DrawFlags::BLEND);
    let flags = match biased {
        true => flags.with(DrawFlags::DECAL),
        false => flags,
    };
    r.begin_frame(Color::BLACK);
    r.set_camera(camera);
    let white = unlit(Color::WHITE, DrawFlags::NONE);
    for wall in walls {
        r.draw_model_matrix(wall.model, &wall.at, Material::VertexLit, &white);
    }
    let red = unlit(Color::rgb(220, 30, 30), flags);
    r.draw_model_matrix(mark.model, &mark.at, Material::VertexLit, &red);
    r.end_frame();
    r.read_offscreen()
}

#[test]
fn a_cut_decal_does_not_flicker_around_a_corner() {
    let (walls, mark) = corner();
    let away = (EYE - TARGET).normalized();
    let to = EYE - TARGET;
    let from = to.dot(to).sqrt();
    // Steps of a few millimetres: what moves a fight from pixel to pixel.
    let moves = [
        Vec3::ZERO,
        Vec3::new(0.004, 0.0, 0.0),
        Vec3::new(0.0, 0.003, -0.002),
        Vec3::new(-0.007, 0.001, 0.0),
        Vec3::new(0.002, -0.006, 0.005),
    ];
    for (profile, size) in [
        (SimProfile::Native, (320u32, 180u32)),
        (SimProfile::N64, (320, 240)),
        (SimProfile::N3ds, (400, 240)),
    ] {
        let Some(mut r) = headless(profile) else {
            return;
        };
        if profile == SimProfile::Native {
            r.set_internal_size(size.0, size.1);
        }
        r.upload_sprite(WHITE, 1, 1, &[255; 4]);
        r.upload_mesh(walls[0].model, walls[0].tmdl.clone());
        r.upload_mesh(mark.model, mark.tmdl.clone());
        let mut fought = 0;
        for d in [1.0f32, 10.0, 50.0] {
            for (step, by) in moves.into_iter().enumerate() {
                let camera = Camera3 {
                    eye: TARGET + away * d + by,
                    target: TARGET,
                    // The corner keeps its size on the screen.
                    fov_y: 2.0 * (30f32.to_radians().tan() * from / d).atan(),
                    ..Camera3::DEFAULT
                };
                let full = marked(&camera, size, &walls, &mark);
                let n = full.iter().filter(|f| **f).count();
                assert!(n > 500, "{profile:?} {d} m {step}: {n} pixels");
                for hw in [true, false] {
                    r.set_hw_tnl(hw);
                    let lost = |img: &[u8]| {
                        let red = img.as_chunks::<4>().0.iter();
                        let red = red.map(|c| i32::from(c[0]) > i32::from(c[1]) + 40);
                        full.iter().zip(red).filter(|(f, r)| **f && !r).count()
                    };
                    let what = format!("{profile:?} {d} m, step {step}, hw {hw}");
                    let held = frame(&mut r, &camera, &walls, &mark, true);
                    if step == 0 && hw && profile == SimProfile::Native {
                        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                            .join("../../target/evidence/decals");
                        write_png(&dir.join(format!("corner-{d}m.png")), size.0, size.1, &held);
                    }
                    assert_eq!(lost(&held), 0, "{what}: of {n}");
                    fought += lost(&frame(&mut r, &camera, &walls, &mark, false));
                }
            }
        }
        println!("{profile:?}: {fought} pixels lost without the decal's bias");
        assert!(fought > 0, "{profile:?}: the scene does fight without it");
    }
}
