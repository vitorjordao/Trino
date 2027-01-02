//! Static merging draws the same picture (issue #378, ADR 0134): a scene of
//! rotated, scaled, stretched and mirrored static pieces, with colors,
//! textures, materials per submesh and color slots, drawn with and without
//! the merge on the PC and on the consoles' looks.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use trino_asset_pipeline::Manifest;
use trino_asset_pipeline::model::{MeshData, SubmeshData};
use trino_asset_pipeline::products::{self, MapMeshes, Products, Request, Stages};
use trino_core::{
    Camera3, Color, DebugView, ModelId, NodeAccess, Renderer, SpriteId, Vec3, asset_id,
};
use trino_platform_pc::{PcRenderer, SimProfile};
use trino_scene::{DrawItem, Library, Scene, Target, resolve_for};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("..")
}

const SPRITES: [&str; 2] = ["sprites/tex_bricks", "sprites/tex_planks"];

/// A box of `half` extents at `at`, its faces flat, its colors a shade per
/// face, its UVs one repeat a face.
fn cuboid(mesh: &mut MeshData, half: [f32; 3], at: [f32; 3], base: [u8; 3], slot: u8) {
    let faces: [([f32; 3], [f32; 3], [f32; 3]); 6] = [
        ([1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]),
        ([-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
        ([0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, -1.0]),
        ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        ([0.0, 0.0, -1.0], [-1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ];
    for (f, (n, right, up)) in faces.into_iter().enumerate() {
        let first = mesh.positions.len() as u32;
        let shade = |c: u8| (c as u32 * (10 - f as u32) / 10) as u8;
        for (u, v) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            let p: [f32; 3] =
                std::array::from_fn(|k| at[k] + (n[k] + right[k] * u + up[k] * v) * half[k]);
            mesh.positions.push(p);
            mesh.normals.push(n);
            mesh.colors
                .push([shade(base[0]), shade(base[1]), shade(base[2]), 255]);
            mesh.uvs.push([(u + 1.0) * 0.5, (1.0 - v) * 0.5]);
            mesh.slots.push(slot);
        }
        mesh.indices.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
    }
}

/// A ball with shared vertices and smooth normals: what a stretched matrix
/// bends.
fn ball(color: [u8; 3]) -> MeshData {
    let mut m = MeshData::default();
    let (rings, sides) = (6, 10);
    for r in 0..=rings {
        let a = r as f32 / rings as f32 * std::f32::consts::PI;
        let (sr, cr) = (trino_core::math3d::sin(a), trino_core::math3d::cos(a));
        for s in 0..=sides {
            let b = s as f32 / sides as f32 * std::f32::consts::TAU;
            let (sa, ca) = (trino_core::math3d::sin(b), trino_core::math3d::cos(b));
            let n = [sr * ca, cr, sr * sa];
            m.positions.push([n[0] * 0.5, n[1] * 0.5, n[2] * 0.5]);
            m.normals.push(n);
            m.colors.push([color[0], color[1], color[2], 255]);
        }
    }
    let at = |r: u32, s: u32| r * (sides + 1) + s;
    for r in 0..rings {
        for s in 0..sides {
            m.indices.extend([at(r, s), at(r, s + 1), at(r + 1, s + 1)]);
            m.indices.extend([at(r, s), at(r + 1, s + 1), at(r + 1, s)]);
        }
    }
    m
}

fn models() -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut add = |name: &str, m: &MeshData| {
        out.insert(format!("models/{name}"), m.encode().unwrap());
    };

    let mut plain = MeshData::default();
    cuboid(&mut plain, [0.4, 0.5, 0.3], [0.0; 3], [220, 180, 120], 0);
    plain.uvs.clear();
    plain.slots.clear();
    add("t_box", &plain);

    // An L of two boxes: not symmetric, so a mirror shows.
    let mut el = MeshData::default();
    cuboid(
        &mut el,
        [0.5, 0.15, 0.15],
        [0.0, -0.3, 0.0],
        [90, 200, 90],
        0,
    );
    // (No face of one in a plane of the other, which would fight by draw order.)
    cuboid(
        &mut el,
        [0.15, 0.35, 0.14],
        [-0.34, 0.15, 0.0],
        [200, 90, 90],
        0,
    );
    el.uvs.clear();
    el.slots.clear();
    add("t_el", &el);

    add("t_ball", &ball([150, 170, 230]));

    // Two submeshes, each its own texture; slot 1 on the upper one.
    let mut two = MeshData::default();
    cuboid(&mut two, [0.5, 0.25, 0.4], [0.0, -0.25, 0.0], [255; 3], 0);
    let split = two.indices.len() as u32;
    cuboid(&mut two, [0.35, 0.25, 0.3], [0.0, 0.25, 0.0], [255; 3], 1);
    let total = two.indices.len() as u32;
    two.submeshes = vec![
        SubmeshData {
            first_index: 0,
            index_count: split,
            texture: Some(asset_id(SPRITES[0])),
            material: trino_core::render3d::NO_MATERIAL,
            name: None,
        },
        SubmeshData {
            first_index: split,
            index_count: total - split,
            texture: Some(asset_id(SPRITES[1])),
            material: trino_core::render3d::NO_MATERIAL,
            name: None,
        },
    ];
    add("t_two", &two);

    let mut ground = MeshData::default();
    cuboid(
        &mut ground,
        [24.0, 0.25, 24.0],
        [0.0; 3],
        [215, 205, 180],
        0,
    );
    ground.uvs.clear();
    ground.slots.clear();
    add("t_ground", &ground);

    let mut indoor = MeshData::default();
    cuboid(&mut indoor, [0.45, 1.0, 0.45], [0.0; 3], [245, 25, 210], 0);
    indoor.colors.fill([245, 25, 210, 255]);
    indoor.uvs.clear();
    indoor.slots.clear();
    add("t_indoor", &indoor);

    out
}

/// Rows of static pieces: every way a matrix turns them, and what merge keeps
/// apart.
fn scene() -> Scene {
    scene_with("")
}

/// [`scene`] with `fields` on every piece.
fn scene_with(fields: &str) -> Scene {
    let mut entities = String::new();
    let poses = [
        ("rot: (0.0, 30.0, 0.0)", "scale: (1.0, 1.0, 1.0)"),
        ("rot: (20.0, 45.0, 10.0)", "scale: (1.25, 1.25, 1.25)"),
        ("rot: (0.0, 90.0, 0.0)", "scale: (1.0, 1.6, 0.6)"),
        ("rot: (15.0, 200.0, 0.0)", "scale: (1.5, 0.7, 1.0)"),
        ("rot: (0.0, 10.0, 0.0)", "scale: (-1.0, 1.0, 1.0)"),
        ("rot: (30.0, 0.0, 5.0)", "scale: (1.0, 1.0, -1.3)"),
    ];
    let mut add = |name: String, model: &str, x: f32, z: f32, pose: usize, extra: &str| {
        let (rotation, scale) = poses[pose % poses.len()];
        entities.push_str(&format!(
            r#"(name: "{name}", static: true, {fields}transform: (pos: ({x:?}, 0.6, {z:?}), {rotation}, {scale}),
                model: Some((path: "models/{model}"{extra}))),"#
        ));
    };
    for i in 0..12 {
        let x = -4.5 + 0.9 * i as f32 * 0.9;
        add(format!("box{i}"), "t_box", x, -1.5, i, "");
        add(format!("el{i}"), "t_el", x, 0.0, i, "");
        add(format!("ball{i}"), "t_ball", x, 1.5, i, "");
        let material = ["", r#", material: Some("materials/stone")"#][i / 6];
        add(format!("two{i}"), "t_two", x, 3.0, i, material);
        if i < 6 {
            add(
                format!("per{i}"),
                "t_two",
                x,
                4.4,
                i,
                r#", materials: ["materials/wood", "materials/unlit"]"#,
            );
        }
    }
    let text = format!(r#"(version: 18, name: "merge", entities: [{entities}])"#);
    Scene::from_ron(&text).unwrap_or_else(|e| panic!("{e}"))
}

/// Six meshes, two copies each, in one square: what the PC's and the Web's
/// own rule merges (their calls drop), with no `merge: Always`.
fn few_copies() -> Scene {
    let mut entities = String::new();
    for (k, model) in ["t_box", "t_el", "t_ball"].into_iter().enumerate() {
        for copy in 0..2 {
            let x = 1.0 + 1.6 * k as f32;
            let z = 0.6 + 1.5 * copy as f32;
            let yaw = 35.0 * k as f32 + 90.0 * copy as f32;
            let sx = if copy == 1 { -1.0 } else { 1.2 };
            entities.push_str(&format!(
                r#"(name: "{model}{copy}", static: true, transform: (pos: ({x:?}, 0.6, {z:?}), rot: (10.0, {yaw:?}, 0.0), scale: ({sx:?}, 1.0, 1.0)),
                    model: Some((path: "models/{model}"))),"#
            ));
        }
    }
    let text = format!(r#"(version: 18, name: "merge", entities: [{entities}])"#);
    Scene::from_ron(&text).unwrap_or_else(|e| panic!("{e}"))
}

struct Drawn {
    items: Vec<DrawItem>,
    resolved: trino_scene::Resolved,
    products: Products,
}

/// `scene` for `target`, its products made and applied when `products` says.
fn made_of(
    scene: &Scene,
    target: Target,
    models: &BTreeMap<String, Vec<u8>>,
    products: bool,
) -> Drawn {
    let root = repo();
    let lib = Library::load(&root);
    let mut resolved = resolve_for(scene, &lib, 0.0, target);
    assert!(resolved.warnings.is_empty(), "{:?}", resolved.warnings);
    if !products {
        let items = resolved.items.clone();
        return Drawn {
            items,
            resolved,
            products: Products::default(),
        };
    }
    let manifest = Manifest::load(&root.join("assets/manifest.toml")).unwrap();
    let meshes = MapMeshes {
        models,
        project: &root,
    };
    let req = Request {
        scene: "merge",
        target,
        lib: &lib,
        manifest: &manifest,
        meshes: &meshes,
        stages: Stages(Stages::MERGE.0 | Stages::PROXIES.0),
        cancel: None,
    };
    let products = products::generate(&resolved, &req);
    assert!(products.problems.is_empty(), "{:?}", products.problems);
    products::apply(&mut resolved, &products);
    let items = resolved.items.clone();
    Drawn {
        items,
        resolved,
        products,
    }
}

fn upload(r: &mut PcRenderer, models: &BTreeMap<String, Vec<u8>>, products: &Products) {
    let manifest = Manifest::load(&repo().join("assets/manifest.toml")).unwrap();
    for name in SPRITES {
        let decl = &manifest.sprites[name.strip_prefix("sprites/").unwrap()];
        let path = repo().join("assets/shared").join(&decl.file);
        let (w, h, rgba) = trino_asset_pipeline::bake::decode_png(&path).unwrap();
        r.upload_sprite(SpriteId(asset_id(name)), w, h, &rgba);
    }
    for (name, tmdl) in models {
        r.upload_mesh(ModelId(asset_id(name)), tmdl.clone());
    }
    for m in &products.models {
        r.upload_mesh(m.id, m.tmdl.clone());
    }
}

fn frame(r: &mut PcRenderer, items: &[DrawItem], eye: Vec3, look: Vec3) -> Vec<u8> {
    let env = scene().environment;
    let cam = Camera3 {
        eye,
        target: look,
        ..Camera3::DEFAULT
    };
    r.begin_frame(Color::rgb(30, 40, 60));
    r.set_camera(&cam);
    r.set_light(&env.core_light());
    let scales = (r.lod_bias(), r.lod_view());
    for item in items {
        // (A proxy has no model until its level.)
        if item.model.is_none() && item.lod.is_empty() {
            continue;
        }
        let now = item.lod_step(None, cam.eye, scales, false);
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
    r.read_offscreen()
}

/// Two frames compared, the shaded pixels apart from those on an edge.
struct Apart {
    mean: f64,
    /// Pixels apart at all.
    any: usize,
    /// The largest difference of a channel where `a` is smooth.
    shaded: u8,
    /// Pixels on an edge of `a` that are further apart than `step`.
    edges: usize,
    /// Pixels more than 8 apart, on an edge or not.
    far: usize,
}

/// A pixel is on an edge (a silhouette, a crease, a texel) where a neighbor
/// of it in `a` is more than 16 of 255 away: there the other picture may show
/// the other side, and the pixels are counted instead of bounded.
fn apart(a: &[u8], b: &[u8], (w, h): (u32, u32), step: u8) -> Apart {
    let (w, h) = (w as usize, h as usize);
    let away = |p: &[u8], q: &[u8]| (0..3).map(|c| p[c].abs_diff(q[c])).max().unwrap_or(0);
    let pixel = |img: &[u8], x: usize, y: usize| -> [u8; 4] {
        let o = (y * w + x) * 4;
        [img[o], img[o + 1], img[o + 2], img[o + 3]]
    };
    let mut out = Apart {
        mean: 0.0,
        any: 0,
        shaded: 0,
        edges: 0,
        far: 0,
    };
    let mut sum = 0u64;
    for y in 0..h {
        for x in 0..w {
            let (p, q) = (pixel(a, x, y), pixel(b, x, y));
            sum += (0..3).map(|c| u64::from(p[c].abs_diff(q[c]))).sum::<u64>();
            let d = away(&p, &q);
            if d == 0 {
                continue;
            }
            out.any += 1;
            out.far += (d > 8) as usize;
            let edge = (y.saturating_sub(1)..(y + 2).min(h))
                .flat_map(|j| (x.saturating_sub(1)..(x + 2).min(w)).map(move |i| (i, j)))
                .any(|(i, j)| away(&p, &pixel(a, i, j)) > 16);
            match edge {
                true => out.edges += (d > step) as usize,
                false => out.shaded = out.shaded.max(d),
            }
        }
    }
    out.mean = sum as f64 / (w * h * 3) as f64;
    out
}

const VIEWS: [(Vec3, Vec3); 3] = [
    (Vec3::new(0.0, 5.0, 9.0), Vec3::new(0.0, 0.0, 1.0)),
    (Vec3::new(-7.0, 2.5, -3.0), Vec3::new(0.0, 0.5, 1.5)),
    (Vec3::new(3.0, 1.2, 6.5), Vec3::new(1.0, 0.6, 1.0)),
];

#[test]
fn merged_and_not_draw_the_same_picture() {
    let models = models();
    let evidence = repo().join("target/evidence/merge");
    std::fs::create_dir_all(&evidence).unwrap();
    let mut table = String::new();
    let mut failed = Vec::new();
    for (profile, target, name) in [
        (SimProfile::Native, Target::Pc, "pc"),
        (SimProfile::N64, Target::N64, "n64"),
        (SimProfile::N3ds, Target::N3ds, "3ds"),
    ] {
        // The many poses (on the PC merged by `Always`, their meshes being
        // repeated), and a scene the target's own rule merges.
        let scenes = [
            (name.to_string(), scene(), true),
            (format!("{name}-few"), few_copies(), false),
        ];
        for (name, authored, forced) in scenes {
            let authored = match (forced, target) {
                (true, Target::Pc) => scene_with("merge: Always, "),
                _ => authored,
            };
            let plain = made_of(&authored, target, &models, false);
            let merged = made_of(&authored, target, &models, true);
            let draws = |d: &Drawn| d.items.iter().filter(|i| i.model.is_some()).count();
            assert!(
                draws(&merged) * 3 < draws(&plain) * 2,
                "{name}: {} draws of {}: {:#?}",
                draws(&merged),
                draws(&plain),
                merged.products.report
            );
            let mut r = pollster::block_on(PcRenderer::new_headless(profile)).expect("a GPU");
            upload(&mut r, &models, &merged.products);
            // A vertex placed at the bake rounds its last bit the other way
            // from one the node's matrix places, and so does a normal. Where
            // the consoles' looks are smooth that is one level of 255 on the
            // 3DS's, and one step of the 16-bit picture (8 or 9 of 255) on the
            // N64's; on an edge the other side may show, in a few pixels. The
            // PC is held within 1/255 in the mean, with no more than a few
            // pixels further apart (on creases between faces): at most 2 on
            // RADV and lavapipe, 13 on Windows' WARP. (Pieces half a
            // millimetre aside put 236 to 700 there.)
            let step = match profile {
                SimProfile::N64 => 9,
                _ => 1,
            };
            for (v, (eye, look)) in VIEWS.into_iter().enumerate() {
                let one = frame(&mut r, &plain.items, eye, look);
                let two = frame(&mut r, &merged.items, eye, look);
                let (w, h) = r.internal_size();
                for (which, picture) in [("plain", &one), ("merged", &two)] {
                    let file = evidence.join(format!("{name}-{v}-{which}.png"));
                    trino_runner_pc::write_png(&file, w, h, picture).unwrap();
                }
                let d = apart(&one, &two, (w, h), step);
                table.push_str(&format!(
                    "{name} view {v}: draws {} -> {}, mean {:.4}/255, {} pixels apart, {} at most where smooth, {} on an edge by more than {step}, {} more than 8 apart, of {}\n",
                    draws(&plain),
                    draws(&merged),
                    d.mean,
                    d.any,
                    d.shaded,
                    d.edges,
                    d.far,
                    w * h
                ));
                let failed_it = match profile {
                    SimProfile::Native => d.mean > 1.0 || d.far > 16,
                    _ => d.mean > 0.01 || d.shaded > step || d.edges > 16,
                };
                if failed_it {
                    failed.push(format!("{name} view {v}"));
                }
            }
        }
    }
    eprintln!("{table}");
    std::fs::write(evidence.join("merge.txt"), &table).unwrap();
    assert!(failed.is_empty(), "{failed:?}\n{table}");
}

/// A house of static pieces with `proxy: At(30.0)`.
fn house() -> Scene {
    let part = |name: &str, model: &str, at: &str, scale: &str| {
        format!(
            r#"(name: "{name}", transform: (pos: {at}, rot: (0.0, 0.0, 0.0), scale: {scale}), model: Some((path: "models/{model}"))),"#
        )
    };
    let parts = [
        part("south", "t_box", "(0.0, 1.5, 2.0)", "(5.0, 3.0, 0.5)"),
        part("north", "t_box", "(0.0, 1.5, -2.0)", "(5.0, 3.0, 0.5)"),
        part("east", "t_box", "(2.0, 1.5, 0.0)", "(0.4, 3.0, 6.0)"),
        part("west", "t_box", "(-2.0, 1.5, 0.0)", "(0.4, 3.0, 6.0)"),
        part("roof", "t_two", "(0.0, 3.4, 0.0)", "(4.6, 0.9, 5.6)"),
        part("sign", "t_el", "(0.0, 1.4, 2.3)", "(2.0, 2.0, 1.0)"),
    ]
    .concat();
    let text = format!(
        r#"(version: 18, name: "merge", entities: [
            (name: "house", static: true, proxy: At(30.0), children: [{parts}]),
        ])"#
    );
    Scene::from_ron(&text).unwrap_or_else(|e| panic!("{e}"))
}

/// Of the pixels either picture draws on: the mean difference of 255, and the
/// share only one of them draws on.
fn building(a: &[u8], b: &[u8]) -> (f64, f64) {
    let sky = &a[..4];
    let (mut sum, mut both, mut one, mut drawn) = (0u64, 0u64, 0u64, 0u64);
    for (p, q) in a.as_chunks::<4>().0.iter().zip(b.as_chunks::<4>().0) {
        let (in_a, in_b) = (p.as_slice() != sky, q.as_slice() != sky);
        if !in_a && !in_b {
            continue;
        }
        drawn += 1;
        if in_a && in_b {
            both += 1;
            sum += (0..3).map(|c| u64::from(p[c].abs_diff(q[c]))).sum::<u64>();
        } else {
            one += 1;
        }
    }
    assert!(drawn > 200, "the building is not in the picture");
    (
        sum as f64 / (both.max(1) * 3) as f64,
        one as f64 / drawn as f64,
    )
}

#[test]
fn a_proxy_takes_over_without_a_jump() {
    let models = models();
    let evidence = repo().join("target/evidence/merge");
    std::fs::create_dir_all(&evidence).unwrap();
    let scene = house();
    let mut table = String::new();
    let mut failed = Vec::new();
    for (profile, target, name) in [
        (SimProfile::Native, Target::Pc, "pc"),
        (SimProfile::N64, Target::N64, "n64"),
        (SimProfile::N3ds, Target::N3ds, "3ds"),
    ] {
        let plain = made_of(&scene, target, &models, false);
        let made = made_of(&scene, target, &models, true);
        let mut r = pollster::block_on(PcRenderer::new_headless(profile)).expect("a GPU");
        upload(&mut r, &models, &made.products);
        // A hair before the proxy's distance and a hair past it, from its
        // origin.
        for (side, away) in [("near", 29.95f32), ("far", 30.05)] {
            let (x, y, z) = (0.5f32, 0.28f32, 0.82f32);
            let len = trino_core::math3d::sqrt(x * x + y * y + z * z);
            let eye = Vec3::new(x, y, z) * (away / len);
            let look = Vec3::new(0.0, 1.5, 0.0);
            let one = frame(&mut r, &plain.items, eye, look);
            let two = frame(&mut r, &made.items, eye, look);
            let (w, h) = r.internal_size();
            for (kind, pixels) in [("plain", &one), ("proxy", &two)] {
                let file = format!("{name}-switch-{side}-{kind}.png");
                trino_runner_pc::write_png(&evidence.join(file), w, h, pixels).unwrap();
            }
            let (mean, edge) = building(&one, &two);
            table.push_str(&format!(
                "{name} {side}: mean {mean:.2}/255 on the building, {:.1} % of it drawn by one only\n",
                edge * 100.0
            ));
            // Near, the clusters draw the originals; past it the proxy is
            // within what an eye takes at that size.
            let (most_mean, most_edge) = match side {
                "near" => (0.05, 0.001),
                _ => (2.0, 0.01),
            };
            if mean > most_mean || edge > most_edge {
                failed.push(format!("{name} {side}"));
            }
        }
    }
    eprintln!("{table}");
    std::fs::write(evidence.join("proxy.txt"), &table).unwrap();
    assert!(failed.is_empty(), "{failed:?}\n{table}");
}

/// `--view batches` (issue #362) colors each draw call: three pieces of three
/// meshes are three colors alone and one merged.
#[test]
fn the_batches_view_colors_a_cluster_once() {
    let models = models();
    let piece = |name: &str, x: f32| {
        format!(
            r#"(name: "{name}", static: true, transform: (pos: ({x:?}, 0.6, 1.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/t_{name}"))),"#
        )
    };
    // (In one square of the ground, clear of its edges.)
    let parts = [piece("box", 1.0), piece("el", 3.0), piece("ball", 5.0)].concat();
    let text = format!(r#"(version: 18, name: "merge", entities: [{parts}])"#);
    let scene = Scene::from_ron(&text).unwrap_or_else(|e| panic!("{e}"));
    let (eye, look) = (Vec3::new(3.0, 2.0, 8.0), Vec3::new(3.0, 0.6, 1.0));
    let mut r = pollster::block_on(PcRenderer::new_headless(SimProfile::Native)).expect("a GPU");
    let colors = |r: &mut PcRenderer, drawn: &Drawn| {
        upload(r, &models, &drawn.products);
        assert!(r.set_debug_view(DebugView::Batches));
        let picture = frame(r, &drawn.items, eye, look);
        let sky: [u8; 4] = picture[..4].try_into().unwrap();
        let mut seen: BTreeMap<[u8; 4], u32> = BTreeMap::new();
        for p in picture.as_chunks::<4>().0 {
            if *p != sky {
                *seen.entry(*p).or_default() += 1;
            }
        }
        seen.values().filter(|&&n| n > 100).count()
    };
    let plain = colors(&mut r, &made_of(&scene, Target::Pc, &models, false));
    let made = made_of(&scene, Target::Pc, &models, true);
    let merged = colors(&mut r, &made);
    assert_eq!((plain, merged), (3, 1), "{:#?}", made.products.report);
}

/// A house with `proxy: At(30.0)`, shadow-casting outer walls around an open
/// front doorway, a shadow-receiving ground, and an interior cell behind a
/// shut portal holding bright magenta furniture (issue #378):
/// - near and far, with the portal shut, nothing indoors leaks into an outer
///   cluster or into the proxy mesh;
/// - opening the portal near reveals the merged indoor cluster through the
///   doorway;
/// - the proxy draws from its distance on and not before, both sides of it cast
///   a shadow, and both look like the house without products.
#[test]
fn a_proxy_draws_with_cells_and_shadow_casters() {
    use trino_core::{Light, ShadowSettings, Vec2};
    const LEAF: &str = "house/leaf";
    let models = models();
    let evidence = repo().join("target/evidence/merge");
    std::fs::create_dir_all(&evidence).unwrap();
    let caster = |name: &str, model: &str, at: &str, scale: &str| {
        format!(
            r#"(name: "{name}", transform: (pos: {at}, rot: (0.0, 0.0, 0.0), scale: {scale}),
                model: Some((path: "models/{model}")), shadow: Some((cast: Mesh))),"#
        )
    };
    // Front (+Z) wall leaves a 1.6 m central doorway (`x` in -0.8..0.8) open
    // so anything drawn in `room` is seen directly from +Z.
    let shell = [
        caster("south_l", "t_box", "(-1.4, 1.5, 2.0)", "(1.5, 3.0, 0.5)"),
        caster("south_r", "t_box", "(1.4, 1.5, 2.0)", "(1.5, 3.0, 0.5)"),
        caster("lintel", "t_box", "(0.0, 2.75, 2.0)", "(2.2, 0.5, 0.5)"),
        caster("north", "t_box", "(0.0, 1.5, -2.0)", "(5.0, 3.0, 0.5)"),
        caster("east", "t_box", "(2.0, 1.5, 0.0)", "(0.5, 3.0, 6.0)"),
        caster("west", "t_box", "(-2.0, 1.5, 0.0)", "(0.5, 3.0, 6.0)"),
        caster("roof", "t_two", "(0.0, 3.3, 0.0)", "(4.6, 0.9, 5.6)"),
    ]
    .concat();
    let text = format!(
        r#"(version: 18, name: "merge", entities: [
            (name: "street", transform: (pos: (0.0, 40.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
             vis: Some(Cell(size: (1.0, 1.0, 1.0), exterior: true))),
            (name: "ground", transform: (pos: (0.0, -0.25, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
             model: Some((path: "models/t_ground")),
             collider: Some((shape: Box(size: (48.0, 0.5, 48.0)))),
             shadow: Some((cast: None, receive: true))),
            (name: "house", static: true, merge: Always, proxy: At(30.0), children: [
                {shell}
                (name: "leaf", static: false, transform: (pos: (0.0, 1.25, 2.1), rot: (0.0, 0.0, 0.0), scale: (2.1, 2.5, 0.1)),
                 model: Some((path: "models/t_box"))),
                (name: "room", transform: (pos: (0.0, 1.5, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
                 vis: Some(Cell(size: (3.5, 3.0, 3.5))), children: [
                    (name: "pillar_a", transform: (pos: (-0.25, -0.4, 0.3), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
                     model: Some((path: "models/t_indoor", material: Some("materials/unlit")))),
                    (name: "pillar_b", transform: (pos: (0.3, -0.4, -0.2), rot: (0.0, 20.0, 0.0), scale: (1.0, 1.0, 1.0)),
                     model: Some((path: "models/t_indoor", material: Some("materials/unlit")))),
                ]),
                (name: "door", transform: (pos: (0.0, 1.1, 2.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
                 vis: Some(Portal(size: (1.6, 2.2, 0.5), a: "room", b: "street", open: false))),
            ]),
        ])"#
    );
    let scene = Scene::from_ron(&text).unwrap_or_else(|e| panic!("{e}"));
    let sun = Light {
        dir: Vec3::new(-0.55, -0.65, -0.52).normalized(),
        ambient: 0.4,
        ..Light::DEFAULT
    };
    // (`leaf`: the door's, which a game draws and hides. Without it a shut door
    // is a hole, and what is behind it must be hidden by its cell alone.)
    let draw_at = |r: &mut PcRenderer, d: &Drawn, eye: Vec3, open: bool, leaf: bool, shadows| {
        let (w, h) = r.internal_size();
        let cam = Camera3 {
            eye,
            target: Vec3::new(0.0, 1.1, 0.0),
            ..Camera3::DEFAULT
        };
        let mut cells = d.resolved.cells();
        cells.set_open(0, if open { 1.0 } else { 0.0 });
        let visible = cells.visible(&cam, Vec2::new(w as f32, h as f32));
        r.begin_frame(Color::rgb(30, 40, 60));
        r.set_camera(&cam);
        r.set_light(&sun);
        r.set_shadow_receivers(&d.resolved.receivers());
        if shadows {
            r.set_shadows(Some(&ShadowSettings {
                distance: 55.0,
                map_size: 1024,
                color: Color::rgba(0, 0, 0, 190),
                ..ShadowSettings::DEFAULT
            }));
        }
        let scales = (r.lod_bias(), r.lod_view());
        for item in &d.items {
            if !trino_core::vis::in_view(item.cell, visible) || (item.name == LEAF && !leaf) {
                continue;
            }
            if item.model.is_none() && item.lod.is_empty() {
                continue;
            }
            let now = item.lod_step(None, cam.eye, scales, false);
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
        r.read_offscreen()
    };
    // Bright magenta indoor pixels: high R and B, very low G.
    let magenta = |rgba: &[u8]| {
        rgba.as_chunks::<4>()
            .0
            .iter()
            .filter(|p| p[0] > 140 && p[2] > 120 && p[1] < 60)
            .count()
    };
    // Pixels darkened by shadows (> 16 of 255 darker than the unshadowed frame).
    let darkened = |lit: &[u8], shadowed: &[u8]| {
        lit.as_chunks::<4>()
            .0
            .iter()
            .zip(shadowed.as_chunks::<4>().0)
            .filter(|(a, b)| a[0].saturating_sub(b[0]) > 16 && a[1].saturating_sub(b[1]) > 16)
            .count()
    };

    for (profile, target, name) in [
        (SimProfile::Native, Target::Pc, "pc"),
        (SimProfile::N64, Target::N64, "n64"),
        (SimProfile::N3ds, Target::N3ds, "3ds"),
    ] {
        let plain = made_of(&scene, target, &models, false);
        let made = made_of(&scene, target, &models, true);
        assert!(
            made.products
                .models
                .iter()
                .any(|m| m.kind == products::Kind::Proxy),
            "{name}: no proxy mesh generated"
        );
        let mut r = pollster::block_on(PcRenderer::new_headless(profile)).expect("a GPU");
        upload(&mut r, &models, &made.products);
        let (w, h) = r.internal_size();

        // 1. Looking straight into the doorway from 9 m: shut hides the room's
        //    cluster, open shows it.
        let front = Vec3::new(0.0, 1.3, 9.0);
        let shut_made = draw_at(&mut r, &made, front, false, false, true);
        let open_plain = draw_at(&mut r, &plain, front, true, false, true);
        let open_made = draw_at(&mut r, &made, front, true, false, true);
        assert_eq!(
            magenta(&shut_made),
            0,
            "{name}: indoor cluster leaked through shut portal"
        );
        assert!(
            magenta(&open_made) > 25 && magenta(&open_plain) > 25,
            "{name}: open portal hid indoor room ({} vs {})",
            magenta(&open_made),
            magenta(&open_plain)
        );
        trino_runner_pc::write_png(
            &evidence.join(format!("{name}-cell-proxy-open.png")),
            w,
            h,
            &open_made,
        )
        .unwrap();

        // 2. What the levels pick: no proxy before 30 m, and from there on the
        //    proxy. A piece measured from an origin of its own leaves later by
        //    its offset, never sooner (ADR 0134, Proxies); farther on none is left.
        let dir = Vec3::new(0.2, 0.24, 0.95).normalized();
        let scales = (r.lod_bias(), r.lod_view());
        let picked = |away: f32| -> (usize, Vec<(&str, f32)>) {
            let drawn = made
                .items
                .iter()
                .filter(|i| i.name != "ground" && i.name != LEAF)
                .filter(|i| {
                    let now = i.lod_step(None, dir * away, scales, false);
                    now.pick.model().is_some()
                });
            let (proxies, pieces): (Vec<_>, Vec<_>) =
                drawn.partition(|i| i.name.starts_with("gen/proxy-"));
            let own = |i: &DrawItem| {
                let m = &i.matrix.m;
                let at = Vec3::new(m[0][3], m[1][3], m[2][3]);
                at.dot(at).sqrt()
            };
            let pieces = pieces.iter().map(|i| (i.name.as_str(), own(i))).collect();
            (proxies.len(), pieces)
        };
        let (near, far, farther) = (picked(29.95), picked(30.05), picked(45.0));
        assert!(near.0 == 0 && !near.1.is_empty(), "{name}: {near:?}");
        assert_eq!(far.0, 1, "{name}: {far:?}");
        assert!(
            far.1.iter().all(|(_, off)| *off > 0.05) && far.1.len() < near.1.len(),
            "{name}: a piece about the house's origin stays under its proxy: {near:?} {far:?}"
        );
        assert_eq!((farther.0, farther.1.len()), (1, 0), "{name}: {farther:?}");

        // 3. Across that distance, the door shut: nothing of the room is in the
        //    proxy, the house looks the same, and its shadow is as large.
        for (side, away) in [("near", 29.95f32), ("far", 30.05)] {
            let eye = dir * away;
            let ajar = draw_at(&mut r, &made, eye, false, false, true);
            assert_eq!(magenta(&ajar), 0, "{name} {side}: the room is in the proxy");
            let [plain_lit, plain_on] =
                [false, true].map(|on| draw_at(&mut r, &plain, eye, false, true, on));
            let [made_lit, made_on] =
                [false, true].map(|on| draw_at(&mut r, &made, eye, false, true, on));
            let file = format!("{name}-cell-proxy-{side}.png");
            trino_runner_pc::write_png(&evidence.join(file), w, h, &made_on).unwrap();
            let d = apart(&plain_lit, &made_lit, (w, h), 9);
            // (The proxy has mean colors where the pieces have a texture: 28
            // pixels on the PC, 5 and 7 on the consoles' looks, where lavapipe
            // samples the 3DS's texture 27 apart. With no leaf
            // in the doorway they are 290, 76 and 78: the proxy drops half of
            // the back wall's inside, ADR 0134, Consequences.)
            let limit = match (side, target) {
                ("near", _) => 10,
                (_, Target::Pc) => 60,
                _ => 40,
            };
            assert!(
                d.far <= limit,
                "{name} {side}: {} pixels off the pieces, at most {limit}",
                d.far
            );
            // (The N64 casts two meshes' shadows a frame: of the house's walls,
            // or of clusters of them, which is more.)
            let (want, cast) = (
                darkened(&plain_lit, &plain_on),
                darkened(&made_lit, &made_on),
            );
            assert!(
                want > 15 && (want / 2..=want * 3).contains(&cast),
                "{name} {side}: {cast} pixels in the shadow, {want} under the pieces"
            );
        }
    }
}
