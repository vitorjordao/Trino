//! Where the edits of an instance and its prefab (issue #334, ADR 0103) could
//! go wrong quietly: an instance of a prefab inside itself, two entities of
//! one name, an instance closed in the wrong place, a cell a portal names,
//! what is said twice, and everything no override can say.

use trino_scene::prefab::{ambiguous_overrides, first_block_overrides, looks_of_nothing};
use trino_scene::{
    Entity, Library, Override, Prefab, PrefabInstance, Scene, authored, resolve, rotation_errors,
    rotation_mismatches,
};

mod prefabs;
use prefabs::*;

// ---- an instance of a prefab inside one of itself

/// What an instance adds is of the file that has the instance: one more of
/// the same prefab there is no circle. One in the prefab's own file is.
#[test]
fn the_same_prefab_under_a_part_of_it_is_drawn() {
    let lib = library();
    let mut s = post("");
    let more = scene(&instance("again", POST, "")).entities.remove(0);
    let notes = edited(&mut s, &lib, 0, |root| root.children[0].children.push(more));
    assert_eq!(notes, Ok(Vec::new()));
    assert_eq!(warnings(&s, &lib), [""; 0]);
    let names = drawn(&s, &lib);
    assert_eq!(names.len(), 8, "{names:?}");
    assert!(names[3].starts_with("a/post/arm/again/post "), "{names:?}");
    let names = authored(&s, &lib).entities;
    assert!(names.iter().any(|e| e.name == "a/post/arm/again/post/base"));
    // With the first of its siblings out of the instance, it is still found,
    // and one inside another.
    let inner = instance("in", POST, "");
    let two = instance(
        "again",
        POST,
        &format!(r#"(target: "arm", removed: true), (target: "", added: [{inner}])"#),
    );
    let s = post(&format!(
        r#"(target: "arm", removed: true), (target: "base", added: [(name: "x"), {two}])"#
    ));
    assert_eq!(warnings(&s, &lib), [""; 0]);
    assert_eq!(drawn(&s, &lib).len(), 2 + 2 + 4);
}

#[test]
fn a_prefab_inside_itself_is_a_circle_by_whatever_way() {
    // The post holds a box, whose instance there adds a post.
    let mut lib = library();
    lib.insert_prefab("prefabs/box", prefab("(name: \"box\")"));
    let add = |path: &str| format!("(target: \"\", added: [{}])", instance("in", path, ""));
    let mut root = prefab(PARTS).root;
    root.children
        .extend(scene(&instance("box", "prefabs/box", &add(POST))).entities);
    lib.insert_prefab(POST, Prefab::new(root));
    // A variant that adds itself, and one of a base that has the variant.
    lib.insert_prefab("prefabs/own", variant("prefabs/box", &add("prefabs/own")));
    let ring = prefab(&format!(
        "(name: \"ring\", children: [{}])",
        instance("in", "prefabs/red", "")
    ));
    lib.insert_prefab("prefabs/ring", ring);
    lib.insert_prefab("prefabs/red", variant("prefabs/ring", ""));
    for path in [POST, "prefabs/own", "prefabs/ring", "prefabs/red"] {
        let s = scene(&instance("a", path, ""));
        let said = warnings(&s, &lib);
        let [one] = &said[..] else {
            panic!("{path}: {said:?}");
        };
        assert!(one.contains("prefab cycle through"), "{path}: {one}");
        assert!(lib.contains(path, path));
    }
    assert!(lib.contains(POST, "prefabs/box") && !lib.contains("prefabs/box", POST));
    assert!(lib.contains("prefabs/own", "prefabs/box"), "its base");
}

/// What an instance adds is not in its prefab, but what comes after that is.
#[test]
fn a_circle_after_what_an_instance_adds_is_seen() {
    let mut lib = library();
    let nest = format!(
        "(name: \"nest\", children: [(name: \"arm\"), {}])",
        instance("in", "prefabs/nest", "")
    );
    lib.insert_prefab("prefabs/nest", prefab(&nest));
    let more = instance("more", POST, "");
    let s = scene(&instance(
        "a",
        "prefabs/nest",
        &format!("(target: \"arm\", added: [{more}])"),
    ));
    let said = warnings(&s, &lib);
    let [one] = &said[..] else { panic!("{said:?}") };
    assert!(one.contains("a/nest/in: prefab cycle through"), "{one}");
    assert!(one.contains("(prefabs/nest)"), "{one}");
}

/// Prefabs that hold and add one another at random, circles and all: what is
/// said of a scene is of the entities that it draws, and says the same.
#[test]
fn what_is_authored_is_what_is_drawn_in_circles_too() {
    const NAMES: [&str; 3] = ["x", "y", "z"];
    const PREFABS: [&str; 4] = ["a", "b", "c", "v"];
    struct Dice(u64);
    impl Dice {
        fn below(&mut self, n: usize) -> usize {
            self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005);
            self.0 = self.0.wrapping_add(9);
            (self.0 >> 33) as usize % n
        }
        fn entity(&mut self, depth: usize) -> Entity {
            let mut e = Entity::new(NAMES[self.below(3)]);
            if self.below(2) == 0 {
                e.prefab = Some(self.instance(depth));
            }
            for _ in 0..self.below(3) * depth.min(1) {
                e.children.push(self.entity(depth - 1));
            }
            e
        }
        fn instance(&mut self, depth: usize) -> PrefabInstance {
            let mut inst = PrefabInstance::new(PREFABS[self.below(4)]);
            for _ in 0..self.below(3) * depth.min(1) {
                let target = ["", "x", "y", "x/y", "z"][self.below(5)];
                let added = (0..self.below(3)).map(|_| self.entity(depth - 1));
                inst.overrides.push(Override {
                    added: added.collect(),
                    removed: !target.is_empty() && self.below(6) == 0,
                    target: target.into(),
                    ..Default::default()
                });
            }
            inst
        }
    }
    let (mut dice, mut circles) = (Dice(7), 0);
    for round in 0..4000 {
        let mut lib = Library::default();
        for name in &PREFABS[..3] {
            let mut root = dice.entity(2);
            root.name = name.to_string();
            lib.insert_prefab(*name, Prefab::new(root));
        }
        lib.insert_prefab("v", Prefab::variant(dice.instance(2)));
        let mut s = Scene::new("t");
        s.entities = vec![dice.entity(2), dice.entity(2)];
        let drawn = resolve(&s, &lib, 0.0);
        if drawn.items.len() > 2000 {
            continue;
        }
        let all = authored(&s, &lib);
        let names = all.entities.iter().map(|e| &e.name);
        assert!(
            names.eq(drawn.items.iter().map(|i| &i.name)),
            "round {round}"
        );
        let circle = |all: &[String]| -> Vec<String> {
            let all = all.iter().filter(|w| w.contains("prefab cycle"));
            all.cloned().collect()
        };
        assert_eq!(circle(&all.problems), circle(&drawn.warnings), "{round}");
        circles += circle(&drawn.warnings).len();
    }
    assert!(circles > 4000, "{circles}");
}

/// The instance may have another of its prefab, the prefab may not.
#[test]
fn what_would_put_a_prefab_inside_itself_stays_on_the_instance() {
    let mut lib = library();
    lib.insert_prefab("prefabs/red", variant(POST, ""));
    let again = format!(
        "(target: \"arm\", added: [(name: \"x\", children: [{}])])",
        instance("in", "prefabs/red", "")
    );
    let mut s = post(&again);
    let (lib_was, was) = (lib.prefabs.clone(), s.clone());
    let change = s.entities[0].prefab.as_ref().unwrap().changes().remove(0);
    for e in [
        lib.apply_change_to_prefab(&mut s, &[0], &change),
        lib.apply_overrides_to_prefab(&mut s, &[0]),
    ] {
        let e = e.unwrap_err();
        assert!(
            e.contains("`x` has an instance of `prefabs/post` in it"),
            "{e}"
        );
    }
    // Nor one of a prefab where only what an instance adds has it.
    let deep = instance(
        "in",
        "prefabs/box",
        &format!("(target: \"\", added: [{}])", instance("in", POST, "")),
    );
    let mut around = lib.clone();
    around.insert_prefab("prefabs/box", prefab("(name: \"box\")"));
    around.insert_prefab(
        "prefabs/row",
        prefab(&format!("(name: \"row\", children: [{deep}])")),
    );
    let mut row = post(&again.replace("prefabs/red", "prefabs/row"));
    let e = around.apply_change_to_prefab(&mut row, &[0], &change);
    assert!(
        e.unwrap_err()
            .contains("`x` has an instance of `prefabs/post` in it")
    );
    // A variant of it is another prefab: there it can be. Not over one that
    // is there, not as what it has inside, not of one with no tree.
    for (name, want) in [
        (POST, "can not be a variant of itself"),
        ("prefabs/red", "there is a prefab `prefabs/red` already"),
    ] {
        let e = lib.make_variant(&mut s, &[0], name).unwrap_err();
        assert!(e.contains(want), "{e}");
    }
    let to_come = again.replace("prefabs/red", "prefabs/new");
    let mut inside = post(&to_come);
    let e = lib.make_variant(&mut inside, &[0], "prefabs/new");
    assert!(e.unwrap_err().contains("can not be inside itself"));
    let mut lost = scene(&instance("a", "prefabs/lost", ""));
    lib.insert_prefab("prefabs/lost", variant("prefabs/none", ""));
    let e = lib.make_variant(&mut lost, &[0], "prefabs/new");
    assert!(e.unwrap_err().contains("is not a prefab here"));
    lib.prefabs.remove("prefabs/lost");
    assert_eq!((&lib.prefabs, &s), (&lib_was, &was));
    let before = drawn(&s, &lib);
    lib.make_variant(&mut s, &[0], "prefabs/new").unwrap();
    assert_eq!((drawn(&s, &lib), changes(&s, 0).len()), (before, 0));
}

// ---- an instance opened and closed

/// Something before the open instance goes, or it is closed already: the
/// entity that is there now is not touched.
#[test]
fn an_instance_is_closed_where_it_is_and_nowhere_else() {
    let lib = library();
    let three = format!(
        "(name: \"x\"), {}, (name: \"guard\", tags: [\"g\"])",
        instance("a", POST, "")
    );
    let mut s = scene(&three);
    let mut opened = lib.open_instance(&mut s, &[1]).unwrap();
    s.entities[1].children[0].children[0].visible = false;
    s.entities.remove(0);
    let moved = s.clone();
    let e = lib.close_instance(&mut s, &opened).unwrap_err();
    assert!(e.contains("`a` is not at the path it was opened at"), "{e}");
    assert_eq!(s, moved);
    opened.path = vec![0];
    assert!(lib.close_instance(&mut s, &opened).unwrap().changed);
    assert_eq!(changes(&s, 0), ["arm: visibility"]);
    // Again, the way it was opened and with the entity gone.
    for path in [vec![0], vec![7], vec![]] {
        opened.path = path;
        let closed = s.clone();
        lib.close_instance(&mut s, &opened).unwrap_err();
        assert_eq!(s, closed);
    }
    // One beside it with its name, and its parts' root gone: which of the two
    // it was can not be told.
    let mut s = scene(&three.replace("guard", "a"));
    let opened = lib.open_instance(&mut s, &[1]).unwrap();
    s.entities.remove(0);
    let moved = s.clone();
    lib.close_instance(&mut s, &opened).unwrap_err();
    assert_eq!(s, moved);
}

/// The exact rotation is what is drawn: one that came, went or is another
/// beside the same angles is a change, and none when it is the prefab's.
#[test]
fn a_rotation_with_the_same_angles_is_another_rotation() {
    let turn = |t: &str| {
        format!(
            "transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 73.0, 0.0), scale: (1.0, 1.0, 1.0){t})"
        )
    };
    let quats = [None, Some([0.0, 0.6, 0.0, 0.8]), Some([0.0, 1.0, 0.0, 0.0])];
    for theirs in quats {
        let text = theirs.map(|q| format!(", quat: {q:?}").replace('[', "(").replace(']', ")"));
        let text = PARTS.replace(
            "(name: \"base\", ",
            &format!("(name: \"base\", {}, ", turn(&text.unwrap_or_default())),
        );
        let mut lib = Library::default();
        lib.insert_prefab(POST, prefab(&text));
        let mut s = post("");
        for mine in quats.into_iter().chain([theirs]) {
            edited(&mut s, &lib, 0, |root| {
                root.children[1].transform.quat = mine
            })
            .unwrap();
            let said: &[&str] = if mine == theirs {
                &[]
            } else {
                &["base: rotation"]
            };
            assert_eq!(changes(&s, 0), said, "{theirs:?} {mine:?}");
            let tree = lib
                .expand(s.entities[0].prefab.as_ref().unwrap())
                .unwrap()
                .0;
            assert_eq!(tree.children[1].transform.quat, mine);
        }
    }
}

/// The entity may be called something else by then, and what its parts name
/// is still from their root.
#[test]
fn an_open_instance_is_renamed() {
    let lib = library();
    let mut s = post("");
    let opened = lib.open_instance(&mut s, &[0]).unwrap();
    let e = &mut s.entities[0];
    e.name = "gate".into();
    let arm = &mut e.children[0].children[0];
    let lamp = &mut arm.blocks_mut().next().unwrap().fields[1].value;
    lamp.each_ref_mut("", &mut |_, r| *r = "gate/post/arm/lamp".into());
    let done = lib.close_instance(&mut s, &opened).unwrap();
    assert!(!done.changed);
    assert_eq!(s, scene(&instance("gate", POST, "")));
}

/// The parts' root is gone, and the instance has a child of its own with that
/// name: it is not taken for the parts.
#[test]
fn an_instances_own_child_is_not_its_parts() {
    let lib = library();
    let own = r#"children: [(name: "post", tags: ["own"])]"#;
    let mut s = scene(&instance("a", POST, "").replace("prefab:", &format!("{own}, prefab:")));
    let before = s.clone();
    let opened = lib.open_instance(&mut s, &[0]).unwrap();
    s.entities[0].children.remove(1);
    let e = lib.close_instance(&mut s, &opened).unwrap_err();
    assert!(e.contains("is the root of"), "{e}");
    assert_eq!(s, before);
    // One before the parts goes, and another of the name comes after them.
    let opened = lib.open_instance(&mut s, &[0]).unwrap();
    let children = &mut s.entities[0].children;
    children[1].children[1].visible = false;
    children.remove(0);
    children.push(Entity::new("post"));
    lib.close_instance(&mut s, &opened).unwrap();
    assert_eq!(changes(&s, 0), ["base: visibility"]);
    assert_eq!(s.entities[0].children, [Entity::new("post")]);
}

/// A part that is moved, or renamed with something else changed, is one out
/// and one of the instance's own: it stops following, and that is said.
#[test]
fn a_part_that_stops_following_is_said() {
    let lib = library();
    let wants = [
        ("`arm/lamp` is not", "`base/lamp` is its own"),
        ("`base` is not", "`foot` is its own"),
    ];
    let edits: [fn(&mut Entity); 2] = [
        |root| {
            let lamp = root.children[0].children.remove(0);
            root.children[1].children.push(lamp);
        },
        |root| (root.children[1].name, root.children[1].visible) = ("foot".into(), false),
    ];
    for (edit, (out, own)) in edits.into_iter().zip(wants) {
        let mut s = post("");
        let notes = edited(&mut s, &lib, 0, edit).unwrap();
        assert!(
            notes.len() == 1 && notes[0].contains(out) && notes[0].contains(own),
            "{notes:?}"
        );
        assert_eq!(changes(&s, 0).len(), 2);
    }
    // One out, or one in, is what was asked for.
    let edits: [fn(&mut Entity); 2] = [
        |root| drop(root.children.remove(0)),
        |root| root.children.push(Entity::new("foot")),
    ];
    for edit in edits {
        assert_eq!(edited(&mut post(""), &lib, 0, edit), Ok(Vec::new()));
    }
}

/// The parts keep the prefab's order.
#[test]
fn parts_in_another_order_are_no_change() {
    let lib = library();
    let mut s = post(r#"(target: "", added: [(name: "x"), (name: "y")])"#);
    let before = s.clone();
    let opened = lib.open_instance(&mut s, &[0]).unwrap();
    s.entities[0].children[0].children.reverse();
    let done = lib.close_instance(&mut s, &opened).unwrap();
    assert!(!done.changed && s == before);
}

/// Of several the instance added with one name, each is the one it is.
#[test]
fn twins_an_instance_added_are_edited_apart() {
    let lib = library();
    let two = |a: &str, b: &str| {
        post(&format!(
            r#"(target: "arm", added: [(name: "x"{a})]), (target: "arm", added: [(name: "x"{b})])"#
        ))
    };
    let mut s = two("", ", visible: false");
    let second = |root: &mut Entity| root.children[0].children[2].tags = vec!["t".into()];
    edited(&mut s, &lib, 0, second).unwrap();
    let tree = |s: &Scene| {
        lib.expand(s.entities[0].prefab.as_ref().unwrap())
            .unwrap()
            .0
    };
    let want = tree(&two("", ", visible: false, tags: [\"t\"]"));
    assert_eq!(tree(&s), want);
    let first = |root: &mut Entity| drop(root.children[0].children.remove(1));
    edited(&mut s, &lib, 0, first).unwrap();
    let added = &tree(&s).children[0].children;
    assert_eq!(added[1..], want.children[0].children[2..]);

    // One that is renamed is the same one, where it was: nothing came in, so
    // a part taken out with it is only that.
    let mut s = two("", ", visible: false");
    let notes = edited(&mut s, &lib, 0, |root| {
        root.children[0].children[1].name = "y".into();
        root.children.remove(1);
    });
    assert_eq!(notes.unwrap(), [""; 0]);
    let names: Vec<_> = tree(&s).children[0]
        .children
        .iter()
        .map(|c| c.name.clone())
        .collect();
    assert_eq!(names, ["lamp", "y", "x"]);
}

/// A prefab with two parts of one name: only the first can be changed.
#[test]
fn the_second_of_two_parts_of_one_name_is_not_changed_in_an_instance() {
    let mut lib = library();
    let legs = r#"(name: "table", children: [(name: "leg"), (name: "leg", tags: ["2"])])"#;
    lib.insert_prefab("prefabs/table", prefab(legs));
    let edits: [fn(&mut Entity); 2] = [
        |root| root.children[1].visible = false,
        |root| drop(root.children.remove(1)),
    ];
    for edit in edits {
        let mut s = scene(&instance("a", "prefabs/table", ""));
        let before = s.clone();
        let e = edited(&mut s, &lib, 0, edit).unwrap_err();
        assert!(
            e.contains("`leg` can not be changed in one instance"),
            "{e}"
        );
        assert_eq!(s, before);
    }
    // The first can be taken out, and it is not the second that goes.
    let mut s = scene(&instance("a", "prefabs/table", ""));
    edited(&mut s, &lib, 0, |root| drop(root.children.remove(0))).unwrap();
    let (tree, _) = lib.expand(s.entities[0].prefab.as_ref().unwrap()).unwrap();
    assert_eq!(
        tree.children,
        lib.prefabs["prefabs/table"].root.children[1..]
    );
    // An entity that has another second one: the prefab's is there, and said.
    let hand = legs
        .replace("\"table\"", "\"a\"")
        .replace("tags", "visible: false, tags");
    let mut s = scene(&hand);
    let done = lib.replace_with(&mut s, &[vec![0]], "prefabs/table", true);
    let done = done.unwrap();
    assert_eq!(done[0].lost, ["a: `leg`, which no override can name"]);
    assert_eq!(changes(&s, 0), [""; 0]);
    // The first of a variant is the second of its base: what an instance of
    // it changes there stays on the instance.
    let red = variant("prefabs/table", r#"(target: "leg", removed: true)"#);
    lib.insert_prefab("prefabs/red", red);
    let mut s = scene(&instance("a", "prefabs/red", ""));
    edited(&mut s, &lib, 0, |root| root.children[0].visible = false).unwrap();
    let was = (s.clone(), lib.prefabs.clone());
    let change = s.entities[0].prefab.as_ref().unwrap().changes().remove(0);
    let e = lib.apply_change_to_prefab(&mut s, &[0], &change);
    let e = e.unwrap_err();
    assert!(
        e.contains("`leg` can not be changed in `prefabs/red`, a variant"),
        "{e}"
    );
    assert_eq!((s, lib.prefabs), was);
}

/// Each thing an override has no word for, by its name.
#[test]
fn everything_no_override_says_is_named() {
    let lib = library();
    let things = [
        ("tags: [\"t\"]", "tags"),
        ("sprite: Some((path: \"sprites/x\"))", "sprite"),
        ("prefab: Some((path: \"prefabs/post\"))", "prefab"),
        ("sound: Some((path: \"sounds/x\"))", "sound"),
        ("vis: Some(Cell(size: (1.0, 1.0, 1.0)))", "cell or portal"),
        ("glow: Some(())", "glow"),
        ("particles: Some((effect: \"particles/x\"))", "particles"),
        ("camera: Some(())", "camera"),
        ("character: Some(())", "character"),
        ("outline: Some(())", "outline"),
        ("anim_graph: Some((graph: \"anim/x\"))", "animation graph"),
        (
            "platforms: (n64: Some((scale: Some((2.0, 2.0, 2.0)))))",
            "platforms",
        ),
        ("props: Some((kind: \"k\", fields: []))", "props"),
    ];
    let bare = Entity::new("e");
    for (text, name) in things {
        let has = scene(&format!("(name: \"e\", {text})")).entities.remove(0);
        assert_ne!(has, bare, "{text}");
        // In the place of a part, and in the place of the whole post.
        let mut s = post("");
        let e = edited(&mut s, &lib, 0, |root| {
            root.children[1] = Entity {
                name: "base".into(),
                model: root.children[1].model.clone(),
                ..has.clone()
            };
        });
        let e = e.unwrap_err();
        let want = format!("`base` can not have its own {name} in an instance");
        assert!(e.starts_with(&want), "{e}");
        let mut s = Scene::new("s");
        s.entities = vec![has];
        if name != "prefab" {
            let done = lib.replace_with(&mut s, &[vec![0]], POST, true).unwrap();
            assert_eq!(done[0].lost, [format!("e: {name}")]);
        }
    }
    // A shadow can be given and changed, and the prefab's not taken away.
    let mut lit = library();
    let cast = r#"(name: "post", shadow: Some(()))"#;
    lit.insert_prefab(POST, prefab(cast));
    let mut s = scene("(name: \"a\")");
    let done = lit.replace_with(&mut s, &[vec![0]], POST, true).unwrap();
    assert_eq!(done[0].lost, ["a: shadow"]);
}

/// The instance's own shadow, and its material under a tint, go back.
#[test]
fn what_an_instance_gave_a_part_is_taken_back_by_an_edit() {
    let lib = library();
    let mut s = post(
        r#"(target: "base", shadow: Some(())),
        (target: "arm", material: Some("materials/rust"), tint: Some((1, 2, 3, 255)))"#,
    );
    let notes = edited(&mut s, &lib, 0, |root| {
        root.children[1].shadow = None;
        root.children[0].model.as_mut().unwrap().material = None;
    });
    assert_eq!(
        (notes, changes(&s, 0)),
        (Ok(vec![]), vec!["arm: tint".into()])
    );
    // The prefab's model again, after another one: with a tint that is all
    // there is to say, and as it was there is nothing.
    let own = lib.prefabs[POST].root.children[0].model.clone();
    let mut red = own.clone();
    red.as_mut().unwrap().tint = Some([9, 0, 0, 255]);
    for (model, want) in [(red, &["arm: tint"][..]), (own, &[])] {
        let mut s = post(r#"(target: "arm", model: Some(Replace((path: "models/x"))))"#);
        edited(&mut s, &lib, 0, |root| root.children[0].model = model).unwrap();
        assert_eq!(changes(&s, 0), want);
    }
}

/// The parts are gone through once: with thousands of them, all changed, a
/// close is as good as done (each used to expand the prefab again, minutes).
#[test]
fn a_big_instance_is_closed_at_once() {
    let mut lib = Library::default();
    let mut big = Entity::new("big");
    big.children = (0..4000).map(|i| Entity::new(format!("p{i}"))).collect();
    lib.insert_prefab("prefabs/big", Prefab::new(big));
    let mut s = scene(&instance("a", "prefabs/big", ""));
    let start = std::time::Instant::now();
    for y in [1.0, 2.0, 0.0] {
        edited(&mut s, &lib, 0, |root| {
            for part in &mut root.children {
                part.transform.pos = [0.0, y, 0.0];
            }
        })
        .unwrap();
        let want = if y == 0.0 { 0 } else { 4000 };
        assert_eq!(changes(&s, 0).len(), want);
    }
    assert!(start.elapsed().as_secs() < 20, "{:?}", start.elapsed());
}

// ---- one change given to the prefab

/// One thing said twice of a part, in two overrides or in the two ways to
/// name its first block: giving the one that counts leaves none behind.
#[test]
fn a_thing_said_twice_goes_to_the_prefab_once() {
    let twice = [
        r#"(target: "base", visible: Some(false)), (target: "base", visible: Some(true), tint: Some((1, 1, 1, 255)))"#,
        r#"(target: "arm", props: [(key: "reach", value: F32(5.0))],
            blocks: [(kind: "swing", fields: [(key: "reach", value: F32(7.0))])])"#,
        r#"(target: "arm", tint: Some((1, 1, 1, 255))), (target: "arm", model: Some(Replace((path: "models/x"))))"#,
        r#"(target: "arm", model: Some(Replace((path: "models/x")))), (target: "arm", tint: Some((1, 1, 1, 255)))"#,
    ];
    for overrides in twice {
        for which in 0..2 {
            let mut lib = library();
            let mut s = post(overrides);
            let look = |s: &Scene, lib: &Library| {
                let tree = lib.expand(s.entities[0].prefab.as_ref().unwrap());
                tree.unwrap().0
            };
            let before = look(&s, &lib);
            let change = &s.entities[0].prefab.as_ref().unwrap().changes()[which];
            let change = change.clone();
            lib.apply_change_to_prefab(&mut s, &[0], &change).unwrap();
            assert_eq!(look(&s, &lib), before, "{change} of {overrides}");
        }
    }
}

/// Given to a variant that has two overrides of a part, a change is over both.
#[test]
fn a_change_goes_over_all_a_variant_says_of_the_part() {
    let mut lib = library();
    let red = r#"(target: "base", visible: Some(true)), (target: "base", visible: Some(true))"#;
    lib.insert_prefab("prefabs/red", variant(POST, red));
    let hide = r#"(target: "base", visible: Some(false))"#;
    let mut s = scene(&instance("a", "prefabs/red", hide));
    let change = s.entities[0].prefab.as_ref().unwrap().changes().remove(0);
    lib.apply_change_to_prefab(&mut s, &[0], &change).unwrap();
    assert!(!lib.prefabs["prefabs/red"].root.children[1].visible);

    // Whatever it is, the newer is all there is of it: of a rotation, both the
    // angles and the exact one, which is what is drawn when it is there.
    let ball = |r: u8| format!("collider: Some(Replace((shape: Sphere(radius: {r}.0))))");
    let turned = "transform: (rot: (0.0, 73.0, 0.0), quat: (0.0, 0.6, 0.0, 0.8))";
    let block = |on: bool| format!("blocks: [(kind: \"swing\", enabled: {on})]");
    let reach = |r: u8| format!("props: [(key: \"reach\", value: F32({r}.0))]");
    let texts: [[String; 2]; 13] = [
        [turned.into(), "transform: (rot: (0.0, 45.0, 0.0))".into()],
        ["transform: (rot: (0.0, 45.0, 0.0))".into(), turned.into()],
        [1, 2].map(|x| format!("transform: (pos: ({x}.0, 0.0, 0.0))")),
        [2, 3].map(|x| format!("transform: (scale: ({x}.0, 1.0, 1.0))")),
        [1, 2].map(|x| format!("light: Some(Replace((radius: {x}.0)))")),
        [1, 2].map(|x| format!("shadow: Some((radius: {x}.0))")),
        [1, 2].map(ball),
        [false, true].map(block),
        [true, false].map(block),
        [3, 4].map(reach),
        [1, 2].map(|x| format!("material: Some(\"materials/{x}\")")),
        [1, 2].map(|x| format!("tint: Some(({x}, 0, 0, 255))")),
        ["Some(Remove)", "Some(Replace((path: \"models/x\")))"].map(|m| format!("model: {m}")),
    ];
    for [old, new] in texts {
        let [old, new] = [old, new].map(|o| format!("(target: \"arm\", {o})"));
        lib.insert_prefab("prefabs/red", variant(POST, &old));
        let mut s = scene(&instance("a", "prefabs/red", &new));
        let instance = s.entities[0].prefab.clone().unwrap();
        let [change] = &instance.changes()[..] else {
            panic!("{new}");
        };
        lib.apply_change_to_prefab(&mut s, &[0], change).unwrap();
        let red = lib.prefabs["prefabs/red"].base.as_ref().unwrap();
        assert_eq!(red.overrides, instance.overrides, "{old}");
    }
}

/// However the prefabs come, one by one, a variant before its base, a base
/// changed or gone, the variants are what they are worked out all at once.
#[test]
fn variants_are_the_same_whatever_came_first() {
    let all = [
        (POST, prefab(PARTS)),
        (
            "prefabs/red",
            variant(POST, r#"(target: "arm", visible: Some(false))"#),
        ),
        (
            "prefabs/blue",
            variant(
                "prefabs/red",
                r#"(target: "arm", tint: Some((0, 0, 9, 255)))"#,
            ),
        ),
        ("prefabs/round", variant("prefabs/trip", "")),
        ("prefabs/trip", variant("prefabs/round", "")),
        ("prefabs/red", variant("prefabs/blue", "")),
        (
            "prefabs/red",
            prefab("(name: \"red\", children: [(name: \"arm\")])"),
        ),
        ("prefabs/trip", prefab(PARTS)),
        (POST, prefab("(name: \"post\")")),
    ];
    for by in [1, 2, 4, 5, 7] {
        let mut lib = Library::default();
        for i in 0..all.len() {
            let (name, prefab) = &all[i * by % all.len()];
            lib.insert_prefab(*name, prefab.clone());
            let mut whole = lib.clone();
            whole.derive_variants();
            assert_eq!(lib.prefabs, whole.prefabs, "{by}, {i}");
            assert_eq!(lib.variants, whole.variants, "{by}, {i}");
        }
    }
}

// ---- an instance in the place of an entity

/// Two copies that name each other: each name leads where it did, once.
#[test]
fn copies_that_name_each_other_still_do() {
    let lib = library();
    let guard = |to: &str| {
        format!(
            "(name: \"g\", props: Some((kind: \"g\", fields: [(key: \"to\", value: Entity(\"{to}\"))])))"
        )
    };
    let text = [
        by_hand("a", "b/arm/lamp"),
        by_hand("b", "a"),
        guard("a/arm"),
        // What an instance in a copy says of the scene too, and `./` there
        // is its own.
        "(name: \"c\")".into(),
    ]
    .join(", ");
    let mut other = scene(&text);
    let (s, lost) = replaced(&lib, &text, 2);
    assert_eq!((lost, warnings(&s, &lib)), (vec![vec![]; 2], vec![]));
    // Whichever is asked for first, and that is the first of the answer.
    let done = lib.replace_with(&mut other, &[vec![1], vec![0]], POST, true);
    let names: Vec<_> = done.unwrap().into_iter().map(|d| d.entity).collect();
    assert_eq!((names, &other), (vec!["b".into(), "a".into()], &s));
    let text = s.to_ron();
    for (name, times) in [
        ("Entity(\"b/post/arm/lamp\")", 1),
        ("Entity(\"a/post\")", 1),
        ("Entity(\"a/post/arm\")", 1),
        ("post/post", 0),
    ] {
        assert_eq!(text.matches(name).count(), times, "{name}: {text}");
    }
    // An instance of the post in `a` that says something of `b`, and of
    // itself.
    let nested = |to: &str| {
        let lamp = format!(r#"(target: "arm", props: [(key: "lamp", value: Entity("{to}"))])"#);
        instance("in", POST, &lamp)
    };
    for (to, want) in [
        ("b/arm", "b/post/arm"),
        ("a/arm", "a/post/arm"),
        ("./base", "./base"),
    ] {
        let text = format!(
            "(name: \"a\", children: [{}, (name: \"arm\", children: [{}])]), {}",
            nested(to),
            nested(to),
            by_hand("b", "b/arm/lamp")
        );
        let (s, _) = replaced(&lib, &text, 2);
        let text = s.to_ron();
        let want = format!("Entity(\"{want}\")");
        assert_eq!(text.matches(&want).count(), 2, "{text}");
        assert_eq!(warnings(&s, &lib), [""; 0]);
    }
}

/// What a name leads to after is not a name to follow again, though there is
/// something there too.
#[test]
fn a_name_is_followed_once() {
    let nest = r#"children: [(name: "post", children: [(name: "post")])]"#;
    let mut lib = Library::default();
    lib.insert_prefab(POST, prefab(&format!("(name: \"post\", {nest})")));
    for (to, want) in [
        ("a", "a/post"),
        ("a/post", "a/post/post"),
        ("a/post/post", "a/post/post/post"),
    ] {
        let guard = format!(
            "(name: \"g\", props: Some((kind: \"g\", fields: [(key: \"to\", value: Entity(\"{to}\"))])))"
        );
        let (s, _) = replaced(&lib, &format!("(name: \"a\", {nest}), {guard}"), 1);
        let text = s.to_ron();
        assert!(
            text.contains(&format!("Entity(\"{want}\")")),
            "{to}: {text}"
        );
    }
}

/// In an instance that an instance adds, `./` is that one's root: what it says
/// of the outer one's part has no words in the prefab, and stays.
#[test]
fn a_name_in_an_added_instance_is_not_made_its_own() {
    let mut lib = library();
    let lamp = r#"(target: "arm", props: [(key: "lamp", value: Entity("a/gate"))])"#;
    let inner = instance("in", POST, lamp);
    lib.insert_prefab("prefabs/gate", prefab("(name: \"gate\")"));
    let gate = instance(
        "a",
        "prefabs/gate",
        &format!("(target: \"\", added: [{inner}])"),
    );
    let mut s = scene(&gate);
    let was = (s.clone(), lib.prefabs.clone());
    let change = s.entities[0].prefab.as_ref().unwrap().changes().remove(0);
    for e in [
        lib.apply_change_to_prefab(&mut s, &[0], &change),
        lib.apply_overrides_to_prefab(&mut s, &[0]),
    ] {
        let e = e.unwrap_err();
        assert!(
            e.contains("refers to `a/gate`, which is this scene's"),
            "{e}"
        );
    }
    let e = lib.make_variant(&mut s, &[0], "prefabs/red").unwrap_err();
    assert!(e.contains("refers to `a/gate`"), "{e}");
    assert_eq!((s, lib.prefabs), was);
}

/// Entities of one name are each itself, and a name that leads to one of them
/// follows that one.
#[test]
fn two_entities_of_one_name_are_replaced_apart() {
    let lib = library();
    let guard = |to: &str| {
        format!(
            "(name: \"g\", props: Some((kind: \"g\", fields: [(key: \"to\", value: Entity(\"{to}\"))])))"
        )
    };
    let hand = by_hand("a", "a/arm/lamp").replace("models/post", "models/old");
    let inst = instance("a", POST, r#"(target: "base", visible: Some(false))"#);
    let text = [hand, inst, guard("a/arm"), guard("a/post/base")].join(", ");
    let before = drawn(&scene(&text), &lib);
    let (s, lost) = replaced(&lib, &text, 2);
    assert_eq!(lost, vec![vec![""; 0]; 2]);
    assert_eq!(changes(&s, 0), ["model"]);
    assert_eq!(changes(&s, 1), ["base: visibility"]);
    let bare = |all: Vec<String>| -> Vec<String> {
        all.into_iter().map(|l| l.replace("a/post", "a")).collect()
    };
    assert_eq!(bare(drawn(&s, &lib)), bare(before));
    // The first guard's leads to two now, and to the first of them before.
    let of = |i: usize| format!("{:?}", s.entities[i].props);
    assert!(of(2).contains("\"a/post/arm\""), "{}", of(2));
    assert!(of(3).contains("\"a/post/base\""), "{}", of(3));
}

/// Nothing moves and nothing hides, whatever the roots of the two prefabs
/// say of themselves; what the old one said of nothing is told.
#[test]
fn nothing_moves_when_an_instance_takes_an_entitys_place() {
    let turned = "transform: (pos: (0.0, 1.0, 0.0), rot: (0.0, 90.0, 0.0), scale: (2.0, 2.0, 2.0))";
    let mut lib = library();
    let old = PARTS.replace("\"post\"", "\"old\"");
    lib.insert_prefab("prefabs/old", prefab(&old));
    let turned_old = old.replacen("model:", &format!("{turned}, model:"), 1);
    lib.insert_prefab("prefabs/turned", prefab(&turned_old));
    let place = r#"(target: "", transform: (pos: (0.0, 5.0, 0.0), scale: (2.0, 2.0, 2.0)))"#;
    let own =
        "transform: (pos: (3.0, 0.0, 0.0), rot: (0.0, 30.0, 0.0), scale: (1.0, 2.0, 1.0)), prefab:";
    let at = |e: String| e.replacen("prefab:", own, 1);
    let olds = [
        at(instance("a", "prefabs/old", "")),
        at(instance("a", "prefabs/old", place)),
        at(instance("a", "prefabs/turned", "")),
        by_hand("a", "a/arm/lamp").replacen("model:", &own.replace("prefab:", "model:"), 1),
        // With a child the post has nothing of.
        by_hand("a", "a/arm/lamp").replacen(
            "children: [",
            "children: [(name: \"cat\", model: Some((path: \"models/cat\"))), ",
            1,
        ),
    ];
    let news = [
        PARTS.to_string(),
        PARTS.replacen("model:", &format!("{turned}, model:"), 1),
        PARTS.replacen("model:", "visible: false, model:", 1),
    ];
    for new in &news {
        for old in &olds {
            lib.insert_prefab(POST, prefab(new));
            let names = |all: Vec<String>| -> Vec<String> {
                let all = all.into_iter();
                let all = all.map(|l| l.replace("a/post", "a").replace("a/old", "a"));
                let mut all: Vec<String> = all.collect();
                all.sort();
                all
            };
            let before = names(drawn(&scene(old), &lib));
            let (s, lost) = replaced(&lib, old, 1);
            assert_eq!(lost, [[""; 0]]);
            assert_eq!(names(drawn(&s, &lib)), before, "{old}\n{new}");
        }
    }
    // Only what is not the prefab's already is said.
    lib.insert_prefab(POST, prefab(&news[1]));
    let (s, _) = replaced(&lib, &olds[2], 1);
    assert_eq!(changes(&s, 0), [""; 0]);
    let stale = r#"(target: "antenna", visible: Some(false))"#;
    let (_, lost) = replaced(&lib, &instance("a", "prefabs/old", stale), 1);
    let want = "a: what it changed in `antenna`, which `prefabs/old` has not";
    assert_eq!(lost, [[want]]);
}

/// A portal names the cells it joined, and a reference to an instance's own
/// child (which has the name of a part) stays.
#[test]
fn portals_and_an_instances_own_children_are_followed() {
    let mut lib = Library::default();
    let cell = |name: &str| format!("(name: \"{name}\", vis: Some(Cell(size: (4.0, 4.0, 4.0))))");
    let house = |name: &str| {
        format!(
            "(name: \"{name}\", children: [{}, {}])",
            cell("kitchen"),
            cell("hall")
        )
    };
    lib.insert_prefab(POST, prefab(&house("post")));
    let door = |a: &str, b: &str| {
        format!(
            "(name: \"door\", vis: Some(Portal(size: (1.0, 2.0, 1.0), a: \"{a}\", b: \"{b}\")))"
        )
    };
    let text = [
        house("house"),
        door("house/kitchen", "hall"),
        door("yard", "house/hall"),
        cell("yard"),
    ]
    .join(", ");
    let joined = |s: &Scene| {
        let r = resolve(s, &lib, 0.0);
        assert_eq!(r.warnings, [""; 0]);
        let doors = r.items.into_iter().filter(|i| i.name == "door");
        doors.map(|i| format!("{:?}", i.vis)).collect::<Vec<_>>()
    };
    let before = joined(&scene(&text));
    let (s, lost) = replaced(&lib, &text, 1);
    assert_eq!((lost, joined(&s)), (vec![vec![]], before));
    let text = s.to_ron();
    assert!(text.contains("a: \"house/post/kitchen\"") && text.contains("b: \"hall\""));

    let lib = library();
    let mut lib = lib.clone();
    let old = PARTS.replace("\"post\"", "\"old\"");
    lib.insert_prefab("prefabs/old", prefab(&old));
    let own = instance("a", "prefabs/old", "").replace(
        "prefab:",
        "children: [(name: \"arm\", tags: [\"own\"])], prefab:",
    );
    let guard = |to: &str| {
        format!(
            "(name: \"g\", props: Some((kind: \"g\", fields: [(key: \"to\", value: Entity(\"{to}\"))])))"
        )
    };
    let text = [own, guard("a/arm"), guard("a/old/arm"), guard("a")].join(", ");
    let (s, _) = replaced(&lib, &text, 1);
    let names = ["\"a/arm\"", "\"a/post/arm\"", "Entity(\"a\")"];
    for (e, name) in s.entities[1..].iter().zip(names) {
        let to = format!("{:?}", e.props);
        assert!(to.contains(name), "{to}");
    }
    assert_eq!(warnings(&s, &lib), [""; 0]);
}

// ---- what is said

/// A material, or a tint, on a part that has no model to have it.
#[test]
fn a_material_on_nothing_is_said_and_not_given() {
    let mut lib = library();
    lib.insert_prefab(
        POST,
        prefab(r#"(name: "post", children: [(name: "hook")])"#),
    );
    let tint = "tint: Some((1, 2, 3, 255))";
    let mut s = post(&format!(
        "(target: \"hook\", {tint}), (target: \"\", material: Some(\"m\"))"
    ));
    let want = [
        "a: override of `hook` gives a tint to a part without a model",
        "a: override of `` gives a material to a part without a model",
    ];
    let notes = |s: &Scene| {
        let mut out = Vec::new();
        looks_of_nothing(&s.entities[0], "", &lib.prefabs, &mut out);
        out
    };
    assert_eq!(notes(&s), want);
    assert_eq!(warnings(&s, &lib), [""; 0]);
    let hidden = |text: String| {
        scene(&format!(
            "(name: \"b\", visible: false, children: [{text}])"
        ))
    };
    let inner = hidden(instance("a", POST, &format!("(target: \"hook\", {tint})")));
    assert_eq!(notes(&inner), [format!("b/{}", want[0])]);
    let inner = instance("b", POST, &format!("(target: \"hook\", {tint})"));
    let inner = post(&format!("(target: \"hook\", added: [{inner}])"));
    assert_eq!(notes(&inner), [want[0].replacen('a', "a/post/hook/b", 1)]);
    let was = s.clone();
    let change = s.entities[0].prefab.as_ref().unwrap().changes().remove(0);
    let e = lib.apply_change_to_prefab(&mut s, &[0], &change);
    assert!(e.unwrap_err().contains("gives a tint to a part"));
    assert_eq!(s, was);
    // With a model of the instance's own it has one.
    let model = r#"model: Some(Replace((path: "models/x")))"#;
    let s = post(&format!("(target: \"hook\", {model}, {tint})"));
    let mut out = Vec::new();
    looks_of_nothing(&s.entities[0], "", &lib.prefabs, &mut out);
    assert_eq!((warnings(&s, &lib), out), (vec![], vec![]));
}

/// What an instance says of nothing is told of a hidden one, of one in a
/// prefab and of a variant's own too: a variant's with its name.
#[test]
fn an_override_of_nothing_is_said_wherever_it_is() {
    let mut lib = library();
    let light = r#"(target: "base", light: Some(Remove))"#;
    lib.insert_prefab("prefabs/red", variant(POST, light));
    lib.insert_prefab("prefabs/blue", variant("prefabs/red", ""));
    let row = format!(
        "(name: \"row\", children: [{}])",
        instance("in", POST, light)
    );
    lib.insert_prefab("prefabs/row", prefab(&row));
    let said = "override of `base` removes its light, but it has none in the prefab";
    for (path, over, want) in [
        (POST, light, format!("a: {said}")),
        ("prefabs/row", "", format!("a/row/in: {said}")),
        ("prefabs/red", "", format!("prefab `prefabs/red`: {said}")),
        ("prefabs/blue", "", format!("prefab `prefabs/red`: {said}")),
    ] {
        let s = scene(&instance("a", path, over));
        assert_eq!(warnings(&s, &lib), [&*want]);
        let hidden =
            scene(&instance("a", path, over).replace("prefab:", "visible: false, prefab:"));
        assert_eq!(resolve(&hidden, &lib, 0.0).warnings, [""; 0]);
        assert_eq!(authored(&hidden, &lib).problems, [want]);
    }
    assert_eq!(lib.said_of_variants().len(), 1);
}

/// A name from the scene's root in a prefab's file is told whoever uses it:
/// an instance, a variant, what an instance in it adds.
#[test]
fn a_name_from_the_scenes_root_in_a_base_is_said_of_its_variants() {
    let mut lib = library();
    lib.insert_prefab(POST, prefab(&PARTS.replace("./arm/lamp", "gate/lamp")));
    lib.insert_prefab("prefabs/red", variant(POST, ""));
    lib.insert_prefab("prefabs/blue", variant("prefabs/red", ""));
    for path in [POST, "prefabs/red", "prefabs/blue"] {
        let r = resolve(&scene(&instance("a", path, "")), &lib, 0.0);
        let of_it =
            |w: &&String| w.starts_with("prefab `prefabs/post`: part `post/arm`: props `lamp`");
        assert_eq!(
            r.warnings.iter().filter(of_it).count(),
            1,
            "{:?}",
            r.warnings
        );
    }
    let bell =
        r#"(name: "bell", props: Some((kind: "k", fields: [(key: "to", value: Entity("gate"))])))"#;
    let added = format!("(target: \"arm/lamp\", added: [{bell}])");
    let refs = variant(POST, &added);
    lib.insert_prefab("prefabs/red", refs);
    let refs = lib.prefabs["prefabs/red"].absolute_refs();
    let [one] = &refs[..] else {
        panic!("{refs:?}");
    };
    assert!(
        one.starts_with("part `post/arm/lamp/bell`: props `to` refers to `gate`"),
        "{one}"
    );
}

/// What is said of an instance's overrides is said of the ones in what it
/// adds, with the name each has in the scene.
#[test]
fn the_checks_go_into_what_an_instance_adds() {
    let mut lib = library();
    let block = |k: &str| format!("(kind: \"{k}\", fields: [(key: \"x\", value: F32(1.0))])");
    let table = format!(
        "(name: \"table\", children: [(name: \"leg\"), (name: \"leg\"), (name: \"top\", blocks: [{}, {}])])",
        block("ka"),
        block("kb")
    );
    lib.insert_prefab("prefabs/table", prefab(&table));
    let turn = "transform: (rot: (10.0, 0.0, 0.0), quat: (0.0, 1.0, 0.0, 0.0))";
    let over = format!(
        r#"(target: "leg", visible: Some(false)), (target: "top", props: [(key: "x", value: F32(2.0))], {turn})"#
    );
    let inner = instance("t", "prefabs/table", &over);
    let s = post(&format!("(target: \"arm/lamp\", added: [{inner}])"));
    let e = &s.entities[0];
    let checks = [
        ambiguous_overrides,
        first_block_overrides,
        rotation_mismatches,
    ];
    for check in checks {
        let mut out = Vec::new();
        check(e, "", &lib.prefabs, &mut out);
        assert_eq!(out.len(), 1, "{out:?}");
        assert!(out[0].starts_with("a/post/arm/lamp/t"), "{out:?}");
    }
    let mut bad = s.clone();
    let i = bad.entities[0].prefab.as_mut().unwrap();
    i.overrides[0].added[0].transform.quat = Some([0.0; 4]);
    let mut out = Vec::new();
    rotation_errors(&bad.entities[0], "a", &lib.prefabs, &mut out);
    assert!(
        out.len() == 1 && out[0].starts_with("a/post/arm/lamp/t:"),
        "{out:?}"
    );
}

/// The assets of a scene are those of what its instances add and change too.
#[test]
fn the_assets_an_instance_brings_are_the_scenes() {
    let s = post(
        r#"(target: "arm", model: Some(Replace((path: "models/axe")))),
        (target: "base", added: [(name: "x", model: Some((path: "models/flag")))])"#,
    );
    let refs = s.asset_refs();
    for path in ["models/axe", "models/flag"] {
        assert!(refs.iter().any(|r| r == path), "{path}: {refs:?}");
    }
}

/// Unpacked, the parts come before the instance's own children.
#[test]
fn an_unpacked_instance_has_its_parts_first() {
    let lib = library();
    let own = "children: [(name: \"sign\"), (name: \"lid\")], prefab:";
    let mut s = scene(&instance("a", POST, "").replace("prefab:", own));
    lib.unpack(&mut s, &[0]).unwrap();
    let names: Vec<_> = s.entities[0].children.iter().map(|c| &c.name).collect();
    assert_eq!(names, ["post", "sign", "lid"]);
}
