//! Kits in a scene (issue #370): a run expands into ordinary instances,
//! follows the ground it is told to, and loosen turns a part, its collider
//! and what it holds alike.

use trino_core::{Mat34, Vec3};
use trino_scene::kit::Kit;
use trino_scene::{
    DrawItem, Library, ModelBounds, Prefab, Resolved, Scene, Target, resolve, resolve_part,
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
    }
    // It climbs with the ground, which was declared after it.
    let (first, last) = (pieces[0], pieces[pieces.len() - 1]);
    let rise = end(&last.matrix, 1.5).y - end(&first.matrix, -1.5).y;
    assert!(rise > 2.0, "{rise}");
    // The pieces are the run's: its owner, and its item.
    for p in &pieces {
        assert_eq!(p.owner, [0]);
        assert_eq!(p.art.as_ref().unwrap().run, Some(0));
        assert!(p.from_prefab && p.collider.is_some());
    }
    assert_eq!(
        r.items.iter().filter(|i| i.name.contains("/cap-")).count(),
        13
    );
    assert_eq!(
        r.items.iter().filter(|i| i.name.contains("/end-")).count(),
        2
    );
    // The same path and seed give the same pieces.
    assert_eq!(resolve(&scene, &lib, 0.0).items, r.items);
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
