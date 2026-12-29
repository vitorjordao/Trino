//! What a person did and what a scene shows are kept by the edits of an
//! instance and its prefab (issue #334, ADR 0103), or what is not is said: one
//! change given to a prefab or a variant, an instance closed after the world
//! around it moved, the doors and the names around an entity that becomes an
//! instance.

use trino_scene::prefab::looks_of_nothing;
use trino_scene::{
    Changed, Entity, Library, ModelComponent, Prefab, PropValue, Scene, authored, resolve,
};

mod prefabs;
use prefabs::*;

const RED: &str = "prefabs/red";

/// What the variant `logical` says of its base.
fn says(lib: &Library, logical: &str) -> Vec<String> {
    let base = lib.prefabs[logical].base.as_ref().unwrap();
    base.changes().iter().map(|c| c.to_string()).collect()
}

/// The parts of the instance at `at`, with what it changes.
fn tree(s: &Scene, lib: &Library, at: usize) -> Entity {
    let instance = s.entities[at].prefab.as_ref().unwrap();
    lib.expand(instance).unwrap().0
}

/// What stops a bake.
fn wrong(s: &Scene, lib: &Library) -> Vec<String> {
    let r = resolve(s, lib, 0.0);
    r.warnings.into_iter().chain(r.props_errors).collect()
}

// ---- given to a variant

/// A thing the variant itself gave a part, taken out in an instance and given
/// to the variant: it does not give it any more, and says nothing its base has
/// nothing for.
#[test]
fn what_a_variant_gave_and_an_instance_takes_out_is_gone() {
    let hook = r#"(name: "post", children: [(name: "hook"), (name: "arm")])"#;
    let gifts = [
        ("model", r#"(path: "models/bell")"#),
        ("light", "(radius: 3.0)"),
        ("collider", "(shape: Sphere(radius: 1.0))"),
    ];
    let hide = r#"(target: "arm", visible: Some(false))"#;
    for (what, gift) in gifts {
        let gives = format!(r#"(target: "hook", {what}: Some(Replace({gift})))"#);
        let shown = r#"(target: "hook", visible: Some(true))"#;
        // Said in one override, and in one of two.
        for said in [
            gives.clone(),
            format!("{gives}, {shown}"),
            format!("{shown}, {gives}"),
        ] {
            for all in [false, true] {
                let mut lib = Library::default();
                lib.insert_prefab(POST, prefab(hook));
                lib.insert_prefab(RED, variant(POST, &said));
                lib.insert_prefab("prefabs/blue", variant(RED, ""));
                let two = [instance("a", RED, hide), instance("b", RED, "")];
                let mut s = scene(&two.join(", "));
                edited(&mut s, &lib, 0, |root| {
                    let hook = &mut root.children[0];
                    (hook.model, hook.light, hook.collider) = (None, None, None);
                })
                .unwrap();
                let took = all_changes(&s, 0);
                let took = took.iter().find(|c| c.target == "hook").unwrap().clone();
                let given = match all {
                    true => lib.apply_overrides_to_prefab(&mut s, &[0]),
                    false => lib.apply_change_to_prefab(&mut s, &[0], &took),
                };
                let given = given.unwrap();
                assert_eq!((given.stale.len(), given.unfit.len()), (0, 0));
                let mut want = vec![];
                want.extend(said.contains("visible").then_some("hook: visibility"));
                want.extend(all.then_some("arm: visibility"));
                let mut left = says(&lib, RED);
                left.sort_by_key(|c| !c.starts_with("hook"));
                assert_eq!(left, want, "{what}: {said}");
                for prefab in [RED, "prefabs/blue"] {
                    let s = scene(&instance("c", prefab, ""));
                    assert_eq!(wrong(&s, &lib), [""; 0]);
                    let hook = &tree(&s, &lib, 0).children[0];
                    let bare = hook.model.is_none() && hook.light.is_none();
                    assert!(bare && hook.collider.is_none(), "{hook:?}");
                }
            }
        }
        // One the base has is taken out of the variant, whatever it gave.
        let mut lib = Library::default();
        let with = format!("(name: \"hook\", {what}: Some({gift}))");
        lib.insert_prefab(POST, prefab(&hook.replace("(name: \"hook\")", &with)));
        lib.insert_prefab(RED, variant(POST, &gives));
        let out = format!(r#"(target: "hook", {what}: Some(Remove))"#);
        let mut s = scene(&instance("a", RED, &out));
        lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
        assert_eq!(says(&lib, RED), [format!("hook: {what}")]);
        assert_eq!(wrong(&s, &lib), [""; 0]);
    }
}

/// All the changes at once, some of which the prefab has no place for: those
/// are named, and in no file; the others are given.
#[test]
fn what_is_left_out_is_not_written() {
    let block = "blocks: [(kind: \"bell\", enabled: false)]";
    let cases = [
        (
            r#"(target: "arm", visible: Some(false), props: [(key: "speed", value: F32(1.0))])"#,
            "sets the prop `speed`",
            vec!["arm: visibility"],
        ),
        (
            r#"(target: "arm", visible: Some(false), props: [(key: "reach", value: I32(1))])"#,
            "sets the prop `reach` as",
            vec!["arm: visibility"],
        ),
        (
            r#"(target: "arm", visible: Some(false)), (target: "", removed: true)"#,
            "removes the prefab's root",
            vec!["arm: visibility"],
        ),
        (
            r#"(target: "base", visible: Some(false), light: Some(Remove))"#,
            "removes its light",
            vec!["base: visibility"],
        ),
        (
            &format!(r#"(target: "base", {block}, added: [(name: "x"), (name: "y")])"#),
            "changes its block `bell`",
            vec!["base: added x", "base: added y"],
        ),
        // The model is out: that the tint is on nothing does not undo it.
        (
            r#"(target: "base", model: Some(Remove), tint: Some((1, 2, 3, 255)))"#,
            "gives a tint to a part without a model",
            vec!["base: model"],
        ),
    ];
    for (overrides, said, left) in cases {
        for path in [POST, RED] {
            let mut lib = library();
            lib.insert_prefab(RED, variant(POST, ""));
            let two = [instance("a", path, overrides), instance("b", path, "")];
            let mut s = scene(&two.join(", "));
            let before = tree(&s, &lib, 0);
            let given = lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
            let [unfit] = &given.unfit[..] else {
                panic!("{overrides}: {:?}", given.unfit);
            };
            assert!(unfit.contains(said), "{unfit}");
            assert_eq!(given.stale, [""; 0]);
            assert_eq!(tree(&s, &lib, 1), before, "{overrides}");
            assert_eq!(wrong(&s, &lib), [""; 0], "{overrides}");
            let mut notes = Vec::new();
            let file = given.content.as_written("red");
            looks_of_nothing(&file, "", &lib.prefabs, &mut notes);
            assert_eq!(notes, [""; 0]);
            if path == RED {
                assert_eq!(says(&lib, RED), left, "{overrides}");
            }
        }
    }
}

/// A block that an override names and says nothing of is not written.
#[test]
fn an_empty_block_goes_in_no_file() {
    let mut lib = library();
    lib.insert_prefab(RED, variant(POST, ""));
    let empty = r#"(target: "arm", visible: Some(false), blocks: [(kind: "swing")])"#;
    let mut s = scene(&instance("a", RED, empty));
    let given = lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
    let base = given.content.base.unwrap();
    assert_eq!(base.overrides[0].blocks, []);
    assert_eq!(base.changes().len(), 1);
    // The value the variant said in a block, said again as the first one's.
    let three =
        r#"(target: "arm", blocks: [(kind: "swing", fields: [(key: "reach", value: F32(3.0))])])"#;
    lib.insert_prefab(RED, variant(POST, three));
    let nine = r#"(target: "arm", props: [(key: "reach", value: F32(9.0))])"#;
    let mut s = scene(&instance("a", RED, nine));
    let given = lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
    assert_eq!(given.content.base.unwrap().overrides[0].blocks, []);
}

/// A variant with two parts of one name, its base's and one it adds, each with
/// a `blade`: a change goes to the one the name finds.
#[test]
fn a_change_goes_in_the_part_its_name_finds() {
    let mut lib = library();
    let arms = r#"(target: "", added: [(name: "arm", children: [(name: "blade")])]),
        (target: "arm", added: [(name: "blade")])"#;
    lib.insert_prefab(RED, variant(POST, arms));
    let hide = r#"(target: "arm/blade", visible: Some(false))"#;
    let mut s = scene(&instance("a", RED, hide));
    let before = tree(&s, &lib, 0);
    assert!(!before.children[0].children[1].visible);
    lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
    assert_eq!(tree(&s, &lib, 0), before);
    // With the base's `arm` out of the variant, it is the other one.
    let arms = format!(r#"{arms}, (target: "arm", removed: true)"#);
    lib.insert_prefab(RED, variant(POST, &arms));
    let mut s = scene(&instance("a", RED, hide));
    let before = tree(&s, &lib, 0);
    assert!(!before.children[1].children[0].visible);
    lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
    assert_eq!(tree(&s, &lib, 0), before);
}

/// The base has two parts of the name and the variant took the first out: a
/// change of the second is refused, and not put in one the variant added.
#[test]
fn a_change_of_the_second_of_a_name_does_not_go_in_another() {
    let mut lib = library();
    let arm = r#"(name: "arm", children: [(name: "blade")])"#;
    let two = format!("(name: \"post\", children: [{arm}, {arm}])");
    lib.insert_prefab(POST, prefab(&two));
    let own = format!(r#"(target: "arm", removed: true), (target: "", added: [{arm}])"#);
    lib.insert_prefab(RED, variant(POST, &own));
    let hide = r#"(target: "arm/blade", visible: Some(false))"#;
    let mut s = scene(&instance("a", RED, hide));
    let was = (s.clone(), lib.prefabs.clone());
    assert!(!tree(&s, &lib, 0).children[0].children[0].visible);
    let change = all_changes(&s, 0).remove(0);
    let e = lib.apply_change_to_prefab(&mut s, &[0], &change);
    assert!(e.unwrap_err().contains("where no override can name it"));
    assert_eq!((&s, &lib.prefabs), (&was.0, &was.1));
    let e = lib.apply_overrides_to_prefab(&mut s, &[0]);
    assert!(e.unwrap_err().contains("where no override can name it"));
    assert_eq!((&s, &lib.prefabs), (&was.0, &was.1));
}

/// A model in one override of a part and a tint in the next are one thing: the
/// tint has the model under it.
#[test]
fn what_two_overrides_say_of_a_part_goes_together() {
    let hook = r#"(name: "post", children: [(name: "hook")])"#;
    let said = r#"(target: "hook", model: Some(Replace((path: "models/bell")))),
        (target: "hook/", tint: Some((1, 2, 3, 255)))"#;
    for path in [POST, RED] {
        let mut lib = Library::default();
        lib.insert_prefab(POST, prefab(hook));
        lib.insert_prefab(RED, variant(POST, ""));
        let mut s = scene(&instance("a", path, said));
        let before = tree(&s, &lib, 0);
        let given = lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
        assert_eq!(given.unfit, [""; 0]);
        assert_eq!(tree(&s, &lib, 0), before);
        let model = before.children[0].model.as_ref().unwrap();
        assert_eq!(model.tint, Some([1, 2, 3, 255]));
    }
}

/// What an instance says of nothing is not in the variant made of it.
#[test]
fn a_variant_is_made_of_what_does_something() {
    let mut lib = library();
    let said = r#"(target: "gone", visible: Some(false)),
        (target: "arm", visible: Some(false), props: [(key: "speed", value: F32(1.0))])"#;
    let mut s = post(said);
    let before = tree(&s, &lib, 0);
    let given = lib.make_variant(&mut s, &[0], RED).unwrap();
    assert_eq!(
        (&*given.prefab, &given.stale[..]),
        (RED, &["gone".into()][..])
    );
    assert!(given.unfit.len() == 1 && given.unfit[0].contains("`speed`"));
    assert_eq!(given.content, lib.prefabs[RED]);
    assert_eq!(says(&lib, RED), ["arm: visibility"]);
    assert_eq!((tree(&s, &lib, 0), wrong(&s, &lib).len()), (before, 0));
}

/// What a base in a circle does to a variant is told the same, whether the
/// prefabs came one by one or all at once.
#[test]
fn a_base_that_goes_round_is_told_the_same() {
    let all = [
        ("prefabs/x", "prefabs/y"),
        ("prefabs/y", "prefabs/x"),
        ("prefabs/z", "prefabs/x"),
        ("prefabs/w", "prefabs/z"),
    ];
    for by in 0..all.len() {
        let mut lib = library();
        for i in 0..all.len() {
            let (name, base) = all[(i + by) % all.len()];
            lib.insert_prefab(name, variant(base, ""));
        }
        let mut whole = lib.clone();
        whole.derive_variants();
        assert_eq!(lib.variants, whole.variants);
        let why = |name: &str| lib.broken(name).unwrap().to_string();
        assert_eq!(why("prefabs/x"), "its base `prefabs/y` comes from it");
        assert_eq!(why("prefabs/y"), "its base `prefabs/x` comes from it");
        let z = "its base `prefabs/x` can not be used: its base `prefabs/y` comes from it";
        assert_eq!(why("prefabs/z"), z);
        let w = format!("its base `prefabs/z` can not be used: {z}");
        assert_eq!(why("prefabs/w"), w);
    }
}

// ---- given to a prefab

/// A name that leads to an entity only this instance has is no name in the
/// prefab: every other instance would have a broken one.
#[test]
fn a_name_of_what_stays_on_the_instance_does_not_go() {
    let hook = r#"(target: "arm", added: [(name: "hook", children: [(name: "tip")])])"#;
    let lamp =
        |to: &str| format!(r#"(target: "arm", props: [(key: "lamp", value: Entity("{to}"))])"#);
    let bell = |to: &str| format!(r#"(target: "base", added: [{}])"#, guard(to));
    let stays = [
        format!("{hook}, {}", lamp("a/post/arm/hook")),
        format!("{hook}, {}", lamp("./arm/hook/tip")),
        format!("{hook}, {}", bell("./arm/hook")),
        // It has the place, and the name, of a part that is not here.
        format!(
            r#"(target: "arm/lamp", removed: true), {}, {}"#,
            hook.replace("hook", "lamp"),
            lamp("a/post/arm/lamp")
        ),
    ];
    for path in [POST, RED] {
        for overrides in &stays {
            let mut lib = library();
            lib.insert_prefab(RED, variant(POST, ""));
            let two = [instance("a", path, overrides), instance("b", path, "")];
            let mut s = scene(&two.join(", "));
            assert_eq!(wrong(&s, &lib), [""; 0]);
            let was = (s.clone(), lib.prefabs.clone());
            let change = all_changes(&s, 0).pop().unwrap();
            let e = lib.apply_change_to_prefab(&mut s, &[0], &change);
            let e = e.unwrap_err();
            assert!(e.contains("which is only in this instance"), "{e}");
            assert_eq!((&s, &lib.prefabs), (&was.0, &was.1));
            // Together both go, and lead where they did.
            lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
            assert_eq!(wrong(&s, &lib), [""; 0]);
            assert_eq!(tree(&s, &lib, 0), tree(&s, &lib, 1));
        }
    }
    // The entity itself, and one that names itself or a part, does go.
    for (overrides, which) in [
        (stays[0].clone(), 0),
        (bell("a/post/base/g"), 0),
        (format!("{hook}, {}", lamp("a/post/base")), 1),
    ] {
        let mut lib = library();
        let mut s = scene(&[instance("a", POST, &overrides), instance("b", POST, "")].join(", "));
        let change = all_changes(&s, 0)[which].clone();
        lib.apply_change_to_prefab(&mut s, &[0], &change).unwrap();
        assert_eq!(wrong(&s, &lib), [""; 0], "{overrides}");
    }
}

/// A name that only starts like the one of the parts' root is no part's.
#[test]
fn a_name_that_starts_like_the_roots_is_the_scenes() {
    let mut lib = library();
    let lamp = r#"(target: "arm", props: [(key: "lamp", value: Entity("a/post-2"))])"#;
    let own = r#"children: [(name: "post-2")], prefab:"#;
    let text = |more: &str| {
        let all = format!("{lamp}{more}");
        scene(&instance("a", POST, &all).replacen("prefab:", own, 1))
    };
    let mut s = text("");
    assert_eq!(wrong(&s, &lib), [""; 0]);
    edited(&mut s, &lib, 0, |root| root.children[1].visible = false).unwrap();
    assert_eq!(s, text(r#", (target: "base", visible: Some(false))"#));
    let change = all_changes(&s, 0).remove(0);
    let e = lib.apply_change_to_prefab(&mut s, &[0], &change);
    assert!(e.unwrap_err().contains("which is this scene's"));
}

/// What was said of a part that is not there is not said of an entity given to
/// the prefab with that name.
#[test]
fn an_entity_given_to_the_prefab_is_not_what_was_missing() {
    let blade = r#"(target: "arm", added: [(name: "blade", model: Some((path: "models/blade")))])"#;
    let stale = r#"(target: "arm/blade/", visible: Some(false)), (target: "arm/blades", visible: Some(false))"#;
    let mut lib = library();
    let mut s = post(&format!("{stale}, {blade}"));
    let before = drawn(&s, &lib);
    let change = all_changes(&s, 0).pop().unwrap();
    let given = lib.apply_change_to_prefab(&mut s, &[0], &change).unwrap();
    assert_eq!(given.stale, ["arm/blade/"]);
    assert_eq!(changes(&s, 0), ["arm/blades: visibility"]);
    assert_eq!(drawn(&s, &lib), before);
    // One the prefab has by that name goes on being that one.
    let lamp = blade.replace("blade", "lamp");
    let mut s = post(&format!(
        r#"(target: "arm/lamp", visible: Some(false)), {lamp}"#
    ));
    let mut lib = library();
    let change = all_changes(&s, 0).pop().unwrap();
    let given = lib.apply_change_to_prefab(&mut s, &[0], &change).unwrap();
    assert_eq!(
        (given.stale.len(), changes(&s, 0)),
        (0, vec!["arm/lamp: visibility".into()])
    );
}

/// `arm/` and `arm` are one part.
#[test]
fn a_part_written_two_ways_is_one() {
    let two = r#"(target: "arm/", visible: Some(false)), (target: "arm", visible: Some(true))"#;
    for path in [POST, RED] {
        let mut lib = library();
        lib.insert_prefab(RED, variant(POST, ""));
        let mut s = scene(&instance("a", path, two));
        let change = all_changes(&s, 0).pop().unwrap();
        lib.apply_change_to_prefab(&mut s, &[0], &change).unwrap();
        assert!(tree(&s, &lib, 0).children[0].visible);
        assert_eq!(changes(&s, 0), [""; 0]);
    }
}

/// A part taken out takes what is said of it and of what was under it; one
/// whose name only starts the same is another part.
#[test]
fn a_part_removed_takes_no_more_than_what_was_under_it() {
    let parts = r#"(name: "post", children: [
        (name: "arm", children: [(name: "lamp")]), (name: "armor", children: [(name: "lamp")])])"#;
    let out = r#"(target: "arm", removed: true)"#;
    let rest = r#"(target: "arm/lamp", visible: Some(false)), (target: "armor", visible: Some(false)),
        (target: "armor/lamp", visible: Some(false))"#;
    let left = ["armor: visibility", "armor/lamp: visibility"];
    let mut lib = Library::default();
    lib.insert_prefab(POST, prefab(parts));
    let mut s = post(&format!("{out}, {rest}"));
    let change = all_changes(&s, 0).remove(0);
    assert_eq!(change.what, Changed::Removed);
    lib.apply_change_to_prefab(&mut s, &[0], &change).unwrap();
    assert_eq!(changes(&s, 0), left);
    // The same of what a variant said.
    lib.insert_prefab(POST, prefab(parts));
    lib.insert_prefab(RED, variant(POST, rest));
    let mut s = scene(&instance("a", RED, out));
    lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
    assert_eq!(says(&lib, RED), [left[0], left[1], "arm: removed"]);
    // And of what the instance says of a part that it takes out itself.
    lib.insert_prefab(RED, variant(POST, ""));
    let mut s = scene(&instance("a", RED, &format!("{rest}, {out}")));
    lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
    let mut said = says(&lib, RED);
    said.sort();
    assert_eq!(said, ["arm: removed", left[1], left[0]]);
}

/// Of a thing said twice, what else was said of the part stays where it was
/// among the other parts.
#[test]
fn what_is_left_of_a_part_keeps_its_place() {
    let mut lib = library();
    let mut s = post(
        r#"(target: "base", visible: Some(false)), (target: "arm", visible: Some(false)),
        (target: "arm", visible: Some(false), props: [(key: "reach", value: F32(9.0))]),
        (target: "arm/lamp", visible: Some(false))"#,
    );
    let change = all_changes(&s, 0)[1].clone();
    lib.apply_change_to_prefab(&mut s, &[0], &change).unwrap();
    let left = ["base: visibility", "arm: reach", "arm/lamp: visibility"];
    assert_eq!(changes(&s, 0), left);
}

// ---- opened and closed

/// The prefab becomes another one while an instance of it is open: the
/// instance says what somebody changed in it, and follows the new one in all
/// the rest.
#[test]
fn a_prefab_that_changes_while_an_instance_is_open_is_followed() {
    let mut lib = library();
    let mut s = post(r#"(target: "arm", tint: Some((1, 2, 3, 255)))"#);
    let opened = lib.open_instance(&mut s, &[0]).unwrap();
    let new = PARTS
        .replace("models/base", "models/new-base")
        .replace(r#"(name: "lamp", model: Some((path: "models/lamp"))),"#, "")
        .replace("(name: \"base\"", "(name: \"bell\"), (name: \"base\"");
    let old = lib.prefabs[POST].clone();
    lib.insert_prefab(POST, prefab(&new));
    let parts = &mut s.entities[0].children[0];
    parts.children[0].visible = false;
    let mut same = s.clone();
    let done = lib.close_instance(&mut s, &opened).unwrap();
    assert_eq!((done.changed, done.notes), (true, vec![]));
    assert_eq!(changes(&s, 0), ["arm: tint", "arm: visibility"]);
    let now = tree(&s, &lib, 0);
    assert_eq!(now.children.len(), 3, "the bell is there");
    assert!(now.children[0].children.is_empty() && !now.children[0].visible);
    assert_eq!(
        now.children[2].model,
        Some(ModelComponent::new("models/new-base"))
    );

    // A change of a part that is gone, or of a prop: said, with the reason.
    let part = &mut same.entities[0].children[0].children[0];
    part.children[0].visible = false;
    let done = lib.close_instance(&mut same, &opened).unwrap();
    let want = "the prefab changed while it was open: `arm/lamp` is not in `prefabs/post`";
    assert_eq!(done.notes, [want]);
    assert_eq!(changes(&same, 0).len(), 3);

    // What had no place before is not the new one's doing.
    lib.insert_prefab(POST, old.clone());
    let mut s = post(r#"(target: "gone", visible: Some(false))"#);
    let opened = lib.open_instance(&mut s, &[0]).unwrap();
    lib.insert_prefab(POST, prefab(&new));
    s.entities[0].children[0].children[0].visible = false;
    let done = lib.close_instance(&mut s, &opened).unwrap();
    assert_eq!((done.changed, done.notes), (true, vec![]));

    // With no edit there is nothing to say, whatever happened to the prefab.
    for gone in [false, true] {
        lib.insert_prefab(POST, old.clone());
        let mut s = post("");
        let before = s.clone();
        let opened = lib.open_instance(&mut s, &[0]).unwrap();
        match gone {
            true => drop(lib.prefabs.remove(POST)),
            false => lib.insert_prefab(POST, prefab(&new)),
        }
        let done = lib.close_instance(&mut s, &opened).unwrap();
        assert_eq!((done.changed, &s), (false, &before));
    }
    // And an edit is not lost with the prefab.
    lib.insert_prefab(POST, old);
    let mut s = post("");
    let opened = lib.open_instance(&mut s, &[0]).unwrap();
    lib.prefabs.remove(POST);
    s.entities[0].children[0].children[1].visible = false;
    let done = lib.close_instance(&mut s, &opened).unwrap();
    let want = "the prefab changed while it was open: `prefabs/post` is not a prefab here";
    assert_eq!(done.notes, [want]);
    assert_eq!(changes(&s, 0), ["base: visibility"]);
}

/// A copy beside it has its name: the open one is still itself when it is
/// called something else, and when its parts' root is gone.
#[test]
fn one_of_two_with_a_name_is_renamed_while_it_is_open() {
    let lib = library();
    let two = [instance("a", POST, ""), instance("a", POST, "")].join(", ");
    for at in 0..2 {
        let mut s = scene(&two);
        let opened = lib.open_instance(&mut s, &[at]).unwrap();
        s.entities[at].name = "gate".into();
        s.entities[at].children[0].children[1].visible = false;
        lib.close_instance(&mut s, &opened).unwrap();
        assert_eq!(changes(&s, at), ["base: visibility"]);
        let opened = lib.open_instance(&mut s, &[at]).unwrap();
        s.entities[at].children.clear();
        let e = lib.close_instance(&mut s, &opened).unwrap_err();
        assert!(e.contains("is the root of `prefabs/post`"), "{e}");
    }
    // Both open: the one that is renamed is told from the other.
    for (at, first) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
        let mut s = scene(&two);
        let open: Vec<_> = (0..2)
            .map(|i| lib.open_instance(&mut s, &[i]).unwrap())
            .collect();
        s.entities[at].name = "gate".into();
        lib.close_instance(&mut s, &open[first]).unwrap();
        lib.close_instance(&mut s, &open[1 - first]).unwrap();
        assert!(s.entities.iter().all(|e| e.prefab.is_some()));
    }
    // One more of the old name since: which is which is not known.
    let mut s = scene(&instance("a", POST, ""));
    let opened = lib.open_instance(&mut s, &[0]).unwrap();
    s.entities.insert(0, s.entities[0].clone());
    s.entities[0].name = "gate".into();
    let e = lib.close_instance(&mut s, &opened).unwrap_err();
    assert!(e.contains("there is one more with the old one"), "{e}");
}

/// Another entity is where the open one was: with a part of that name, or
/// with its name under another parent, it is not the instance.
#[test]
fn another_entity_is_not_closed_as_the_instance() {
    let lib = library();
    let other = r#"(name: "b", children: [(name: "post", children: [(name: "mine")])])"#;
    let a = instance("a", POST, "");
    let one = format!("(name: \"one\", children: [{a}])");
    let bare = r#"(name: "two", children: [(name: "a", tags: ["t"])])"#;
    for (text, at) in [
        (format!("{a}, {other}"), vec![0]),
        (format!("{one}, {bare}"), vec![0, 0]),
    ] {
        let mut s = scene(&text);
        let mut opened = lib.open_instance(&mut s, &at).unwrap();
        s.entities.swap(0, 1);
        let moved = s.clone();
        let e = lib.close_instance(&mut s, &opened).unwrap_err();
        assert!(e.contains("not at the path it was opened at"), "{e}");
        assert_eq!(s, moved);
        opened.path[0] = 1;
        lib.close_instance(&mut s, &opened).unwrap();
        s.entities.swap(0, 1);
        assert_eq!(s, scene(&text));
    }
}

/// Renamed while it is open, the names its parts had written with the old name
/// are still their own.
#[test]
fn the_names_of_a_renamed_open_instance_are_its_own() {
    let lib = library();
    // From its root, and as somebody wrote it in the scene's file.
    for overrides in [
        "",
        r#"(target: "arm", props: [(key: "lamp", value: Entity("a/post/base"))])"#,
    ] {
        let mut s = post(overrides);
        let opened = lib.open_instance(&mut s, &[0]).unwrap();
        s.entities[0].name = "gate".into();
        s.entities[0].children[0].children[1].transform.pos = [0.0, 1.0, 0.0];
        lib.close_instance(&mut s, &opened).unwrap();
        assert_eq!(wrong(&s, &lib), [""; 0]);
        let mut said = changes(&s, 0);
        said.retain(|c| c != "arm: lamp" || overrides.is_empty());
        assert_eq!(said, ["base: position"]);
    }
    // Not renamed, what the file says stays as it was written.
    let text = r#"(target: "arm", props: [(key: "lamp", value: Entity("a/post/base"))])"#;
    let mut s = post(text);
    edited(&mut s, &lib, 0, |root| root.children[1].visible = false).unwrap();
    let hide = r#"(target: "base", visible: Some(false))"#;
    assert_eq!(s, post(&format!("{text}, {hide}")));
}

/// Two of the entities an instance adds go in one edit: the other is the one
/// that stays.
#[test]
fn two_added_entities_go_in_one_edit() {
    let lib = library();
    let mut s =
        post(r#"(target: "arm", added: [(name: "x"), (name: "y"), (name: "z"), (name: "w")])"#);
    edited(&mut s, &lib, 0, |root| {
        root.children[0]
            .children
            .retain(|c| !["x", "z"].contains(&&*c.name))
    })
    .unwrap();
    assert_eq!(changes(&s, 0), ["arm: added y", "arm: added w"]);
}

/// A part taken out while it is open takes what was said of it, and of what
/// was under it.
#[test]
fn what_was_said_under_a_part_taken_out_goes() {
    let lib = library();
    let mut s = post(
        r#"(target: "arm/lamp", visible: Some(false)), (target: "arm", visible: Some(false)),
        (target: "base", visible: Some(false))"#,
    );
    edited(&mut s, &lib, 0, |root| drop(root.children.remove(0))).unwrap();
    assert_eq!(changes(&s, 0), ["base: visibility", "arm: removed"]);
    assert_eq!(wrong(&s, &lib), [""; 0]);
}

/// A part that was taken out and is put back as something else is not the
/// prefab's: what is different in it stays.
#[test]
fn a_part_put_back_changed_is_what_was_put_back() {
    let lib = library();
    let mut s = post(r#"(target: "base", removed: true)"#);
    let mut base = lib.prefabs[POST].root.children[1].clone();
    edited(&mut s, &lib, 0, |root| root.children.push(base.clone())).unwrap();
    assert_eq!(changes(&s, 0), [""; 0], "as it was, it is the prefab's");
    let mut s = post(r#"(target: "base", removed: true)"#);
    base.visible = false;
    edited(&mut s, &lib, 0, |root| root.children.push(base)).unwrap();
    let shown = &tree(&s, &lib, 0).children;
    let [base] = &shown
        .iter()
        .filter(|c| c.name == "base")
        .collect::<Vec<_>>()[..]
    else {
        panic!("{shown:?}");
    };
    assert!(!base.visible);
}

/// The instance has a child of its own with the name of the parts' root, and
/// parts like its: the parts are the others.
#[test]
fn a_child_like_the_parts_is_not_the_parts() {
    let lib = library();
    let own = r#"children: [(name: "post", children: [(name: "arm")])], prefab:"#;
    let mut s = scene(&instance("a", POST, "").replace("prefab:", own));
    let children = s.entities[0].children.clone();
    let opened = lib.open_instance(&mut s, &[0]).unwrap();
    s.entities[0].children[1].children.clear();
    lib.close_instance(&mut s, &opened).unwrap();
    assert_eq!(s.entities[0].children, children);
    assert_eq!(changes(&s, 0), ["arm: removed", "base: removed"]);
    // Closed already: the child is no more its parts than it was.
    let done = s.clone();
    let e = lib.close_instance(&mut s, &opened).unwrap_err();
    assert!(e.contains("not at the path it was opened at"), "{e}");
    assert_eq!(s, done);
}

/// An empty part has nothing to know it by: one taken out and another empty
/// entity put in are that, and a part with something in it that only has
/// another name is a rename, which is refused.
#[test]
fn an_empty_part_out_and_an_empty_entity_in() {
    let mut lib = Library::default();
    let parts = r#"(name: "post", children: [(name: "slot"), (name: "arm", tags: ["t"])])"#;
    lib.insert_prefab(POST, prefab(parts));
    let mut s = post("");
    let notes = edited(&mut s, &lib, 0, |root| {
        root.children.remove(0);
        root.children.push(Entity::new("hook"));
    });
    assert_eq!(notes.unwrap().len(), 1);
    assert_eq!(changes(&s, 0), ["added hook", "slot: removed"]);
    let e = edited(&mut s, &lib, 0, |root| root.children[0].name = "leg".into());
    assert!(e.unwrap_err().contains("can not be called `leg`"));
}

/// Of another type, a prop is not the prefab's any more: no override says it.
#[test]
fn a_prop_of_another_type_is_refused() {
    let lib = library();
    let mut s = post("");
    let e = edited(&mut s, &lib, 0, |root| {
        let props = root.children[0].blocks_mut().next().unwrap();
        props.fields[0].value = PropValue::I32(3);
    });
    assert!(e.unwrap_err().contains("can not have its own props"));
    assert_eq!(s, post(""));
}

/// A number that is none is not a change of itself.
#[test]
fn a_value_that_is_no_number_is_no_change() {
    let mut lib = library();
    lib.insert_prefab(POST, prefab(&PARTS.replace("F32(2.0)", "F32(NaN)")));
    let nan = r#"(name: "x", props: Some((kind: "k", fields: [(key: "n", value: F32(NaN))])))"#;
    for overrides in ["", &format!(r#"(target: "arm", added: [{nan}])"#)] {
        let mut s = post(overrides);
        let before = s.to_ron();
        let opened = lib.open_instance(&mut s, &[0]).unwrap();
        let done = lib.close_instance(&mut s, &opened).unwrap();
        assert_eq!((done.changed, s.to_ron()), (false, before));
    }
    // A part out and in again as it was, and one that is a number now.
    let mut s = post(r#"(target: "arm", removed: true)"#);
    let arm = lib.prefabs[POST].root.children[0].clone();
    edited(&mut s, &lib, 0, |root| root.children.push(arm)).unwrap();
    assert_eq!(changes(&s, 0), [""; 0]);
    edited(&mut s, &lib, 0, |root| {
        let props = root.children[0].blocks_mut().next().unwrap();
        props.fields[0].value = PropValue::F32(1.0);
    })
    .unwrap();
    assert_eq!(changes(&s, 0), ["arm: reach"]);
}

// ---- an instance in the place of an entity

/// The doors of a scene, each with the two cells it joins.
fn doors(s: &Scene, lib: &Library) -> Vec<String> {
    use trino_core::VisVolume;
    let items = resolve(s, lib, 0.0).items;
    let cells: Vec<&str> = items
        .iter()
        .filter(|i| matches!(i.vis, Some(VisVolume::Cell { .. })))
        .map(|i| &*i.name)
        .collect();
    let doors = items.iter().filter(|i| i.name.ends_with("door"));
    doors
        .map(|i| match i.vis {
            Some(VisVolume::Portal { a, b, .. }) => {
                format!("{} {}", cells[a as usize], cells[b as usize])
            }
            _ => "nothing".to_string(),
        })
        .collect()
}

/// The first entity of `text` becomes an instance of the post: the doors
/// before and after, and what is lost.
fn doors_after(lib: &Library, text: &str, keep: bool) -> (Vec<String>, Vec<String>, Vec<String>) {
    let mut s = scene(text);
    let before = doors(&s, lib);
    let mut done = lib.replace_with(&mut s, &[vec![0]], POST, keep).unwrap();
    (before, doors(&s, lib), done.remove(0).lost)
}

/// A door goes on joining the cells it did, wherever they are now: in an
/// instance inside what moves, after others of the name that are drawn first
/// now, with a part that is replaced whole. The ones an instance adds too.
#[test]
fn a_door_joins_the_cells_it_did() {
    let house = |name: &str, rooms: &[String]| {
        format!("(name: \"{name}\", children: [{}])", rooms.join(", "))
    };
    let yard = cell("yard", 1.0);
    let room = instance("room", "prefabs/box", "");
    let up = |size| house("up", &[cell("hall", size)]);
    let kitchen = house("room", &[cell("hall", 9.0)]);
    let cellar = house("cellar", &[cell("hall", 9.0)]);
    let hidden = cell("hall", 9.0).replacen("(name", "(visible: false, name", 1);
    let hidden = format!("(name: \"cat\", children: [{hidden}])");
    let cases = [
        (vec![room.clone()], vec![room.clone()], "a/room/box/kitchen"),
        (vec![room.clone()], vec![room.clone()], "kitchen"),
        // The parts are drawn before the child that stays.
        (
            vec![cell("hall", 4.0)],
            vec![cellar.clone(), cell("hall", 4.0)],
            "hall",
        ),
        // The first is another one than the prefab's: replaced, it is last.
        (
            vec![cell("hall", 4.0), up(5.0)],
            vec![cell("hall", 6.0), up(5.0)],
            "hall",
        ),
        (vec![kitchen.clone()], vec![kitchen], "a/room/hall"),
        // One that is hidden is no cell.
        (
            vec![cell("hall", 4.0)],
            vec![hidden, cell("hall", 4.0)],
            "hall",
        ),
    ];
    for (parts, own, b) in cases {
        let mut lib = Library::default();
        lib.insert_prefab(
            "prefabs/box",
            prefab(&house("box", &[cell("kitchen", 4.0)])),
        );
        lib.insert_prefab("prefabs/gate", prefab("(name: \"gate\")"));
        lib.insert_prefab(POST, prefab(&house("post", &parts)));
        let given = format!("(target: \"\", added: [{}])", door("yard", b));
        let by_an_instance = instance("in", "prefabs/gate", &given);
        for (place, extra) in [
            (door("yard", b), None),
            (by_an_instance, None),
            // In the entity itself, and in the prefab.
            (yard.clone(), Some(door("yard", b))),
        ] {
            let mut own = own.clone();
            own.extend(extra.clone());
            let mut lib = lib.clone();
            if let Some(door) = extra {
                let parts = [parts.clone(), vec![door]].concat();
                lib.insert_prefab(POST, prefab(&house("post", &parts)));
            }
            let text = [house("a", &own), place, yard.clone()].join(", ");
            let (before, after, lost) = doors_after(&lib, &text, true);
            assert_eq!(lost, [""; 0], "{text}");
            assert_eq!((before.len(), after.len()), (1, 1), "{text}");
            let moved = |cell: &str| match cell.strip_prefix("a/") {
                Some(rest) if !rest.starts_with("cellar") => format!("a/post/{rest}"),
                _ => cell.to_string(),
            };
            let (a, b) = before[0].split_once(' ').unwrap();
            assert_eq!(after, [format!("{} {}", moved(a), moved(b))], "{text}");
        }
    }
}

/// A door of the prefab the entity was an instance of is followed too, though
/// its names are in a file: it becomes the instance's own.
#[test]
fn a_door_of_the_old_prefab_joins_the_cell_it_did() {
    let den = format!("(name: \"den\", children: [{}])", cell("hall", 9.0));
    let (hall, door) = (cell("hall", 4.0), door("yard", "hall"));
    let mut lib = Library::default();
    let old = format!("(name: \"old\", children: [{den}, {hall}, {door}])");
    lib.insert_prefab("prefabs/old", prefab(&old));
    let new = format!("(name: \"post\", children: [{hall}, {den}, {door}])");
    lib.insert_prefab(POST, prefab(&new));
    let text = [instance("a", "prefabs/old", ""), cell("yard", 1.0)].join(", ");
    let (before, after, lost) = doors_after(&lib, &text, true);
    assert_eq!(before, ["yard a/old/den/hall"]);
    assert_eq!((&*after[0], lost.len()), ("yard a/post/den/hall", 0));
}

/// A door that names its cell in more words is not the prefab's any more, and
/// goes after the other parts with the cell under it: what another door looked
/// for there is looked at again.
#[test]
fn a_door_renamed_moves_the_cells_under_it() {
    let hall = cell("hall", 4.0);
    let gate = door("yard", "hall").replace("\"door\"", "\"gate\"");
    let gate = gate.replacen(
        "vis:",
        &format!("children: [{}], vis:", cell("den", 2.0)),
        1,
    );
    let cup = format!("(name: \"cup\", children: [{}])", cell("den", 3.0));
    let mut lib = Library::default();
    let post = format!("(name: \"post\", children: [{gate}, {hall}, {cup}])");
    lib.insert_prefab(POST, prefab(&post));
    let cellar = format!("(name: \"cellar\", children: [{}])", cell("hall", 9.0));
    let a = format!("(name: \"a\", children: [{cellar}, {gate}, {hall}, {cup}])");
    let text = [a, door("yard", "den"), cell("yard", 1.0)].join(", ");
    let (before, after, lost) = doors_after(&lib, &text, true);
    assert_eq!(before, ["yard a/gate/den"]);
    assert_eq!((&*after[0], &lost[..]), ("yard a/post/gate/den", &[][..]));
}

/// A door that can not go on joining what it did is told.
#[test]
fn a_door_that_joins_another_cell_is_said() {
    let hall = |size| cell("hall", size);
    let house = |name: &str, rooms: &str| format!("(name: \"{name}\", children: [{rooms}])");
    let mut lib = Library::default();
    lib.insert_prefab(POST, prefab(&house("post", &hall(4.0))));
    // Its names are in the file of another prefab.
    lib.insert_prefab(
        "prefabs/gate",
        prefab(&house("gate", &door("yard", "hall"))),
    );
    let cellar = house("cellar", &hall(9.0));
    let a = house("a", &format!("{cellar}, {}", hall(4.0)));
    let gate = instance("gate", "prefabs/gate", "");
    let text = [a, gate, cell("yard", 1.0)].join(", ");
    let (before, after, lost) = doors_after(&lib, &text, true);
    assert_eq!(before, ["yard a/cellar/hall"]);
    assert_eq!(after, ["yard a/post/hall"]);
    let said = "a: the portal `gate/gate/door` joined the cell `a/cellar/hall`, and joins \
                `a/post/hall` now";
    assert_eq!(lost, [said]);

    // The cell is not there: the prefab as it is has none.
    lib.insert_prefab(
        POST,
        prefab("(name: \"post\", children: [(name: \"hall\")])"),
    );
    let text = [
        house("a", &hall(4.0)),
        door("yard", "hall"),
        cell("yard", 1.0),
    ]
    .join(", ");
    let (before, after, lost) = doors_after(&lib, &text, false);
    assert_eq!((&*before[0], &*after[0]), ("yard a/hall", "nothing"));
    let said = "a: the portal `door` joined the cell `a/hall`, and joins no cell now";
    assert!(lost.contains(&said.to_string()), "{lost:?}");
    // Kept, it is; and with the prefab's own in the way too.
    let (_, after, lost) = doors_after(&lib, &text, true);
    assert_eq!((&*after[0], lost.len()), ("yard a/post/hall", 0));

    // Two of one name in one place, the first of them replaced: it comes after
    // the other, and there is no telling them apart by name.
    let two = |first: f32| format!("{}, {}", hall(first), hall(5.0));
    lib.insert_prefab(POST, prefab(&house("post", &two(4.0))));
    let text = [
        house("a", &two(6.0)),
        door("yard", "hall"),
        cell("yard", 1.0),
    ]
    .join(", ");
    let (_, _, lost) = doors_after(&lib, &text, true);
    let said = "a: the portal `door` joined the cell `a/hall`, and joins `a/post/hall` now";
    assert_eq!(lost, [said]);
    // Of a door in what moves, by the name it has now.
    let with_door = |first: f32| format!("{}, {}", two(first), door("yard", "hall"));
    lib.insert_prefab(POST, prefab(&house("post", &with_door(4.0))));
    let text = [house("a", &with_door(6.0)), cell("yard", 1.0)].join(", ");
    let (_, _, lost) = doors_after(&lib, &text, true);
    assert_eq!(lost, [said.replace("`door`", "`a/post/door`")]);
}

/// Everything an instance said that did nothing is told when it becomes one
/// of another prefab, or of its own again.
#[test]
fn what_an_instance_said_of_nothing_is_told_when_it_is_replaced() {
    let mut lib = library();
    let tall = PARTS
        .replace("\"post\"", "\"tall\"")
        .replace("reach", "speed");
    lib.insert_prefab("prefabs/tall", prefab(&tall));
    lib.insert_prefab(RED, variant(POST, ""));
    let bare = PARTS.replace(", model: Some((path: \"models/base\"))", "");
    lib.insert_prefab("prefabs/bare", prefab(&bare));
    for (path, overrides, said) in [
        (
            POST,
            r#"(target: "arm", props: [(key: "speed", value: F32(9.0))])"#,
            "a: override of `arm` sets the prop `speed`, which the prefab does not have",
        ),
        (
            RED,
            r#"(target: "arm", blocks: [(kind: "swing", nth: 1, enabled: false)])"#,
            "a: override of `arm` changes its block `swing #2`, which the prefab does not have",
        ),
        (
            "prefabs/bare",
            r#"(target: "base", tint: Some((1, 2, 3, 255)))"#,
            "a: override of `base` gives a tint to a part without a model",
        ),
        (
            POST,
            r#"(target: "antenna", visible: Some(false))"#,
            "a: what it changed in `antenna`, which `prefabs/post` has not",
        ),
    ] {
        for to in [POST, "prefabs/tall"] {
            let hidden = r#"(target: "base", visible: Some(false))"#;
            let mut s = scene(&instance("a", path, &format!("{overrides}, {hidden}")));
            let done = lib.replace_with(&mut s, &[vec![0]], to, true).unwrap();
            assert_eq!(done[0].lost, [said], "{path} to {to}");
            assert!(changes(&s, 0).contains(&"base: visibility".to_string()));
        }
    }
}

/// A name goes on leading where it did: into an instance inside what moves
/// too. One that can be of two entities is not guessed.
#[test]
fn a_name_is_followed_only_where_it_leads() {
    let to = |s: &Scene| {
        let props = s.entities.last().unwrap().props.as_ref().unwrap();
        let PropValue::Entity(to) = &props.fields[0].value else {
            panic!("{props:?}");
        };
        to.clone()
    };
    let rod = r#"(name: "a", children: [(name: "rod")])"#;
    let room = instance("room", "prefabs/box", "");
    let holder = format!("(name: \"a\", children: [{room}])");
    for (text, want) in [
        (
            [holder, guard("a/room/box/kitchen")].join(", "),
            "a/post/room/box/kitchen",
        ),
        // An instance of something else has no `rod`: the name is the other's.
        (
            [rod.into(), instance("a", "prefabs/box", ""), guard("a/rod")].join(", "),
            "a/post/rod",
        ),
        // Two that have one: which was meant nobody knows.
        ([rod, rod, &guard("a/rod")].join(", "), "a/rod"),
    ] {
        let mut lib = library();
        lib.insert_prefab(
            "prefabs/box",
            prefab(r#"(name: "box", children: [(name: "kitchen")])"#),
        );
        let parts = format!("(name: \"post\", children: [(name: \"rod\"), {room}])");
        lib.insert_prefab(POST, prefab(&parts));
        let (s, _) = replaced(&lib, &text, 1);
        assert_eq!(to(&s), want, "{text}");
    }
}

// ---- what an override finds

/// With many overrides the names are read once: the first of two is still the
/// one a name finds.
#[test]
fn a_name_finds_the_first_among_many_overrides_too() {
    let mut parts = vec![cell("twin", 1.0), cell("twin", 2.0)];
    parts.extend((0..12).map(|i| format!("(name: \"p{i}\")")));
    let mut lib = Library::default();
    let post_of = format!("(name: \"post\", children: [{}])", parts.join(", "));
    lib.insert_prefab(POST, prefab(&post_of));
    let hide = |name: &str| format!("(target: \"{name}\", visible: Some(false))");
    for n in [0, 12] {
        let mut all: Vec<String> = (0..n).map(|i| hide(&format!("p{i}"))).collect();
        all.push(hide("twin"));
        let shown = tree(&post(&all.join(", ")), &lib, 0).children;
        assert_eq!((shown[0].visible, shown[1].visible), (false, true), "{n}");
    }
}

/// The models a part's own model changes to from afar are the scene's too.
#[test]
fn the_far_models_of_an_instances_model_are_the_scenes() {
    let lod = r#"lod: [(path: Some("models/axe-far"), distance: 20.0)]"#;
    let s = post(&format!(
        r#"(target: "arm", model: Some(Replace((path: "models/axe", {lod}))))"#
    ));
    let refs = s.asset_refs();
    assert!(refs.iter().any(|r| r == "models/axe-far"), "{refs:?}");
}

/// A material or a tint on a part without a model is written in files of every
/// version, and did nothing: it does nothing still, and stops no bake. What
/// only the newer fields say does.
#[test]
fn an_old_file_that_baked_still_bakes() {
    let mut lib = library();
    let hook = r#"(version: 9, root: (name: "post", children: [(name: "hook")]))"#;
    lib.insert_prefab(POST, Prefab::from_ron(hook).unwrap());
    for given in [
        "tint: Some((1, 2, 3, 255))",
        "material: Some(\"materials/x\")",
    ] {
        let old = |over: &str| {
            let a = instance("a", POST, over);
            Scene::from_ron(&format!("(version: 9, name: \"s\", entities: [{a}])")).unwrap()
        };
        let s = old(&format!("(target: \"hook\", {given})"));
        let blob = |s: &Scene| trino_scene::bake::to_tscn(s, &lib);
        assert_eq!(blob(&s), (blob(&old("")).0, vec![]));
        assert_eq!(authored(&s, &lib).problems, [""; 0]);
        let mut notes = Vec::new();
        looks_of_nothing(&s.entities[0], "", &lib.prefabs, &mut notes);
        assert!(notes.len() == 1 && notes[0].starts_with("a: override of `hook` gives a "));
        // Two overrides of the part, one of which gives it a model.
        let model = r#"(target: "hook/", model: Some(Replace((path: "models/x"))))"#;
        let s = old(&format!("{model}, (target: \"hook\", {given})"));
        notes.clear();
        looks_of_nothing(&s.entities[0], "", &lib.prefabs, &mut notes);
        assert_eq!(notes, [""; 0]);
    }
}
