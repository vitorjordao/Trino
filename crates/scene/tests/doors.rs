//! The `vis` fields of scene v18 (issue #377, ADR 0133) on content as a level
//! has it: a house prefab with its own rooms and door, placed twice, turned,
//! and inside another prefab.

use trino_core::math::{Vec2, Vec3};
use trino_core::render3d::Fog;
use trino_core::scene::{BakedScene, TSCN_CHUNKS_VERSION};
use trino_core::{Camera3, Cells, VisFlags, VisVolume};
use trino_scene::{
    Library, Prefab, Resolved, Scene, Target, VisComponent, bake, codegen, resolve_for,
};

const SCREEN: Vec2 = Vec2::new(320.0, 240.0);

/// A 4 x 3 x 4 hall with a 2 m closet behind it (along -X), a door between
/// them and a front door in the +Z wall.
const HOUSE: &str = r#"(
    // A house: comments and layout are the author's.
    version: 15, name: "house", root: (name: "house", children: [
        (name: "hall", transform: (pos: (0.0, 1.5, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
            vis: Some(Cell(size: (4.0, 3.0, 4.0), groups: ["hall"],
                environment: Some((ambient: 0.25, exposure: -0.5))))),
        (name: "closet", transform: (pos: (-3.0, 1.5, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
            vis: Some(Cell(size: (2.0, 3.0, 4.0)))),
        (name: "inner", transform: (pos: (-2.0, 1.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
            vis: Some(Portal(size: (0.2, 2.0, 1.0), a: "hall", b: "closet"))),
        // The front door starts shut.
        (name: "front", transform: (pos: (0.0, 1.0, 2.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
            vis: Some(Portal(size: (1.2, 2.0, 0.2), a: "hall", b: "street",
                open: false, preload: 5.0, limit: 1.5))),
    ]),
)"#;

const BLOCK: &str = r#"(version: 15, name: "block", root: (name: "block", children: [
    (name: "corner", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 90.0, 0.0), scale: (1.0, 1.0, 1.0)),
        prefab: Some((path: "house"))),
]))"#;

const LEVEL: &str = r#"(version: 18, name: "s",
    environment: (fog: Some((color: (10, 20, 30), near: 10.0, far: 60.0))),
    entities: [
        (name: "street", transform: (pos: (0.0, 40.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
            vis: Some(Cell(size: (1.0, 1.0, 1.0), exterior: true))),
        (name: "sign"),
        (name: "a", transform: (pos: (-20.0, 0.0, 0.0), rot: (0.0, 30.0, 0.0), scale: (1.0, 1.0, 1.0)),
            prefab: Some((path: "house"))),
        (name: "b", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
            prefab: Some((path: "house"))),
        (name: "far", transform: (pos: (40.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
            prefab: Some((path: "block"))),
    ])"#;

fn level() -> (Scene, Library) {
    let mut lib = Library::default();
    for (name, text) in [("house", HOUSE), ("block", BLOCK)] {
        let prefab = Prefab::from_ron(text).unwrap();
        lib.prefabs.insert(name.into(), prefab);
    }
    (Scene::from_ron(LEVEL).unwrap(), lib)
}

fn resolved(target: Target) -> Resolved {
    let (scene, lib) = level();
    let r = resolve_for(&scene, &lib, 0.0, target);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    assert!(r.notes.is_empty(), "{:?}", r.notes);
    r
}

/// The world point `(x, y, z)` of the house placed at `at` turned `degrees`.
fn in_house(at: Vec3, degrees: f32, x: f32, y: f32, z: f32) -> Vec3 {
    let (sin, cos) = degrees.to_radians().sin_cos();
    at + Vec3::new(x * cos + z * sin, y, z * cos - x * sin)
}

const HOUSES: [(Vec3, f32); 3] = [
    (Vec3::new(-20.0, 0.0, 0.0), 30.0),
    (Vec3::new(0.0, 0.0, 0.0), 0.0),
    (Vec3::new(40.0, 0.0, 0.0), 90.0),
];

/// The street, then each house's hall and closet.
fn hall(house: usize) -> u8 {
    1 + 2 * house as u8
}

#[test]
fn each_house_is_its_own_rooms_and_doors() {
    for target in Target::EVERY {
        let r = resolved(target);
        let mut cells = r.cells();
        assert_eq!((cells.cell_count(), cells.portal_count()), (7, 6));
        assert_eq!(cells.exterior(), Some(0));
        for (h, (at, degrees)) in HOUSES.into_iter().enumerate() {
            let point = |x: f32, z: f32| in_house(at, degrees, x, 1.0, z);
            for (x, z) in [(1.9, 1.9), (-1.9, -1.9), (1.9, -1.9)] {
                assert_eq!(cells.cell_of(point(x, z)), Some(hall(h)), "{h}: {x} {z}");
            }
            assert_eq!(cells.cell_of(point(-3.5, 0.0)), Some(hall(h) + 1));
            assert_eq!(cells.cell_of(point(2.2, 0.0)), Some(0), "{h}");
            let joins = |i: usize| cells.portal(i as u8).map(|p| (p.a, p.b));
            assert_eq!(joins(2 * h), Some((hall(h), hall(h) + 1)));
            assert_eq!(joins(2 * h + 1), Some((hall(h), 0)));
            assert_eq!(cells.open(2 * h as u8), 1.0);
            assert_eq!(cells.open(2 * h as u8 + 1), 0.0);
        }
        // From the street, one door opened: that house and no other.
        let (at, degrees) = HOUSES[0];
        let camera = Camera3 {
            eye: in_house(at, degrees, 0.0, 1.0, 6.0),
            target: in_house(at, degrees, 0.0, 1.0, 0.0),
            fov_y: 1.0,
            ..Camera3::DEFAULT
        };
        assert_eq!(cells.visible(&camera, SCREEN), 1);
        cells.set_open(1, 1.0);
        let seen = cells.visible(&camera, SCREEN);
        assert_eq!(seen & 0b111_1111, 0b000_0011, "{seen:b}");
        assert_eq!(
            r.doors.iter().map(|d| d.portal).collect::<Vec<_>>(),
            [1, 3, 5]
        );
        assert!(r.doors.iter().all(|d| d.preload == 5.0 && d.limit == 1.5));
        // The sign, in no cell, is the street's; nothing is in no cell.
        let sign = r.items.iter().find(|i| i.name == "sign");
        assert!(sign.is_none_or(|s| s.cell == 0));
        assert!(r.items.iter().all(|i| i.cell != trino_core::NO_CELL));
    }
}

#[test]
fn the_baked_level_says_what_the_resolved_one_does() {
    let (scene, lib) = level();
    for target in Target::EVERY {
        let (blob, warnings) = bake::to_tscn_for(&scene, &lib, target);
        assert!(warnings.is_empty(), "{warnings:?}");
        let baked = BakedScene::parse(blob.leak()).unwrap();
        assert_eq!(baked.version(), TSCN_CHUNKS_VERSION);
        baked.validate_vis().unwrap();
        let r = resolved(target);
        let nodes: Vec<_> = baked.nodes().collect();
        let exported: Vec<_> = r.items.iter().filter(|i| i.exported()).collect();
        assert_eq!(nodes.len(), exported.len());
        for (n, i) in nodes.iter().zip(&exported) {
            assert_eq!((n.name, n.cell, n.vis), (&*i.name, i.cell, i.vis));
        }
        let cells: Cells<8> = Cells::from_nodes(baked.nodes());
        let live = r.cells();
        for (at, degrees) in HOUSES {
            for (x, z) in [(1.9, 1.9), (-3.5, 0.0), (2.2, 0.0), (0.0, 2.5)] {
                let p = in_house(at, degrees, x, 1.0, z);
                assert_eq!(cells.cell_of(p), live.cell_of(p));
            }
        }
        for d in baked.doors() {
            let node = &nodes[d.item as usize];
            assert!(node.name.ends_with("/front"), "{}", node.name);
            assert_eq!(
                Cells::<8>::portal_index(baked.nodes(), d.item as usize),
                Some(d.portal)
            );
            assert_eq!((d.preload, d.limit), (5.0, 1.5));
        }
        assert_eq!(baked.doors().count(), 3);
        // The halls' environment: fog left out is no fog, the rest is the
        // scene's unless said.
        for cell in 0..7 {
            let env = baked.cell_env(cell);
            assert_eq!(env.is_some(), [1, 3, 5].contains(&cell), "{cell}");
            if let Some(e) = env {
                assert_eq!((e.ambient, e.exposure), (0.25, -0.5));
                assert!(!e.fog.enabled());
                assert_eq!(e, r.cell_envs[cell as usize].unwrap());
            }
        }
    }
}

#[test]
fn the_exported_level_carries_the_doors_and_environments() {
    let (scene, lib) = level();
    let (code, warnings) = codegen::to_rust_for(&scene, &lib, Target::N64);
    assert!(warnings.is_empty(), "{warnings:?}");
    for part in [
        "pub const DOORS: &[trino_core::DoorDef]",
        "portal: 5, preload: 5.0, limit: 1.5",
        "pub const CELL_ENVS: &[(u8, trino_core::CellEnv)]",
        "(5, trino_core::CellEnv { ambient: 0.25,",
        "VisVolume::Room {",
        "VisVolume::Opening {",
        "trino_core::VisFlags(",
    ] {
        assert!(code.contains(part), "no `{part}`");
    }
}

#[test]
fn a_turn_by_a_quarter_keeps_the_plain_volume_and_a_tilt_is_said() {
    let r = resolved(Target::Pc);
    let flags = |name: &str| {
        let item = r.items.iter().find(|i| i.name == name).expect(name);
        item.vis.unwrap().flags()
    };
    assert_eq!(flags("a/house/hall"), VisFlags(VisFlags::TURNED));
    assert_eq!(flags("b/house/hall"), VisFlags::NONE);
    assert_eq!(flags("far/block/corner/house/hall"), VisFlags::NONE);
    let front = r.items.iter().find(|i| i.name == "b/house/front").unwrap();
    assert!(matches!(front.vis, Some(VisVolume::Opening { .. })));

    let scene = Scene::from_ron(
        r#"(version: 16, name: "s", entities: [
            (name: "attic", transform: (pos: (0.0, 0.0, 0.0), rot: (20.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)),
                vis: Some(Cell(size: (2.0, 2.0, 2.0)))),
        ])"#,
    )
    .unwrap();
    let r = resolve_for(&scene, &Library::default(), 0.0, Target::Pc);
    assert!(r.warnings.is_empty(), "{:?}", r.warnings);
    assert!(matches!(r.items[0].vis, Some(VisVolume::Cell { .. })));
    assert_eq!(r.notes.len(), 1);
    assert!(
        r.notes[0].starts_with("attic: a tilted cell"),
        "{:?}",
        r.notes
    );
}

#[test]
fn an_exterior_is_one_and_the_scenes() {
    let (_, lib) = level();
    let scene = |entities: &str| {
        let text = format!("(version: 18, name: \"s\", entities: [{entities}])");
        let r = resolve_for(&Scene::from_ron(&text).unwrap(), &lib, 0.0, Target::Pc);
        r.warnings
    };
    let out = "(name: \"NAME\", vis: Some(Cell(size: (1.0, 1.0, 1.0), exterior: true)))";
    let two = format!("{}, {}", out.replace("NAME", "a"), out.replace("NAME", "b"));
    assert_eq!(scene(&two), ["b: a second exterior: a scene has one"]);
    let mut lib = Library::default();
    let prefab = format!(
        "(version: 15, name: \"p\", root: (name: \"p\", children: [{}]))",
        out.replace("NAME", "yard")
    );
    lib.prefabs
        .insert("p".into(), Prefab::from_ron(&prefab).unwrap());
    let text =
        "(version: 16, name: \"s\", entities: [(name: \"i\", prefab: Some((path: \"p\"))) ])";
    let r = resolve_for(&Scene::from_ron(text).unwrap(), &lib, 0.0, Target::Pc);
    assert_eq!(r.warnings.len(), 1);
    assert!(
        r.warnings[0].starts_with("i/p/yard: the exterior is the scene's"),
        "{:?}",
        r.warnings
    );
}

#[test]
fn the_new_fields_are_written_only_when_said_and_comments_stay() {
    let house = Prefab::from_ron(HOUSE).unwrap();
    assert_eq!(house.file_version(), 15);
    let written = house.to_ron_over(HOUSE);
    assert_eq!(written, HOUSE);
    let plain = VisComponent::portal([1.0, 1.0, 1.0], "a", "b");
    let text = ron::to_string(&plain).unwrap();
    for field in ["open", "preload", "limit", "stand_in"] {
        assert!(!text.contains(field), "{text}");
    }
    let cell = ron::to_string(&VisComponent::cell([1.0, 1.0, 1.0])).unwrap();
    assert!(
        !cell.contains("exterior") && !cell.contains("environment"),
        "{cell}"
    );
    // A scene with none of them keeps its version.
    let old = r#"(version: 16, name: "s", entities: [
        (name: "room", vis: Some(Cell(size: (2.0, 2.0, 2.0)))), // mine
    ])"#;
    let scene = Scene::from_ron(old).unwrap();
    assert!(scene.file_version() < 18);
    assert!(scene.to_ron_over(old).contains("// mine"));
}

#[test]
fn sixty_four_rooms_and_the_next_one() {
    let room = |i: usize| {
        format!(
            "(name: \"r{i}\", transform: (pos: ({}.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), \
             scale: (1.0, 1.0, 1.0)), vis: Some(Cell(size: (1.0, 1.0, 1.0))))",
            i * 2
        )
    };
    let door = |i: usize| {
        format!(
            "(name: \"d{i}\", vis: Some(Portal(size: (0.2, 1.0, 1.0), a: \"r{i}\", b: \"r{}\", \
             open: false)))",
            i + 1
        )
    };
    let mut entities: Vec<String> = (0..65).map(room).collect();
    entities.extend((0..63).map(door));
    // 10 000 entities beside them.
    entities.extend((0..10_000).map(|i| format!("(name: \"e{i}\")")));
    let text = format!(
        "(version: 18, name: \"s\", entities: [{}])",
        entities.join(", ")
    );
    let scene = Scene::from_ron(&text).unwrap();
    let r = resolve_for(&scene, &Library::default(), 0.0, Target::Pc);
    assert_eq!(r.warnings.len(), 1, "{:?}", r.warnings);
    assert!(r.warnings[0].starts_with("r64: more than 64 cells"));
    assert_eq!(r.doors.len(), 63);
    assert_eq!(r.doors[62].portal, 62);
    let cells = r.cells();
    assert_eq!((cells.cell_count(), cells.portal_count()), (64, 63));
    assert_eq!(cells.cell_of(Vec3::new(126.0, 0.0, 0.0)), Some(63));
    assert_eq!(cells.neighbors(u64::MAX >> 1), 0, "all shut");
}

#[test]
fn a_turned_room_alone_bakes_flagged_and_reads_back() {
    let scene = Scene::from_ron(
        r#"(version: 18, name: "t", entities: [
            (name: "room",
                transform: (pos: (0.0, 1.5, 0.0), rot: (0.0, 30.0, 0.0), scale: (1.0, 1.0, 1.0)),
                vis: Some(Cell(size: (4.0, 3.0, 4.0)))),
        ])"#,
    )
    .unwrap();
    let lib = Library::default();
    let resolved = resolve_for(&scene, &lib, 0.0, Target::Pc);
    let (blob, warnings) = bake::to_tscn_for(&scene, &lib, Target::Pc);
    assert!(warnings.is_empty(), "{warnings:?}");
    let baked = BakedScene::parse(blob.leak()).unwrap();
    assert_eq!(baked.version(), TSCN_CHUNKS_VERSION);
    let vis = baked.nodes().next().unwrap().vis.unwrap();
    assert!(
        matches!(vis, VisVolume::Room { flags, .. } if flags.has(VisFlags::TURNED)),
        "{vis:?}"
    );
    let level: Cells<4> = Cells::from_nodes(baked.nodes());
    // Inside the turned box, and inside the box around it only.
    let inside = in_house(Vec3::ZERO, 30.0, 1.9, 1.0, 1.9);
    let outside = in_house(Vec3::ZERO, 30.0, 2.5, 1.0, 0.0);
    for cells in [level.cell_of(inside), resolved.cells().cell_of(inside)] {
        assert_eq!(cells, Some(0));
    }
    for cells in [level.cell_of(outside), resolved.cells().cell_of(outside)] {
        assert_eq!(cells, None);
    }
}

#[test]
fn a_change_of_the_scenes_light_reaches_the_cells_that_take_from_it() {
    let (mut scene, lib) = level();
    let mut out = resolve_for(&scene, &lib, 0.0, Target::Pc);
    // The hall sets its ambient and exposure and takes the color from the
    // scene: updating the settings alone would leave the old color in it.
    scene.environment.light.ambient_color = [1, 2, 3];
    assert!(!trino_scene::resolve_environment(&mut out, &scene));
}

/// The environment a camera is in: the scene's in the street, the room's
/// inside, and between the two across an open doorway.
#[test]
fn a_camera_takes_the_environment_of_where_it_is() {
    let r = resolved(Target::Pc);
    let (scene, _) = level();
    let scene = scene.environment.cell_env();
    let (at, turn) = HOUSES[1];
    let eye = |z: f32| in_house(at, turn, 0.0, 1.0, z);
    assert_eq!(r.env_at(&scene, eye(10.0), 1.0), scene);
    let room = r.env_at(&scene, eye(0.0), 1.0);
    assert_eq!((room.ambient, room.exposure), (0.25, -0.5));
    assert_eq!(room.fog, Fog::NONE, "a room says its fog, or has none");
    // The front door starts shut: nothing is blended through it.
    assert_eq!(r.env_at(&scene, eye(2.3), 1.0), scene);
    let mut cells = r.cells();
    for door in &r.doors {
        cells.set_open(door.portal, 1.0);
    }
    let across = r.env_in(&cells, &scene, eye(2.0), 1.0);
    let half = (scene.ambient + 0.25) * 0.5;
    assert!((across.ambient - half).abs() < 1e-4, "{}", across.ambient);
}

/// What the bake cannot hold is said, not silently clamped: a preload or a
/// limit out of range, and a door past the 256th portal.
#[test]
fn a_door_that_does_not_fit_the_bake_is_said() {
    let cell = |name: &str, extra: &str| {
        format!("(name: \"{name}\", vis: Some(Cell(size: (4, 3, 4){extra})))")
    };
    let portal = |name: String, fields: &str| {
        format!(
            "(name: \"{name}\", vis: Some(Portal(size: (1, 2, 1), a: \"a\", b: \"b\"{fields})))"
        )
    };
    let warnings = |portals: Vec<String>| {
        let mut all = vec![cell("a", ""), cell("b", "")];
        all.extend(portals);
        let text = format!("(version: 18, name: \"s\", entities: [{}])", all.join(","));
        let scene = Scene::from_ron(&text).unwrap();
        let r = resolve_for(&scene, &Library::default(), 0.0, Target::Pc);
        (r.warnings.clone(), r.doors.len())
    };
    let (said, doors) = warnings(vec![portal("d".into(), ", preload: -1.0, limit: 100.0")]);
    assert_eq!(doors, 1);
    assert_eq!(
        said,
        [
            "d: preload -1 is outside 0 to 63.75 m — it is baked as 0",
            "d: limit 100 is outside 0 to 25.5 s — it is baked as 25.5",
        ]
    );
    assert!(
        warnings(vec![portal("d".into(), ", preload: 63.75, limit: 0.0")])
            .0
            .is_empty()
    );
    let mut many: Vec<String> = (0..256).map(|i| portal(format!("w{i}"), "")).collect();
    many.push(portal("late".into(), ", open: false"));
    let (said, doors) = warnings(many);
    assert_eq!(doors, 0);
    assert_eq!(
        said,
        ["late: portal 256 of the scene is past the 256 a door can name — it is no door"]
    );
}
