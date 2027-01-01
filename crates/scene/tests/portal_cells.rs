//! Which cells a portal joins when a prefab with rooms is placed more than
//! once (issue #360, ADR 0133): its own prefab instance first, then the
//! instances around it, and the whole scene last.

use trino_core::BakedScene;
use trino_core::vis::VisVolume;
use trino_scene::bake::to_tscn_for;
use trino_scene::{
    Entity, Library, Override, Prefab, PrefabInstance, Resolved, Scene, Target, VisComponent,
    resolve_for,
};

fn cell(name: &str, x: f32) -> Entity {
    let mut e = Entity::new(name).at([x, 0.0, 0.0]);
    e.vis = Some(VisComponent::Cell {
        size: [4.0; 3],
        groups: Vec::new(),
        exterior: false,
        environment: None,
    });
    e
}

fn portal(name: &str, a: &str, b: &str) -> Entity {
    let mut e = Entity::new(name);
    e.vis = Some(VisComponent::Portal {
        size: [0.2, 2.0, 1.0],
        a: a.into(),
        b: b.into(),
        open: true,
        preload: 8.0,
        limit: 2.0,
        stand_in: false,
    });
    e
}

fn with(name: &str, children: Vec<Entity>) -> Entity {
    let mut e = Entity::new(name);
    e.children = children;
    e
}

fn instance(name: &str, of: &str, x: f32) -> Entity {
    let mut e = Entity::new(name).at([x, 0.0, 0.0]);
    e.prefab = Some(PrefabInstance::new(of));
    e
}

/// A house: a hall, a yard and the door between them.
fn lib() -> Library {
    let mut lib = Library::default();
    let house = with(
        "house",
        vec![
            cell("hall", 0.0),
            cell("yard", 4.0),
            portal("door", "hall", "yard"),
        ],
    );
    lib.insert_prefab("prefabs/house", Prefab::new(house));
    // A block of two houses with a way between them, and a gate of its own
    // that leads to the garden of whatever scene it is in.
    let block = with(
        "block",
        vec![
            instance("left", "prefabs/house", 0.0),
            instance("right", "prefabs/house", 20.0),
            cell("alley", 10.0),
            portal("way", "alley", "left/house/yard"),
            portal("gate", "alley", "garden"),
        ],
    );
    lib.insert_prefab("prefabs/block", Prefab::new(block));
    lib
}

fn scene(entities: Vec<Entity>) -> Scene {
    let mut s = Scene::new("t");
    s.entities = entities;
    s
}

/// For each portal in order, its name and the names of the two cells it joins.
fn joins(r: &Resolved) -> Vec<(String, [String; 2])> {
    let cells: Vec<&str> = r
        .items
        .iter()
        .filter(|i| matches!(i.vis, Some(VisVolume::Cell { .. })))
        .map(|i| i.name.as_str())
        .collect();
    r.items
        .iter()
        .filter_map(|i| match i.vis {
            Some(VisVolume::Portal { a, b, .. }) => Some((
                i.name.clone(),
                [a, b].map(|c| cells[usize::from(c)].to_string()),
            )),
            _ => None,
        })
        .collect()
}

/// The same pairs of cell indices, read from the blob a platform bakes.
fn baked(s: &Scene, lib: &Library, target: Target) -> Vec<[u8; 2]> {
    let (blob, warnings) = to_tscn_for(s, lib, target);
    assert_eq!(warnings, [""; 0]);
    let level = BakedScene::parse(Box::leak(blob.into_boxed_slice())).unwrap();
    level
        .nodes()
        .filter_map(|n| match n.vis {
            Some(VisVolume::Portal { a, b, .. }) => Some([a, b]),
            _ => None,
        })
        .collect()
}

fn pair(name: &str, a: &str, b: &str) -> (String, [String; 2]) {
    (name.into(), [a.into(), b.into()])
}

#[test]
fn a_house_placed_twice_has_each_door_join_its_own_rooms() {
    let lib = lib();
    let s = scene(vec![
        instance("house-1", "prefabs/house", 0.0),
        instance("house-2", "prefabs/house", 20.0),
    ]);
    for target in Target::EVERY {
        let r = resolve_for(&s, &lib, 0.0, target);
        assert_eq!(r.warnings, [""; 0]);
        assert_eq!(r.notes, [""; 0]);
        assert_eq!(
            joins(&r),
            [
                pair(
                    "house-1/house/door",
                    "house-1/house/hall",
                    "house-1/house/yard"
                ),
                pair(
                    "house-2/house/door",
                    "house-2/house/hall",
                    "house-2/house/yard"
                ),
            ],
            "{target:?}"
        );
        assert_eq!(baked(&s, &lib, target), [[0, 1], [2, 3]], "{target:?}");
    }
}

#[test]
fn a_house_in_another_prefab_joins_its_own_rooms_too() {
    let lib = lib();
    let s = scene(vec![
        cell("garden", -20.0),
        instance("block-1", "prefabs/block", 0.0),
        instance("block-2", "prefabs/block", 40.0),
    ]);
    let r = resolve_for(&s, &lib, 0.0, Target::Pc);
    assert_eq!(r.warnings, [""; 0]);
    assert_eq!(r.notes, [""; 0]);
    let mut expected = Vec::new();
    for block in ["block-1/block", "block-2/block"] {
        for house in ["left/house", "right/house"] {
            let at = format!("{block}/{house}");
            expected.push(pair(
                &format!("{at}/door"),
                &format!("{at}/hall"),
                &format!("{at}/yard"),
            ));
        }
        let alley = format!("{block}/alley");
        // The block's own `left` house, not the first block's.
        let yard = format!("{block}/left/house/yard");
        expected.push(pair(&format!("{block}/way"), &alley, &yard));
        // Nothing of that name in the block: the scene's.
        expected.push(pair(&format!("{block}/gate"), &alley, "garden"));
    }
    assert_eq!(joins(&r), expected);
}

#[test]
fn a_door_of_the_scene_names_a_room_of_an_instance() {
    let lib = lib();
    let s = scene(vec![
        instance("house-1", "prefabs/house", 0.0),
        cell("garden", -20.0),
        instance("house-2", "prefabs/house", 20.0),
        portal("path", "garden", "house-2/house/yard"),
    ]);
    let r = resolve_for(&s, &lib, 0.0, Target::Pc);
    assert_eq!(r.warnings, [""; 0]);
    assert_eq!(r.notes, [""; 0]);
    assert_eq!(
        joins(&r).last().unwrap(),
        &pair("path", "garden", "house-2/house/yard")
    );
}

#[test]
fn a_room_of_its_own_wins_over_one_earlier_in_the_scene() {
    let lib = lib();
    // The scene's `hall` comes before the house in the order of the tree.
    let s = scene(vec![
        cell("hall", -20.0),
        instance("h", "prefabs/house", 0.0),
    ]);
    let r = resolve_for(&s, &lib, 0.0, Target::Pc);
    assert_eq!(r.notes, [""; 0]);
    assert_eq!(
        joins(&r),
        [pair("h/house/door", "h/house/hall", "h/house/yard")]
    );
}

#[test]
fn a_name_that_fits_two_rooms_is_said() {
    let lib = lib();
    let s = scene(vec![
        with("east", vec![cell("hall", 0.0)]),
        with("west", vec![cell("hall", 8.0)]),
        cell("yard", 4.0),
        portal("door", "hall", "yard"),
        portal("arch", "west/hall", "yard"),
    ]);
    for target in Target::EVERY {
        let r = resolve_for(&s, &lib, 0.0, target);
        // It refuses nothing, and the first is taken, as before.
        assert_eq!(r.warnings, [""; 0]);
        assert_eq!(joins(&r)[0], pair("door", "east/hall", "yard"));
        assert_eq!(
            r.notes,
            [
                "door: portal name `hall` fits the cells `east/hall`, `west/hall` — it joins \
              `east/hall`; name one by a longer end of its path"
            ],
        );
        assert_eq!(r.noted(0), Some(&[3][..]));
        assert_eq!(baked(&s, &lib, target), [[0, 2], [1, 2]]);
    }
}

#[test]
fn a_name_that_fits_two_rooms_of_one_instance_is_said_of_each() {
    let mut lib = lib();
    let twin = with(
        "twin",
        vec![
            with("a", vec![cell("room", 0.0)]),
            with("b", vec![cell("room", 8.0)]),
            cell("yard", 4.0),
            portal("door", "room", "yard"),
        ],
    );
    lib.insert_prefab("prefabs/twin", Prefab::new(twin));
    let s = scene(vec![
        instance("t-1", "prefabs/twin", 0.0),
        instance("t-2", "prefabs/twin", 20.0),
    ]);
    let r = resolve_for(&s, &lib, 0.0, Target::Pc);
    assert_eq!(r.notes.len(), 2, "{:?}", r.notes);
    for (note, at) in r.notes.iter().zip(["t-1/twin", "t-2/twin"]) {
        // Only the rooms of that instance: the other's are further out.
        assert_eq!(
            note,
            &format!(
                "{at}/door: portal name `room` fits the cells `{at}/a/room`, `{at}/b/room` — it \
                 joins `{at}/a/room`; name one by a longer end of its path"
            )
        );
    }
}

#[test]
fn a_room_taken_out_of_one_house_is_not_silently_the_neighbours() {
    let lib = lib();
    let mut second = instance("house-2", "prefabs/house", 20.0);
    second.prefab.as_mut().unwrap().overrides = vec![Override {
        removed: true,
        target: "hall".into(),
        ..Override::default()
    }];
    let s = scene(vec![instance("house-1", "prefabs/house", 0.0), second]);
    let r = resolve_for(&s, &lib, 0.0, Target::Pc);
    assert_eq!(r.warnings, [""; 0]);
    assert_eq!(
        r.notes,
        [
            "house-2/house/door: portal name `hall` fits no cell of its own prefab instance — it \
          joins `house-1/house/hall`, inside another one; name it by its path if that is meant"
        ],
    );
}

#[test]
fn a_whole_path_that_also_ends_another_is_not_said() {
    let lib = lib();
    let s = scene(vec![
        cell("hall", 0.0),
        with("shed", vec![cell("hall", 8.0)]),
        cell("yard", 4.0),
        portal("door", "hall", "yard"),
    ]);
    let r = resolve_for(&s, &lib, 0.0, Target::Pc);
    assert_eq!(r.notes, [""; 0], "the author wrote the whole path");
    assert_eq!(joins(&r)[0], pair("door", "hall", "yard"));
}
