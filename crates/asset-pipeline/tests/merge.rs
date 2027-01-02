//! What static merging must not change (issue #378, ADR 0134): collision,
//! sounds, names and tags stay where they were, a game's targets are refused,
//! and the decision follows each platform's costs.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use trino_asset_pipeline::memory;
use trino_asset_pipeline::model::{MeshData, SubmeshData};
use trino_asset_pipeline::products::{self, Edit, Kind, MapMeshes, Products, Request, Stages};
use trino_asset_pipeline::{BakeMode, Manifest, Platform};
use trino_core::BakedScene;
use trino_core::HwTier;
use trino_core::scene::{lod_start, lod_view};
use trino_scene::bake::to_tscn_of;
use trino_scene::{Library, Resolved, Scene, Target, resolve_for};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A flat square facing +Y, `n` by `n` quads.
fn slab(n: u32) -> Vec<u8> {
    let mut m = MeshData::default();
    for z in 0..=n {
        for x in 0..=n {
            let at = |i: u32| i as f32 / n as f32 - 0.5;
            m.positions.push([at(x), 0.0, at(z)]);
            m.normals.push([0.0, 1.0, 0.0]);
            m.colors.push([200, 190, 180, 255]);
        }
    }
    for z in 0..n {
        for x in 0..n {
            let a = z * (n + 1) + x;
            let b = a + n + 1;
            m.indices.extend([a, b, a + 1, a + 1, b, b + 1]);
        }
    }
    m.encode().unwrap()
}

fn models() -> BTreeMap<String, Vec<u8>> {
    BTreeMap::from([
        ("models/a".to_string(), slab(2)),
        ("models/b".to_string(), slab(3)),
        ("models/c".to_string(), slab(4)),
    ])
}

fn scene(entities: &str) -> Scene {
    Scene::from_ron(&format!(
        r#"(version: 18, name: "s", entities: [{entities}])"#
    ))
    .unwrap_or_else(|e| panic!("{e}"))
}

/// A `static` model at `x`, with `extra` fields.
fn piece(name: &str, model: &str, x: f32, extra: &str) -> String {
    format!(
        r#"(name: "{name}", static: true, transform: (pos: ({x:?}, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
            model: Some((path: "models/{model}")), {extra}),"#
    )
}

fn run(
    resolved: &Resolved,
    target: Target,
    models: &BTreeMap<String, Vec<u8>>,
    project: &Path,
) -> Products {
    let manifest = Manifest::load(&repo().join("assets/manifest.toml")).unwrap();
    let lib = Library::default();
    let meshes = MapMeshes { models, project };
    let req = Request {
        scene: "s",
        target,
        lib: &lib,
        manifest: &manifest,
        meshes: &meshes,
        stages: Stages(Stages::MERGE.0 | Stages::PROXIES.0),
        cancel: None,
    };
    let made = products::generate(resolved, &req);
    assert!(made.problems.is_empty(), "{:?}", made.problems);
    made
}

fn baked(scene: &Scene, resolved: &Resolved) -> BakedScene {
    let (bytes, warnings) = to_tscn_of(scene, resolved, &Default::default());
    assert!(warnings.is_empty(), "{warnings:?}");
    BakedScene::parse(Box::leak(bytes.into_boxed_slice())).unwrap()
}

/// What a game reads of a node that has more than a model.
fn kept(s: &BakedScene) -> Vec<String> {
    s.nodes()
        .filter(|n| n.collider.is_some() || n.sound.is_some() || !n.tags.is_empty())
        .map(|n| {
            format!(
                "{} {:?} {:?} {:?} {:?}",
                n.name, n.matrix, n.collider, n.sound, n.tags
            )
        })
        .collect()
}

#[test]
fn collision_sounds_and_names_stay() {
    let solid = r#"collider: Some((shape: Box(size: (1.0, 0.2, 1.0))))"#;
    let text = [
        piece("floor0", "a", 0.0, solid),
        piece("floor1", "b", 1.1, solid),
        piece(
            "fountain",
            "a",
            2.2,
            r#"sound: Some((path: "sounds/jump"))"#,
        ),
        piece("marked", "b", 3.3, r#"tags: ["well"]"#),
        piece("bare0", "a", 4.4, ""),
        piece("bare1", "b", 5.5, ""),
    ]
    .concat();
    let scene = scene(&text);
    let models = models();
    for target in Target::EVERY {
        let resolved = resolve_for(&scene, &Library::default(), 0.0, target);
        assert!(resolved.warnings.is_empty(), "{:?}", resolved.warnings);
        let plain = baked(&scene, &resolved);
        let made = run(&resolved, target, &models, &repo());
        assert!(!made.models.is_empty(), "{target:?}: {:?}", made.report);
        let mut applied = resolved.clone();
        products::apply(&mut applied, &made);
        let merged = baked(&scene, &applied);
        assert_eq!(kept(&plain), kept(&merged), "{target:?}");
        assert_eq!(
            format!("{:?}", plain.physics()),
            format!("{:?}", merged.physics()),
            "{target:?}: collision"
        );
        // The bare ones leave, the rest stay as markers.
        let edits: Vec<&Edit> = made.edits.iter().map(|e| &e.1).collect();
        assert_eq!(
            edits.iter().filter(|e| ***e == Edit::Drop).count(),
            2,
            "{target:?}: {edits:?}"
        );
        assert!(merged.find("bare0").is_none());
        assert!(merged.find("fountain").is_some_and(|n| n.model.is_none()));
    }
}

#[test]
fn the_scene_check_refuses_what_a_game_moves_or_looks_up() {
    let text = [
        piece("spins", "a", 0.0, r#"anim_graph: Some((graph: "anim/x"))"#),
        piece(
            "door",
            "a",
            1.0,
            r#"props: Some((kind: "door", fields: []))"#,
        ),
        piece("leaf", "a", 2.0, ""),
        // A prop that names `leaf`: a door's part.
        r#"(name: "hinge", props: Some((kind: "hinge", fields: [(key: "leaf", value: Entity("leaf"))]))),"#
            .to_string(),
        piece(
            "gone",
            "a",
            3.0,
            r#"platforms: (n64: Some((visible: Some(false))))"#,
        ),
    ]
    .concat();
    let resolved = resolve_for(&scene(&text), &Library::default(), 0.0, Target::Pc);
    let said = resolved.warnings.join("\n");
    for (entity, why) in [
        ("spins", "`anim_graph`"),
        ("door", "`props`"),
        ("leaf", "prop that refers to it"),
        ("gone", "`visible`"),
    ] {
        assert!(
            resolved
                .warnings
                .iter()
                .any(|w| w.starts_with(entity) && w.contains(why)),
            "{entity}: {said}"
        );
    }
}

#[test]
fn a_piece_left_out_on_a_platform_is_static_where_it_is() {
    // `disabled` is the bake's business: nothing changes while the game
    // runs. Of the piece's own, or under a static group.
    let out = r#"platforms: (n64: Some((disabled: true)))"#;
    let group = format!(
        r#"(name: "kit", static: true, children: [
            (name: "part", model: Some((path: "models/b")), {out}),
        ]),"#
    );
    let text = [
        piece("one", "a", 0.0, ""),
        piece("own", "b", 1.1, out),
        group,
    ]
    .concat();
    let draws = |target: Target| {
        let resolved = resolve_for(&scene(&text), &Library::default(), 0.0, target);
        assert!(resolved.warnings.is_empty(), "{:?}", resolved.warnings);
        let drawn = resolved.items.iter().filter(|i| i.model.is_some()).count();
        let made = run(&resolved, target, &models(), &repo());
        (
            drawn,
            made.report
                .stages
                .first()
                .map_or(drawn as u32, |s| s.draws_after),
        )
    };
    assert_eq!(draws(Target::Pc), (3, 1));
    assert_eq!(draws(Target::N64), (1, 1));
}

#[test]
fn the_decision_follows_the_platform() {
    let row = |n: u32, extra: &str| {
        // (All of them in one square of the ground.)
        let step = if n > 6 { 0.15 } else { 1.1 };
        let text: String = (0..n)
            .map(|i| {
                let model = ["a", "b"][i as usize % 2];
                piece(&format!("p{i}"), model, i as f32 * step, extra)
            })
            .collect();
        resolve_for(&scene(&text), &Library::default(), 0.0, Target::Pc)
    };
    let models = models();
    // (A scene where nothing may merge makes no report.)
    let draws = |r: &Resolved, target: Target, models: &BTreeMap<String, Vec<u8>>| {
        let made = run(r, target, models, &repo());
        let as_it_is = r.items.iter().filter(|i| i.model.is_some()).count() as u32;
        made.report
            .stages
            .first()
            .map_or(as_it_is, |s| s.draws_after)
    };

    // PC: two meshes, few copies of each: one draw.
    assert_eq!(draws(&row(6, ""), Target::Pc, &models), 1);
    // Twenty copies of each instance already.
    assert_eq!(draws(&row(40, ""), Target::Pc, &models), 40);
    // One mesh repeated instances already too.
    let one = BTreeMap::from([
        ("models/a".to_string(), slab(2)),
        ("models/b".to_string(), slab(2)),
    ]);
    let same = {
        let text: String = (0..6)
            .map(|i| piece(&format!("p{i}"), "a", i as f32, ""))
            .collect();
        resolve_for(&scene(&text), &Library::default(), 0.0, Target::Pc)
    };
    assert_eq!(draws(&same, Target::Pc, &one), 6);
    // The consoles merge copies too: fewer commands.
    assert_eq!(draws(&same, Target::N64, &one), 1);
    // `Never` and `Always`.
    assert_eq!(draws(&row(6, "merge: Never,"), Target::Pc, &models), 6);
    assert_eq!(draws(&row(40, "merge: Always,"), Target::Pc, &models), 1);

    // A piece over 2 m stays apart on the PC and the Web, where its draw
    // costs less than its overdraw would; the consoles and `Always` take it.
    let pair = |extra: &str, target: Target| {
        let text: String = ["a", "b"]
            .iter()
            .enumerate()
            .map(|(i, model)| {
                format!(
                    r#"(name: "big{i}", static: true, {extra} transform: (pos: ({}.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (4.0, 1.0, 4.0)),
                        model: Some((path: "models/{model}"))),"#,
                    i
                )
            })
            .collect();
        resolve_for(&scene(&text), &Library::default(), 0.0, target)
    };
    for (target, drawn) in [
        (Target::Pc, 2),
        (Target::Web, 2),
        (Target::N3ds, 1),
        (Target::N64, 1),
    ] {
        assert_eq!(
            draws(&pair("", target), target, &models),
            drawn,
            "{target:?}"
        );
    }
    assert_eq!(
        draws(&pair("merge: Always,", Target::Pc), Target::Pc, &models),
        1
    );
    let said = run(&pair("", Target::Pc), Target::Pc, &models, &repo()).report;
    assert!(
        said.stages[0]
            .decisions
            .iter()
            .any(|d| d.contains("too big to gain")),
        "{said:?}"
    );

    // A console's budget is `trino.toml`'s.
    let poor = tempfile::tempdir().unwrap();
    std::fs::write(poor.path().join("trino.toml"), "[products]\nmerge_kb = 0\n").unwrap();
    let made = run(&row(6, ""), Target::N64, &models, poor.path());
    assert!(made.models.is_empty(), "{:?}", made.report);
    assert!(
        made.report.stages[0]
            .decisions
            .iter()
            .any(|d| d.contains("over the 0 KB merge budget")),
        "{:?}",
        made.report.stages[0].decisions
    );
}

/// A house on a ground: a roof, four walls, a cellar under the ground, a
/// table inside its room and a door that moves.
fn house(proxy: &str) -> Scene {
    house_with(proxy, "")
}

/// The house, its table and stool with `small`.
fn house_with(proxy: &str, small: &str) -> Scene {
    let part = |name: &str, model: &str, at: &str, extra: &str| {
        format!(
            r#"(name: "{name}", transform: (pos: {at}, {extra}), model: Some((path: "models/{model}"))),"#
        )
    };
    let light = |name: &str, model: &str, at: &str| {
        format!(
            r#"(name: "{name}", transform: (pos: {at}, rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/{model}")), {small}),"#
        )
    };
    let parts = [
        part(
            "roof",
            "a",
            "(0.0, 3.0, 0.0)",
            "rot: (0.0, 0.0, 0.0), scale: (4.0, 1.0, 4.0)",
        ),
        part(
            "south",
            "b",
            "(0.0, 1.5, 2.0)",
            "rot: (90.0, 0.0, 0.0), scale: (4.0, 1.0, 3.0)",
        ),
        part(
            "north",
            "b",
            "(0.0, 1.5, -2.0)",
            "rot: (-90.0, 0.0, 0.0), scale: (4.0, 1.0, 3.0)",
        ),
        part(
            "east",
            "b",
            "(2.0, 1.5, 0.0)",
            "rot: (0.0, 0.0, -90.0), scale: (3.0, 1.0, 4.0)",
        ),
        part(
            "west",
            "b",
            "(-2.0, 1.5, 0.0)",
            "rot: (0.0, 0.0, 90.0), scale: (3.0, 1.0, 4.0)",
        ),
        part(
            "cellar",
            "a",
            "(0.0, -1.0, 0.0)",
            "rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)",
        ),
        light("table", "a", "(0.0, 1.0, 0.0)"),
        // (Small pieces of two meshes.)
        light("stool", "b", "(0.9, 0.9, 0.0)"),
    ]
    .concat();
    let ground = part(
        "ground",
        "a",
        "(0.0, 0.0, 0.0)",
        "rot: (0.0, 0.0, 0.0), scale: (40.0, 1.0, 40.0)",
    );
    scene(&format!(
        r#"{ground}
        (name: "house", static: true, proxy: {proxy}, transform: (pos: (6.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
            collider: Some((shape: Box(size: (4.0, 3.0, 4.0)))), children: [
            {parts}
            (name: "room", transform: (pos: (0.0, 1.5, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), vis: Some(Cell(size: (3.8, 2.8, 3.8)))),
            (name: "door", static: false, transform: (pos: (1.0, 1.0, 2.1), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
                model: Some((path: "models/a"))),
        ]),"#
    ))
}

#[test]
fn a_proxy_replaces_a_building_without_a_jump() {
    // (The walls draw these meshes on, so the PC would not merge the two.)
    let scene = house_with("At(30.0)", "merge: Always");
    let models = models();
    for target in Target::EVERY {
        let resolved = resolve_for(&scene, &Library::default(), 0.0, target);
        assert!(resolved.warnings.is_empty(), "{:?}", resolved.warnings);
        let made = run(&resolved, target, &models, &repo());

        let proxies: Vec<_> = (0..made.models.len())
            .filter(|&i| made.models[i].kind == Kind::Proxy)
            .collect();
        assert_eq!(proxies.len(), 1, "{target:?}: {:?}", made.report);
        let proxy = &made.models[proxies[0]];
        // The roof and walls at most: no cellar, no table, no door.
        assert!(
            proxy.tris > 0 && proxy.tris <= 80,
            "{target:?}: {}",
            proxy.tris
        );
        let (lo, hi) = trino_core::Mesh::from_tmdl(&proxy.tmdl)
            .unwrap()
            .aabb()
            .unwrap();
        assert!(lo.y > -0.1 && hi.y < 3.1, "{target:?}: {lo:?} {hi:?}");
        assert!(hi.x > 1.8 && lo.x < -1.8, "{target:?}: {lo:?} {hi:?}");

        let node = made
            .nodes
            .iter()
            .find(|n| n.lod.iter().any(|l| l.2 == Some(proxies[0])))
            .unwrap();
        assert_eq!(node.model, None);
        assert_eq!(node.lod, [(30.0, 0.0, Some(proxies[0]))]);
        // The clusters leave at the distance the proxy comes, measured from
        // its origin.
        let clusters: Vec<_> = made.nodes.iter().filter(|n| n.root.is_some()).collect();
        assert!(!clusters.is_empty(), "{target:?}");
        for c in clusters {
            assert_eq!(c.matrix, node.matrix, "{target:?}");
            assert_eq!(c.lod.last(), Some(&(30.0, 0.0, None)), "{target:?}");
        }
        // Every static piece under the house that still draws leaves too,
        // never before; the door that is not static stays.
        let root = resolved.items.iter().position(|i| i.name == "house");
        let root = root.unwrap() as u32;
        let mut applied = resolved.clone();
        products::apply(&mut applied, &made);
        for item in &resolved.items {
            let under = item.art.as_ref().and_then(|a| a.proxy_root) == Some(root);
            if !under || item.model.is_none() {
                continue;
            }
            let Some(now) = applied.items.iter().find(|i| i.name == item.name) else {
                continue;
            };
            if !item.art.as_ref().is_some_and(|a| a.fixed) {
                assert!(now.lod.is_empty(), "{target:?}: {}", now.name);
            } else if now.model.is_some() {
                let cull = now.lod.last().expect("a cull level");
                assert!(cull.distance >= 30.0, "{target:?}: {}", now.name);
            }
        }
        assert_eq!(
            format!("{:?}", baked(&scene, &resolved).physics()),
            format!("{:?}", baked(&scene, &applied).physics()),
            "{target:?}: collision"
        );
    }

    // `Auto` switches where its error is a pixel, past the building.
    let scene = house("Auto");
    let resolved = resolve_for(&scene, &Library::default(), 0.0, Target::Pc);
    let made = run(&resolved, Target::Pc, &models, &repo());
    let level = made
        .nodes
        .iter()
        .flat_map(|n| &n.lod)
        .find(|l| l.2.is_some());
    let (distance, reach, _) = *level.expect("a proxy");
    assert!(distance > 5.0 && reach > 0.0, "{distance} {reach}");
}

#[test]
fn a_cluster_keeps_its_surface_maps() {
    let text = [piece("a0", "a", 0.0, ""), piece("b0", "b", 1.1, "")].concat();
    let scene = scene(&text);
    // (Texture coordinates, which the maps need.)
    let uvs = |n| {
        let mut m = MeshData::from_tmdl(&slab(n)).unwrap();
        m.uvs = m.positions.iter().map(|p| [p[0], p[2]]).collect();
        m.keep_uvs = true;
        m.encode().unwrap()
    };
    let models = BTreeMap::from([
        ("models/a".to_string(), uvs(2)),
        ("models/b".to_string(), uvs(3)),
    ]);
    let mut resolved = resolve_for(&scene, &Library::default(), 0.0, Target::Pc);
    let mut maps = trino_core::Surface::NONE;
    maps.maps.normal = trino_core::SpriteId(7);
    for item in &mut resolved.items {
        item.surface = Some(maps);
    }
    let made = run(&resolved, Target::Pc, &models, &repo());
    assert_eq!(made.models.len(), 1, "{:?}", made.report);
    let cluster = MeshData::from_tmdl(&made.models[0].tmdl).unwrap();
    assert_eq!(cluster.uvs.len(), cluster.positions.len());
    let mut applied = resolved.clone();
    products::apply(&mut applied, &made);
    let drawn: Vec<_> = applied.items.iter().filter(|i| i.model.is_some()).collect();
    assert_eq!(drawn.len(), 1);
    assert_eq!(drawn[0].surface.map(|s| s.maps), Some(maps.maps));

    // Other maps keep apart.
    resolved.items[0].surface = None;
    let made = run(&resolved, Target::Pc, &models, &repo());
    assert!(made.models.is_empty(), "{:?}", made.report);
}

/// A merged mesh is one draw at one place in the batch.
#[test]
fn draws_of_another_order_keep_apart() {
    let text = [piece("a0", "a", 0.0, ""), piece("b0", "b", 1.1, "")].concat();
    let scene = scene(&text);
    let mut resolved = resolve_for(&scene, &Library::default(), 0.0, Target::Pc);
    for item in &mut resolved.items {
        item.params = item.params.with_order(1);
    }
    let made = run(&resolved, Target::Pc, &models(), &repo());
    assert_eq!(made.models.len(), 1, "{:?}", made.report);
    resolved.items[0].params = resolved.items[0].params.with_order(0);
    let made = run(&resolved, Target::Pc, &models(), &repo());
    assert!(made.models.is_empty(), "{:?}", made.report);
}

/// An entity at `pos`, turned `rot`, stretched `scale`, with `rest`.
fn entity(name: &str, pos: [f32; 3], rot: [f32; 3], scale: [f32; 3], rest: &str) -> String {
    let t = |v: [f32; 3]| format!("({:?}, {:?}, {:?})", v[0], v[1], v[2]);
    format!(
        r#"(name: "{name}", transform: (pos: {}, rot: {}, scale: {}), {rest}),"#,
        t(pos),
        t(rot),
        t(scale)
    )
}

/// An upright piece of `models/<model>` at `pos`.
fn upright(name: &str, model: &str, pos: [f32; 3], extra: &str) -> String {
    let rest = format!(r#"model: Some((path: "models/{model}")), {extra}"#);
    entity(name, pos, [0.0; 3], [1.0; 3], &rest)
}

/// A house at the origin, turned `yaw` degrees, with `fields` and `children`.
fn a_house(yaw: f32, fields: &str, children: &str) -> Scene {
    let rest = format!("static: true, {fields}, children: [{children}]");
    scene(&entity("house", [0.0; 3], [0.0, yaw, 0.0], [1.0; 3], &rest))
}

/// The nodes that draw a cluster under a proxy.
fn under_a_proxy(made: &Products) -> Vec<&products::GenNode> {
    let clusters = made.nodes.iter();
    clusters
        .filter(|n| n.root.is_some() && n.model.is_some())
        .collect()
}

#[test]
fn a_room_under_a_proxy_keeps_its_own_clusters() {
    // A table in a room in the walls' material, before the walls in order.
    let table = [
        upright("t0", "a", [0.0, 0.5, 0.0], ""),
        upright("t1", "b", [0.5, 0.5, 0.5], ""),
    ]
    .concat();
    let room = entity(
        "room",
        [0.0, 1.0, 0.0],
        [0.0; 3],
        [1.0; 3],
        &format!("vis: Some(Cell(size: (3.0, 2.0, 3.0))), children: [{table}]"),
    );
    let walls = [
        upright("w0", "a", [-1.0, 1.0, 2.0], ""),
        upright("w1", "b", [1.0, 1.0, 2.0], ""),
    ]
    .concat();
    let scene = a_house(
        0.0,
        "merge: Always, proxy: At(30.0)",
        &format!("{room}{walls}"),
    );
    let models = models();
    for target in [Target::Pc, Target::N64] {
        let resolved = resolve_for(&scene, &Library::default(), 0.0, target);
        let cell = resolved.items.iter().find(|i| i.name.ends_with("t0"));
        let cell = cell.map(|i| i.cell).unwrap();
        assert_ne!(cell, trino_core::NO_CELL);
        let made = run(&resolved, target, &models, &repo());
        let mut cells: Vec<u8> = under_a_proxy(&made).iter().map(|n| n.cell).collect();
        cells.sort_unstable();
        assert_eq!(cells, [cell, trino_core::NO_CELL], "{target:?}");
    }
}

#[test]
fn a_proxy_leaves_no_hole_on_a_small_picture() {
    let cast = r#"shadow: Some((cast: Mesh))"#;
    // (A level placed by hand is the model's.)
    let far = |name: &str, model: &str, pos: [f32; 3]| {
        let rest = format!(
            r#"merge: Always, model: Some((path: "models/{model}", lod: [(distance: 12.0, path: Some("models/a"))]))"#
        );
        entity(name, pos, [0.0; 3], [1.0; 3], &rest)
    };
    let parts = [
        // What stays unmerged: casters on the consoles, `merge: Never`.
        upright("north", "a", [0.0, 1.0, -4.0], cast),
        upright("south", "b", [0.0, 1.0, 4.0], cast),
        upright("never", "a", [3.0, 1.0, 0.0], "merge: Never"),
        // Merged, with a level placed by hand, away from the house's origin.
        far("m0", "a", [-3.0, 0.5, 0.0]),
        far("m1", "b", [-3.0, 0.5, 1.0]),
    ]
    .concat();
    let models = models();
    for proxy in ["Auto", "At(30.0)"] {
        let scene = a_house(0.0, &format!("proxy: {proxy}"), &parts);
        // (The bias each picks with: the PC's Low and High, a console's one.)
        for (target, bias) in [(Target::N64, 1.0), (Target::Pc, 0.6), (Target::Pc, 1.0)] {
            let resolved = resolve_for(&scene, &Library::default(), 0.0, target);
            let made = run(&resolved, target, &models, &repo());
            let node = made
                .nodes
                .iter()
                .find(|n| n.root.is_none() && n.model.is_none());
            let (d, r, _) = node.expect("the proxy").lod[0];
            let away = |m: &trino_core::Mat34| {
                let (x, y, z) = (m.m[0][3], m.m[1][3], m.m[2][3]);
                (x * x + y * y + z * z).sqrt()
            };
            let mut left = 0;
            let mut merged = 0;
            for lines in [240.0, 1080.0] {
                let scales = (bias, lod_view(lines, 60f32.to_radians()));
                for drawn in [false, true] {
                    let proxy_at = lod_start(d, r, scales, drawn);
                    for (i, edit) in &made.edits {
                        let Edit::Cull { distance, reach } = *edit else {
                            continue;
                        };
                        let item = &resolved.items[*i as usize];
                        left += 1;
                        // Seen from its far side, the proxy's pivot is that
                        // much farther than the piece.
                        let member = lod_start(distance, reach, scales, drawn);
                        let need = proxy_at + away(&item.matrix);
                        assert!(
                            member >= need - 1e-3,
                            "{proxy} {target:?} {lines} bias {bias}: {} leaves at {member}, {need}",
                            item.name
                        );
                    }
                    // No merged level comes before its members' own.
                    for n in under_a_proxy(&made) {
                        for &(cd, cr, _) in n.lod.iter().filter(|l| l.2.is_some()) {
                            merged += 1;
                            let cluster = lod_start(cd, cr, scales, drawn);
                            let member = lod_start(12.0, 0.0, scales, drawn);
                            let need = member + (10.0f32).sqrt();
                            assert!(
                                cluster >= need - 1e-3,
                                "{proxy} {target:?} bias {bias}: {} at {cluster}, {need}",
                                n.name
                            );
                        }
                    }
                }
            }
            assert!(left > 0, "{proxy} {target:?}: nothing left unmerged");
            assert!(merged > 0, "{proxy} {target:?}: no merged level");
        }
    }
}

/// The area of the proxy's mesh.
fn proxy_area(scene: &Scene, models: &BTreeMap<String, Vec<u8>>) -> f32 {
    let resolved = resolve_for(scene, &Library::default(), 0.0, Target::Pc);
    let made = run(&resolved, Target::Pc, models, &repo());
    let proxy = made.models.iter().find(|m| m.kind == Kind::Proxy);
    let mesh = MeshData::from_tmdl(&proxy.expect("a proxy").tmdl).unwrap();
    let mut sum = 0.0;
    for t in mesh.indices.chunks(3) {
        let p: [[f32; 3]; 3] = std::array::from_fn(|k| mesh.positions[t[k] as usize]);
        let [u, v]: [[f32; 3]; 2] =
            std::array::from_fn(|e| std::array::from_fn(|k| p[e + 1][k] - p[0][k]));
        let n = [
            u[1] * v[2] - u[2] * v[1],
            u[2] * v[0] - u[0] * v[2],
            u[0] * v[1] - u[1] * v[0],
        ];
        sum += (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt() * 0.5;
    }
    sum
}

#[test]
fn a_turned_house_keeps_its_walls() {
    // Each wall in three pieces, as a kit lays them.
    let mut parts = String::new();
    let third = 4.0 / 3.0;
    for (k, along) in [-third, 0.0, third].into_iter().enumerate() {
        for (side, pos, rot, scale) in [
            ("s", [along, 1.5, 2.0], [90.0, 0.0, 0.0], [third, 1.0, 3.0]),
            (
                "n",
                [along, 1.5, -2.0],
                [-90.0, 0.0, 0.0],
                [third, 1.0, 3.0],
            ),
            ("e", [2.0, 1.5, along], [0.0, 0.0, -90.0], [3.0, 1.0, third]),
            ("w", [-2.0, 1.5, along], [0.0, 0.0, 90.0], [3.0, 1.0, third]),
        ] {
            let rest = r#"model: Some((path: "models/b"))"#;
            parts += &entity(&format!("{side}{k}"), pos, rot, scale, rest);
        }
    }
    parts += &entity(
        "room",
        [0.0, 1.5, 0.0],
        [0.0; 3],
        [1.0; 3],
        "vis: Some(Cell(size: (3.8, 2.8, 3.8)))",
    );
    // (And a table indoors, which no proxy shows.)
    parts += &upright("table", "a", [0.0, 1.0, 0.0], "");
    let models = models();
    let straight = proxy_area(&a_house(0.0, "proxy: At(30.0)", &parts), &models);
    assert!((straight - 48.0).abs() < 1.0, "{straight}");
    let turned = proxy_area(&a_house(45.0, "proxy: At(30.0)", &parts), &models);
    assert!((turned - straight).abs() < 1.0, "{turned} of {straight}");
}

#[test]
fn clusters_under_a_proxy_keep_to_the_budget() {
    let models = models();
    let house = |n: u32| {
        let parts: String = (0..n)
            .map(|i| upright(&format!("p{i}"), "a", [i as f32 * 0.3, 1.0, 0.0], ""))
            .collect();
        a_house(0.0, "proxy: At(30.0)", &parts)
    };
    let left = |made: &Products| {
        let culls = made.edits.iter();
        culls.filter(|e| matches!(e.1, Edit::Cull { .. })).count()
    };

    // A console's budget holds under a proxy too (an authored one, which
    // takes none of it).
    let poor = tempfile::tempdir().unwrap();
    std::fs::write(poor.path().join("trino.toml"), "[products]\nmerge_kb = 0\n").unwrap();
    let parts: String = (0..4)
        .map(|i| upright(&format!("p{i}"), "a", [i as f32 * 0.3, 1.0, 0.0], ""))
        .collect();
    let authored = a_house(0.0, r#"proxy: Model("models/c", 30.0)"#, &parts);
    let resolved = resolve_for(&authored, &Library::default(), 0.0, Target::N64);
    let made = run(&resolved, Target::N64, &models, poor.path());
    assert!(under_a_proxy(&made).is_empty(), "{:?}", made.report);
    assert_eq!(left(&made), 4, "{:?}", made.edits);

    // Copies of one mesh instance on the PC, under a proxy too.
    let resolved = resolve_for(&house(12), &Library::default(), 0.0, Target::Pc);
    let made = run(&resolved, Target::Pc, &models, &repo());
    assert!(under_a_proxy(&made).is_empty(), "{:?}", made.report);
    assert_eq!(left(&made), 12, "{:?}", made.edits);
}

/// The items a product leaves no draw of their own.
fn taken(made: &Products, resolved: &Resolved) -> Vec<String> {
    let edits = made.edits.iter();
    edits
        .filter(|e| matches!(e.1, Edit::Drop | Edit::NoModel))
        .map(|e| resolved.items[e.0 as usize].name.clone())
        .collect()
}

#[test]
fn a_caster_under_a_proxy_leaves_on_its_frame() {
    // On a console a caster joins no other, but none may be drawn beside the
    // proxy: its walls would fight the proxy's.
    let cast = r#"shadow: Some((cast: Mesh))"#;
    let parts = [
        upright("north", "a", [0.0, 1.0, -4.0], cast),
        upright("south", "b", [0.0, 1.0, 4.0], cast),
    ]
    .concat();
    let scene = a_house(0.0, "proxy: At(30.0)", &parts);
    let resolved = resolve_for(&scene, &Library::default(), 0.0, Target::N64);
    let made = run(&resolved, Target::N64, &models(), &repo());
    let mut names = taken(&made, &resolved);
    names.sort();
    assert_eq!(names, ["house/north", "house/south"], "{:?}", made.edits);
    let nodes = under_a_proxy(&made);
    assert_eq!(nodes.len(), 2);
    for n in nodes {
        assert_eq!(n.lod.last(), Some(&(30.0, 0.0, None)), "{}", n.name);
        assert_ne!(n.params.shadow, trino_core::shadow::ShadowCast::None);
    }
}

#[test]
fn a_tall_house_casts_a_blob_as_wide_as_it_stands() {
    let cast = r#"model: Some((path: "models/b")), shadow: Some((cast: Mesh))"#;
    let parts = [
        ("s", [0.0, 5.0, 2.0], [90.0, 0.0, 0.0], [4.0, 1.0, 10.0]),
        ("n", [0.0, 5.0, -2.0], [-90.0, 0.0, 0.0], [4.0, 1.0, 10.0]),
        ("e", [2.0, 5.0, 0.0], [0.0, 0.0, -90.0], [10.0, 1.0, 4.0]),
        ("w", [-2.0, 5.0, 0.0], [0.0, 0.0, 90.0], [10.0, 1.0, 4.0]),
    ]
    .map(|(name, pos, rot, scale)| entity(name, pos, rot, scale, cast))
    .concat();
    let scene = a_house(0.0, "proxy: At(30.0)", &parts);
    let resolved = resolve_for(&scene, &Library::default(), 0.0, Target::N64);
    let made = run(&resolved, Target::N64, &models(), &repo());
    let proxy = made.nodes.iter().find(|n| n.root.is_none());
    let shadow = proxy.expect("the proxy").params.shadow;
    let trino_core::shadow::ShadowCast::Auto { blob_radius } = shadow else {
        panic!("{shadow:?}");
    };
    assert!((blob_radius - 2.0).abs() < 0.1, "{blob_radius}");
}

#[test]
fn two_houses_may_share_a_name() {
    let house = |x: f32| {
        let parts = [
            upright("w0", "a", [-1.0, 1.0, 0.0], "merge: Always"),
            upright("w1", "b", [1.0, 1.0, 0.0], "merge: Always"),
        ]
        .concat();
        let rest = format!("static: true, proxy: At(30.0), children: [{parts}]");
        entity("house", [x, 0.0, 0.0], [0.0; 3], [1.0; 3], &rest)
    };
    let scene = scene(&[house(0.0), house(20.0)].concat());
    let resolved = resolve_for(&scene, &Library::default(), 0.0, Target::Pc);
    let made = run(&resolved, Target::Pc, &models(), &repo());
    for kind in [Kind::Proxy, Kind::Cluster] {
        let mut names: Vec<&String> = (made.models.iter())
            .filter(|m| m.kind == kind)
            .map(|m| &m.name)
            .collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), 2, "{kind:?} {names:?}");
    }
}

#[test]
fn a_mesh_copied_many_times_leaves_the_rest_to_merge() {
    let mut entities = String::new();
    for i in 0..12 {
        entities += &piece(&format!("a{i}"), "a", i as f32 * 0.2, "");
    }
    for i in 0..3 {
        entities += &piece(&format!("b{i}"), "b", i as f32 * 0.2, "");
        entities += &piece(&format!("c{i}"), "c", i as f32 * 0.2, "");
    }
    let scene = scene(&entities);
    let resolved = resolve_for(&scene, &Library::default(), 0.0, Target::Pc);
    let made = run(&resolved, Target::Pc, &models(), &repo());
    let mut names = taken(&made, &resolved);
    names.sort();
    assert_eq!(
        names,
        ["b0", "b1", "b2", "c0", "c1", "c2"],
        "{:?}",
        made.report
    );
}

#[test]
fn pieces_culled_far_apart_share_no_cluster() {
    let mut entities = String::new();
    for (i, at) in [10.0, 10.0, 100.0, 100.0].into_iter().enumerate() {
        let rest = format!(
            r#"static: true, model: Some((path: "models/a", lod: [(distance: {at:?}, path: None)]))"#
        );
        let pos = [i as f32 * 0.5, 0.0, 0.0];
        entities += &entity(&format!("p{i}"), pos, [0.0; 3], [1.0; 3], &rest);
    }
    let scene = scene(&entities);
    let resolved = resolve_for(&scene, &Library::default(), 0.0, Target::N64);
    let made = run(&resolved, Target::N64, &models(), &repo());
    let mut ends: Vec<f32> = (made.nodes.iter())
        .map(|n| n.lod.last().expect("a cull").0)
        .collect();
    ends.sort_by(f32::total_cmp);
    assert_eq!(ends.len(), 2, "{ends:?}");
    assert!(ends[0] < 20.0 && ends[1] > 90.0, "{ends:?}");
}

#[test]
fn a_cluster_stays_on_the_rsp() {
    use trino_core::render3d::{Mesh, TnlContext, rsp_check, rsp_mesh_check};
    use trino_core::{Camera3, DEFAULT_LIGHT, Vec2, Vec3};
    // As many pieces as the N64's clusters take, and more.
    let mut entities = String::new();
    for i in 0..256 {
        let model = ["a", "b", "c"][i % 3];
        let (x, z) = ((i % 16) as f32 * 0.5, (i / 16) as f32 * 0.5);
        entities += &entity(
            &format!("p{i}"),
            [x, 0.0, z],
            [0.0, (i * 30) as f32, 0.0],
            [0.5, 1.0, -0.5],
            &format!(r#"static: true, model: Some((path: "models/{model}"))"#),
        );
    }
    let scene = scene(&entities);
    let resolved = resolve_for(&scene, &Library::default(), 0.0, Target::N64);
    let poor = tempfile::tempdir().unwrap();
    std::fs::write(
        poor.path().join("trino.toml"),
        "[products]\nmerge_kb = 512\n",
    )
    .unwrap();
    let made = run(&resolved, Target::N64, &models(), poor.path());
    assert!(!made.nodes.is_empty(), "{:?}", made.report);
    let camera = Camera3 {
        eye: Vec3::new(4.0, 6.0, 14.0),
        target: Vec3::new(4.0, 0.0, 4.0),
        ..Camera3::default()
    };
    let ctx = TnlContext::new(&camera, &DEFAULT_LIGHT, Vec2::new(320.0, 240.0));
    let mut most = 0;
    for n in &made.nodes {
        let tmdl = &made.models[n.model.expect("a cluster")].tmdl;
        let mesh = Mesh::from_tmdl(tmdl).unwrap();
        most = most.max(mesh.vertex_count);
        assert_eq!(rsp_mesh_check(&mesh), Ok(()), "{}", n.name);
        let checked = rsp_check(&ctx, &mesh, &n.matrix, &n.params);
        assert!(checked.is_ok(), "{}: {checked:?}", n.name);
    }
    // (The clusters are near the limit the stage packs to.)
    assert!(most > 1_000, "{most}");
}

#[test]
fn a_kits_sockets_do_not_keep_a_piece_apart() {
    let marked = |name: &str| {
        let mut m = MeshData::from_tmdl(&slab(2)).unwrap();
        m.markers.push(trino_asset_pipeline::model::MarkerData {
            name: name.into(),
            joint: None,
            local: [
                [1.0, 0.0, 0.0, 0.5],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
            ],
        });
        m.encode().unwrap()
    };
    let mut models = models();
    models.insert("models/socket".into(), marked("snap.wall.side.001"));
    models.insert("models/muzzle".into(), marked("muzzle"));
    for (model, want) in [("socket", 2), ("muzzle", 0)] {
        let entities = [
            piece("p0", model, 0.0, "merge: Always"),
            piece("p1", model, 1.0, "merge: Always"),
        ]
        .concat();
        let scene = scene(&entities);
        let resolved = resolve_for(&scene, &Library::default(), 0.0, Target::Pc);
        let made = run(&resolved, Target::Pc, &models, &repo());
        assert_eq!(taken(&made, &resolved).len(), want, "{model}");
    }
}

/// Pieces that leave the export come before a shut door in the tree: the door
/// is still on its portal's node, and neither the doorway's `stand_in` nor the
/// leaf is merged (issues #377, #378).
#[test]
fn a_merged_piece_before_a_door_leaves_the_door_on_its_node() {
    let door = r#"
        (name: "front", static: true, transform: (pos: (0.0, 1.0, -4.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
            model: Some((path: "models/a")),
            vis: Some(Portal(size: (1.2, 2.0, 0.2), a: "hall", b: "street", open: false, stand_in: true))),
        (name: "leaf", static: true, tags: ["leaf:front"], transform: (pos: (0.5, 1.0, -3.9), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
            model: Some((path: "models/b"))),"#;
    let rooms = r#"
        (name: "street", transform: (pos: (0.0, 40.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
            vis: Some(Cell(size: (1.0, 1.0, 1.0), exterior: true))),
        (name: "hall", transform: (pos: (0.0, 1.5, -6.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
            vis: Some(Cell(size: (4.0, 3.0, 4.0)))),"#;
    // (The door draws these meshes on, so the PC would not merge them.)
    let pieces = [
        piece("p0", "a", 1.0, "merge: Always"),
        piece("p1", "b", 2.1, "merge: Always"),
    ]
    .concat();
    let apart = scene(&format!("{pieces}{rooms}{door}"));
    let proxied = scene(&format!(
        r#"{rooms}
        (name: "house", static: true, proxy: At(30.0), children: [{pieces}{door}]),"#
    ));
    let models = models();
    for (name, scene) in [("cluster", &apart), ("proxy", &proxied)] {
        for target in Target::EVERY {
            let resolved = resolve_for(scene, &Library::default(), 0.0, target);
            assert!(resolved.warnings.is_empty(), "{:?}", resolved.warnings);
            let made = run(&resolved, target, &models, &repo());
            let mut applied = resolved.clone();
            products::apply(&mut applied, &made);
            let s = baked(scene, &applied);
            // (Under the house a node's name carries it.)
            let named = |n: &str, want: &str| n.rsplit('/').next() == Some(want);
            assert!(
                s.nodes().all(|n| !named(n.name, "p0")),
                "{name} {target:?}: {:?}",
                made.report
            );
            let door = s.doors().next().expect("a door");
            let node = s.nodes().nth(door.item as usize).expect("its node");
            assert!(
                named(node.name, "front"),
                "{name} {target:?}: {}",
                node.name
            );
            for kept in ["front", "leaf"] {
                let node = s.nodes().find(|n| named(n.name, kept)).expect(kept);
                assert!(node.model.is_some(), "{name} {target:?}: {kept}");
            }
            let front = s.nodes().find(|n| named(n.name, "front")).expect("front");
            assert!(front.lod.is_empty(), "{name} {target:?}: {:?}", front.lod);
        }
    }
}

/// A flat slab whose vertices are see-through: a pane.
fn glass() -> Vec<u8> {
    let mut m = MeshData::from_tmdl(&slab(3)).unwrap();
    for c in &mut m.colors {
        c[3] = 100;
    }
    m.encode().unwrap()
}

/// Whether `name` still draws past every distance.
fn always_drawn(applied: &Resolved, name: &str) -> bool {
    let item = applied.items.iter().find(|i| i.name == name);
    let item = item.unwrap_or_else(|| panic!("no `{name}`"));
    item.model.is_some() && item.lod.is_empty()
}

#[test]
fn a_proxy_culls_only_what_it_holds() {
    let mut models = models();
    models.insert("models/glass".to_string(), glass());
    let house = |pane: &str| {
        let wall = entity(
            "south",
            [0.0, 1.5, 2.0],
            [90.0, 0.0, 0.0],
            [4.0, 1.0, 3.0],
            r#"model: Some((path: "models/b"))"#,
        );
        // A door the game opens, and a skylight well above the wall.
        let door = upright("door", "a", [1.0, 1.0, 2.1], "static: false,");
        let pane = entity(
            "pane",
            [0.0, 3.5, 0.0],
            [0.0; 3],
            [4.0, 1.0, 4.0],
            &format!(r#"model: Some((path: "models/{pane}"))"#),
        );
        a_house(0.0, "proxy: At(30.0)", &[wall, door, pane].concat())
    };
    let scene = house("glass");
    for target in Target::EVERY {
        let resolved = resolve_for(&scene, &Library::default(), 0.0, target);
        assert!(resolved.warnings.is_empty(), "{:?}", resolved.warnings);
        let made = run(&resolved, target, &models, &repo());
        let mut applied = resolved.clone();
        products::apply(&mut applied, &made);
        // The door is not the proxy's, so it keeps being drawn.
        assert!(always_drawn(&applied, "house/door"), "{target:?}");
    }
    // Glass leaves, and the proxy shows it as an opaque face.
    let with_glass = proxy_area(&house("glass"), &models);
    let opaque = proxy_area(&house("c"), &models);
    assert!((with_glass - opaque).abs() < 0.5, "{with_glass} {opaque}");
    assert!(with_glass > 20.0, "{with_glass}");
}

/// A statue: a plinth of one state and a body with a texture of its own.
fn statue(texture: u32) -> Vec<u8> {
    let mut m = MeshData::from_tmdl(&slab(1)).unwrap();
    let body = MeshData::from_tmdl(&slab(12)).unwrap();
    let (first, verts) = (m.indices.len() as u32, m.positions.len() as u32);
    m.positions
        .extend(body.positions.iter().map(|p| [p[0], p[1] + 0.5, p[2]]));
    m.normals.extend(body.normals);
    m.colors.extend(body.colors);
    m.indices.extend(body.indices.iter().map(|i| i + verts));
    m.uvs = m.positions.iter().map(|p| [p[0], p[2]]).collect();
    let sub = |first_index, index_count, texture| SubmeshData {
        first_index,
        index_count,
        texture,
        material: u32::from(texture.is_some()),
        name: None,
    };
    m.submeshes = vec![
        sub(0, first, None),
        sub(first, m.indices.len() as u32 - first, Some(texture)),
    ];
    m.encode().unwrap()
}

/// A project whose first ten sprites are all one opaque picture.
fn ten_pictures() -> (tempfile::TempDir, Vec<u32>) {
    let dir = tempfile::tempdir().unwrap();
    let manifest = Manifest::load(&repo().join("assets/manifest.toml")).unwrap();
    let brick = std::fs::read(
        repo()
            .join("assets/shared")
            .join(&manifest.sprites["brick"].file),
    );
    let brick = brick.unwrap();
    let ids = manifest
        .sprites
        .iter()
        .take(10)
        .map(|(name, decl)| {
            let at = dir.path().join("assets/shared").join(&decl.file);
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(at, &brick).unwrap();
            trino_core::asset_id(&format!("sprites/{name}"))
        })
        .collect();
    (dir, ids)
}

#[test]
fn parts_baked_alone_are_charged() {
    let (project, textures) = ten_pictures();
    let mut models = BTreeMap::new();
    let mut text = String::new();
    for (i, &t) in textures.iter().enumerate() {
        models.insert(format!("models/s{i}"), statue(t));
        text += &piece(&format!("p{i}"), &format!("s{i}"), i as f32 * 0.4, "");
    }
    let resolved = resolve_for(&scene(&text), &Library::default(), 0.0, Target::N64);
    let budget = |kb: u32| {
        let text = format!("[products]\nmerge_kb = {kb}\n");
        std::fs::write(project.path().join("trino.toml"), text).unwrap();
        run(&resolved, Target::N64, &models, project.path())
    };
    // Eight KB hold the plinths, not the ten bodies they would bring.
    let made = budget(8);
    let bytes: u64 = made.models.iter().map(|m| m.tmdl.len() as u64).sum();
    assert!(bytes <= 8 * 1024, "{bytes}: {:?}", made.report);
    // With room for all, the bodies are baked and said.
    let made = budget(512);
    assert_eq!(made.models.len(), 11, "{:?}", made.report);
    let said = &made.report.stages[0].decisions;
    assert_eq!(
        said.iter().filter(|d| d.contains("baked alone")).count(),
        10,
        "{said:?}"
    );
}

/// A flat square whose surface waves: many vertices that matter.
fn wavy(n: u32) -> Vec<u8> {
    let mut m = MeshData::from_tmdl(&slab(n)).unwrap();
    for p in &mut m.positions {
        p[1] = 0.3 * (p[0] * 40.0).sin() * (p[2] * 40.0).sin();
    }
    m.encode().unwrap()
}

#[test]
fn a_proxy_counts_against_the_budget_and_the_vertex_limit() {
    // No room: the building keeps its pieces.
    let poor = tempfile::tempdir().unwrap();
    std::fs::write(poor.path().join("trino.toml"), "[products]\nmerge_kb = 0\n").unwrap();
    let scene = house("At(30.0)");
    let resolved = resolve_for(&scene, &Library::default(), 0.0, Target::N64);
    let made = run(&resolved, Target::N64, &models(), poor.path());
    assert!(made.models.is_empty(), "{:?}", made.report);
    let culls = made
        .edits
        .iter()
        .filter(|e| matches!(e.1, Edit::Cull { .. }));
    assert_eq!(culls.count(), 0, "{:?}", made.edits);
    let said = format!("{:?}", made.report);
    assert!(said.contains("over the 0 KB merge budget"), "{said}");

    // More detail than one N64 mesh holds: the proxy is made coarser.
    let models = BTreeMap::from([("models/w".to_string(), wavy(48))]);
    let roof = entity(
        "roof",
        [0.0, 2.0, 0.0],
        [0.0; 3],
        [4.0, 1.0, 4.0],
        r#"model: Some((path: "models/w"))"#,
    );
    let scene = a_house(0.0, "proxy: At(30.0)", &roof);
    let resolved = resolve_for(&scene, &Library::default(), 0.0, Target::N64);
    let made = run(&resolved, Target::N64, &models, &repo());
    let proxy = made.models.iter().find(|m| m.kind == Kind::Proxy);
    let mesh = MeshData::from_tmdl(&proxy.expect("a proxy").tmdl).unwrap();
    let most = products::merge_limits(Target::N64).vertices;
    assert!(mesh.positions.len() <= most, "{}", mesh.positions.len());
}

#[test]
fn on_the_n64_a_light_or_a_long_edge_keeps_pieces_apart() {
    let draws = |text: &str| {
        let resolved = resolve_for(&scene(text), &Library::default(), 0.0, Target::N64);
        assert!(resolved.warnings.is_empty(), "{:?}", resolved.warnings);
        let made = run(&resolved, Target::N64, &models(), &repo());
        made.report.stages[0].draws_after
    };
    let lamp = |x: f32, radius: f32| {
        format!(
            r#"(name: "lamp", transform: (pos: ({x:?}, 0.5, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
                light: Some((radius: {radius:?}))),"#
        )
    };
    let row = |xs: &[f32]| -> String {
        xs.iter()
            .enumerate()
            .map(|(i, &x)| piece(&format!("p{i}"), ["a", "b"][i % 2], x, ""))
            .collect()
    };
    // Two under the lamp and two out of its reach: a draw each pair.
    let four = row(&[0.6, 1.8, 5.0, 6.2]);
    assert_eq!(draws(&four), 1);
    assert_eq!(draws(&format!("{four}{}", lamp(0.6, 1.5))), 2);
    // Between two pieces it does not reach, the joined one would be lit.
    let pair = row(&[0.6, 6.4]);
    assert_eq!(draws(&pair), 1);
    assert_eq!(draws(&format!("{pair}{}", lamp(3.5, 1.0))), 2);
    // An edge past the split depth takes a fogged or textured draw off the
    // RSP, and with it all that joins it.
    let long: String = ["a", "b"]
        .iter()
        .enumerate()
        .map(|(i, model)| {
            format!(
                r#"(name: "p{i}", static: true, transform: (pos: ({i}.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (8.0, 1.0, 1.0)),
                    model: Some((path: "models/{model}"))),"#
            )
        })
        .collect();
    assert_eq!(draws(&long), 2);
}

#[test]
fn the_pc_counts_copies_over_the_scene_and_caps_the_bytes() {
    // Five of each mesh in each of four squares: twenty copies each in the
    // scene, which instance.
    let text: String = (0..40)
        .map(|i| {
            let x = (i / 10) as f32 * 8.0 + (i % 10) as f32 * 0.15 + 1.0;
            piece(&format!("p{i}"), ["a", "b"][i % 2], x, "")
        })
        .collect();
    let resolved = resolve_for(&scene(&text), &Library::default(), 0.0, Target::Pc);
    let made = run(&resolved, Target::Pc, &models(), &repo());
    assert!(made.models.is_empty(), "{:?}", made.report);

    // The PC and the Web have a cap of their own.
    let none = tempfile::tempdir().unwrap();
    let text = "[products]\nmerge_kb = { pc = 0 }\n";
    std::fs::write(none.path().join("trino.toml"), text).unwrap();
    let few: String = (0..4)
        .map(|i| piece(&format!("p{i}"), ["a", "b"][i % 2], i as f32, ""))
        .collect();
    let resolved = resolve_for(&scene(&few), &Library::default(), 0.0, Target::Pc);
    assert!(
        !run(&resolved, Target::Pc, &models(), &repo())
            .models
            .is_empty()
    );
    let made = run(&resolved, Target::Pc, &models(), none.path());
    assert!(made.models.is_empty(), "{:?}", made.report);
}

#[test]
fn an_authored_proxy_is_an_asset_of_the_scene() {
    let scene = a_house(
        0.0,
        r#"proxy: Model("models/far_house", 60.0)"#,
        &upright("wall", "a", [0.0; 3], ""),
    );
    let assets = trino_asset_pipeline::groups::scene_assets(&scene, &Library::default());
    assert!(
        assets.iter().any(|(path, _)| path == "models/far_house"),
        "{assets:?}"
    );
}

#[test]
fn the_memory_report_counts_the_generated_meshes() {
    let dir = tempfile::tempdir().unwrap();
    let put = |file: &str, bytes: &[u8]| {
        let at = dir.path().join(file);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, bytes).unwrap();
    };
    let prim = std::fs::read(repo().join("assets/shared/models/proxies/crate.prim.ron"));
    put("assets/shared/crate.prim.ron", &prim.unwrap());
    put(
        "assets/manifest.toml",
        b"version = 1\n\n[models.crate]\nfile = \"crate.prim.ron\"\n\n[scenes.s]\nfile = \"scenes/s.scene.ron\"\n",
    );
    let piece = |name: &str, x: f32| {
        format!(
            r#"(name: "{name}", transform: (pos: ({x:?}, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/crate"))),"#
        )
    };
    let scene = format!(
        r#"(version: 18, name: "s", entities: [(name: "house", static: true, children: [{}{}])])"#,
        piece("one", 0.0),
        piece("two", 1.5)
    );
    put("scenes/s.scene.ron", scene.as_bytes());

    let assets = dir.path().join("assets");
    let plan = memory::plan(&assets, Platform::N64, HwTier::Base).unwrap();
    let merged: u64 = (plan.assets.iter())
        .filter(|a| a.logical.contains("/gen/"))
        .map(|a| a.bytes)
        .sum();
    assert!(merged > 0, "{:?}", plan.assets);
}

#[test]
fn the_pc_merges_only_where_the_calls_go_down() {
    // Slabs of different sizes: different meshes.
    let models: BTreeMap<String, Vec<u8>> = (["a", "b", "c", "d"].iter().zip(2..))
        .map(|(name, n)| (format!("models/{name}"), slab(n)))
        .collect();
    // `squares` squares of the ground, one of each of `names` in each.
    let row = |names: &[&str], squares: usize, rest: &str| {
        let mut text = String::new();
        for q in 0..squares {
            for (i, name) in names.iter().enumerate() {
                let x = q as f32 * 16.0 + i as f32 * 1.1 + 1.0;
                text += &piece(&format!("{name}{q}"), name, x, "");
            }
        }
        text += rest;
        resolve_for(&scene(&text), &Library::default(), 0.0, Target::Pc)
    };
    let report = |r: &Resolved| {
        let made = run(r, Target::Pc, &models, &repo());
        let stage = made.report.stages[0].clone();
        (made.models.len(), stage.decisions.join("\n"))
    };

    // Four meshes in one square: one call where there were four.
    let (made, said) = report(&row(&["a", "b", "c", "d"], 1, ""));
    assert_eq!(made, 1, "{said}");
    assert!(said.contains("calls 4 into 1"), "{said}");

    // Four meshes in each of five squares: five meshes where four calls were.
    let (made, said) = report(&row(&["a", "b", "c", "d"], 5, ""));
    assert_eq!(made, 0, "{said}");
    assert!(said.contains("would not lower the scene's calls"), "{said}");
    assert!(said.contains("calls 4 into 4"), "{said}");

    // Drawn elsewhere by what is not static: nothing leaves, so no call goes.
    let others: String = (["a", "b"].iter())
        .map(|m| piece(&format!("far-{m}"), m, 90.0, "").replace("static: true,", "static: false,"))
        .collect();
    let (made, said) = report(&row(&["a", "b"], 1, &others));
    assert_eq!(made, 0, "{said}");
    // One of them drawn elsewhere: three calls into two.
    let one = piece("far-a", "a", 90.0, "").replace("static: true,", "static: false,");
    let (made, said) = report(&row(&["a", "b", "c"], 1, &one));
    assert_eq!(made, 1, "{said}");
    assert!(said.contains("calls 3 into 2"), "{said}");

    // A level of detail is a mesh of its own, before the merge and after.
    let far = |name: &str, x: f32| {
        piece(name, name, x, "").replace(
            &format!(r#"path: "models/{name}""#),
            &format!(r#"path: "models/{name}", lod: [(distance: 12.0, path: Some("models/c"))]"#),
        )
    };
    let two = format!("{}{}", far("a", 1.0), far("b", 2.1));
    let (made, said) = report(&row(&[], 0, &two));
    assert_eq!(made, 2, "{said}");
    assert!(said.contains("calls 3 into 2"), "{said}");
    // With the level drawn elsewhere, two calls would become two.
    let other = piece("far-c", "c", 90.0, "").replace("static: true,", "static: false,");
    let (made, said) = report(&row(&[], 0, &format!("{two}{other}")));
    assert_eq!(made, 0, "{said}");
}

#[test]
fn the_3ds_keeps_what_a_light_reaches_apart() {
    let lamp = r#"(name: "lamp", transform: (pos: (1.0, 1.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
        light: Some((color: (255, 200, 150), intensity: 1.0, radius: 2.0))),"#;
    // Two under the lamp and two out of its reach.
    let text: String = [0.6, 1.8, 5.0, 6.2]
        .iter()
        .enumerate()
        .map(|(i, &x)| piece(&format!("p{i}"), ["a", "b"][i % 2], x, ""))
        .collect();
    let draws = |text: &str| {
        let resolved = resolve_for(&scene(text), &Library::default(), 0.0, Target::N3ds);
        assert!(resolved.warnings.is_empty(), "{:?}", resolved.warnings);
        let made = run(&resolved, Target::N3ds, &models(), &repo());
        made.report.stages[0].draws_after
    };
    let unlit = draws(&text);
    let lit = draws(&format!("{text}{lamp}"));
    assert!(lit > unlit, "{lit} lit, {unlit} without the lamp");
}

#[test]
fn a_proxy_placed_by_hand_drops_nothing_to_fit() {
    let models = BTreeMap::from([("models/w".to_string(), wavy(96))]);
    let roof = entity(
        "roof",
        [0.0, 2.0, 0.0],
        [0.0; 3],
        [4.0, 3.0, 4.0],
        r#"model: Some((path: "models/w"))"#,
    );
    let generate = |fields: &str| {
        let scene = a_house(0.0, fields, &roof);
        let resolved = resolve_for(&scene, &Library::default(), 0.0, Target::N64);
        run(&resolved, Target::N64, &models, &repo())
    };
    // At one metre the N64's mesh can't hold it: the house keeps its pieces.
    let made = generate("proxy: At(1.0)");
    assert!(
        made.models.iter().all(|m| m.kind != Kind::Proxy),
        "{:?}",
        made.report
    );
    let said = format!("{:?}", made.report);
    assert!(said.contains("coarser would drop"), "{said}");
    // `Auto` moves out with its error.
    let made = generate("proxy: Auto");
    assert!(
        made.models.iter().any(|m| m.kind == Kind::Proxy),
        "{:?}",
        made.report
    );

    // A distance that is no number is an error, and ends.
    let scene = a_house(0.0, "proxy: At(NaN)", &roof);
    let resolved = resolve_for(&scene, &Library::default(), 0.0, Target::N64);
    let manifest = Manifest::load(&repo().join("assets/manifest.toml")).unwrap();
    let project = repo();
    let meshes = MapMeshes {
        models: &models,
        project: &project,
    };
    let lib = Library::default();
    let made = products::generate(
        &resolved,
        &Request {
            scene: "s",
            target: Target::N64,
            lib: &lib,
            manifest: &manifest,
            meshes: &meshes,
            stages: Stages(Stages::MERGE.0 | Stages::PROXIES.0),
            cancel: None,
        },
    );
    let said = format!("{:?}", made.problems);
    assert!(said.contains("is not a number"), "{said}");
}

#[test]
fn a_proxy_leaves_what_is_cut_out_or_culled_by_hand() {
    let walls: String = (0..2)
        .map(|i| {
            entity(
                &format!("wall{i}"),
                [i as f32 * 2.0, 1.0, 0.0],
                [0.0; 3],
                [2.0, 2.0, 0.5],
                r#"model: Some((path: "models/a"))"#,
            )
        })
        .collect();
    let pot = entity(
        "pot",
        [0.0, 1.0, 1.0],
        [0.0; 3],
        [0.3, 0.3, 0.3],
        r#"model: Some((path: "models/b", lod: [(distance: 10.0)]))"#,
    );
    let scene = a_house(0.0, "proxy: At(30.0)", &format!("{walls}{pot}"));
    let mut resolved = resolve_for(&scene, &Library::default(), 0.0, Target::Pc);
    assert!(resolved.warnings.is_empty(), "{:?}", resolved.warnings);
    let said = |r: &Resolved| format!("{:?}", run(r, Target::Pc, &models(), &repo()).report);
    let first = said(&resolved);
    assert!(first.contains("2 entities"), "{first}");
    assert!(first.contains("1 under it stay drawn past it"), "{first}");
    // A material's cutout: its holes would be filled.
    let wall = resolved
        .items
        .iter_mut()
        .find(|i| i.name.ends_with("wall1"));
    wall.expect("the wall").alpha_cutoff = Some(128);
    let cut = said(&resolved);
    assert!(cut.contains("2 under it stay drawn past it"), "{cut}");
}

#[test]
fn the_pc_bake_sees_its_budget_and_grading_change() {
    let dir = tempfile::tempdir().unwrap();
    let put = |file: &str, bytes: &[u8]| {
        let at = dir.path().join(file);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, bytes).unwrap();
    };
    let prim = std::fs::read(repo().join("assets/shared/models/proxies/crate.prim.ron"));
    let prim = prim.unwrap();
    put("assets/shared/a.prim.ron", &prim);
    put("assets/shared/b.prim.ron", &prim);
    let mut cube = "LUT_3D_SIZE 2\n".to_string();
    for i in 0..8 {
        cube += &format!("{} {} {}\n", i & 1, (i >> 1) & 1, (i >> 2) & 1);
    }
    put("assets/shared/x.cube", cube.as_bytes());
    let manifest = |graded: &str| {
        format!(
            "version = 1\n\n[luts.x]\nfile = \"x.cube\"\n\n[models.a]\nfile = \"a.prim.ron\"\n{graded}\n[models.b]\nfile = \"b.prim.ron\"\n\n[scenes.s]\nfile = \"scenes/s.scene.ron\"\n"
        )
    };
    put("assets/manifest.toml", manifest("").as_bytes());
    let piece = |name: &str, model: &str, x: f32| {
        format!(
            r#"(name: "{name}", static: true, transform: (pos: ({x:?}, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/{model}"))),"#
        )
    };
    let scene = format!(
        r#"(version: 18, name: "s", entities: [{}{}])"#,
        piece("one", "a", 0.0),
        piece("two", "b", 1.5)
    );
    put("scenes/s.scene.ron", scene.as_bytes());

    let assets = dir.path().join("assets");
    let out = dir.path().join("target/assets/pc");
    let bake = || {
        trino_asset_pipeline::bake::bake_recorded(&assets, Platform::Pc, &out, 1, BakeMode::Changed)
    };
    let merged = || {
        let report = bake();
        assert!(report.is_ok(), "{:?}", report.err());
        let index = std::fs::read_to_string(out.join("index.toml")).unwrap();
        index.contains("/gen/cluster-")
    };
    assert!(merged());
    // The budget.
    put("trino.toml", b"[products]\nmerge_kb = { pc = 0 }\n");
    assert!(!merged(), "the old clusters stayed");
    put("trino.toml", b"[products]\nmerge_kb = { pc = 64 }\n");
    assert!(merged());
    // A grading: the PC leaves the graded model apart.
    put(
        "assets/manifest.toml",
        manifest("grading = \"luts/x\"\n").as_bytes(),
    );
    assert!(!merged(), "the old clusters stayed");
    put("assets/manifest.toml", manifest("").as_bytes());
    assert!(merged());
    // A key nobody reads is an error, though the record has this scene.
    put("trino.toml", b"[products]\nmerge_kb = { pcc = 0 }\n");
    let said = format!("{:?}", bake().err());
    assert!(said.contains("no target `pcc`"), "{said}");
}

/// [`slab`] with a march share a vertex (`RLFW`), as a `relief_edges` bake
/// writes it.
fn relieved(n: u32) -> Vec<u8> {
    let mut blob = slab(n);
    let shares: Vec<u8> = (0..(n + 1) * (n + 1)).map(|i| (i * 7) as u8).collect();
    blob.extend_from_slice(b"RLFW");
    blob.extend_from_slice(&(shares.len() as u32).to_le_bytes());
    blob.extend_from_slice(&shares);
    blob
}

/// The march shares of a mesh, sorted.
fn shares(tmdl: &[u8]) -> Vec<u8> {
    let mesh = trino_core::Mesh::from_tmdl(tmdl).unwrap();
    let mut all: Vec<u8> = (0..mesh.vertex_count)
        .map(|i| mesh.march_weight(i))
        .collect();
    all.sort_unstable();
    all
}

#[test]
fn a_merged_cluster_keeps_the_march_shares_of_its_parts() {
    let mut models = models();
    models.insert("models/relief".to_string(), relieved(2));
    let entities = [
        piece("a", "relief", 0.0, "merge: Always"),
        piece("b", "b", 1.0, "merge: Always"),
    ]
    .concat();
    let resolved = resolve_for(&scene(&entities), &Library::default(), 0.0, Target::Pc);
    let made = run(&resolved, Target::Pc, &models, &repo());
    let clusters: Vec<_> = made
        .models
        .iter()
        .filter(|m| m.kind == Kind::Cluster)
        .collect();
    assert_eq!(clusters.len(), 1, "{:?}", made.report);
    // Each vertex its own; a part without shares marches whole.
    let mut expected = shares(&models["models/relief"]);
    expected.extend(shares(&models["models/b"]));
    expected.sort_unstable();
    assert_eq!(shares(&clusters[0].tmdl), expected);
}

#[test]
fn a_proxy_takes_a_building_of_relieved_walls() {
    let scene = house_with("At(30.0)", "merge: Always");
    let proxy = |models: &BTreeMap<String, Vec<u8>>| {
        let resolved = resolve_for(&scene, &Library::default(), 0.0, Target::Pc);
        let made = run(&resolved, Target::Pc, models, &repo());
        let said = format!("{:?}", made.report);
        assert!(!said.contains("RLFW"), "{said}");
        let mesh = made.models.iter().find(|m| m.kind == Kind::Proxy);
        mesh.expect("a proxy").tmdl.clone()
    };
    let plain = proxy(&models());
    let mut relief = models();
    relief.insert("models/b".to_string(), relieved(3));
    // A proxy has no march: the same mesh, the walls' shares left behind.
    assert_eq!(proxy(&relief), plain);
}

#[test]
fn a_mesh_with_a_section_merge_does_not_know_stays_as_it_is() {
    // A section a later format could add (palette surfaces, leaf flutter):
    // a joined mesh would drop it.
    let mut marked = slab(2);
    marked.extend_from_slice(b"ZZZZ");
    marked.extend_from_slice(&4u32.to_le_bytes());
    marked.extend_from_slice(&[1, 2, 3, 4]);
    let mut models = models();
    models.insert("models/marked".to_string(), marked);
    let entities = [
        piece("a", "marked", 0.0, "merge: Always"),
        piece("b", "marked", 1.0, "merge: Always"),
        format!(
            r#"(name: "house", static: true, proxy: Auto, children: [{}{}]),"#,
            piece("wall", "marked", 4.0, ""),
            piece("floor", "a", 5.0, ""),
        ),
    ]
    .concat();
    let resolved = resolve_for(&scene(&entities), &Library::default(), 0.0, Target::Pc);
    let made = run(&resolved, Target::Pc, &models, &repo());
    let index = |name: &str| {
        let found = resolved.items.iter().position(|i| i.name.ends_with(name));
        found.unwrap_or_else(|| panic!("no {name}")) as u32
    };
    // Neither merge nor the proxy takes them: no edit, so each draws its own
    // mesh with all it has.
    for name in ["a", "b", "wall"] {
        let i = index(name);
        assert!(
            made.edits.iter().all(|(e, _)| *e != i),
            "{name}: {:?}",
            made.edits
        );
    }
    let said = format!("{:?}", made.report);
    // Both stages say which section.
    assert!(
        said.contains("has mesh data a merged mesh would lose (a `ZZZZ` section)"),
        "{said}"
    );
    assert!(
        said.contains("1 has a `ZZZZ` section a proxy would lose"),
        "{said}"
    );
}
