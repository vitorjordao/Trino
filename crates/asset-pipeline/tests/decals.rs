//! The decal cut and the decals stage of the scene products (issue #373,
//! ADR 0129).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use std::sync::Arc;

use trino_asset_pipeline::model::{MeshData, ModelOptions, bake_model};
use trino_asset_pipeline::paint::{Channel, Paint, PaintMesh, Texel, Where, fill};
use trino_asset_pipeline::products::{
    self, Edit, GenModel, Kind, MeshSource, Products, Request, SourceMeshes, Stages, World,
};
use trino_asset_pipeline::scene_check::Checker;
use trino_asset_pipeline::{Manifest, Platform};
use trino_core::{DrawFlags, Vec3};
use trino_scene::{Library, Resolved, Scene, Target, resolve_for};

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

const MODELS: [(&str, &str); 4] = [
    ("wall", "Box(size: (4.0, 3.0, 0.2))"),
    ("side", "Box(size: (0.2, 3.0, 4.0))"),
    ("sill", "Box(size: (0.8, 0.1, 0.2))"),
    ("post", "Box(size: (0.05, 0.05, 0.05))"),
];

fn project() -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let mut manifest = String::from("version = 1\n\n[sprites.red]\nfile = \"red.png\"\n");
    for (name, shape) in MODELS {
        manifest.push_str(&format!("[models.{name}]\nfile = \"{name}.prim.ron\"\n"));
        write(
            root,
            &format!("assets/shared/{name}.prim.ron"),
            &format!("(version: 1, shape: {shape})"),
        );
    }
    write(root, "assets/manifest.toml", &manifest);
    write(root, "assets/materials/mark.material.ron", "(version: 1)");
    write(
        root,
        "assets/materials/red.material.ron",
        "(version: 1, texture: Some(\"sprites/red\"))",
    );
    let file = std::fs::File::create(root.join("assets/shared/red.png")).unwrap();
    let mut png = png::Encoder::new(file, 2, 2);
    png.set_color(png::ColorType::Rgba);
    png.set_depth(png::BitDepth::Eight);
    let mut png = png.write_header().unwrap();
    png.write_image_data(&[255, 0, 0, 255].repeat(4)).unwrap();
    dir
}

/// The wall's front is `z = 0`, the side's front `x = 0`: an inside corner
/// along Y, with a sill out of the wall.
const ROOM: &str = r#"
    (name: "wall", static: true, tags: ["brick"], transform: (pos: (2.0, 1.5, -0.1), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
     model: Some((path: "models/wall"))),
    (name: "side", static: true, transform: (pos: (-0.1, 1.5, 2.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
     model: Some((path: "models/side"))),
    (name: "sill", static: true, transform: (pos: (1.4, 1.0, 0.1), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
     model: Some((path: "models/sill"))),
"#;

fn decal(name: &str, at: [f32; 3], turn: [f32; 2], size: [f32; 3], rest: &str) -> String {
    let [x, y, z] = at;
    let [rx, ry] = turn;
    let [w, h, d] = size;
    format!(
        "(name: \"{name}\", static: true, transform: (pos: ({x:?}, {y:?}, {z:?}), \
         rot: ({rx:?}, {ry:?}, 0.0), scale: (1.0, 1.0, 1.0)), decal: Some((material: \"materials/mark\", \
         size: ({w:?}, {h:?}, {d:?}){rest}))),\n"
    )
}

struct Made {
    resolved: Resolved,
    out: Products,
    meshes: SourceMeshes,
}

fn made_for(root: &Path, entities: &str, target: Target) -> Made {
    let lib = Library::load(root);
    let scene = format!("(version: 18, name: \"s\", entities: [{entities}])");
    let scene = Scene::from_ron(&scene).unwrap_or_else(|e| panic!("{e}\n{scene}"));
    let resolved = resolve_for(&scene, &lib, 0.0, target);
    assert_eq!(resolved.warnings, [""; 0]);
    let assets = root.join("assets");
    let manifest = Arc::new(Manifest::load(&assets.join("manifest.toml")).unwrap());
    let meshes = SourceMeshes::new(&assets, target, manifest.clone());
    let req = Request {
        scene: "s",
        target,
        lib: &lib,
        manifest: &manifest,
        meshes: &meshes,
        stages: Stages(Stages::DECALS.0 | Stages::MASKS.0),
        cancel: None,
    };
    let out = products::generate(&resolved, &req);
    Made {
        resolved,
        out,
        meshes,
    }
}

fn made(root: &Path, entities: &str) -> Made {
    made_for(root, entities, Target::Pc)
}

fn said(m: &Made) -> Vec<&str> {
    m.out.problems.iter().map(|p| p.message.as_str()).collect()
}

fn decals(out: &Products) -> Vec<&GenModel> {
    out.models
        .iter()
        .filter(|m| m.kind == Kind::Decal)
        .collect()
}

/// A decal mesh in the world, with the node that draws it.
fn placed(m: &Made, model: &GenModel) -> MeshData {
    let mut mesh = MeshData::from_tmdl(&model.tmdl).unwrap();
    let at = m.out.models.iter().position(|x| x.name == model.name);
    let node = m.out.nodes.iter().find(|n| n.model == at).unwrap();
    assert!(node.params.flags.decal() && node.params.flags.has(DrawFlags::BLEND));
    // Flat on what it lies on: it casts no shadow of its own.
    assert_eq!(node.params.shadow, trino_core::ShadowCast::None);
    for p in &mut mesh.positions {
        for (i, v) in p.iter_mut().enumerate() {
            *v += node.matrix.m[i][3];
        }
    }
    mesh
}

/// Decal on the corner: 45 degrees to both walls.
fn corner() -> String {
    decal(
        "corner",
        [0.25, 2.0, 0.25],
        [0.0, 45.0],
        [0.8, 0.6, 1.0],
        "",
    )
}

/// Every vertex of `mesh` on the corner line, by the wall it is of.
fn on_corner(mesh: &MeshData, normal: usize) -> BTreeSet<u32> {
    (0..mesh.positions.len())
        .filter(|&i| {
            let p = mesh.positions[i];
            mesh.normals[i][normal] > 0.9 && p[0].abs() < 1e-3 && p[2].abs() < 1e-3
        })
        .map(|i| mesh.positions[i][1].to_bits())
        .collect()
}

#[test]
fn a_decal_follows_a_corner_and_a_sill() {
    let dir = project();
    let m = made(dir.path(), &format!("{ROOM}{}", corner()));
    assert_eq!(said(&m), [""; 0]);
    let [model] = decals(&m.out)[..] else {
        panic!("one mesh: {:?}", m.out.models.len());
    };
    let mesh = placed(&m, model);
    // Both walls, and the two meet: the same points on the corner.
    let (front, side) = (on_corner(&mesh, 2), on_corner(&mesh, 0));
    let ends = |s: &BTreeSet<u32>| {
        let ys = s.iter().map(|&b| f32::from_bits(b));
        let lo = ys.clone().fold(f32::MAX, f32::min);
        (lo.to_bits(), ys.fold(f32::MIN, f32::max).to_bits())
    };
    assert!(front.len() >= 2 && side.len() >= 2, "{front:?} {side:?}");
    assert_eq!(ends(&front), ends(&side));

    // Over the sill, from above and in front: its top, its front and the wall.
    let over = decal("over", [1.4, 1.1, 0.15], [-45.0, 0.0], [0.4, 0.5, 0.6], "");
    let m = made(dir.path(), &format!("{ROOM}{over}"));
    assert_eq!(said(&m), [""; 0]);
    let mesh = placed(&m, decals(&m.out)[0]);
    let any = |f: &dyn Fn([f32; 3], [f32; 3]) -> bool| {
        (0..mesh.positions.len()).any(|i| f(mesh.positions[i], mesh.normals[i]))
    };
    assert!(any(&|p, n| n[1] > 0.9 && (p[1] - 1.05).abs() < 1e-4), "top");
    assert!(
        any(&|p, n| n[2] > 0.9 && (p[2] - 0.2).abs() < 1e-4),
        "front"
    );
    assert!(any(&|p, n| n[2] > 0.9 && p[2].abs() < 1e-4), "wall");
}

/// Is `p` on the triangle `t`, within `slack`?
fn on_triangle(p: Vec3, t: [Vec3; 3], slack: f32) -> bool {
    let (a, b) = (t[1] - t[0], t[2] - t[0]);
    let n = a.cross(b).normalized();
    if n.dot(p - t[0]).abs() > slack {
        return false;
    }
    (0..3).all(|i| {
        let edge = t[(i + 1) % 3] - t[i];
        n.cross(edge).normalized().dot(p - t[i]) >= -slack
    })
}

#[test]
fn every_cut_triangle_lies_in_a_receiver_and_in_the_box() {
    let dir = project();
    let mut all = String::from(ROOM);
    // Projectors all over the room, turned every way.
    let mut poses = Vec::new();
    for k in 0..60u32 {
        let spread = |m: u32, n: u32| (k * m % n) as f32 / n as f32;
        let at = [
            spread(7, 31) * 2.0,
            0.5 + spread(11, 29) * 2.0,
            spread(13, 23) * 0.6,
        ];
        let turn = [-60.0 + spread(5, 19) * 120.0, -20.0 + spread(3, 17) * 100.0];
        let size = [
            0.2 + spread(17, 37),
            0.2 + spread(19, 41),
            0.4 + spread(23, 43),
        ];
        let angle = format!(", angle: {:?}", 30.0 + spread(29, 47) * 60.0);
        poses.push((format!("d{k}"), size));
        all.push_str(&decal(&format!("d{k}"), at, turn, size, &angle));
    }
    let m = made(dir.path(), &all);
    let world = World::new(&m.resolved, &m.meshes);
    let mut surfaces = Vec::new();
    for i in 0..m.resolved.items.len() as u32 {
        world.triangles(i, &mut |p, _, _, _| surfaces.push(p));
    }
    let mut cut = 0;
    for (index, item) in m.resolved.items.iter().enumerate() {
        let Some((_, size)) = poses.iter().find(|(name, _)| *name == item.name) else {
            continue;
        };
        let found = products::cut_one(&world, index as u32, &[]).unwrap();
        let to_local = item.matrix.inverse();
        for tri in found.mesh.indices.chunks(3) {
            let p: [Vec3; 3] = std::array::from_fn(|k| {
                let v = found.mesh.positions[tri[k] as usize];
                Vec3::new(v[0], v[1], v[2])
            });
            for v in p {
                let l = to_local.transform_point(v);
                for (l, side) in [l.x, l.y, l.z].into_iter().zip(size) {
                    assert!(l.abs() <= side * 0.5 + 2e-3, "{}: {l} of {side}", item.name);
                }
            }
            assert!(
                surfaces
                    .iter()
                    .any(|&t| p.iter().all(|&v| on_triangle(v, t, 2e-3))),
                "{}: {p:?} is in no receiver",
                item.name
            );
            cut += 1;
        }
    }
    assert!(cut > 100, "the property was hardly asked: {cut}");
}

fn hash_of(m: &Made) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for model in decals(&m.out) {
        for &b in &model.tmdl {
            h = (h ^ b as u64).wrapping_mul(0x0100_0000_01b3);
        }
    }
    h
}

/// The cut's bytes are pinned: another machine, thread or build that rounds
/// otherwise fails here. Change the number only when the cut is meant to
/// change (and `PRODUCTS_VERSION` with it).
#[test]
fn the_cut_is_the_same_bytes_everywhere() {
    let dir = project();
    let scene = format!("{ROOM}{}", corner());
    let here = hash_of(&made(dir.path(), &scene));
    let there = std::thread::scope(|s| {
        let runs = [(); 2].map(|()| s.spawn(|| hash_of(&made(dir.path(), &scene))));
        runs.map(|r| r.join().unwrap())
    });
    assert_eq!(there, [here; 2]);
    assert_eq!(here, 0x2604_61e1_f5df_e5f2, "{here:#018x}");
}

#[test]
fn moving_the_wall_moves_the_cut() {
    let dir = project();
    let mark = decal("mark", [2.0, 2.0, 0.0], [0.0, 0.0], [0.5, 0.5, 0.6], "");
    let front = |scene: &str| {
        let m = made(dir.path(), &format!("{scene}{mark}"));
        assert_eq!(said(&m), [""; 0]);
        let mesh = placed(&m, decals(&m.out)[0]);
        let z: BTreeSet<u32> = mesh.positions.iter().map(|p| p[2].to_bits()).collect();
        (m.out.key, z)
    };
    let (key, z) = front(ROOM);
    assert_eq!(z, [0.0f32.to_bits()].into());
    let (moved_key, moved) = front(&ROOM.replace("1.5, -0.1)", "1.5, 0.0)"));
    assert_ne!(key, moved_key);
    assert_eq!(moved, [0.1f32.to_bits()].into());
}

#[test]
fn a_hundred_decals_one_sheet_few_draws() {
    let dir = project();
    let mut all = String::from(ROOM);
    for k in 0..100 {
        let at = [
            0.2 + (k % 20) as f32 * 0.18,
            1.3 + (k / 20) as f32 * 0.3,
            0.0,
        ];
        all.push_str(&decal(
            &format!("d{k}"),
            at,
            [0.0, 0.0],
            [0.15, 0.2, 0.1],
            "",
        ));
    }
    let mut m = made(dir.path(), &all);
    assert_eq!(said(&m), [""; 0]);
    assert_eq!(decals(&m.out).len(), 1);
    assert_eq!(decals(&m.out)[0].from, 100);
    assert_eq!(m.out.nodes.len(), 1);
    assert!(decals(&m.out)[0].tris >= 200);
    // The projectors leave the scene, the mesh comes in.
    let walls = 3;
    products::apply(&mut m.resolved, &m.out);
    assert_eq!(m.resolved.items.len(), walls + 1);
}

#[test]
fn a_fade_takes_only_the_ends_of_the_depth() {
    let dir = project();
    // At 45 degrees to the wall, which crosses the box's whole depth (0.3):
    // its cut corners are all on the two ends.
    let slant = decal(
        "slant",
        [2.0, 2.0, 0.0],
        [0.0, 45.0],
        [1.0, 0.5, 0.3],
        ", fade: 0.1",
    );
    let m = made(dir.path(), &format!("{ROOM}{slant}"));
    assert_eq!(said(&m), [""; 0]);
    let mesh = placed(&m, decals(&m.out)[0]);
    let depth = |i: u32| (mesh.positions[i as usize][0] - 2.0) * std::f32::consts::FRAC_1_SQRT_2;
    let mut whole = 0;
    for i in 0..mesh.positions.len() as u32 {
        let want = ((0.15 - depth(i).abs()) / 0.03).clamp(0.0, 1.0) * 255.0;
        let alpha = mesh.colors[i as usize][3];
        assert!(
            (alpha as f32 - want).abs() <= 2.0,
            "{alpha} at {}",
            depth(i)
        );
        whole += (alpha == 255) as usize;
    }
    assert!(whole >= 4, "the middle is whole: {whole}");
    // No triangle reaches across a bend, where its alpha would not be linear.
    for t in mesh.indices.chunks(3) {
        let z: Vec<f32> = t.iter().map(|&i| depth(i)).collect();
        for bend in [-0.12, 0.12] {
            let under = z.iter().any(|&z| z < bend - 1e-3);
            let over = z.iter().any(|&z| z > bend + 1e-3);
            assert!(!(under && over), "{z:?} across {bend}");
        }
    }
}

#[test]
fn a_baked_scene_keeps_the_order_of_its_decals() {
    let dir = project();
    let at = [2.0, 2.0, 0.0];
    let under = decal("under", at, [0.0, 0.0], [0.5, 0.5, 0.6], ", order: -3");
    let over = decal("over", at, [0.0, 0.0], [0.4, 0.4, 0.6], ", order: 5");
    let entities = format!("{ROOM}{under}{over}");
    let mut m = made(dir.path(), &entities);
    assert_eq!(said(&m), [""; 0]);
    let mut want: Vec<(i8, u8)> = m
        .out
        .nodes
        .iter()
        .map(|n| (n.params.flags.order(), n.params.flags.0))
        .collect();
    want.sort();
    assert_eq!([want[0].0, want[1].0], [-3, 5]);

    let scene = format!("(version: 18, name: \"s\", entities: [{entities}])");
    let scene = Scene::from_ron(&scene).unwrap();
    products::apply(&mut m.resolved, &m.out);
    let (blob, warnings) = trino_scene::bake::to_tscn_of(&scene, &m.resolved, &m.out.chunks);
    assert_eq!(warnings, [""; 0]);
    let baked = trino_core::scene::BakedScene::parse(blob.leak()).unwrap();
    let mut got: Vec<(i8, u8)> = baked
        .nodes()
        .filter(|n| n.params.flags.decal())
        .map(|n| (n.params.flags.order(), n.params.flags.0))
        .collect();
    got.sort();
    assert_eq!(got, want);
}

/// A projector leaves the scene, so every item after it moves down: a door
/// still names its portal, and a painted mask its node, with a part the
/// platform leaves out between them.
#[test]
fn a_door_after_a_decal_is_still_its_portal() {
    let dir = project();
    let at = |x: f32, y: f32, z: f32| {
        format!(
            "transform: (pos: ({x:?}, {y:?}, {z:?}), rot: (0.0, 0.0, 0.0), \
             scale: (1.0, 1.0, 1.0))"
        )
    };
    let (room, _) = painted_room(dir.path());
    let entities = format!(
        "(name: \"street\", {}, vis: Some(Cell(size: (1.0, 1.0, 1.0), exterior: true))),
         (name: \"ghost\", {}, model: Some((path: \"models/post\")),
             platforms: (pc: Some((disabled: true)))),
         {}{room}
         (name: \"hall\", {}, vis: Some(Cell(size: (4.0, 3.0, 4.0)))),
         (name: \"front\", {}, vis: Some(Portal(size: (1.2, 2.0, 0.2), a: \"hall\",
             b: \"street\", open: false))),",
        at(0.0, 40.0, 0.0),
        at(5.0, 0.0, 5.0),
        corner(),
        at(20.0, 1.5, 0.0),
        at(20.0, 1.0, 2.0),
    );
    let mut m = made(dir.path(), &entities);
    assert_eq!(said(&m), [""; 0]);
    assert_eq!(decals(&m.out).len(), 1);
    let chunks = products::apply_chunked(&mut m.resolved, &m.out);
    assert!(m.resolved.items.iter().all(|i| i.name != "ghost"));
    let [door] = m.resolved.doors[..] else {
        panic!("one door: {:?}", m.resolved.doors);
    };
    assert_eq!(m.resolved.items[door.item as usize].name, "front");

    let scene = format!("(version: 18, name: \"s\", entities: [{entities}])");
    let scene = Scene::from_ron(&scene).unwrap();
    let (blob, warnings) = trino_scene::bake::to_tscn_of(&scene, &m.resolved, &chunks);
    assert_eq!(warnings, [""; 0]);
    let baked = trino_core::scene::BakedScene::parse(blob.leak()).unwrap();
    let [door] = baked.doors().collect::<Vec<_>>()[..] else {
        panic!("one baked door");
    };
    assert_eq!(baked.node(door.item as usize).name, "front");
    let painted = baked.nodes().filter(|n| n.mask.is_some());
    assert_eq!(painted.map(|n| n.name).collect::<Vec<_>>(), ["side"]);
}

#[test]
fn a_decal_is_in_the_cell_of_what_it_lies_on() {
    let dir = project();
    let cell = |name: &str, inside: &str| {
        format!(
            "(name: \"{name}\", vis: Some(Cell(size: (10.0, 10.0, 10.0))), \
             children: [{inside}]),\n"
        )
    };
    let cell_of = |m: &Made, name: &str| {
        let found = m.resolved.items.iter().find(|i| i.name.ends_with(name));
        found.unwrap().cell
    };
    let cells = |m: &Made| {
        let nodes = m.out.nodes.iter().map(|n| n.cell);
        nodes.collect::<BTreeSet<u8>>()
    };
    let warned = |m: &Made| {
        let warnings = m.out.warnings.iter();
        warnings.map(|w| w.message.clone()).collect::<Vec<_>>()
    };
    let mark = decal("mark", [2.0, 2.0, 0.0], [0.0, 0.0], [0.5, 0.5, 0.6], "");

    // Outside every cell, as a drop in the editor leaves it: the mesh goes
    // with the wall, and is culled and loaded with it.
    let room = cell("room", ROOM);
    let m = made(dir.path(), &format!("{room}{mark}"));
    assert_eq!(said(&m), [""; 0]);
    assert_ne!(cell_of(&m, "wall"), trino_core::NO_CELL);
    assert_eq!(cells(&m), [cell_of(&m, "wall")].into());
    assert_eq!(warned(&m), [""; 0]);

    // In another cell than the wall: the same, and said.
    let away = cell("away", &mark);
    let m = made(dir.path(), &format!("{room}{away}"));
    assert_eq!(said(&m), [""; 0]);
    assert_eq!(cells(&m), [cell_of(&m, "wall")].into());
    let [warning] = &warned(&m)[..] else {
        panic!("{:?}", warned(&m));
    };
    assert!(
        warning.contains("cell `room`, outside its own cell `away`"),
        "{warning}"
    );

    // Over a wall of a cell and one of none: a mesh for each.
    let (front, rest) = ROOM.split_once("(name: \"side\"").unwrap();
    let scene = format!("{}(name: \"side\"{rest}{}", cell("room", front), corner());
    let m = made(dir.path(), &scene);
    assert_eq!(said(&m), [""; 0]);
    assert_eq!(cells(&m), [cell_of(&m, "wall"), trino_core::NO_CELL].into());
    let tris: u32 = decals(&m.out).iter().map(|d| d.tris).sum();
    let whole = made(dir.path(), &format!("{ROOM}{}", corner()));
    assert_eq!(tris, decals(&whole.out)[0].tris);
}

/// A product is named by its cell: a room that is outdoors or turned is a
/// cell like any other, and two cells may have one name or be called `out`.
#[test]
fn a_mark_in_each_cell_makes_its_own_product() {
    let dir = project();
    // A wall with a mark on it, `x` meters along.
    let marked = |n: usize, x: f32| {
        let wall = format!(
            "(name: \"wall{n}\", static: true, transform: (pos: ({x:?}, 1.5, -0.1), \
             rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), \
             model: Some((path: \"models/wall\"))),\n"
        );
        let mark = decal(
            &format!("mark{n}"),
            [x, 2.0, 0.0],
            [0.0, 0.0],
            [0.5, 0.5, 0.6],
            "",
        );
        format!("{wall}{mark}")
    };
    let cell = |name: &str, turn: f32, more: &str, inside: String| {
        format!(
            "(name: \"{name}\", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, {turn:?}, 0.0), \
             scale: (1.0, 1.0, 1.0)), vis: Some(Cell(size: (9.0, 9.0, 9.0){more})), \
             children: [{inside}]),\n"
        )
    };
    let products = |scene: &[String]| {
        let m = made(dir.path(), &scene.concat());
        assert_eq!(said(&m), [""; 0]);
        let made = decals(&m.out);
        let names: BTreeSet<&str> = made.iter().map(|d| d.name.as_str()).collect();
        (made.len(), names.len())
    };
    // A turned room and no cell.
    assert_eq!(
        products(&[cell("hall", 30.0, "", marked(0, 0.0)), marked(1, 20.0)]),
        (2, 2)
    );
    // With an exterior, what is under no cell is in it: its mark joins the
    // yard's. The two halls and the cell called `out` keep their own.
    let scene = [
        cell("yard", 0.0, ", exterior: true", marked(0, 0.0)),
        cell("hall", 30.0, "", marked(1, 20.0)),
        cell("hall", 0.0, "", marked(2, 40.0)),
        cell("out", 0.0, "", marked(3, 60.0)),
        marked(4, 80.0),
    ];
    assert_eq!(products(&scene), (4, 4));
}

#[test]
fn a_receiver_with_levels_of_detail_is_said() {
    let dir = project();
    let mark = decal("mark", [2.0, 2.0, 0.0], [0.0, 0.0], [0.5, 0.5, 0.6], "");
    let levelled = ROOM.replace(
        "model: Some((path: \"models/wall\"))",
        "model: Some((path: \"models/wall\", lod: [(path: None, distance: 40.0)]))",
    );
    let m = made(dir.path(), &format!("{levelled}{mark}"));
    assert_eq!(said(&m), [""; 0]);
    assert_eq!(decals(&m.out).len(), 1);
    let [warning] = &m.out.warnings[..] else {
        panic!("{:?}", m.out.warnings);
    };
    assert!(
        warning
            .message
            .starts_with("mark: `wall` has levels of detail"),
        "{}",
        warning.message
    );
}

/// A world drawn at 1/64: its decals are thousandths of a unit, and are
/// neither welded to a point nor dropped as slivers.
#[test]
fn a_decal_of_a_small_world_is_cut() {
    let dir = project();
    let mark = decal(
        "mark",
        [2.0, 2.0, 0.0],
        [0.0, 0.0],
        [0.002, 0.002, 0.01],
        "",
    );
    let m = made(dir.path(), &format!("{ROOM}{mark}"));
    assert_eq!(said(&m), [""; 0]);
    let mesh = placed(&m, decals(&m.out)[0]);
    assert!(mesh.positions.len() >= 4 && mesh.indices.len() >= 6);
}

#[test]
fn one_decal_goes_around_a_corner_and_over_a_sill() {
    let dir = project();
    // The sill reaches into the corner, under the mark.
    let room = ROOM.replace("pos: (1.4, 1.0, 0.1)", "pos: (0.4, 1.0, 0.1)");
    let mark = decal(
        "mark",
        [0.35, 1.15, 0.35],
        [-30.0, 45.0],
        [1.0, 0.8, 1.4],
        ", angle: 75.0",
    );
    let m = made(dir.path(), &format!("{room}{mark}"));
    assert_eq!(said(&m), [""; 0]);
    let [model] = decals(&m.out)[..] else {
        panic!("one mesh: {:?}", m.out.models.len());
    };
    let mesh = placed(&m, model);
    // The x of the vertices facing `axis` where `at` says.
    let across = |axis: usize, at: &dyn Fn([f32; 3]) -> bool| {
        (0..mesh.positions.len())
            .filter(|&i| mesh.normals[i][axis] > 0.9 && at(mesh.positions[i]))
            .map(|i| (mesh.positions[i][0] * 1024.0).round() as i32)
            .collect::<BTreeSet<_>>()
    };
    let wall = across(2, &|p| p[2].abs() < 1e-3);
    let side = across(0, &|p| p[0].abs() < 1e-3);
    let top = across(1, &|p| (p[1] - 1.05).abs() < 1e-3);
    let front = across(2, &|p| (p[2] - 0.2).abs() < 1e-3);
    assert!(!wall.is_empty() && !side.is_empty() && !top.is_empty() && !front.is_empty());
    // No gap at the sill's edge: its top and its front end at the same
    // points there.
    let edge = |axis: usize| {
        across(axis, &|p| {
            (p[1] - 1.05).abs() < 1e-3 && (p[2] - 0.2).abs() < 1e-3
        })
    };
    let ends = |s: &BTreeSet<i32>| (s.first().copied(), s.last().copied());
    assert!(edge(1).len() >= 2, "{:?}", edge(1));
    assert_eq!(ends(&edge(1)), ends(&edge(2)));
    // And none in the corner: the wall and the side share its points.
    let corner = |axis: usize| {
        let of = (0..mesh.positions.len()).filter(|&i| {
            let p = mesh.positions[i];
            mesh.normals[i][axis] > 0.9 && p[0].abs() < 1e-3 && p[2].abs() < 1e-3
        });
        let y = of.map(|i| (mesh.positions[i][1] * 1024.0).round() as i32);
        y.collect::<BTreeSet<_>>()
    };
    assert_eq!(ends(&corner(2)), ends(&corner(0)));
    assert!(corner(2).len() >= 2);
}

/// A triangle's winding agrees with its normals: it faces out, as its
/// receiver does.
fn faces_out(mesh: &MeshData) {
    let at = |i: u32| {
        let p = mesh.positions[i as usize];
        Vec3::new(p[0], p[1], p[2])
    };
    for t in mesh.indices.chunks(3) {
        let n = mesh.normals[t[0] as usize];
        let face = (at(t[1]) - at(t[0])).cross(at(t[2]) - at(t[0]));
        assert!(face.dot(Vec3::new(n[0], n[1], n[2])) > 0.0, "{t:?}");
    }
}

#[test]
fn a_decal_on_a_scaled_or_mirrored_wall_faces_out() {
    let dir = project();
    let mark = decal("mark", [2.5, 2.0, 0.0], [0.0, 0.0], [0.5, 0.5, 0.6], "");
    for scale in ["(2.0, 1.0, 1.0)", "(-1.0, 1.0, 1.0)", "(1.5, 2.0, 1.0)"] {
        let room = ROOM.replacen("scale: (1.0, 1.0, 1.0)", &format!("scale: {scale}"), 1);
        let m = made(dir.path(), &format!("{room}{mark}"));
        assert_eq!(said(&m), [""; 0], "{scale}");
        let mesh = placed(&m, decals(&m.out)[0]);
        faces_out(&mesh);
        for (p, n) in mesh.positions.iter().zip(&mesh.normals) {
            assert!(p[2].abs() < 1e-3 && n[2] > 0.99, "{scale}: {p:?} {n:?}");
        }
        let x = mesh.positions.iter().map(|p| p[0]);
        let (lo, hi) = (
            x.clone().fold(f32::MAX, f32::min),
            x.fold(f32::MIN, f32::max),
        );
        assert!(
            (lo - 2.25).abs() < 1e-3 && (hi - 2.75).abs() < 1e-3,
            "{lo} {hi}"
        );
    }
}

#[test]
fn a_decal_of_a_prefab_is_cut_at_every_instance() {
    let dir = project();
    let mark = decal("mark", [2.0, 2.0, 0.0], [0.0, 0.0], [0.5, 0.5, 0.6], "");
    write(
        dir.path(),
        "prefabs/bay.prefab.ron",
        &format!("(version: 15, root: (name: \"bay\", children: [{ROOM}{mark}]))"),
    );
    let bay = |name: &str, z: f32| {
        format!(
            "(name: \"{name}\", static: true, transform: (pos: (0.0, 0.0, {z:?}), \
             rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), \
             prefab: Some((path: \"prefabs/bay\"))),\n"
        )
    };
    let m = made(dir.path(), &format!("{}{}", bay("a", 0.0), bay("b", 20.0)));
    assert_eq!(said(&m), [""; 0]);
    // One material, one cell: one mesh of both.
    let [model] = decals(&m.out)[..] else {
        panic!("one mesh: {:?}", m.out.models.len());
    };
    assert_eq!(model.from, 2);
    let mesh = placed(&m, model);
    let mut z: Vec<i32> = mesh.positions.iter().map(|p| p[2].round() as i32).collect();
    z.sort();
    z.dedup();
    assert_eq!(z, [0, 20]);
}

#[test]
fn a_decal_lands_only_where_it_is_asked() {
    let dir = project();
    let at = [2.0, 2.0, 0.0];
    let flat = |rest: &str| decal("mark", at, [0.0, 0.0], [0.5, 0.5, 0.6], rest);
    let brick = made(dir.path(), &format!("{ROOM}{}", flat(", on: [\"brick\"]")));
    assert_eq!(said(&brick), [""; 0]);
    assert_eq!(decals(&brick.out).len(), 1);
    // The default collision layer is `world`; the wall has no collider.
    let other = made(dir.path(), &format!("{ROOM}{}", flat(", on: [\"wood\"]")));
    assert_eq!(said(&other), ["mark: the decal touches nothing"]);
    let solid = ROOM.replace(
        "model: Some((path: \"models/wall\"))",
        "model: Some((path: \"models/wall\")), \
         collider: Some((shape: Box(size: (4.0, 4.0, 0.2))))",
    );
    let world = made(dir.path(), &format!("{solid}{}", flat(", on: [\"world\"]")));
    assert_eq!(said(&world), [""; 0]);
}

#[test]
fn what_a_decal_cannot_do_is_said() {
    let dir = project();
    let far = decal("far", [9.0, 9.0, 9.0], [0.0, 0.0], [0.5, 0.5, 0.5], "");
    let m = made(dir.path(), &format!("{ROOM}{far}"));
    assert_eq!(said(&m), ["far: the decal touches nothing"]);
    assert!(m.out.nodes.is_empty());

    let mark = decal("mark", [2.0, 2.0, 0.0], [0.0, 0.0], [0.5, 0.5, 0.6], "");
    let loose = ROOM.replace("name: \"wall\", static: true,", "name: \"wall\",");
    let m = made(dir.path(), &format!("{loose}{mark}"));
    assert_eq!(
        said(&m),
        [
            "mark: the decal would lie on `wall`, which is not `static` (make it static, or \
          narrow the decal with `on`)"
        ]
    );

    // A loose thing beside a static wall is skipped: said, never refused.
    let crate_ = "(name: \"crate\", transform: (pos: (2.0, 2.0, 0.1), rot: (0.0, 0.0, 0.0), \
                  scale: (1.0, 1.0, 1.0)), model: Some((path: \"models/post\"))),";
    let m = made(dir.path(), &format!("{ROOM}{crate_}{mark}"));
    assert_eq!(said(&m), [""; 0]);
    assert_eq!(decals(&m.out).len(), 1);
    let [warning] = &m.out.warnings[..] else {
        panic!("{:?}", m.out.warnings);
    };
    assert_eq!(
        warning.message,
        "mark: `crate` is not `static`: the decal skips it"
    );

    // 48 posts: 96 triangles, past the N64's 64 and within the PC's 256.
    let mut posts = String::new();
    for k in 0..48 {
        let (x, y) = ((k % 8) as f32 * 0.1, (k / 8) as f32 * 0.1);
        posts.push_str(&format!(
            "(name: \"p{k}\", static: true, transform: (pos: ({x:?}, {y:?}, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), \
             model: Some((path: \"models/post\"))),\n"
        ));
    }
    let big = decal("big", [0.35, 0.25, 0.05], [0.0, 0.0], [1.0, 1.0, 0.2], "");
    let scene = format!("{posts}{big}");
    assert_eq!(said(&made(dir.path(), &scene)), [""; 0]);
    assert_eq!(
        said(&made_for(dir.path(), &scene, Target::N64)),
        ["big: the decal cuts 96 triangles (at most 64): make its box smaller"]
    );
}

#[test]
fn a_burned_decal_colors_the_receivers_and_makes_no_mesh() {
    let dir = project();
    // On the side's two lower front corners: the box holds vertices.
    let mark = "(name: \"mark\", static: true, transform: (pos: (0.0, 0.0, 2.0), \
                rot: (0.0, 90.0, 0.0), scale: (1.0, 1.0, 1.0)), decal: Some((material: \"materials/red\", \
                size: (5.0, 0.5, 0.4))), platforms: (n64: Some((decal: Some(Burn))))),";
    let scene = format!("{ROOM}{mark}");
    let pc = made(dir.path(), &scene);
    assert_eq!(said(&pc), [""; 0]);
    assert_eq!(decals(&pc.out).len(), 1);

    let n64 = made_for(dir.path(), &scene, Target::N64);
    assert_eq!(said(&n64), [""; 0]);
    assert!(decals(&n64.out).is_empty() && n64.out.nodes.is_empty());
    let copies: BTreeMap<u32, &GenModel> = n64
        .out
        .edits
        .iter()
        .filter_map(|(i, e)| match e {
            Edit::Model { model, .. } => Some((*i, &n64.out.models[*model])),
            _ => None,
        })
        .collect();
    let [(item, copy)] = copies.into_iter().collect::<Vec<_>>()[..] else {
        panic!("the side alone");
    };
    assert_eq!(n64.resolved.items[item as usize].name, "side");
    assert_eq!(copy.kind, Kind::Paint);
    let mesh = MeshData::from_tmdl(&copy.tmdl).unwrap();
    let red = mesh.colors.iter().filter(|c| c[0] > 0 && c[1] == 0).count();
    assert_eq!(red, 2, "the corners in the box, and no other");
    // The texture is in the key: another picture, other colors.
    let file = std::fs::File::create(dir.path().join("assets/shared/red.png")).unwrap();
    let mut png = png::Encoder::new(file, 1, 1);
    png.set_color(png::ColorType::Rgba);
    png.set_depth(png::BitDepth::Eight);
    let mut png = png.write_header().unwrap();
    png.write_image_data(&[0, 255, 0, 255]).unwrap();
    png.finish().unwrap();
    assert_ne!(
        n64.out.key,
        made_for(dir.path(), &scene, Target::N64).out.key
    );
}

/// The colors of the one copy a console draws instead of the side's model.
fn side_copy(m: &Made) -> Vec<[u8; 4]> {
    let copies: Vec<&GenModel> = (m.out.edits.iter())
        .filter_map(|(i, e)| match e {
            Edit::Model { model, .. } if m.resolved.items[*i as usize].name == "side" => {
                Some(&m.out.models[*model])
            }
            _ => None,
        })
        .collect();
    let [copy] = copies[..] else {
        panic!("one copy of the side, not {}", copies.len());
    };
    MeshData::from_tmdl(&copy.tmdl).unwrap().colors
}

/// `ROOM` with the side painted all over, and the side's colors unpainted.
fn painted_room(root: &Path) -> (String, Vec<[u8; 4]>) {
    let model = root.join("assets/shared/side.prim.ron");
    let tmdl = bake_model(&model, &ModelOptions::default()).unwrap();
    let mesh = PaintMesh::from_tmdl(&tmdl).unwrap();
    let mut paint = Paint::new(&mesh);
    let dirt = Texel {
        value: 128,
        cover: 255,
    };
    let all = Where::parse("y > -100.0").unwrap();
    assert!(fill(&mut paint, &mesh, Channel::Dirt, dirt, Some(&all)) > 0);
    std::fs::create_dir_all(root.join("paint")).unwrap();
    std::fs::write(root.join("paint/side.tpnt"), paint.write()).unwrap();
    let side = "model: Some((path: \"models/side\"))";
    let room = ROOM.replace(side, &format!("paint: Some(\"paint/side\"), {side}"));
    assert_ne!(room, ROOM);
    (room, MeshData::from_tmdl(&tmdl).unwrap().colors)
}

/// Issues #372 and #373: a burn's copy is what the paint goes over.
#[test]
fn a_model_with_a_burn_and_paint_shows_both_on_a_console() {
    let dir = project();
    let (room, plain) = painted_room(dir.path());
    let mark = "(name: \"mark\", static: true, transform: (pos: (0.0, 0.0, 2.0), \
                rot: (0.0, 90.0, 0.0), scale: (1.0, 1.0, 1.0)), decal: Some((material: \"materials/red\", \
                size: (5.0, 0.5, 0.4))), platforms: (n64: Some((decal: Some(Burn))))),";
    let of = |entities: String| {
        let m = made_for(dir.path(), &entities, Target::N64);
        assert_eq!(said(&m), [""; 0]);
        side_copy(&m)
    };
    let burned = of(format!("{ROOM}{mark}"));
    let painted = of(room.clone());
    let both = of(format!("{room}{mark}"));
    let marked: Vec<usize> = (0..plain.len())
        .filter(|&v| burned[v] != plain[v])
        .collect();
    assert_eq!(marked.len(), 2);
    for v in 0..plain.len() {
        if marked.contains(&v) {
            assert_ne!(both[v], burned[v], "vertex {v}: no paint over the burn");
            assert_ne!(both[v], painted[v], "vertex {v}: no burn under the paint");
        } else {
            assert_eq!(both[v], painted[v], "vertex {v}");
        }
    }
}

/// On the PC a painted model keeps its mesh and draws a mask: a decal on it
/// is the same mesh at the same place, and draws none.
#[test]
fn a_decal_over_a_painted_model_takes_no_mask() {
    let dir = project();
    let (room, _) = painted_room(dir.path());
    let mark = decal("mark", [0.0, 1.5, 2.0], [0.0, 90.0], [1.0, 1.0, 0.4], "");
    let plain = made(dir.path(), &format!("{ROOM}{mark}"));
    let painted = made(dir.path(), &format!("{room}{mark}"));
    assert_eq!(said(&painted), [""; 0]);
    let cut = |m: &Made| -> Vec<(Vec<u8>, [[f32; 4]; 3])> {
        (m.out.nodes.iter())
            .filter_map(|n| Some((m.out.models[n.model?].tmdl.clone(), n.matrix.m)))
            .collect()
    };
    assert!(!cut(&painted).is_empty());
    assert_eq!(cut(&painted), cut(&plain));

    let mut resolved = painted.resolved.clone();
    let masks = products::apply_with_masks(&mut resolved, &painted.out);
    assert_eq!(masks.len(), resolved.items.len());
    // (The nodes are the last items: the projector itself is dropped.)
    let decals = masks.len() - painted.out.nodes.len();
    let side = resolved
        .items
        .iter()
        .position(|i| i.name == "side")
        .unwrap();
    assert!(masks[side].is_some(), "the side is painted");
    assert!(masks[decals..].iter().all(Option::is_none));
}

/// A burn leaves a surface whose vertex colors weigh its layers, and says so.
/// (On a console no layers are drawn, and the colors are a look.)
#[test]
fn a_burn_leaves_layer_weights_alone() {
    let dir = project();
    write(
        dir.path(),
        "assets/materials/weighted.material.ron",
        "(version: 1, texture: Some(\"sprites/red\"), layers: (mask: \"sprites/red\", \
         vertex_weights: true, slots: [(texture: \"sprites/red\")]))",
    );
    let mark = "(name: \"mark\", static: true, transform: (pos: (0.0, 0.0, 2.0), \
                rot: (0.0, 90.0, 0.0), scale: (1.0, 1.0, 1.0)), decal: Some((material: \"materials/red\", \
                size: (5.0, 0.5, 0.4))), platforms: (web: Some((decal: Some(Burn))))),";
    let side = "model: Some((path: \"models/side\"";
    let room = ROOM.replace(
        side,
        &format!("{side}, material: Some(\"materials/weighted\")"),
    );
    assert_ne!(room, ROOM);
    let m = made_for(dir.path(), &format!("{room}{mark}"), Target::Web);
    // (A warning, not a problem: the scene bakes.)
    assert_eq!(said(&m), [""; 0]);
    // (The one edit drops the projector.)
    let colored = |(_, e): &(u32, Edit)| matches!(e, Edit::Model { .. });
    assert!(!m.out.edits.iter().any(colored), "the side's colors stay");
    assert!(
        (m.out.warnings.iter()).any(|w| w.message.contains("`side` blends layers")),
        "{:?}",
        m.out.warnings
    );
}

/// A burn colors the full mesh alone, and says so of a receiver with levels.
#[test]
fn a_burn_on_a_receiver_with_levels_of_detail_is_said() {
    let dir = project();
    let mark = "(name: \"mark\", static: true, transform: (pos: (0.0, 0.0, 2.0), \
                rot: (0.0, 90.0, 0.0), scale: (1.0, 1.0, 1.0)), decal: Some((material: \"materials/red\", \
                size: (5.0, 0.5, 0.4))), platforms: (n64: Some((decal: Some(Burn))))),";
    let levelled = ROOM.replace(
        "model: Some((path: \"models/side\"))",
        "model: Some((path: \"models/side\", lod: [(path: None, distance: 40.0)]))",
    );
    let m = made_for(dir.path(), &format!("{levelled}{mark}"), Target::N64);
    assert_eq!(said(&m), [""; 0]);
    assert!(
        matches!(&m.out.warnings[..], [w] if w.message.starts_with("mark: `side` has levels of detail: the burn")),
        "{:?}",
        m.out.warnings
    );
}

/// The Web takes the PC's override of a picture, as its bake does.
#[test]
fn a_burn_on_the_web_reads_the_picture_the_web_bakes() {
    let dir = project();
    std::fs::create_dir_all(dir.path().join("assets/pc")).unwrap();
    let file = std::fs::File::create(dir.path().join("assets/pc/red.png")).unwrap();
    let mut png = png::Encoder::new(file, 1, 1);
    png.set_color(png::ColorType::Rgba);
    png.set_depth(png::BitDepth::Eight);
    let mut png = png.write_header().unwrap();
    png.write_image_data(&[0, 255, 0, 255]).unwrap();
    png.finish().unwrap();
    let mark = "(name: \"mark\", static: true, transform: (pos: (0.0, 0.0, 2.0), \
                rot: (0.0, 90.0, 0.0), scale: (1.0, 1.0, 1.0)), decal: Some((material: \"materials/red\", \
                size: (5.0, 0.5, 0.4))), platforms: (web: Some((decal: Some(Burn))))),";
    let web = made_for(dir.path(), &format!("{ROOM}{mark}"), Target::Web);
    assert_eq!(said(&web), [""; 0]);
    let copy = web.out.models.iter().find(|m| m.kind == Kind::Paint);
    let mesh = MeshData::from_tmdl(&copy.expect("a painted copy").tmdl).unwrap();
    let of = |color: usize| {
        let burned = mesh
            .colors
            .iter()
            .filter(|c| c[color] > 0 && c[1 - color] == 0);
        burned.count()
    };
    assert_eq!((of(1), of(0)), (2, 0), "green, not red");
}

/// The time ADR 0129 states: 100 decals in a scene of 10,000 entities.
/// `cargo test --release -p trino-asset-pipeline --test decals
/// -- --ignored --nocapture`.
#[test]
#[ignore = "a timing, printed"]
fn cut_time_on_ten_thousand_entities() {
    let dir = project();
    let mut all = String::new();
    // A floor of 9,900 posts, a hundred decals over them.
    for k in 0..9_900 {
        let (x, z) = ((k % 100) as f32 * 0.25, (k / 100) as f32 * 0.25);
        all.push_str(&format!(
            "(name: \"p{k}\", static: true, transform: (pos: ({x:?}, 0.0, {z:?}), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), \
             model: Some((path: \"models/post\"))),\n"
        ));
    }
    for k in 0..100 {
        let (x, z) = ((k % 10) as f32 * 2.5, (k / 10) as f32 * 2.5);
        all.push_str(&decal(
            &format!("d{k}"),
            [x, 0.03, z],
            [-90.0, 0.0],
            [0.6, 0.6, 0.1],
            "",
        ));
    }
    let lib = Library::load(dir.path());
    let scene = format!("(version: 18, name: \"s\", entities: [{all}])");
    let scene = Scene::from_ron(&scene).unwrap();
    let started = std::time::Instant::now();
    let resolved = resolve_for(&scene, &lib, 0.0, Target::Pc);
    let resolving = started.elapsed();
    let assets = dir.path().join("assets");
    let manifest = Arc::new(Manifest::load(&assets.join("manifest.toml")).unwrap());
    let meshes = SourceMeshes::new(&assets, Target::Pc, manifest.clone());
    let req = Request {
        scene: "s",
        target: Target::Pc,
        lib: &lib,
        manifest: &manifest,
        meshes: &meshes,
        stages: Stages::DECALS,
        cancel: None,
    };
    let mut times = Vec::new();
    let mut last = Products::default();
    for _ in 0..4 {
        let started = std::time::Instant::now();
        last = products::generate(&resolved, &req);
        times.push(started.elapsed());
    }
    let started = std::time::Instant::now();
    let world = World::new(&resolved, &meshes);
    let indexing = started.elapsed();
    let first = (resolved.items.len() - 100) as u32;
    let started = std::time::Instant::now();
    let tris: usize = (first..first + 100)
        .map(|i| products::cut_one(&world, i, &[]).map_or(0, |c| c.tris()))
        .sum();
    let cutting = started.elapsed();
    println!(
        "entities {} resolve {resolving:?}; decals stage, first then warm {times:?}; \
         world {indexing:?}; 100 cuts {cutting:?}, {tris} triangles, {} meshes",
        resolved.items.len(),
        last.models.len(),
    );
    assert!(tris > 0);
}

/// The decal's own maps go on its node where surfaces are drawn with them,
/// and stay there through the side file of the bake's record.
#[test]
fn a_decal_carries_its_materials_maps() {
    let dir = project();
    write(
        dir.path(),
        "assets/materials/mark.material.ron",
        "(version: 1, maps: (normal: \"sprites/red\"))",
    );
    let mark = decal("mark", [2.0, 2.0, 0.0], [0.0, 0.0], [0.5, 0.5, 0.6], "");
    let scene = format!("{ROOM}{mark}");
    let pc = made(dir.path(), &scene);
    assert_eq!(said(&pc), [""; 0]);
    let maps = pc.out.nodes[0].surface.expect("the PC draws the maps");
    assert!(!maps.maps.is_none());
    let text = products::save_text(&pc.out).unwrap();
    let again = products::load_saved(&text, &pc.resolved).unwrap();
    assert_eq!(again.nodes, pc.out.nodes);
    let n64 = made_for(dir.path(), &scene, Target::N64);
    assert_eq!(n64.out.nodes[0].surface, None);
}

/// The six starter marks (`assets/trims/decals.trim.ron`): the layout's check
/// passes on every platform, and each sheet has the six marks, clear at the
/// strip's edges, so no decal of a whole strip shows one.
#[test]
fn the_starter_marks_are_a_trim_with_clear_edges() {
    use trino_asset_pipeline::trim::{View, check};
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for platform in [Platform::Pc, Platform::N64, Platform::N3ds, Platform::Web] {
        let report = check(&root, platform, View::default());
        let said = |m: &&String| m.contains("trim `decals`");
        let errors: Vec<_> = report.errors.iter().filter(said).collect();
        assert!(errors.is_empty(), "{platform:?}: {errors:?}");
    }
    let sheet = root.join("assets/shared/sprites/decal_marks.png");
    let file = std::io::BufReader::new(std::fs::File::open(sheet).unwrap());
    let mut reader = png::Decoder::new(file).read_info().unwrap();
    let mut pixels = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut pixels).unwrap();
    let (w, h) = (info.width as usize, info.height as usize);
    assert_eq!((w, h, info.color_type), (1024, 2048, png::ColorType::Rgba));
    let alpha = |x: usize, y: usize| pixels[(y * w + x) * 4 + 3];
    for (y, rows) in [
        (0, 512),
        (512, 384),
        (896, 384),
        (1280, 256),
        (1536, 256),
        (1792, 256),
    ] {
        let marked = (y..y + rows).any(|row| (0..w).any(|x| alpha(x, row) > 128));
        assert!(marked, "no mark in the strip at {y}");
        for row in y..y + rows {
            assert_eq!(
                (alpha(0, row), alpha(w - 1, row)),
                (0, 0),
                "sides, row {row}"
            );
        }
        for x in 0..w {
            assert_eq!(
                (alpha(x, y), alpha(x, y + rows - 1)),
                (0, 0),
                "ends, column {x}"
            );
        }
    }
}

/// The paint wear's edge is a soft shadow: a dark one read as an ink line.
#[test]
fn the_paint_wear_has_no_ink_outline() {
    let sheet = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../assets/shared/sprites/decal_marks.png"
    );
    let decoder = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(sheet).unwrap()));
    let mut reader = decoder.read_info().unwrap();
    let mut data = vec![0; reader.output_buffer_size().unwrap()];
    let info = reader.next_frame(&mut data).unwrap();
    assert_eq!(info.color_type, png::ColorType::Rgba);
    // The wear's strip: the last 256 rows of 2048.
    let from = info.line_size * info.height as usize * 7 / 8;
    let mut light: Vec<u32> = data[from..info.buffer_size()]
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] >= 128)
        .map(|p| (299 * p[0] as u32 + 587 * p[1] as u32 + 114 * p[2] as u32) / 1000)
        .collect();
    light.sort_unstable();
    assert!(light.len() > 10_000, "{}", light.len());
    let dark = light[light.len() / 100];
    assert!(dark >= 95, "1% of the paint is darker than {dark}");
}

/// A mark's texture in a group the scene does not load would draw white in
/// the game: `assets check` and `scene check` say so.
#[test]
fn a_decals_texture_must_be_in_a_group_the_scene_loads() {
    let dir = project();
    let root = dir.path();
    let manifest_file = root.join("assets/manifest.toml");
    let text = std::fs::read_to_string(&manifest_file).unwrap();
    let grouped = "file = \"red.png\"\ngroups = [\"marks\"]\n[groups.marks]\n";
    std::fs::write(
        &manifest_file,
        text.replace("file = \"red.png\"\n", grouped),
    )
    .unwrap();
    let mark = decal("mark", [2.0, 2.0, 0.0], [0.0, 0.0], [0.5, 0.5, 0.6], "")
        .replace("materials/mark", "materials/red");
    let said = |requires: &str| {
        let scene = format!("(version: 18, name: \"s\", {requires}entities: [{ROOM}{mark}])");
        write(root, "scenes/s.scene.ron", &scene);
        let lib = Library::load(root);
        let manifest = Manifest::load(&manifest_file).unwrap();
        let scene = Scene::from_ron(&scene).unwrap();
        let assets = trino_asset_pipeline::groups::scene_problems(&scene, &lib, &manifest);
        let mut check = Checker::new(root, &lib);
        check.scene_file(&root.join("scenes/s.scene.ron"));
        let scene: Vec<String> = check
            .report
            .problems
            .into_iter()
            .map(|p| p.message)
            .filter(|m| m.contains("sprites/red"))
            .collect();
        (assets, scene)
    };
    let (assets, scene) = said("");
    assert!(
        matches!(&assets[..], [m] if m.contains("sprites/red")),
        "{assets:?}"
    );
    assert_eq!(scene, assets);
    assert_eq!(said("requires: [\"boot\", \"marks\"], "), (vec![], vec![]));
}

/// A project with no decals, or with marks that only burn, may load a
/// material's texture group in the game's own code: neither check refuses it.
#[test]
fn a_texture_no_cut_mesh_samples_is_not_the_checks_business() {
    let dir = project();
    let root = dir.path();
    let manifest_file = root.join("assets/manifest.toml");
    let text = std::fs::read_to_string(&manifest_file).unwrap();
    let grouped = "file = \"red.png\"\ngroups = [\"marks\"]\n[groups.marks]\n";
    let text = text.replace("file = \"red.png\"\n", grouped);
    std::fs::write(&manifest_file, text).unwrap();
    let worn = ROOM.replace(
        "path: \"models/wall\"",
        "path: \"models/wall\", material: Some(\"materials/red\")",
    );
    assert_ne!(worn, ROOM);
    let burn = "Some((decal: Some(Burn)))";
    let mark = decal("mark", [2.0, 2.0, 0.0], [0.0, 0.0], [0.5, 0.5, 0.6], "")
        .replace("materials/mark", "materials/red")
        .replace(
            "))),\n",
            &format!(")), platforms: (pc: {burn}, n64: {burn}, n3ds: {burn}, web: {burn})),\n"),
        );
    for entities in [worn, format!("{ROOM}{mark}")] {
        let text = format!("(version: 18, name: \"s\", entities: [{entities}])");
        write(root, "scenes/s.scene.ron", &text);
        let lib = Library::load(root);
        let manifest = Manifest::load(&manifest_file).unwrap();
        let scene = Scene::from_ron(&text).unwrap();
        let assets = trino_asset_pipeline::groups::scene_problems(&scene, &lib, &manifest);
        assert_eq!(assets, [""; 0], "{entities}");
        let mut check = Checker::new(root, &lib);
        check.scene_file(&root.join("scenes/s.scene.ron"));
        let problems = check.report.problems.iter();
        let said: Vec<&String> = problems
            .map(|p| &p.message)
            .filter(|m| m.contains("sprites/red"))
            .collect();
        assert!(said.is_empty(), "{said:?}");
    }
}

/// A project's own game shows no decals or plants of a scene the manifest
/// does not list: `scene check` says so, and of no other scene.
#[test]
fn check_names_an_unlisted_scene_with_decals_or_plants() {
    let dir = project();
    let root = dir.path();
    let manifest = root.join("assets/manifest.toml");
    let listed = std::fs::read_to_string(&manifest).unwrap();
    let listed = format!("{listed}\n[scenes.s]\nfile = \"scenes/s.scene.ron\"\n");
    let mark = decal("mark", [2.0, 2.0, 0.0], [0.0, 0.0], [0.5, 0.5, 0.6], "");
    let lawn = "(name: \"lawn\", foliage: Some((rules: \"foliage/lawn\", \
                area: Box((4.0, 2.0, 4.0))))),";
    let said = |entities: &str| {
        let text = format!("(version: 18, name: \"s\", entities: [{ROOM}{entities}])");
        write(root, "scenes/s.scene.ron", &text);
        let lib = Library::load(root);
        let mut check = Checker::new(root, &lib);
        check.scene_file(&root.join("scenes/s.scene.ron"));
        let warned = check.report.warnings();
        warned
            .filter(|p| p.message.contains("does not list it"))
            .count()
    };
    assert_eq!(said(&mark), 1);
    assert_eq!(said(lawn), 1);
    assert_eq!(said(""), 0);
    std::fs::write(&manifest, listed).unwrap();
    assert_eq!(said(&mark), 0);
    assert_eq!(said(lawn), 0);
}

/// A wall 3,000 km out is past what the weld's grid counts: it is cut without
/// a panic.
#[test]
fn a_mark_far_from_the_origin_does_not_panic() {
    let dir = project();
    for x in [3_000_000.0_f32, -3_000_000.0] {
        let wall = format!(
            "(name: \"wall\", static: true, transform: (pos: ({x:?}, 1.5, -0.1), \
             rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: \"models/wall\"))),"
        );
        let mark = decal("mark", [x, 2.0, 0.0], [0.0, 0.0], [0.5, 0.5, 0.6], "");
        made(dir.path(), &format!("{wall}{mark}"));
    }
}

/// A door's leaf moves, and a mark would stay in the doorway: no decal is cut
/// from it, though it says `static`.
#[test]
fn a_doors_leaf_receives_no_decal() {
    let dir = project();
    let leaf = "(name: \"shut\", static: true, tags: [\"leaf:front\"], \
        transform: (pos: (2.0, 1.5, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), \
        model: Some((path: \"models/wall\"))),";
    // The door it is the leaf of, far from the wall.
    let at = "rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)";
    let door = format!(
        "(name: \"street\", transform: (pos: (0.0, 40.0, 0.0), {at}), \
           vis: Some(Cell(size: (1.0, 1.0, 1.0), exterior: true))),
         (name: \"hall\", transform: (pos: (20.0, 1.5, 0.0), {at}), \
           vis: Some(Cell(size: (4.0, 3.0, 4.0)))),
         (name: \"front\", transform: (pos: (20.0, 1.0, 2.0), {at}), \
           vis: Some(Portal(size: (1.2, 2.0, 0.2), a: \"hall\", b: \"street\", open: false))),"
    );
    let leaf = format!("{door}{leaf}");
    let mark = decal("mark", [2.0, 1.5, 0.1], [0.0, 0.0], [0.5, 0.5, 0.6], "");
    let m = made(dir.path(), &format!("{leaf}{mark}"));
    assert!(
        matches!(said(&m)[..], [p] if p.contains("`shut`, a door's leaf")),
        "{:?}",
        said(&m)
    );
    assert!(decals(&m.out).is_empty());
    // A panel of the leaf moves with it too, though it says `static`.
    let panel = leaf.replace(
        "model: Some((path: \"models/wall\"))),",
        "children: [(name: \"panel\", static: true, model: Some((path: \"models/wall\")))]),",
    );
    assert_ne!(panel, leaf);
    let m = made(dir.path(), &format!("{panel}{mark}"));
    assert!(
        matches!(said(&m)[..], [p] if p.contains("`shut/panel`, a door's leaf")),
        "{:?}",
        said(&m)
    );
    assert!(decals(&m.out).is_empty());
    // With the wall behind it the mark goes on the wall, and says so.
    let m = made(dir.path(), &format!("{ROOM}{leaf}{mark}"));
    assert_eq!(said(&m), [""; 0]);
    assert!(
        m.out.warnings.iter().any(|w| w.message.contains("`shut`")),
        "{:?}",
        m.out.warnings
    );
    assert_eq!(decals(&m.out).len(), 1);
}

/// Another Pillow may write other bytes than the committed sheets, so the
/// marks' generator refuses it.
#[test]
fn the_mark_generator_pins_its_pillow() {
    let script = include_str!("../../../tools/decal_marks.py");
    assert!(script.contains("\nPILLOW = \"12.3.0\"\n"));
    assert!(script.contains("if PIL.__version__ != PILLOW:"));
}

/// A burn's copy, and a paint over it, keep the march's share of a receiver
/// with `relief_edges` (`RLFW`, issue #368): without it the copy marches
/// whole over its strip.
#[test]
fn a_burned_copy_of_a_relieved_wall_keeps_its_march_shares() {
    let dir = project();
    let root = dir.path();
    write(
        root,
        "assets/materials/stone.material.ron",
        "(version: 1, maps: (height: \"sprites/stone_h\", relief_mm: 40))",
    );
    let file = std::fs::File::create(root.join("assets/shared/stone_h.png")).unwrap();
    let mut png = png::Encoder::new(file, 4, 4);
    png.set_color(png::ColorType::Grayscale);
    png.set_depth(png::BitDepth::Eight);
    let mut png = png.write_header().unwrap();
    png.write_image_data(&[0; 16]).unwrap();
    png.finish().unwrap();
    let manifest = root.join("assets/manifest.toml");
    let text = std::fs::read_to_string(&manifest).unwrap().replace(
        "file = \"wall.prim.ron\"\n",
        "file = \"wall.prim.ron\"\n\
         relief_edges = { material = \"materials/stone\", width = 0.2, divisions = 2 }\n",
    );
    let text = format!("{text}[sprites.stone_h]\nfile = \"stone_h.png\"\nkind = \"height\"\n");
    std::fs::write(&manifest, text).unwrap();
    // Over the foot of the wall, where its strip has vertices.
    let mark = "(name: \"mark\", static: true, transform: (pos: (2.0, 0.1, 0.0), rot: (0.0, 0.0, 0.0), \
                scale: (1.0, 1.0, 1.0)), decal: Some((material: \"materials/red\", \
                size: (2.0, 0.5, 0.4))), platforms: (web: Some((decal: Some(Burn))))),";
    let m = made_for(root, &format!("{ROOM}{mark}"), Target::Web);
    assert_eq!(said(&m), [""; 0]);
    let shares = |tmdl: &[u8], what: &str| {
        let mesh = trino_core::Mesh::from_tmdl(tmdl).unwrap();
        assert!(mesh.has_march_weights(), "{what} has no march shares");
        (0..mesh.vertex_count)
            .map(|i| mesh.march_weight(i))
            .collect::<Vec<_>>()
    };
    let source = shares(&m.meshes.tmdl("models/wall").unwrap(), "the source");
    assert!(source.iter().any(|&w| w < 255));
    let copies: Vec<_> = m
        .out
        .models
        .iter()
        .filter(|m| m.kind == Kind::Paint)
        .collect();
    let [copy] = copies.as_slice() else {
        panic!("{} burned copies", copies.len());
    };
    assert_eq!(shares(&copy.tmdl, "the burned copy"), source);
    // The painted masks write colors into such a copy.
    let colors = MeshData::from_tmdl(&copy.tmdl).unwrap().colors;
    let painted = trino_asset_pipeline::paint::recolored(&copy.tmdl, &colors).unwrap();
    assert_eq!(shares(&painted, "the painted copy"), source);
}

/// [`ROOM`] with its `wall` of `materials/deep`, and a mark on it.
fn over_the_wall(mark: &str) -> String {
    let room = ROOM.replacen(
        "path: \"models/wall\"",
        "path: \"models/wall\", material: Some(\"materials/deep\")",
        1,
    );
    format!("{room}{mark}")
}

fn warned(m: &Made) -> Vec<&str> {
    m.out.warnings.iter().map(|w| w.message.as_str()).collect()
}

/// A mark over a wall that marches its one height map takes the wall's
/// coordinates and its march (issue #366), on the platforms that march.
#[test]
fn a_decal_over_a_marched_wall_carries_its_march() {
    let dir = project();
    write(
        dir.path(),
        "assets/materials/deep.material.ron",
        "(version: 1, maps: (height: \"sprites/red\"), parallax: (depth_mm: 40))",
    );
    // (A model keeps its coordinates only when something samples them.)
    let manifest = dir.path().join("assets/manifest.toml");
    let declared = std::fs::read_to_string(&manifest).unwrap().replace(
        "file = \"wall.prim.ron\"\n",
        "file = \"wall.prim.ron\"\ntexture = \"sprites/red\"\n",
    );
    std::fs::write(&manifest, declared).unwrap();
    let text = over_the_wall(&decal(
        "mark",
        [2.0, 2.0, 0.0],
        [0.0, 0.0],
        [0.5, 0.5, 0.6],
        "",
    ));
    for target in [Target::Pc, Target::Web] {
        let m = made_for(dir.path(), &text, target);
        assert_eq!((said(&m), warned(&m)), (vec![], vec![]), "{target:?}");
        let [model] = decals(&m.out)[..] else {
            panic!("one mesh");
        };
        let node = &m.out.nodes[0];
        let surface = node.surface.expect("a surface");
        let parallax = surface.parallax.expect("a march");
        assert!(parallax.is_under() && parallax.depth_mm == 40);
        let red = trino_core::SpriteId::from_path("sprites/red");
        assert_eq!(surface.maps.height, red);
        // The wall's coordinates, corner by corner: its front face is 4 by 3
        // from (0, 0), one picture over it.
        let mesh = placed(&m, model);
        assert_eq!(mesh.uv2.len(), mesh.positions.len());
        assert_eq!(mesh.uvs.len(), mesh.positions.len());
        let wall = MeshData::from_tmdl(&m.meshes.tmdl("models/wall").unwrap()).unwrap();
        let front: Vec<usize> = (0..wall.positions.len())
            .filter(|&i| wall.normals[i][2] > 0.9)
            .collect();
        // (A box's face is flat: its coordinates are affine in the place.)
        let of = |x: f32, y: f32, k: usize| {
            let at = |i: usize| (wall.positions[i], wall.uvs[i][k]);
            let (p0, v0) = at(front[0]);
            let mut v = v0;
            for axis in [0, 1] {
                let other = front
                    .iter()
                    .map(|&i| at(i))
                    .find(|(p, _)| p[axis] != p0[axis] && p[1 - axis] == p0[1 - axis]);
                let (p1, v1) = other.unwrap();
                let here = [x, y][axis];
                v += (v1 - v0) * (here - p0[axis]) / (p1[axis] - p0[axis]);
            }
            v
        };
        for (p, uv) in mesh.positions.iter().zip(&mesh.uv2) {
            let (x, y) = (p[0] - 2.0, p[1] - 1.5);
            for k in 0..2 {
                assert!((uv[k] - of(x, y, k)).abs() < 1e-4, "{p:?} {uv:?}");
            }
        }
    }
    // A console draws the wall flat: no march, and the bytes of a plain mark.
    let m = made_for(dir.path(), &text, Target::N64);
    assert_eq!(warned(&m), [""; 0]);
    assert!(m.out.nodes[0].surface.is_none());
    assert!(
        MeshData::from_tmdl(&decals(&m.out)[0].tmdl)
            .unwrap()
            .uv2
            .is_empty()
    );
}

/// What a decal cannot march, `scene check` says: an unlit material, and a
/// height that is layers'.
#[test]
fn a_decal_over_a_parallax_it_does_not_march_is_said() {
    let dir = project();
    write(
        dir.path(),
        "assets/materials/deep.material.ron",
        "(version: 1, maps: (height: \"sprites/red\"), parallax: (depth_mm: 40))",
    );
    write(
        dir.path(),
        "assets/materials/mark.material.ron",
        "(version: 1, shading: Unlit)",
    );
    let text = over_the_wall(&decal(
        "mark",
        [2.0, 2.0, 0.0],
        [0.0, 0.0],
        [0.5, 0.5, 0.6],
        "",
    ));
    let m = made(dir.path(), &text);
    assert_eq!(said(&m), [""; 0]);
    let [warning] = warned(&m)[..] else {
        panic!("{:?}", warned(&m));
    };
    assert!(
        warning.starts_with("mark: `wall` has a parallax the decal does not march"),
        "{warning}"
    );
    assert!(
        MeshData::from_tmdl(&decals(&m.out)[0].tmdl)
            .unwrap()
            .uv2
            .is_empty()
    );
}

/// A wall drawn blended would cover a mark drawn before it: a see-through
/// texture, or a mask without a cutoff, is not marched.
#[test]
fn a_see_through_wall_under_a_decal_is_not_marched() {
    let dir = project();
    let manifest = dir.path().join("assets/manifest.toml");
    let declared = std::fs::read_to_string(&manifest).unwrap().replace(
        "file = \"wall.prim.ron\"\n",
        "file = \"wall.prim.ron\"\ntexture = \"sprites/red\"\n",
    );
    let sheets =
        "\n[sprites.glass]\nfile = \"glass.png\"\n\n[sprites.grille]\nfile = \"grille.png\"\n";
    std::fs::write(&manifest, declared + sheets).unwrap();
    for (name, alphas) in [("glass", [128, 128]), ("grille", [255, 0])] {
        let file = std::fs::File::create(dir.path().join(format!("assets/shared/{name}.png")));
        let mut png = png::Encoder::new(file.unwrap(), 2, 2);
        png.set_color(png::ColorType::Rgba);
        png.set_depth(png::BitDepth::Eight);
        let texels: Vec<u8> = (alphas.iter().chain(&alphas))
            .flat_map(|&a| [0, 0, 255, a])
            .collect();
        png.write_header()
            .unwrap()
            .write_image_data(&texels)
            .unwrap();
    }
    let text = over_the_wall(&decal(
        "mark",
        [2.0, 2.0, 0.0],
        [0.0, 0.0],
        [0.5, 0.5, 0.6],
        "",
    ));
    let of = |rest: &str| {
        write(
            dir.path(),
            "assets/materials/deep.material.ron",
            &format!(
                "(version: 1, maps: (height: \"sprites/red\"), parallax: (depth_mm: 40){rest})"
            ),
        );
        let m = made(dir.path(), &text);
        assert_eq!(said(&m), [""; 0]);
        let mesh = MeshData::from_tmdl(&decals(&m.out)[0].tmdl).unwrap();
        (
            m.out.nodes[0].surface.is_some(),
            mesh.uv2.is_empty(),
            warned(&m).len(),
        )
    };
    let flat = (false, true, 1);
    let marched = (true, false, 0);
    assert_eq!(of(", texture: Some(\"sprites/red\")"), marched);
    assert_eq!(of(", texture: Some(\"sprites/glass\")"), flat);
    assert_eq!(of(", texture: Some(\"sprites/grille\")"), flat);
    assert_eq!(
        of(", texture: Some(\"sprites/grille\"), alpha_cutoff: 0.5"),
        marched
    );
}

/// A mark over many repeats of its wall's picture, some below zero: its
/// triangles are cut so that none spans more than fifteen.
#[test]
fn a_long_mark_over_a_marched_wall_is_cut_by_its_repeats() {
    let dir = project();
    let manifest = dir.path().join("assets/manifest.toml");
    let declared = std::fs::read_to_string(&manifest).unwrap();
    let long = "\n[models.long]\nfile = \"long.prim.ron\"\ntexture = \"sprites/red\"\n";
    std::fs::write(&manifest, declared + long).unwrap();
    write(
        dir.path(),
        "assets/shared/long.prim.ron",
        "(version: 1, shape: Box(size: (40.0, 3.0, 0.2)))",
    );
    write(
        dir.path(),
        "assets/materials/deep.material.ron",
        "(version: 1, maps: (height: \"sprites/red\"), parallax: (depth_mm: 40))",
    );
    let wall = "(name: \"wall\", static: true, transform: (pos: (0.0, 1.5, -0.1), \
                rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: \
                \"models/long\", material: Some(\"materials/deep\")))),\n";
    let mark = decal("mark", [0.0, 1.5, 0.0], [0.0, 0.0], [38.0, 1.0, 0.6], "");
    let m = made(dir.path(), &format!("{wall}{mark}"));
    assert_eq!((said(&m), warned(&m)), (vec![], vec![]));
    let [model] = decals(&m.out)[..] else {
        panic!("one mesh");
    };
    let mesh = placed(&m, model);
    assert!(m.out.nodes[0].surface.is_some());
    for tri in mesh.indices.chunks(3) {
        let [a, b, c] = [0, 1, 2].map(|k| mesh.uv2[tri[k] as usize]);
        for (p, q) in [(a, b), (b, c), (c, a)] {
            let far = (p[0] - q[0]).abs().max((p[1] - q[1]).abs());
            assert!(far <= 15.0 + 1e-3, "{p:?} {q:?}");
        }
    }
    // The wall's own coordinates still, from -18.5 to 19.5.
    for (p, uv) in mesh.positions.iter().zip(&mesh.uv2) {
        assert!((uv[0] - (p[0] + 0.5)).abs() < 1e-3, "{p:?} {uv:?}");
        assert!((uv[1] - (2.0 - p[1])).abs() < 1e-3, "{p:?} {uv:?}");
    }
    let least = mesh.uv2.iter().map(|uv| uv[0]).fold(f32::MAX, f32::min);
    let most = mesh.uv2.iter().map(|uv| uv[0]).fold(f32::MIN, f32::max);
    assert!((least + 18.5).abs() < 1e-3 && (most - 19.5).abs() < 1e-3);
    // Over more than 240 repeats a triangle is not cut: the mark lies flat.
    write(
        dir.path(),
        "assets/shared/long.prim.ron",
        "(version: 1, shape: Box(size: (600.0, 3.0, 0.2)))",
    );
    let mark = decal("mark", [0.0, 1.5, 0.0], [0.0, 0.0], [590.0, 1.0, 0.6], "");
    let m = made(dir.path(), &format!("{wall}{mark}"));
    assert_eq!((said(&m), warned(&m).len()), (vec![], 1));
    assert!(m.out.nodes[0].surface.is_none());
}
