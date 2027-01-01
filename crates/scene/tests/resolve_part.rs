//! Resolving only what changed (issue #329) gives what resolving it all does,
//! or says that it can't.

mod edits;

use edits::{Dice, TARGETS, world};
use trino_scene::{
    AnimComponent, CameraComponent, ColliderComponent, Entity, Library, MaterialDef,
    ModelComponent, ParticlesComponent, Prefab, PrefabInstance, Resolved, Scene, Target,
    resolve_environment, resolve_for, resolve_into, resolve_part,
};

fn lib() -> Library {
    let mut root = Entity::new("lamp");
    root.model = Some(ModelComponent::new("models/lamp"));
    root.children.push(Entity::new("bulb").at([0.0, 2.0, 0.0]));
    let mut lib = Library::default();
    lib.prefabs.insert("prefabs/lamp".into(), Prefab::new(root));
    lib.materials
        .insert("materials/red".into(), MaterialDef::default());
    let unit = ([-0.5; 3], [0.5; 3]);
    lib.model_bounds.insert("models/crate".into(), unit);
    lib.model_bounds.insert("models/lamp".into(), unit);
    lib
}

/// Two streets of houses with doors, a prefab lamp under each.
fn scene() -> Scene {
    let mut s = Scene::new("town");
    for street in 0..2 {
        let mut top = Entity::new(format!("street-{street}")).at([street as f32 * 20.0, 0.0, 0.0]);
        top.transform.rot[1] = 30.0;
        top.transform.scale = [2.0, 1.0, 1.0];
        for house in 0..3 {
            let mut h = Entity::new(format!("house-{house}")).at([house as f32, 0.0, 1.0]);
            h.model = Some(ModelComponent::new("models/crate"));
            h.collider = Some(ColliderComponent::default());
            h.children.push(Entity::new("door").at([0.0, 0.0, 0.5]));
            let mut lamp = Entity::new("post").at([1.0, 0.0, 0.0]);
            lamp.prefab = Some(PrefabInstance::new("prefabs/lamp"));
            h.children.push(lamp);
            top.children.push(h);
        }
        s.entities.push(top);
    }
    s
}

fn text(r: &Resolved) -> String {
    format!("{r:#?}")
}

/// Edit the entity at `path`; whether the part was enough. Then it must be
/// the whole's, and else nothing may have been touched.
fn try_part(mut s: Scene, path: &[usize], edit: impl Fn(&mut Entity)) -> bool {
    let lib = lib();
    let mut enough = Vec::new();
    for target in [Target::Pc, Target::N64] {
        let mut out = resolve_for(&s, &lib, 1.0, target);
        let before = text(&out);
        let mut after = s.clone();
        edit(after.get_mut(path).unwrap());
        let part = resolve_part(&mut out, &after, &lib, 1.0, target, path);
        match &part {
            Some(range) => {
                assert_eq!(text(&out), text(&resolve_for(&after, &lib, 1.0, target)));
                assert!(range.len() < out.items.len());
                let owned = |i: &trino_scene::DrawItem| i.owner.starts_with(path);
                assert!(out.items[range.clone()].iter().all(owned));
            }
            None => assert_eq!(text(&out), before),
        }
        enough.push(part.is_some());
        if target == Target::N64 {
            s = after;
        }
    }
    assert_eq!(enough[0], enough[1]);
    enough[0]
}

#[test]
fn a_part_is_enough_for_an_entitys_own_changes() {
    for path in [&[0][..], &[1], &[0, 2], &[1, 0], &[1, 1, 0], &[0, 1, 1]] {
        assert!(try_part(scene(), path, |e| {
            e.transform.pos = [3.0, -1.0, 0.25];
            e.transform.rot = [10.0, 20.0, 30.0];
            e.transform.scale = [1.0, 3.0, 0.5];
        }));
    }
    assert!(try_part(scene(), &[1, 2], |e| {
        let m = e.model.as_mut().unwrap();
        m.material = Some("materials/red".into());
        m.anim = Some(AnimComponent {
            clip: "walk".into(),
            speed: 2.0,
        });
        e.tags.push("tall".into());
    }));
    assert!(try_part(scene(), &[1, 2], |e| e.collider = None));
    // An effect and a camera are the entity's own, once it is a node.
    assert!(try_part(scene(), &[1, 2], |e| {
        e.particles = Some(ParticlesComponent::new("particles/smoke"));
        e.camera = Some(CameraComponent::default());
    }));
}

#[test]
fn what_reaches_further_is_left_to_the_whole() {
    use trino_scene::{PropField, PropValue, PropsComponent, VisComponent};
    assert!(!try_part(scene(), &[0, 1], |e| e.name = "inn".into()));
    assert!(!try_part(scene(), &[0, 1], |e| e.visible = false));
    assert!(!try_part(scene(), &[0, 1], |e| {
        e.children.pop();
    }));
    assert!(!try_part(scene(), &[0, 1], |e| e.vis =
        Some(VisComponent::Cell {
            size: [1.0; 3],
            groups: Vec::new(),
            exterior: false,
            environment: None
        })));
    assert!(!try_part(scene(), &[0, 1], |e| {
        let value = PropValue::Entity("street-1".into());
        let key = "to".into();
        e.props = Some(PropsComponent {
            kind: "warp".into(),
            enabled: true,
            fields: vec![PropField { key, value }],
        });
    }));
    // A block after the first is the scene's too.
    let block = |kind: &str| PropsComponent {
        kind: kind.into(),
        enabled: true,
        fields: Vec::new(),
    };
    let mut two = scene();
    let blocks = vec![block("warp"), block("door")];
    two.get_mut(&[0, 1]).unwrap().set_blocks(blocks);
    assert!(try_part(two.clone(), &[0, 1], |e| e.transform.pos[0] = 4.0));
    assert!(!try_part(two, &[0, 1], |e| {
        e.blocks_mut().last().unwrap().enabled = false;
    }));
    // A warning comes, and a warning goes.
    let unknown = |e: &mut Entity| {
        e.model.as_mut().unwrap().material = Some("materials/none".into());
    };
    assert!(!try_part(scene(), &[0, 1], unknown));
    let mut warned = scene();
    unknown(warned.get_mut(&[0, 1]).unwrap());
    assert!(!try_part(warned.clone(), &[0, 1], |e| {
        e.model.as_mut().unwrap().material = None;
    }));
    // Another entity's is nothing to this one.
    assert!(try_part(warned, &[1, 1], |e| e.transform.pos[0] = 4.0));
}

/// What an entity, or one it holds, is warned about does not stop the short
/// way while it stays the same: a material and a prefab that are not there, a
/// prop that names a missing entity, a problem another entity said first.
#[test]
fn a_part_with_the_same_warnings_is_enough() {
    use trino_scene::{PropValue, PropsComponent};
    let to = |name: &str| {
        let door = PropsComponent::new("door");
        Some(door.with("to", PropValue::Entity(name.into())))
    };
    let mut s = scene();
    let house = s.get_mut(&[0, 1]).unwrap();
    house.model.as_mut().unwrap().material = Some("materials/none".into());
    house.children[0].props = to("nobody");
    house.children[1].prefab = Some(PrefabInstance::new("prefabs/none"));
    // (Relative to a prefab, and in none: said of each.)
    s.get_mut(&[1, 0]).unwrap().props = to("./x");
    s.get_mut(&[1, 1]).unwrap().props = to("./x");
    let all = resolve_for(&s, &lib(), 1.0, Target::Pc);
    assert_eq!(all.warnings.len(), 5, "{:#?}", all.warnings);
    let moved = |e: &mut Entity| e.transform.pos[0] = 4.0;
    for path in [
        &[0, 1][..],
        &[0, 1, 0],
        &[0],
        &[1, 0],
        &[1, 1],
        &[1],
        &[0, 2],
    ] {
        assert!(try_part(s.clone(), path, moved), "{path:?}");
    }
    // One goes, one comes in its place, one more comes.
    assert!(!try_part(s.clone(), &[0, 1], |e| {
        e.children[1].prefab = Some(PrefabInstance::new("prefabs/lamp"));
    }));
    assert!(!try_part(s.clone(), &[0], |e| {
        let house = &mut e.children[1];
        house.model.as_mut().unwrap().material = Some("materials/other".into());
    }));
    assert!(!try_part(s, &[0, 1], |e| {
        e.children[0].prefab = Some(PrefabInstance::new("prefabs/none"));
    }));
}

/// A portal between cells that are not there is ignored with a warning, which
/// goes when the portal does.
#[test]
fn a_portal_with_a_warning_is_left_to_the_whole() {
    let mut s = scene();
    s.get_mut(&[0, 1, 0]).unwrap().vis = Some(trino_scene::VisComponent::Portal {
        size: [1.0; 3],
        a: "nowhere".into(),
        b: "here".into(),
        open: true,
        preload: 8.0,
        limit: 2.0,
        stand_in: false,
    });
    let all = resolve_for(&s, &lib(), 1.0, Target::Pc);
    assert_eq!(all.warnings.len(), 1, "{:#?}", all.warnings);
    assert!(!try_part(s.clone(), &[0, 1], |e| e.children[0].vis = None));
    assert!(!try_part(s.clone(), &[0, 1, 0], |e| e.vis = None));
    assert!(try_part(s, &[0, 2], |e| e.transform.pos[0] = 4.0));
}

/// A problem of a prefab's file is said once, by the first instance: moving
/// that one or another is a part's work.
#[test]
fn a_problem_said_by_the_first_instance_stays_its_own() {
    use trino_scene::{PropValue, PropsComponent};
    let mut root = Entity::new("gate");
    let door = PropsComponent::new("door");
    root.props = Some(door.with("to", PropValue::Entity("town/square".into())));
    let mut lib = lib();
    lib.prefabs.insert("prefabs/gate".into(), Prefab::new(root));
    let mut s = Scene::new("s");
    for i in 0..3 {
        let mut e = Entity::new(format!("gate-{i}"));
        e.prefab = Some(PrefabInstance::new("prefabs/gate"));
        s.entities.push(e);
    }
    let first = resolve_for(&s, &lib, 1.0, Target::Pc);
    assert!(!first.props_errors.is_empty());
    for i in 0..3 {
        let mut out = first.clone();
        let mut s = s.clone();
        s.entities[i].transform.pos[2] = 5.0;
        let part = resolve_part(&mut out, &s, &lib, 1.0, Target::Pc, &[i]);
        assert!(part.is_some(), "{i}: {:#?}", first.warnings);
        assert!(out == resolve_for(&s, &lib, 1.0, Target::Pc));
        // Hidden, the next one says it.
        s.entities[i].visible = false;
        assert!(resolve_part(&mut out, &s, &lib, 1.0, Target::Pc, &[i]).is_none());
    }
}

/// Two parts of a level may each have a `gate` (issue #337): a problem that one
/// of them has, in the same words, is not said for the other.
#[test]
fn a_problem_the_other_of_a_name_has_is_not_said_for_it() {
    use trino_scene::{BlockOverride, Override};
    let bad = |e: &mut Entity| {
        let block = BlockOverride {
            kind: "none".into(),
            enabled: Some(false),
            ..Default::default()
        };
        e.prefab.as_mut().unwrap().overrides = vec![Override {
            target: "bulb".into(),
            blocks: vec![block],
            ..Default::default()
        }];
    };
    let mut s = Scene::new("town");
    for part in [1, 2, 3] {
        let mut gate = Entity::new("gate");
        gate.prefab = Some(PrefabInstance::new("prefabs/lamp"));
        gate.part = part;
        s.entities.push(gate);
    }
    let moved = |e: &mut Entity| e.transform.pos[0] = 4.0;
    // The first has it, and the second gets it, has it, loses it.
    bad(&mut s.entities[0]);
    assert!(!try_part(s.clone(), &[1], bad));
    bad(&mut s.entities[1]);
    let all = resolve_for(&s, &lib(), 1.0, Target::Pc);
    assert_eq!(all.props_errors.len(), 2, "{:#?}", all.warnings);
    assert_eq!(all.warnings[0], all.warnings[1]);
    assert_eq!([all.warned(0), all.warned(1)], [Some(&[0][..]), Some(&[1])]);
    for i in 0..3 {
        assert!(try_part(s.clone(), &[i], moved), "{i}");
    }
    for i in 0..2 {
        assert!(!try_part(s.clone(), &[i], |e| {
            e.prefab.as_mut().unwrap().overrides.clear();
        }));
    }
}

/// A `leaf:` tag that names no door is warned of, which takes the whole.
#[test]
fn a_leaf_of_no_door_is_the_wholes() {
    let tag = |e: &mut Entity| e.tags.push("leaf:nowhere".into());
    assert!(!try_part(scene(), &[1, 1], tag));
}

/// An entity inside a cell keeps the cell; the cell itself is the whole's.
#[test]
fn a_part_stays_in_its_cell() {
    use trino_scene::VisComponent;
    let mut s = scene();
    s.get_mut(&[1]).unwrap().vis = Some(VisComponent::Cell {
        size: [9.0; 3],
        groups: Vec::new(),
        exterior: false,
        environment: None,
    });
    assert!(try_part(s.clone(), &[1, 1], |e| e.transform.pos[0] = 4.0));
    assert!(!try_part(s, &[1], |e| e.transform.pos[0] = 4.0));
}

/// Thousands of edits one after the other, each brought into the resolved
/// scene the short way when it says it can: it never drifts from the whole.
#[test]
fn random_edits_never_leave_it_stale() {
    let (mut short, mut whole) = (0, 0);
    for seed in 1..=30 {
        let mut dice = Dice::new(seed);
        let mut w = world();
        // (Of a level: its roots are of three files.)
        for (i, root) in w.scene.entities.iter_mut().enumerate() {
            root.part = i as u16 % 3;
        }
        let mut out = TARGETS.map(|t| resolve_for(&w.scene, &w.lib, 1.0, t));
        for step in 0..100 {
            let mut path = dice.path(&w.scene);
            match dice.roll(20) {
                // What is changed inside an entity is its part...
                0..=15 => {
                    let mut scene = w.scene.clone();
                    let at = path.clone();
                    // (...or that of any entity above it.)
                    path.truncate(1 + dice.roll(path.len()));
                    for _ in 0..1 + dice.roll(3) {
                        w.change(scene.get_mut(&at).unwrap(), &mut dice);
                    }
                    w.scene = scene;
                }
                // ...and so is everything under one that is rearranged.
                16 => {
                    let mut own = Scene::new("one");
                    own.entities.push(w.scene.get(&path).unwrap().clone());
                    w.arrange(&mut own, &mut dice);
                    if own.entities.len() == 1 {
                        *w.scene.get_mut(&path).unwrap() = own.entities.remove(0);
                    }
                }
                other => {
                    let mut scene = w.scene.clone();
                    match other {
                        17..=18 => w.arrange(&mut scene, &mut dice),
                        _ => w.set(&mut scene, &mut dice),
                    }
                    w.scene = scene;
                    // (Whatever moved, only a root says whose it is.)
                    w.scene
                        .walk(|p, e| assert!(p.len() == 1 || e.part == 0, "{p:?}"));
                    if dice.roll(2) == 0 {
                        w.change_library(&mut dice);
                    }
                    // (Into what the scene was, or anew: the same.)
                    for (out, target) in out.iter_mut().zip(TARGETS) {
                        resolve_into(out, &w.scene, &w.lib, 1.0, target);
                        assert!(*out == resolve_for(&w.scene, &w.lib, 1.0, target));
                    }
                    continue;
                }
            }
            for (out, target) in out.iter_mut().zip(TARGETS) {
                let before = out.clone();
                let all = resolve_for(&w.scene, &w.lib, 1.0, target);
                let part = resolve_part(out, &w.scene, &w.lib, 1.0, target, &path);
                let at = format!("seed {seed}, step {step}, {target:?}, {path:?}");
                if part.is_some() {
                    short += 1;
                    assert_eq!(text(out), text(&all), "{at}");
                    assert!(*out == all, "{at}");
                } else {
                    whole += 1;
                    assert!(*out == before, "{at}: touched, and given up");
                    *out = all;
                }
            }
        }
    }
    // Neither way is left out by how the edits happen to fall.
    assert!(
        short > 2_000 && whole > 1_000,
        "{short} short, {whole} whole"
    );
}

/// The items of an entity and of all it holds are one range, found from any
/// place before it; a hidden one has none.
#[test]
fn an_entitys_items_are_a_range() {
    let w = world();
    let mut dice = Dice::new(41);
    let mut s = w.scene.clone();
    let (mut some, mut none) = (0, 0);
    for step in 0..60 {
        w.arrange(&mut s, &mut dice);
        let path = dice.path(&s);
        let e = s.get_mut(&path).unwrap();
        w.change(e, &mut dice);
        // (Few of the changes hide one.)
        e.visible &= step % 8 > 0;
        let out = resolve_for(&s, &w.lib, 0.0, Target::Pc);
        s.walk(|path, _| {
            let is = |i: &usize| out.items[*i].owner.starts_with(path);
            let all: Vec<usize> = (0..out.items.len()).filter(is).collect();
            let range = out.under(path);
            assert_eq!(range.clone().collect::<Vec<_>>(), all, "{path:?}");
            for from in [0, range.start / 2, range.start] {
                assert_eq!(out.under_from(from, path), range);
            }
            *(if all.is_empty() { &mut none } else { &mut some }) += 1;
        });
    }
    assert!(some > 500 && none > 20, "{some} with items, {none} without");
}

/// A change of the environment alone is taken in with no entity resolved, or
/// refused with nothing touched.
#[test]
fn the_environment_is_taken_in_alone() {
    let mut dice = Dice::new(5);
    let w = world();
    let mut s = w.scene.clone();
    let mut out = TARGETS.map(|t| resolve_for(&s, &w.lib, 1.0, t));
    let (mut short, mut whole) = (0, 0);
    for step in 0..200 {
        w.set(&mut s, &mut dice);
        for (out, target) in out.iter_mut().zip(TARGETS) {
            let (before, all) = (out.clone(), resolve_for(&s, &w.lib, 1.0, target));
            if resolve_environment(out, &s) {
                short += 1;
                assert!(*out == all, "step {step}, {target:?}");
            } else {
                whole += 1;
                assert!(*out == before, "step {step}, {target:?}");
                *out = all;
            }
        }
    }
    assert!(short > 200 && whole > 60, "{short} short, {whole} whole");
}
