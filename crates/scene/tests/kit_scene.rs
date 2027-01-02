//! Kits in a scene (issue #370): a run expands into ordinary instances,
//! follows the ground it is told to, and loosen turns a part, its collider
//! and what it holds alike.

use trino_core::physics::{
    Aabb, CharacterController, ColliderPath, ControllerConfig, Shape, Solid, Surface, V3,
    tcol_bytes, write_tcol,
};
use trino_core::{Mat34, Vec3};
use trino_scene::kit::Kit;
use trino_scene::{
    DrawItem, Library, ModelBounds, Prefab, Resolved, Scene, Target, resolve, resolve_for,
    resolve_part, resolve_without_into,
};

const KIT: &str = r#"(
    footprint: (3.0, 3.0, 3.0), snap: 1.5, foundation: 2.0,
    parts: [(name: "wall", kind: "wall", prefabs: ["prefabs/wall"])],
    runs: [(name: "retaining_wall", segments: ["prefabs/rw_a", "prefabs/rw_b"],
            cap: "prefabs/rw_cap", ends: "prefabs/rw_end", max_turn: 12)],
)"#;

fn lib() -> Library {
    let mut lib = Library::default();
    lib.kits
        .insert("kits/town".into(), Kit::from_ron(KIT).unwrap());
    lib.physics.layers.push("ground".into());
    let bounds = |min: [f32; 3], max: [f32; 3]| -> ModelBounds { (min, max) };
    for (name, min, max) in [
        ("rw_a", [-1.5, 0.0, -0.25], [1.5, 1.0, 0.25]),
        ("rw_b", [-1.5, 0.0, -0.25], [1.5, 1.0, 0.25]),
        ("rw_cap", [-1.5, 1.0, -0.3], [1.5, 1.2, 0.3]),
        ("rw_end", [0.0, 0.0, -0.3], [0.4, 1.2, 0.3]),
        ("wall", [-1.5, 0.0, -0.25], [1.5, 3.0, 0.25]),
    ] {
        lib.model_bounds
            .insert(format!("models/{name}"), bounds(min, max));
        let text = format!(
            "(version: 13, root: (name: \"{name}\", model: Some((path: \"models/{name}\")), \
             collider: Some((shape: Auto))))"
        );
        lib.insert_prefab(format!("prefabs/{name}"), Prefab::from_ron(&text).unwrap());
    }
    lib
}

fn scene(entities: &str) -> Scene {
    Scene::from_ron(&format!(
        "(version: 18, name: \"s\", entities: [{entities}])"
    ))
    .unwrap()
}

/// A 40 m quarter circle that climbs 4 m along x.
fn curve() -> String {
    let radius = 80.0 / std::f32::consts::PI;
    let points: Vec<String> = (0..=16)
        .map(|i| {
            let a = i as f32 / 16.0 * std::f32::consts::FRAC_PI_2;
            let (x, z) = (radius * a.sin(), radius * (1.0 - a.cos()));
            format!("({x:.4}, 0.0, {z:.4})")
        })
        .collect();
    points.join(", ")
}

fn wall(ground: &str) -> String {
    format!(
        "(name: \"rw\", props: Some((kind: \"line\", fields: [(key: \"points\", \
         value: Vec3s([{}]))])), run: Some((kit: \"kits/town\", name: \"retaining_wall\", \
         seed: 7, ground: {ground})))",
        curve()
    )
}

/// A slope along x: 4 m over 30.
const SLOPE: &str = r#"(name: "hill", tags: ["ground"], transform: (pos: (15.0, 2.0, 15.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
    collider: Some((shape: Ramp(size: (36.0, 4.0, 40.0), dir: PosX))))"#;

/// [`SLOPE`]'s top as a mesh: `models/hill`'s collision.
const HILL: &str =
    r#"(name: "hill", tags: ["ground"], collider: Some((shape: Mesh("models/hill"))))"#;

fn hill(lib: &mut Library) {
    let v = [
        Vec3::new(-3.0, 0.0, -5.0),
        Vec3::new(33.0, 4.0, -5.0),
        Vec3::new(33.0, 4.0, 35.0),
        Vec3::new(-3.0, 0.0, 35.0),
    ];
    let tris = [[0u16, 2, 1], [0, 3, 2]];
    let mut bytes = vec![0; tcol_bytes(v.len(), tris.len())];
    let n = write_tcol(&v, &tris, &mut [0; 2], &mut bytes).unwrap();
    bytes.truncate(n);
    lib.model_bounds
        .insert("models/hill".into(), ([-3.0, 0.0, -5.0], [33.0, 4.0, 35.0]));
    lib.collision
        .insert(trino_core::asset_id("collision/hill"), bytes.into());
}

#[test]
fn a_run_follows_a_mesh_ground_as_it_does_a_ramp() {
    let mut lib = lib();
    hill(&mut lib);
    for follow in ["Slope", "Step"] {
        let on = |ground: &str| resolve(&scene(&format!("{}, {ground}", wall(follow))), &lib, 0.0);
        let (mesh, ramp) = (on(HILL), on(SLOPE));
        assert!(mesh.warnings.is_empty(), "{:?}", mesh.warnings);
        let (a, b) = (segments(&mesh), segments(&ramp));
        assert_eq!(a.len(), b.len());
        for (a, b) in a.iter().zip(&b) {
            for x in [-1.5, 1.5] {
                let off = far(end(&a.matrix, x), end(&b.matrix, x));
                assert!(off < 2e-3, "{follow} {}: {off} m from the ramp's", a.name);
            }
        }
    }
    // Without the triangles there is nothing to stand on, and it says so.
    lib.collision.clear();
    let r = resolve(&scene(&format!("{}, {HILL}", wall("Slope"))), &lib, 0.0);
    assert!(
        r.warnings.iter().any(|w| w.contains("no ground under")),
        "{:?}",
        r.warnings
    );
}

fn segments(r: &Resolved) -> Vec<&DrawItem> {
    r.items
        .iter()
        .filter(|i| i.name.contains("/segment-") && i.model.is_some())
        .collect()
}

fn model(i: &DrawItem) -> &str {
    &i.model.as_ref().unwrap().1
}

fn end(m: &Mat34, x: f32) -> Vec3 {
    m.transform_point(Vec3::new(x, 0.0, 0.0))
}

fn far(a: Vec3, b: Vec3) -> f32 {
    let d = a - b;
    d.dot(d).sqrt()
}

/// FNV-1a over each item's name, model and matrix bits.
fn digest(items: &[DrawItem]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    for item in items {
        let model = item.model.as_ref().map_or("", |m| &m.1);
        let bits = item
            .matrix
            .m
            .iter()
            .flatten()
            .flat_map(|v| v.to_bits().to_le_bytes());
        for b in item.name.bytes().chain(model.bytes()).chain(bits) {
            h = (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3);
        }
    }
    h
}

#[test]
fn a_run_on_a_curve_up_a_slope_is_ordinary_instances_with_no_gap() {
    let lib = lib();
    let scene = scene(&format!("{}, {SLOPE}", wall("Slope")));
    let r = resolve(&scene, &lib, 0.0);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    assert!(r.follows_ground);
    let pieces = segments(&r);
    assert_eq!(pieces.len(), 13, "40 m of 3 m segments");
    for (a, b) in pieces.iter().zip(&pieces[1..]) {
        // The opening at both faces: how far the next one starts ahead of
        // where this one ends (behind is overlap, which closes a bend), and
        // any step between them.
        let ahead = (end(&a.matrix, 1.5) - end(&a.matrix, 0.0)).normalized();
        let gap = [-0.25f32, 0.25]
            .map(|z| {
                let from = a.matrix.transform_point(Vec3::new(1.5, 0.0, z));
                let to = b.matrix.transform_point(Vec3::new(-1.5, 0.0, z));
                let d = to - from;
                (d.x * ahead.x + d.z * ahead.z).max(d.y.abs())
            })
            .into_iter()
            .fold(0.0, f32::max);
        assert!(
            gap <= 0.03 + 1e-3,
            "{gap} between {} and {}",
            a.name,
            b.name
        );
        assert_ne!(model(a), model(b), "a variant beside itself");
        // The two centerline ends are not one point: each end reaches half the
        // depth times tan(turn / 2) past the joint so that the outer corners
        // meet, and between them they overlap by twice that. (3.2 cm at the
        // sharpest joint of this polyline, which is overlap and no opening.)
        let heading = |m: &Mat34| {
            let d = end(m, 1.5) - end(m, 0.0);
            Vec3::new(d.x, 0.0, d.z).normalized()
        };
        let turn = heading(&a.matrix).dot(heading(&b.matrix)).min(1.0).acos();
        let between = end(&a.matrix, 1.5) - end(&b.matrix, -1.5);
        let between = (between.x * between.x + between.z * between.z).sqrt();
        let overlap = 2.0 * 0.25 * (turn * 0.5).tan();
        assert!((between - overlap).abs() < 2e-3, "{between} {overlap}");
    }
    // It climbs with the ground, which was declared after it.
    let (first, last) = (pieces[0], pieces[pieces.len() - 1]);
    let rise = end(&last.matrix, 1.5).y - end(&first.matrix, -1.5).y;
    assert!(rise > 2.0, "{rise}");
    // The pieces are the run's: its owner, and its item.
    for p in &pieces {
        assert_eq!(p.owner, [0]);
        assert_eq!(p.art.as_ref().unwrap().run, Some(0));
        assert!(p.from_prefab);
    }
    // (An instance is two items, the instance and the prefab's root: count
    // what draws.)
    let drawn = |name: &str| {
        let of = |i: &&DrawItem| i.name.contains(name) && i.model.is_some();
        r.items.iter().filter(of).count()
    };
    assert_eq!(drawn("/cap-"), 13);
    assert_eq!(drawn("/end-"), 2);
    // The same path and seed give the same pieces: on every run, host and
    // build, not only twice in this one.
    assert_eq!(resolve(&scene, &lib, 0.0).items, r.items);
    assert_eq!(digest(&r.items), 0xfc82c4bb3ddf3809);
}

/// The boxes of the run: every solid of it, as physics takes them.
fn run_solids(r: &Resolved) -> Vec<(&DrawItem, Solid)> {
    r.items
        .iter()
        .filter(|i| i.art.as_ref().is_some_and(|a| a.run.is_some()))
        .filter_map(|i| Some((i, i.collider?.world_solid(&i.matrix)?)))
        .collect()
}

#[test]
fn a_run_on_a_slope_collides_as_the_boxes_it_draws() {
    let lib = lib();
    let r = resolve(&scene(&format!("{}, {SLOPE}", wall("Slope"))), &lib, 0.0);
    let solids = run_solids(&r);
    // Every box is exact: turned about Y, not its world bounds.
    let mut yawed = 0;
    for (item, _) in &solids {
        let path = item.collider.unwrap().path(&item.matrix);
        assert!(
            matches!(path, ColliderPath::Yawed(_) | ColliderPath::Box),
            "{}: {path:?}",
            item.name
        );
        yawed += usize::from(matches!(path, ColliderPath::Yawed(_)));
    }
    assert!(yawed > 20, "{yawed} of {}", solids.len());
    // Each sheared segment drawn is held by its boxes, all of it.
    let mut held = 0;
    for piece in segments(&r).iter().filter(|p| p.collider.is_none()) {
        let name = format!("{}#collider", piece.name);
        let boxes: Vec<_> = solids
            .iter()
            .filter(|(i, _)| i.name == name || i.name.starts_with(&format!("{name}-")))
            .map(|(i, _)| {
                let half = match i.collider.unwrap().shape {
                    Shape::Box { half } => half,
                    other => panic!("{other:?}"),
                };
                (i.matrix, half)
            })
            .collect();
        for k in 0..=24 * 4 {
            let (x, corner) = (k / 4, k % 4);
            let pick = |bit: usize, lo: f32, hi: f32| if corner & bit != 0 { hi } else { lo };
            let local = Vec3::new(
                x as f32 / 8.0 - 1.5,
                pick(1, 0.0, 1.0),
                pick(2, -0.25, 0.25),
            );
            let p = piece.matrix.transform_point(local);
            let inside = boxes.iter().any(|(m, half)| {
                let d = p - m.transform_point(Vec3::ZERO);
                let on = |c: usize| d.dot(Vec3::new(m.m[0][c], m.m[1][c], m.m[2][c])).abs();
                on(0) <= half.x + 1e-3 && on(1) <= half.y + 1e-3 && on(2) <= half.z + 1e-3
            });
            assert!(
                inside,
                "{name} leaves {local:?} out of its {} boxes",
                boxes.len()
            );
        }
        held += 1;
    }
    assert!(held > 10, "{held} sheared segments");
}

// What the engine's exact queries see (casts, rays, overlaps). The character
// controller meets a turned box as its world bounds (ADR 0035 §17), so this
// says nothing about how close it gets to a run heading diagonally.
#[test]
fn a_body_beside_a_run_up_a_slope_clears_its_boxes_and_meets_them_on_the_path() {
    let lib = lib();
    let r = resolve(&scene(&format!("{}, {SLOPE}", wall("Slope"))), &lib, 0.0);
    let solids = run_solids(&r);
    // The curve of `curve()`: a quarter circle around (0, 0, radius).
    let radius = 80.0 / std::f32::consts::PI;
    // The body is a 0.6 m box (0.42 m to its corner) and the cap is 0.3 m
    // from the path: 0.8 m from the path is clear of both by 8 cm. As world
    // bounds, a segment heading at 45 degrees reaches 1.24 m.
    let half = Vec3::new(0.3, 0.55, 0.3);
    let touched = |side: f32, a: f32| {
        let out = radius + side;
        let (x, z) = (out * a.sin(), radius - out * a.cos());
        // Feet just above the hill: 4 m of rise over 36 m from x = -3.
        let c = Vec3::new(x, 4.0 * (x + 3.0) / 36.0 + half.y + 0.01, z);
        let body = Aabb::new(c - half, c + half);
        solids.iter().find(|(_, s)| s.overlaps_aabb(&body))
    };
    for k in 0..=400 {
        let a = 0.02 + (std::f32::consts::FRAC_PI_2 - 0.04) * k as f32 / 400.0;
        for side in [0.8f32, -0.8] {
            let hit = touched(side, a).map(|(i, _)| i.name.as_str());
            assert_eq!(hit, None, "side {side} at {a}");
        }
        assert!(touched(0.0, a).is_some(), "a hole in the wall at {a}");
    }
}

#[test]
fn a_body_walks_along_both_sides_of_a_diagonal_run_up_a_slope() {
    let lib = lib();
    // Straight at 45 degrees: where the bounds of a whole segment's box stand
    // 1.5 m past its face.
    let diagonal = wall("Slope").replace(&curve(), "(1.0, 0.0, 1.0), (20.0, 0.0, 20.0)");
    let r = resolve(&scene(&format!("{diagonal}, {SLOPE}")), &lib, 0.0);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    // Nine segments and their nine caps, six boxes each, and the two ends.
    assert_eq!(run_solids(&r).len(), 9 * 2 * 6 + 2);
    let mut surfaces: Vec<Surface<f32>> = run_solids(&r).iter().map(|(_, s)| s.into()).collect();
    let hill = r.items.iter().find(|i| i.name == "hill").unwrap();
    let hill = hill.collider.unwrap().world_solid(&hill.matrix).unwrap();
    surfaces.push((&hill).into());
    // A 0.6 m box reaches 0.42 m toward a wall at 45 degrees, the cap is
    // 0.3 m from the path and a box's bounds 0.25 m past its face at most.
    let (along, across) = (
        std::f32::consts::FRAC_1_SQRT_2,
        Vec3::new(
            -std::f32::consts::FRAC_1_SQRT_2,
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
        ),
    );
    for side in [1.05f32, -1.05] {
        let start = Vec3::new(1.0 + along, 0.0, 1.0 + along) + across * side;
        let y = 4.0 * (start.x + 3.0) / 36.0 + 0.6;
        let config = ControllerConfig {
            snap_down: 0.2,
            step_height: 0.2,
            ..ControllerConfig::new(V3::new(0.3, 0.55, 0.3), 25.0, 20.0).with_max_slope_deg(45.0)
        };
        let mut body = CharacterController::new(config, V3::new(start.x, y, start.z));
        let mut frames = 0;
        while body.pos.x + body.pos.z < 38.0 {
            body.vel.x = along * 3.0;
            body.vel.z = along * 3.0;
            let step = body.step(1.0 / 60.0, &surfaces, &[]);
            assert!(!step.hit_wall, "side {side}: blocked at {:?}", body.pos);
            let off = (body.pos.z - body.pos.x) * along;
            assert!((off - side).abs() < 0.02, "side {side}: pushed to {off}");
            frames += 1;
            assert!(frames < 2000, "side {side}: stuck at {:?}", body.pos);
        }
        let top = 4.0 * (body.pos.x + 3.0) / 36.0;
        assert!((body.pos.y - 0.55 - top).abs() < 0.1, "{:?}", body.pos);
    }
}

#[test]
fn putting_the_grounds_file_away_moves_no_run() {
    let lib = lib();
    let mut scene = scene(&format!("{}, {SLOPE}", wall("Slope")));
    // The hill is another file's of the level.
    scene.entities[1].part = 1;
    let pieces = |away: &[u16]| {
        let mut out = Resolved::default();
        resolve_without_into(&mut out, &scene, &lib, 0.0, Target::Pc, away);
        assert!(out.warnings.is_empty(), "{:?}", out.warnings);
        let runs = out.items.into_iter();
        runs.filter(|i| i.name.starts_with("rw/"))
            .map(|i| (i.name, i.matrix))
            .collect::<Vec<_>>()
    };
    let all = pieces(&[]);
    assert!(all.iter().any(|(_, m)| m.m[1][3] > 1.0), "up the hill");
    assert_eq!(pieces(&[1]), all);
}

#[test]
fn a_run_says_what_is_missing_and_where_it_bends_too_sharply() {
    let lib = lib();
    let sharp = wall("None").replace(
        &curve(),
        "(0.0, 0.0, 0.0), (6.0, 0.0, 0.0), (6.0, 0.0, 6.0)",
    );
    let r = resolve(&scene(&sharp), &lib, 0.0);
    assert!(
        r.warnings
            .iter()
            .any(|w| w.starts_with("rw:") && w.contains("needs a corner part")),
        "{:?}",
        r.warnings
    );
    let unknown = sharp.replace("kits/town", "kits/none");
    let r = resolve(&scene(&unknown), &lib, 0.0);
    assert!(
        r.warnings
            .iter()
            .any(|w| w.contains("unknown kit `kits/none`")),
        "{:?}",
        r.warnings
    );
}

#[test]
fn a_change_of_the_ground_resolves_the_run_again() {
    let lib = lib();
    let mut scene = scene(&format!("{}, {SLOPE}", wall("Slope")));
    let mut r = resolve(&scene, &lib, 0.0);
    scene.entities[1].transform.pos[1] += 1.0;
    assert!(resolve_part(&mut r, &scene, &lib, 0.0, Target::Pc, &[1]).is_none());
    let higher = resolve(&scene, &lib, 0.0);
    let y = |r: &Resolved| segments(r)[6].matrix.m[1][3];
    assert!((y(&higher) - y(&r) - 1.0).abs() < 1e-3);
}

#[test]
fn a_run_resolved_alone_names_itself_by_the_whole_scenes_index() {
    let lib = lib();
    let scene = scene(&format!("{SLOPE}, {}", wall("None")));
    let whole = resolve(&scene, &lib, 0.0);
    let mut part = resolve(&scene, &lib, 0.0);
    assert!(resolve_part(&mut part, &scene, &lib, 0.0, Target::Pc, &[1]).is_some());
    // (The run is not the first item: the hill is.)
    assert_eq!(part.items, whole.items);
}

/// A wall of the kit with a lamp on it, loosened.
fn loose(limits: &str) -> String {
    format!(
        "(name: \"w\", transform: (pos: (3.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), prefab: Some((path: \"prefabs/wall\")), \
         kit: Some((kit: \"kits/town\", part: \"wall\")), loosen: Some({limits}), children: [\
         (name: \"lamp\", transform: (pos: (1.0, 2.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: \"models/rw_a\")))])"
    )
}

#[test]
fn loosen_turns_the_part_its_collider_and_its_children_alike() {
    let lib = lib();
    let still = resolve(&scene(&loose("()")), &lib, 0.0);
    let one = resolve(
        &scene(&loose("(seed: 3, turn: 0.2, offset: 0.004, scale: 0.001)")),
        &lib,
        0.0,
    );
    assert!(one.warnings.is_empty(), "{:?}", one.warnings);
    assert_eq!(still.items.len(), 3);
    // What took the entity's own matrix to the loosened one.
    let point = Vec3::new(1.0, 2.0, 0.25);
    let moved = |r: &Resolved, i: usize| r.items[i].matrix.transform_point(point);
    for i in 0..3 {
        assert!(far(moved(&still, i), moved(&one, i)) > 1e-4, "item {i}");
        assert!(far(moved(&still, i), moved(&one, i)) < 0.03, "item {i}");
    }
    // The part's collider stands where its model is drawn.
    let solid = |r: &Resolved| {
        let part = &r.items[1];
        part.collider.unwrap().world_aabb(&part.matrix)
    };
    assert_ne!(solid(&still), solid(&one));
    // The lamp stays on its place on the wall.
    let on_wall = |r: &Resolved| {
        let (wall, lamp) = (&r.items[0].matrix, &r.items[2].matrix);
        far(end(wall, 0.0), end(lamp, 0.0))
    };
    assert!((on_wall(&still) - on_wall(&one)).abs() < 0.005);
    // Resolving the lamp alone keeps it on the loosened wall.
    let scene = scene(&loose("(seed: 3, turn: 0.2, offset: 0.004, scale: 0.001)"));
    let mut part = resolve(&scene, &lib, 0.0);
    assert!(resolve_part(&mut part, &scene, &lib, 0.0, Target::Pc, &[0, 0]).is_some());
    assert_eq!(part.items, one.items);
    // The same seed again is the same scene.
    let again = resolve(&scene, &lib, 0.0);
    assert_eq!(again.items, one.items);
}

#[test]
fn loosen_never_parts_two_parts_by_more_than_they_hide() {
    let lib = lib();
    let asked = "(seed: 3, turn: 5.0, offset: 0.2, scale: 0.05)";
    let r = resolve(&scene(&loose(asked)), &lib, 0.0);
    // The resolve applies them cut; `scene check` says so.
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    let cut =
        trino_scene::kit::scene::loosen_cut(&lib, &scene(&loose(asked)).entities[0]).expect("cut");
    assert!(cut.turn < 5.0 && cut.offset < 0.2, "{cut:?}");
    let still = resolve(&scene(&loose("()")), &lib, 0.0);
    for x in [-1.5, 1.5] {
        for y in [0.0, 3.0] {
            let at = Vec3::new(x, y, 0.0);
            let drift = far(
                still.items[0].matrix.transform_point(at),
                r.items[0].matrix.transform_point(at),
            );
            assert!(drift <= 0.025 + 1e-4, "{drift}");
        }
    }
}

#[test]
fn a_platform_that_hides_a_run_or_a_loosened_part_collides_as_the_others() {
    let lib = lib();
    let hidden = "platforms: (n64: Some((visible: Some(false)))), ";
    let hide = |text: String| text.replacen("(name: ", &format!("({hidden}name: "), 1);
    let wall = hide(wall("Slope"));
    let part = hide(loose("(seed: 3, turn: 0.2, offset: 0.004, scale: 0.001)"));
    let scene = scene(&format!("{wall}, {SLOPE}, {part}"));
    let solids = |r: &Resolved| -> Vec<Solid> {
        let boxes = r.items.iter();
        boxes
            .filter_map(|i| i.collider?.world_solid(&i.matrix))
            .collect()
    };
    let pc = resolve(&scene, &lib, 0.0);
    let n64 = resolve_for(&scene, &lib, 0.0, Target::N64);
    assert!(n64.warnings.is_empty(), "{:?}", n64.warnings);
    assert!(n64.items.iter().all(|i| i.model.is_none()));
    assert!(solids(&pc).len() > 30, "{}", solids(&pc).len());
    assert_eq!(
        format!("{:?}", solids(&n64)),
        format!("{:?}", solids(&pc)),
        "a wall is in one place on every platform"
    );
}

/// The fuzz `ron` target starts from a kit with a run, so its parser and the
/// run's expansion are reached (`kits/old_town.kit.ron`, copied).
#[test]
fn the_fuzz_seed_is_a_kit_with_a_run() {
    let file =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../fuzz/seeds/ron/kit_old_town");
    let text = std::fs::read_to_string(&file).expect("the seed");
    let kit = trino_scene::kit::Kit::from_ron(&text).unwrap();
    assert!(!kit.runs.is_empty());
}
