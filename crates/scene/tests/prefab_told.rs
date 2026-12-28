//! What the edits of an instance and of its prefab answer (issue #334, ADR
//! 0103) when somebody has something to know: a name that breaks in other
//! instances, a portal that joins another cell on one platform, a change that
//! stays, one that has no place in a prefab that became another. And what they
//! do not touch when they refuse.

use trino_core::VisVolume;
use trino_scene::{Change, Entity, Library, PropValue, Scene, Target, VisComponent, resolve_for};

mod prefabs;
use prefabs::*;

const RED: &str = "prefabs/red";
const NONE: [&str; 0] = [];

fn tree(s: &Scene, lib: &Library, at: usize) -> Entity {
    let instance = s.entities[at].prefab.as_ref().unwrap();
    lib.expand(instance).unwrap().0
}

/// What stops a bake for one platform.
fn wrong(s: &Scene, lib: &Library, on: Target) -> Vec<String> {
    resolve_for(s, lib, 0.0, on).warnings
}

fn bakes(s: &Scene, lib: &Library) {
    for on in Target::EVERY {
        assert_eq!(wrong(s, lib, on), NONE, "{on:?}");
    }
}

fn house(name: &str, rooms: &[&str]) -> String {
    format!("(name: \"{name}\", children: [{}])", rooms.join(", "))
}

/// `entity` with one more thing said of it.
fn with(entity: &str, more: &str) -> String {
    entity.replacen("(name:", &format!("({more}, name:"), 1)
}

/// `platforms` that hide it on these.
fn hidden_on(these: &[&str]) -> String {
    let all = these.iter();
    let all = all.map(|t| format!("{t}: Some((visible: Some(false)))"));
    format!("platforms: ({})", all.collect::<Vec<_>>().join(", "))
}

/// The library with the post, and a variant of it that changes nothing.
fn post_and_red(post: &str) -> Library {
    let mut lib = Library::default();
    lib.insert_prefab(POST, prefab(post));
    lib.insert_prefab(RED, variant(POST, ""));
    lib
}

/// `a`, an instance with `overrides`, and `b`, a plain one.
fn two(path: &str, overrides: &str) -> Scene {
    scene(&[instance("a", path, overrides), instance("b", path, "")].join(", "))
}

/// The change of `a` that reads `what`.
fn change(s: &Scene, what: &str) -> Change {
    let all = all_changes(s, 0);
    let one = all.iter().find(|c| c.to_string() == what);
    one.unwrap_or_else(|| panic!("{what}: {all:?}")).clone()
}

// ---- a door on every platform

/// The cells the first door of `s` joins, and what it calls them.
fn doors(s: &Scene, lib: &Library, on: Target) -> Vec<String> {
    let items = resolve_for(s, lib, 0.0, on).items;
    let cells = items.iter();
    let cells = cells.filter(|i| matches!(i.vis, Some(VisVolume::Cell { .. })));
    let cells: Vec<&str> = cells.map(|i| &*i.name).collect();
    let doors = items.iter().filter(|i| i.name.ends_with("door"));
    let joins = doors.map(|i| match i.vis {
        Some(VisVolume::Portal { a, b, .. }) => {
            format!("{} {}", cells[a as usize], cells[b as usize])
        }
        _ => "nothing".to_string(),
    });
    joins.collect()
}

/// What the door of the scene's file calls its second cell.
fn called(s: &Scene) -> String {
    let mut name = String::new();
    s.walk(|_, e| {
        if let Some(VisComponent::Portal { b, .. }) = &e.vis {
            name = b.clone();
        }
    });
    name
}

/// `entity`, `x` metres from its parent.
fn at(x: f32, entity: &str) -> String {
    let turn = "rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)";
    with(
        entity,
        &format!("transform: (pos: ({x:?}, 0.0, 0.0), {turn})"),
    )
}

/// A cell that one platform leaves out: a longer name for a door is written
/// where it is right on all of them, and the door that has none is told with
/// the platforms it joins another cell on. No platform loses its bake.
#[test]
fn a_door_is_followed_on_every_platform_or_told() {
    let cellar = |out: &[&str]| with(&house("cellar", &[&cell("hall", 9.0)]), &hidden_on(out));
    let consoles = ["n64", "n3ds"];
    let door = door("yard", "hall");
    let cases = [
        // (On the N64 it was the other `hall` all along.)
        (cellar(&["n64"]), door.clone(), "PC, 3DS, Web, New 3DS"),
        (cellar(&["pc"]), door.clone(), "N64, 3DS, N64+Pak, New 3DS"),
        (
            cellar(&["n64_expanded"]),
            door.clone(),
            "PC, N64, 3DS, Web, New 3DS",
        ),
        // The door is not there where the cell is not.
        (cellar(&["n64"]), with(&door, &hidden_on(&["n64"])), ""),
        (cellar(&consoles), with(&door, &hidden_on(&consoles)), ""),
        (
            cellar(&["n64"]),
            with(&house("porch", &[&door]), &hidden_on(&["n64"])),
            "",
        ),
        // It is somewhere where the cell is not.
        (
            cellar(&consoles),
            with(&door, &hidden_on(&["n64"])),
            "PC, Web",
        ),
    ];
    for (cellar, door, lost_on) in cases {
        let lib = post_and_red(&house("post", &[&cell("hall", 4.0)]));
        let a = house("a", &[&cellar, &cell("hall", 4.0)]);
        let mut s = scene(&[a, door, cell("yard", 1.0)].join(", "));
        bakes(&s, &lib);
        let before = Target::EVERY.map(|on| doors(&s, &lib, on));
        let done = lib.replace_with(&mut s, &[vec![0]], POST, true).unwrap();
        bakes(&s, &lib);
        let mut other = Vec::new();
        for (on, before) in Target::EVERY.iter().zip(before) {
            let after = doors(&s, &lib, *on);
            let want = before.iter().map(|d| d.replace("a/hall", "a/post/hall"));
            if after != want.collect::<Vec<_>>() {
                assert_eq!(after, ["yard a/post/hall"]);
                other.push(on.label());
            }
        }
        assert_eq!(other.join(", "), lost_on);
        if lost_on.is_empty() {
            assert_eq!((done[0].lost.len(), &*called(&s)), (0, "a/cellar/hall"));
        } else {
            let said = format!(
                "a: the portal `door` joined the cell `a/cellar/hall`, and joins `a/post/hall` \
                 now ({lost_on})"
            );
            assert_eq!((&done[0].lost[..], &*called(&s)), (&[said][..], "hall"));
        }
    }
}

/// An entity that is not there on a platform is not there as an instance, nor
/// is what stays under it. What else a platform changes in it is told.
#[test]
fn what_a_platform_leaves_out_stays_out() {
    let lib = post_and_red(PARTS);
    let sign = r#"(name: "sign", model: Some((path: "models/sign")))"#;
    let parts = PARTS
        .replace("\"post\"", "\"a\"")
        .replace("./arm/lamp", "a/arm/lamp");
    let a = parts.replace(
        "children: [\n    (name: \"arm\"",
        &format!("children: [{sign},\n    (name: \"arm\""),
    );
    assert_ne!(a, parts);
    let drawn = |s: &Scene, on: Target| -> Vec<String> {
        let items = resolve_for(s, &lib, 0.0, on).items.into_iter();
        let mut all: Vec<_> = items.filter_map(|i| Some(i.model?.1)).collect();
        all.sort();
        all
    };
    let hide = "Some((visible: Some(false)))";
    for (said, lost) in [
        (format!("n64: {hide}, n64_expanded: Some(())"), vec![]),
        (format!("pc: {hide}, web: Some(())"), vec![]),
        ("n3ds: Some((disabled: true))".to_string(), vec![]),
        (
            format!("n64: {hide}, pc: Some((model: Some(\"models/x\")))"),
            vec!["a: platforms"],
        ),
    ] {
        let mut s = scene(&with(&a, &format!("platforms: ({said})")));
        let before = Target::EVERY.map(|on| drawn(&s, on));
        let done = lib.replace_with(&mut s, &[vec![0]], POST, true).unwrap();
        assert_eq!(done[0].lost, lost, "{said}");
        for (on, before) in Target::EVERY.into_iter().zip(before) {
            let after = drawn(&s, on);
            assert!(before.is_empty() == after.is_empty(), "{said}: {on:?}");
            assert!(!lost.is_empty() || before == after, "{said}: {on:?}");
        }
    }
}

/// A door nobody sees yet is followed like one that is seen.
#[test]
fn a_hidden_door_is_followed_too() {
    let lib = post_and_red(&house("post", &[&cell("hall", 4.0)]));
    let a = house(
        "a",
        &[&house("cellar", &[&cell("hall", 9.0)]), &cell("hall", 4.0)],
    );
    let door = with(&door("yard", "hall"), "visible: false");
    let mut s = scene(&[a, door, cell("yard", 1.0)].join(", "));
    lib.replace_with(&mut s, &[vec![0]], POST, true).unwrap();
    assert_eq!(called(&s), "a/cellar/hall");
}

/// Two doors of one name, of which the prefab has the second: each joins what
/// it did, in another order, and there is nothing to tell. In one place, and in
/// two.
#[test]
fn doors_of_one_name_are_not_told_by_their_order() {
    for place in [
        "",
        "transform: (pos: (3.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0))",
    ] {
        let den = with(&door("yard", "den"), "tags: []");
        let den = if place.is_empty() {
            den
        } else {
            with(&den, place)
        };
        let lib = post_and_red(&house("post", &[&den]));
        let a = house("a", &[&door("yard", "hall"), &den]);
        let rooms = [cell("yard", 1.0), cell("hall", 4.0), cell("den", 2.0)];
        let mut s = scene(&format!("{a}, {}", rooms.join(", ")));
        assert_eq!(doors(&s, &lib, Target::Pc), ["yard hall", "yard den"]);
        let done = lib.replace_with(&mut s, &[vec![0]], POST, true).unwrap();
        assert_eq!(doors(&s, &lib, Target::Pc), ["yard den", "yard hall"]);
        assert_eq!(done[0].lost, NONE);
        // One of them joins another cell for good: that one is told.
        let den = den.replace("\"den\"", "\"hall\"");
        let lib = post_and_red(&house("post", &[&den]));
        let mut s = scene(&format!("{a}, {}", rooms.join(", ")));
        let done = lib.replace_with(&mut s, &[vec![0]], POST, false).unwrap();
        let told = done[0].lost.iter().filter(|l| l.contains("portal"));
        assert!(told.count() <= 1, "{:?}", done[0].lost);
    }
}

/// Of two doors of one name, each is told with the cell that the one in its
/// place joins now.
#[test]
fn doors_of_one_name_are_told_by_their_place() {
    let new = [
        at(5.0, &door("yard", "attic")),
        at(0.0, &door("yard", "loft")),
    ];
    let lib = post_and_red(&house("post", &[&new.join(", ")]));
    let old = [
        at(0.0, &door("yard", "hall")),
        at(5.0, &door("yard", "den")),
    ];
    let names = ["yard", "hall", "den", "attic", "loft"];
    let rooms = names.map(|name| cell(name, 1.0)).join(", ");
    let mut s = scene(&format!("{}, {rooms}", house("a", &[&old.join(", ")])));
    let done = lib.replace_with(&mut s, &[vec![0]], POST, false).unwrap();
    let doors = done[0].lost.iter().filter(|l| l.contains("portal"));
    let said = |was: &str, now: &str| {
        format!("a: the portal `a/post/door` joined the cell `{was}`, and joins `{now}` now")
    };
    let want = [said("hall", "loft"), said("den", "attic")];
    assert_eq!(doors.collect::<Vec<_>>(), want.iter().collect::<Vec<_>>());
}

/// Of two doors in the place of one, the one that joins something is it.
#[test]
fn a_door_that_joins_nothing_is_not_the_one_there_was() {
    let new = [door("yard", "nowhere"), door("yard", "attic")];
    let lib = post_and_red(&house("post", &[&new.join(", ")]));
    let rooms = ["yard", "hall", "attic"].map(|name| cell(name, 1.0));
    let a = house("a", &[&door("yard", "hall")]);
    let mut s = scene(&format!("{a}, {}", rooms.join(", ")));
    let done = lib.replace_with(&mut s, &[vec![0]], POST, false).unwrap();
    let doors = done[0].lost.iter().filter(|l| l.contains("portal"));
    let said = "a: the portal `a/post/door` joined the cell `hall`, and joins `attic` now";
    assert_eq!(doors.collect::<Vec<_>>(), [said]);
}

/// An instance's own child stays where it is, with its name: a door to it is
/// called by that name when the new prefab has one like it.
#[test]
fn a_door_to_a_child_that_stays_is_followed() {
    let mut lib = post_and_red(&house("post", &[&cell("hall", 4.0)]));
    lib.insert_prefab("prefabs/old", prefab("(name: \"old\")"));
    let own = format!("children: [{}], prefab:", cell("hall", 9.0));
    let a = instance("a", "prefabs/old", "").replace("prefab:", &own);
    let text = [a, door("yard", "hall"), cell("yard", 1.0)].join(", ");
    for keep in [true, false] {
        let mut s = scene(&text);
        let done = lib.replace_with(&mut s, &[vec![0]], POST, keep).unwrap();
        assert_eq!(doors(&s, &lib, Target::Pc), ["yard a/hall"]);
        // (Kept, the instance has no other `hall`.)
        let name = if keep { "hall" } else { "a/hall" };
        assert_eq!((&*called(&s), &done[0].lost[..]), (name, &[][..]));
    }
}

/// Two cells of one name and one size are told apart by their place, and a
/// longer name that finds the wrong one of them is not written.
#[test]
fn cells_of_one_name_are_told_by_their_place() {
    let at = |x: f32, more: &str| {
        let turn = "rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)";
        let place = format!("transform: (pos: ({x:?}, 0.0, 0.0), {turn}){more}");
        with(&cell("hall", 4.0), &place)
    };
    // The first is not the prefab's: it goes whole, and comes after the other.
    let rooms = |tags: &str| [at(0.0, tags), at(5.0, "")];
    let [first, second] = rooms("");
    let lib = post_and_red(&house("post", &[&first, &second]));
    let [first, second] = rooms(", tags: [\"t\"]");
    let a = house("a", &[&first, &second]);
    let mut s = scene(&[a, door("yard", "hall"), cell("yard", 1.0)].join(", "));
    let done = lib.replace_with(&mut s, &[vec![0]], POST, true).unwrap();
    let said = "a: the portal `door` joined the cell `a/hall`, and joins `a/post/hall` now";
    assert_eq!(done[0].lost, [said]);
    assert_eq!(called(&s), "hall", "`a/post/hall` is the wrong one too");
}

/// Of several entities, each is told of its own doors.
#[test]
fn a_door_is_told_with_the_entity_it_is_of() {
    let rooms = |first: f32| [cell("hall", first), cell("hall", 5.0)].join(", ");
    let lib = post_and_red(&house("post", &[&rooms(4.0)]));
    let of = |name: &str, first: f32| house(name, &[&rooms(first)]);
    let doors = [door("yard", "a/hall"), door("yard", "b/hall")];
    let text = [
        of("a", 4.0),
        of("b", 6.0),
        doors.join(", "),
        cell("yard", 1.0),
    ];
    let mut s = scene(&text.join(", "));
    let paths = [vec![0], vec![1]];
    let done = lib.replace_with(&mut s, &paths, POST, true).unwrap();
    assert_eq!(done[0].lost, NONE);
    let said = "b: the portal `door` joined the cell `b/hall`, and joins `b/post/hall` now";
    assert_eq!(done[1].lost, [said]);

    // One that is in `a` is `a`'s, whichever cell it lost.
    let a = house("a", &[&rooms(4.0), &door("yard", "b/hall")]);
    let mut s = scene(&[a, of("b", 6.0), cell("yard", 1.0)].join(", "));
    let done = lib.replace_with(&mut s, &paths, POST, true).unwrap();
    let said = "a: the portal `a/door` joined the cell `b/hall`, and joins `b/post/hall` now";
    assert_eq!(
        (&done[0].lost[..], done[1].lost.len()),
        (&[said.to_string()][..], 0)
    );

    // One between the two is told once, with the first.
    let text = [of("a", 6.0), of("b", 6.0), door("a/hall", "b/hall")];
    let mut s = scene(&text.join(", "));
    let done = lib.replace_with(&mut s, &paths, POST, true).unwrap();
    assert_eq!((done[0].lost.len(), done[1].lost.len()), (2, 0));

    // One that joins none now is told of the cell that went.
    let none = post_and_red("(name: \"post\")");
    let text = [cell("a", 4.0), door("yard", "a"), cell("yard", 1.0)];
    let mut s = scene(&text.join(", "));
    let done = none.replace_with(&mut s, &[vec![0]], POST, false).unwrap();
    let doors = done[0].lost.iter().filter(|l| l.contains("the portal"));
    let said = "a: the portal `door` joined the cell `a`, and joins no cell now";
    assert_eq!(doors.collect::<Vec<_>>(), [said]);
}

// ---- one change given, and what it breaks

/// `arm` and `hook`, one naming the other.
fn arm_and_hook(to: &str, hook: &str) -> String {
    let arm = format!(
        r#"(name: "arm", props: Some((kind: "k", fields: [(key: "to", value: Entity("{to}"))])))"#
    );
    house("post", &[&arm, &with(r#"(name: "hook")"#, hook)])
}

fn to(name: &str) -> String {
    format!(r#"(target: "arm", props: [(key: "to", value: Entity("{name}"))])"#)
}

/// A name of a part that only this instance shows, or that is nowhere, is no
/// name in the prefab: refused, and nothing moved.
#[test]
fn a_name_that_other_instances_do_not_have_does_not_go() {
    let show = r#"(target: "hook", visible: Some(true))"#;
    let swap = r#"(target: "hook", removed: true), (target: "", added: [(name: "hook")])"#;
    let hidden =
        arm_and_hook("", "tags: []").replace("(name: \"arm\"", "(visible: false, name: \"arm\"");
    let cases = [
        // (parts, what else the instance says, the name it gives)
        (arm_and_hook("", "visible: false"), show, "a/post/hook"),
        (arm_and_hook("", "visible: false"), show, "./hook"),
        (arm_and_hook("", &hidden_on(&["n64"])), "", "./hook"),
        (arm_and_hook("", "tags: []"), "", "./nowhere"),
        // (No bake says it, until something shows it.)
        (hidden, "", "./nowhere"),
    ];
    for path in [POST, RED] {
        for (parts, more, name) in &cases {
            let mut lib = post_and_red(parts);
            let mut all = vec![to(name)];
            all.extend((!more.is_empty()).then(|| more.to_string()));
            let mut s = two(path, &all.join(", "));
            let was = (s.clone(), lib.prefabs.clone(), lib.variants.clone());
            let one = change(&s, "arm: to");
            let e = lib.apply_change_to_prefab(&mut s, &[0], &one).unwrap_err();
            let said = format!(
                "`arm` refers to `./{}`, which other instances of `{path}` would not have",
                name.rsplit('/').next().unwrap()
            );
            assert!(e.starts_with(&said), "{e}");
            assert_eq!((&s, &lib.prefabs, &lib.variants), (&was.0, &was.1, &was.2));
            // All together: a part that is shown goes with its name.
            let all = lib.apply_overrides_to_prefab(&mut s, &[0]);
            if more.is_empty() {
                assert!(all.unwrap_err().starts_with(&said));
                assert_eq!((&s, &lib.prefabs, &lib.variants), (&was.0, &was.1, &was.2));
            } else {
                assert_eq!(all.unwrap().breaks, NONE);
                bakes(&s, &lib);
                assert_eq!(tree(&s, &lib, 0), tree(&s, &lib, 1));
            }
        }
        // An entity that takes the name of a part would make it two.
        let mut lib = post_and_red(&arm_and_hook("", "tags: []"));
        let bell = r#"(name: "bell", props: Some((kind: "k", fields: [(key: "to", value: Entity("./hook"))])))"#;
        let both = swap.replace(
            r#"[(name: "hook")]"#,
            &format!(r#"[(name: "hook", children: [{bell}])]"#),
        );
        let mut s = two(path, &both);
        bakes(&s, &lib);
        let one = change(&s, "added hook");
        let e = lib.apply_change_to_prefab(&mut s, &[0], &one).unwrap_err();
        assert!(
            e.starts_with("`post` refers to `./hook`, which other"),
            "{e}"
        );
        lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
        bakes(&s, &lib);
    }
}

/// A part that others name is hidden, or taken out, for every instance: it is
/// what was asked, and the answer says which names break by it.
#[test]
fn a_part_that_others_name_goes_and_is_told() {
    let cases = [
        (r#"visible: Some(false)"#, "hook: visibility"),
        (r#"removed: true"#, "hook: removed"),
    ];
    let said = "post/arm: props `to` refers to `post/hook`, which is not in the scene (a typo, or \
                the entity is hidden or left out on this platform)";
    for path in [POST, RED] {
        for (how, what) in cases {
            let mut lib = post_and_red(&arm_and_hook("./hook", "tags: []"));
            lib.insert_prefab("prefabs/blue", variant(RED, ""));
            let mut s = two(path, &format!("(target: \"hook\", {how}), {}", to("")));
            bakes(&s, &lib);
            let before = tree(&s, &lib, 0);
            let one = change(&s, what);
            let given = lib.apply_change_to_prefab(&mut s, &[0], &one).unwrap();
            assert_eq!(given.breaks, [said], "{path}: {what}");
            assert_eq!((given.stale.len(), given.unfit.len()), (0, 0));
            assert_eq!(given.content, lib.prefabs[path]);
            assert_eq!(tree(&s, &lib, 0), before);
            assert_eq!(
                wrong(&s, &lib, Target::Pc),
                [said.replace("post/", "b/post/")]
            );
            // The other one goes too, and nothing is broken any more.
            let given = lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
            assert_eq!(given.breaks, NONE);
            bakes(&s, &lib);
        }
    }
    // A name of the same letters, from the root of an instance it adds, is
    // that one's own.
    let mut lib = post_and_red(&arm_and_hook("./hook", "tags: []"));
    lib.insert_prefab("prefabs/small", prefab(&arm_and_hook("", "tags: []")));
    let small = instance("n", "prefabs/small", &to("./hook"));
    let all = format!(r#"(target: "hook", removed: true), (target: "", added: [{small}])"#);
    let mut s = two(POST, &format!("{all}, {}", to("")));
    s.entities[0].prefab.as_mut().unwrap().overrides.pop();
    let given = lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
    assert_eq!(given.breaks, [said]);
    // On one platform alone, it is said of that one.
    let n64 = with(r#"(name: "hook")"#, &hidden_on(&["n64"]));
    let mut lib = post_and_red(&arm_and_hook("./hook", "tags: []"));
    let out = format!(r#"(target: "hook", removed: true), (target: "", added: [{n64}])"#);
    let mut s = two(POST, &format!("{out}, {}", to("")));
    let one = change(&s, "hook: removed");
    lib.apply_change_to_prefab(&mut s, &[0], &one).unwrap();
    let one = change(&s, "added hook");
    lib.apply_change_to_prefab(&mut s, &[0], &one).unwrap();
    let mut s = two(POST, r#"(target: "hook", visible: Some(false))"#);
    let one = change(&s, "hook: visibility");
    let given = lib.apply_change_to_prefab(&mut s, &[0], &one);
    let not_the_n64 = " (PC, 3DS, Web, New 3DS)";
    assert_eq!(given.unwrap().breaks, [format!("{said}{not_the_n64}")]);
}

/// Two parts of a level may each have a `b` (issue #337). One, made by hand,
/// has no collider to get a shadow on and says so already; the other loses its
/// own now, says it in the same words, and is told.
#[test]
fn what_breaks_in_another_entity_of_the_name_is_told() {
    let hook = r#"(name: "hook", collider: Some((shape: Box(size: (1.0, 1.0, 1.0)))))"#;
    let lib = post_and_red(&house("post", &[hook]));
    let takes = r#"(target: "hook", collider: Some(Remove))"#;
    let gets = r#"(target: "hook", shadow: Some((cast: None, receive: true)))"#;
    let gives = instance("a", POST, takes);
    let hook = r#"(name: "hook", shadow: Some((cast: None, receive: true)))"#;
    let own = house("b", &[&house("post", &[hook])]);
    let loses = instance("b", POST, gets);
    let said = "b/post/hook: a shadow receiver needs a collider or a model with known bounds — it \
                receives nothing";
    for (others, told) in [
        (vec![&own], 0),
        (vec![&loses], 1),
        (vec![&own, &loses], 1),
        (vec![&loses, &own], 1),
        (vec![&loses, &own, &loses], 1),
    ] {
        let all: Vec<&str> = std::iter::once(&gives)
            .chain(others)
            .map(|e| &**e)
            .collect();
        let mut s = scene(&all.join(", "));
        let one = change(&s, "hook: collider");
        let given = lib.clone().apply_change_to_prefab(&mut s, &[0], &one);
        assert_eq!(given.unwrap().breaks, vec![said; told], "{all:?}");
    }
}

/// A door that an instance adds, to a cell of the scene or to one that stays
/// on the instance: it goes with its names, and the answer says that they lead
/// nowhere elsewhere.
#[test]
fn a_door_given_alone_is_told_where_it_leads_nowhere() {
    for path in [POST, RED] {
        let gate = format!(
            r#"(target: "", added: [{}]), (target: "arm", added: [{}])"#,
            door("yard", "den"),
            cell("den", 3.0)
        );
        let mut lib = post_and_red(&arm_and_hook("", "tags: []"));
        let mut s = scene(&format!(
            "{}, {}",
            instance("a", path, &gate),
            cell("yard", 1.0)
        ));
        bakes(&s, &lib);
        let one = change(&s, "added door");
        let given = lib.apply_change_to_prefab(&mut s, &[0], &one).unwrap();
        let said = "post/door: portal names unknown cell `yard` — portal ignored";
        assert_eq!(given.breaks, [said]);
        bakes(&s, &lib);
        let one = change(&s, "arm: added den");
        let given = lib.apply_change_to_prefab(&mut s, &[0], &one).unwrap();
        assert_eq!(given.breaks, NONE);
    }
}

/// A prefab of the library that has an instance of this one in it, and names a
/// part of it: it is named, in no scene, in one that holds it, and in this
/// scene. What is wrong in any instance is said once, not again for each prefab
/// that has one.
#[test]
fn what_breaks_in_a_prefab_that_holds_one_is_told() {
    let nested = |name: &str, path: &str| instance(name, path, "");
    for (to_hook, path) in [("", POST), ("./hook", POST), ("./hook", RED)] {
        let mut lib = post_and_red(&arm_and_hook(to_hook, "tags: []"));
        let wall = [nested("p", path), guard("./p/post/hook")];
        let wall = prefab(&house("wall", &[&wall.join(", ")]));
        lib.insert_prefab("prefabs/wall", wall);
        let castle = house("castle", &[&nested("w", "prefabs/wall")]);
        // (Before the wall in the library's order.)
        lib.insert_prefab("prefabs/castle", prefab(&castle));
        lib.insert_prefab("prefabs/other", prefab(&house("other", &[&guard("./no")])));
        // (`a` names no hook, in a scene that bakes.)
        let out = r#"(target: "hook", removed: true)"#;
        let out = match to_hook {
            "" => out.to_string(),
            _ => format!("{out}, {}", to("")),
        };
        for beside in ["", &nested("b", "prefabs/castle")] {
            let mut lib = lib.clone();
            let mut s = scene(&format!("{}, {beside}", instance("a", POST, &out)));
            bakes(&s, &lib);
            let one = change(&s, "hook: removed");
            let given = lib.apply_change_to_prefab(&mut s, &[0], &one).unwrap();
            let breaks = given.breaks.iter();
            let of = |who: &str| breaks.clone().filter(|b| b.starts_with(who)).count();
            let own = usize::from(!to_hook.is_empty());
            assert_eq!(
                (
                    of("in `prefabs/wall`: wall/g: "),
                    of("post/arm: "),
                    given.breaks.len()
                ),
                (1, own, 1 + own),
                "{:?}",
                given.breaks
            );
            assert!(breaks.clone().any(|b| b.contains("`wall/p/post/hook`")));
        }
    }
}

/// Two files with the same thing wrong, whose roots have one name: each is told
/// with its path. A variant that has it from its base is not.
#[test]
fn what_breaks_in_two_prefabs_is_told_of_each() {
    let said = |file: &str, part: &str, hook: &str| {
        format!(
            "in `prefabs/{file}`: {part}: props `to` refers to `{hook}`, which is not in the scene \
             (a typo, or the entity is hidden or left out on this platform)"
        )
    };
    let mut lib = post_and_red(&arm_and_hook("", "tags: []"));
    for name in [RED, "prefabs/blue"] {
        lib.insert_prefab(name, variant(POST, &to("./hook")));
    }
    lib.insert_prefab("prefabs/pink", variant(RED, ""));
    let all = [
        instance("a", POST, r#"(target: "hook", removed: true)"#),
        instance("r", RED, ""),
        instance("b", "prefabs/blue", ""),
        instance("p", "prefabs/pink", ""),
    ];
    let mut s = scene(&all.join(", "));
    bakes(&s, &lib);
    let one = change(&s, "hook: removed");
    let given = lib.apply_change_to_prefab(&mut s, &[0], &one).unwrap();
    let want = ["blue", "red"].map(|file| said(file, "post/arm", "post/hook"));
    assert_eq!(given.breaks, want);

    let mut lib = post_and_red(&arm_and_hook("", "tags: []"));
    let wall = [instance("p", POST, ""), guard("./p/post/hook")];
    for name in ["prefabs/wall-1", "prefabs/wall-2"] {
        lib.insert_prefab(name, prefab(&house("wall", &[&wall.join(", ")])));
    }
    let mut s = scene(&all[0]);
    let given = lib.apply_change_to_prefab(&mut s, &[0], &one).unwrap();
    let want = ["wall-1", "wall-2"].map(|file| said(file, "wall/g", "wall/p/post/hook"));
    assert_eq!(given.breaks, want);

    // The scene's own, in the same words: twice, for there are two.
    let doors = [door("yard", "hall"), cell("yard", 1.0)].join(", ");
    let mut lib = post_and_red(&house("post", &[&doors, &cell("hall", 4.0)]));
    let out = r#"(target: "hall", removed: true), (target: "door", removed: true)"#;
    let beside = [instance("b", POST, ""), house("post", &[&doors])];
    let mut s = scene(&format!(
        "{}, {}",
        instance("a", POST, out),
        beside.join(", ")
    ));
    let one = change(&s, "hall: removed");
    let given = lib.apply_change_to_prefab(&mut s, &[0], &one).unwrap();
    let said = "post/door: portal names unknown cell `hall` — portal ignored";
    assert_eq!(given.breaks, [said, said]);
}

/// What breaks in the scene, or in a variant, on some platforms alone: the PC
/// is not one of them, or the prefab has the same wrong on the others.
#[test]
fn what_breaks_on_a_platform_alone_is_told() {
    let mut lib = post_and_red(&arm_and_hook("", "tags: []"));
    let out = instance("a", POST, r#"(target: "hook", removed: true)"#);
    let there = with(&guard("b/post/hook"), &hidden_on(&["pc", "web"]));
    let mut s = scene(&format!("{out}, {}, {there}", instance("b", POST, "")));
    bakes(&s, &lib);
    let one = change(&s, "hook: removed");
    let given = lib.apply_change_to_prefab(&mut s, &[0], &one).unwrap();
    let [said] = &given.breaks[..] else {
        panic!("{:?}", given.breaks);
    };
    assert!(said.starts_with("g: props `to` refers to `b/post/hook`"));
    assert!(said.ends_with(" (N64, 3DS, N64+Pak, New 3DS)"), "{said}");

    // Two of a name, in the same words: one line, and each platform once.
    let mut lib = post_and_red(&house("post", &[&cell("hall", 4.0)]));
    let there = with(&door("yard", "b/post/hall"), &hidden_on(&["pc", "web"]));
    let out = instance("a", POST, r#"(target: "hall", removed: true)"#);
    let all = [
        out,
        instance("b", POST, ""),
        there.clone(),
        there,
        cell("yard", 1.0),
    ];
    let mut s = scene(&all.join(", "));
    let one = change(&s, "hall: removed");
    let given = lib.apply_change_to_prefab(&mut s, &[0], &one).unwrap();
    let said = "door: portal names unknown cell `b/post/hall` — portal ignored \
                (N64, 3DS, N64+Pak, New 3DS)";
    assert_eq!(given.breaks, [said]);

    // One more hook is one too many where the prefab's own is there. Where it
    // is not, `b` and `red` have theirs.
    let post = arm_and_hook("./hook", &hidden_on(&["n64"]));
    let mine = with(
        r#"(name: "hook")"#,
        &hidden_on(&["pc", "n3ds", "web", "n3ds_new"]),
    );
    let mine = format!(r#"(target: "", added: [{mine}])"#);
    let mut lib = post_and_red(&post);
    lib.insert_prefab(RED, variant(POST, &mine));
    let more = r#"(target: "", added: [(name: "hook")])"#;
    let mut s = scene(&[instance("a", POST, more), instance("b", POST, &mine)].join(", "));
    let one = change(&s, "added hook");
    let given = lib.apply_change_to_prefab(&mut s, &[0], &one).unwrap();
    let said = |who: &str, root: &str, on: &str| {
        format!(
            "{who}{root}/arm: props `to` refers to `{root}/hook`, but 2 entities have that name{on}"
        )
    };
    let (most, rest) = (" (PC, 3DS, Web, New 3DS)", " (N64, N64+Pak)");
    let want = [
        said("", "post", most),
        said("in `prefabs/red`: ", "post", rest),
        said("", "b/post", rest),
    ];
    assert_eq!(given.breaks, want);
}

/// A variant that was hidden is shown, and gets an instance of its base, whose
/// root has the same name and the same thing wrong: each of them is told.
#[test]
fn what_another_of_the_same_name_says_is_told_too() {
    let mut lib = post_and_red(&arm_and_hook("./no", "tags: []"));
    let hidden = r#"(target: "", visible: Some(false))"#;
    lib.insert_prefab(RED, variant(POST, hidden));
    let n = instance("n", POST, "");
    let both = format!(r#"(target: "", visible: Some(true), added: [{n}])"#);
    let mut s = two(RED, &both);
    let given = lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
    let why = "which is not in the scene (a typo, or the entity is hidden or left out on this \
               platform)";
    let said = ["post", "post/n/post"]
        .map(|post| format!("{post}/arm: props `to` refers to `{post}/no`, {why}"));
    assert_eq!(given.breaks, said);
}

/// Two of one name, and only one of them is like any of its prefab: what is
/// wrong may be the other's own, an instance or not, so it is told.
#[test]
fn what_one_of_two_of_a_name_says_is_told() {
    let mut lib = post_and_red(&arm_and_hook("./hook", "tags: []"));
    lib.insert_prefab(RED, variant(POST, &to("")));
    let a = instance(
        "a",
        POST,
        &format!(r#"(target: "hook", removed: true), {}"#, to("")),
    );
    let (like, own) = (instance("b", POST, ""), instance("b", RED, &to("./hook")));
    let plain = arm_and_hook("b/post/hook", "tags: []").replace("(tags: [], name: \"hook\")", "");
    let plain = house("b", &[&plain]);
    for (beside, told) in [
        (like.clone(), 0),
        (own.clone(), 1),
        (format!("{like}, {own}"), 1),
        (format!("{own}, {like}"), 1),
        (format!("{like}, {plain}"), 1),
        (format!("{plain}, {like}"), 1),
    ] {
        let mut lib = lib.clone();
        let mut s = scene(&format!("{a}, {beside}"));
        let one = change(&s, "hook: removed");
        let given = lib.apply_change_to_prefab(&mut s, &[0], &one).unwrap();
        let of = |who: &str| given.breaks.iter().filter(|b| b.starts_with(who)).count();
        assert_eq!(
            (of("post/arm: "), of("b/post/arm: "), given.breaks.len()),
            (1, told, 1 + told),
            "{beside}: {:?}",
            given.breaks
        );
    }
}

/// The same thing taken out in three places: given to the variant that gave
/// it, the other two have nothing to take out, and the answer names them.
#[test]
fn what_others_take_out_too_is_told() {
    let mut lib = post_and_red(r#"(name: "post", children: [(name: "hook")])"#);
    let gives = r#"(target: "hook", light: Some(Replace((radius: 3.0))))"#;
    lib.insert_prefab(RED, variant(POST, gives));
    let takes = r#"(target: "hook", light: Some(Remove))"#;
    lib.insert_prefab("prefabs/blue", variant(RED, takes));
    // (`blue` is wrong once, whoever has one.)
    let blue = instance("n", "prefabs/blue", "");
    lib.insert_prefab("prefabs/wall", prefab(&house("wall", &[&blue])));
    let all = [instance("a", RED, takes), instance("b", RED, takes), blue];
    let mut s = scene(&all.join(", "));
    bakes(&s, &lib);
    let one = change(&s, "hook: light");
    let given = lib.apply_change_to_prefab(&mut s, &[0], &one).unwrap();
    let [blue, b] = &given.breaks[..] else {
        panic!("{:?}", given.breaks);
    };
    let said = "override of `hook` removes its light, but it has none in the prefab";
    assert_eq!(*blue, format!("prefab `prefabs/blue`: {said}"));
    assert_eq!(*b, format!("b: {said}"));
    assert_eq!(changes(&s, 0), NONE);
}

/// A name inside an instance that this one adds is that one's own: it is no
/// name of what stays here.
#[test]
fn a_name_of_an_added_instances_own_goes_with_it() {
    let bell =
        r#"(name: "bell", props: Some((kind: "k", fields: [(key: "to", value: Entity(""))])))"#;
    let boxed = house("box", &[r#"(name: "hook")"#, bell]);
    let own = r#"(target: "bell", props: [(key: "to", value: Entity("./hook"))])"#;
    let added = instance("in", "prefabs/box", own);
    for path in [POST, RED] {
        let mut lib = post_and_red(r#"(name: "post")"#);
        lib.insert_prefab("prefabs/box", prefab(&boxed));
        let both = format!(r#"(target: "", added: [(name: "hook"), {added}])"#);
        let mut s = two(path, &both);
        bakes(&s, &lib);
        let one = change(&s, "added in");
        let given = lib.apply_change_to_prefab(&mut s, &[0], &one).unwrap();
        assert_eq!(given.breaks, NONE);
        assert_eq!(changes(&s, 0), ["added hook"]);
        bakes(&s, &lib);
    }
}

/// A stale change under an entity that goes to the prefab does not come to life
/// with it.
#[test]
fn what_was_said_under_a_new_part_goes_with_the_stale() {
    let blade = r#"(target: "arm", added: [(name: "blade", children: [(name: "tip")])])"#;
    for path in [POST, RED] {
        let mut lib = post_and_red(PARTS);
        let stale = r#"(target: "arm/blade/tip", visible: Some(false))"#;
        let mut s = two(path, &format!("{stale}, {blade}"));
        let before = tree(&s, &lib, 0);
        let one = change(&s, "arm: added blade");
        let given = lib.apply_change_to_prefab(&mut s, &[0], &one).unwrap();
        assert_eq!(given.stale, ["arm/blade/tip"]);
        assert_eq!((tree(&s, &lib, 0), changes(&s, 0).len()), (before, 0));
    }
}

/// A value of a part's first block, said as its block's and then as the part's
/// own: the last one said is the one that is given.
#[test]
fn a_value_said_in_two_ways_is_the_last_one() {
    let as_block =
        r#"(target: "arm", blocks: [(kind: "swing", fields: [(key: "reach", value: F32(3.0))])])"#;
    let as_own = r#"(target: "arm", props: [(key: "reach", value: F32(9.0))])"#;
    for path in [POST, RED] {
        for (first, last) in [(as_block, as_own), (as_own, as_block)] {
            let mut lib = post_and_red(PARTS);
            let mut s = two(path, &format!("{first}, {last}"));
            let before = tree(&s, &lib, 0);
            lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
            assert_eq!(tree(&s, &lib, 0), before);
            assert_eq!(tree(&s, &lib, 1), before);
        }
    }
}

// ---- all changes given to a variant

/// Two parts of one name, the first of which the variant took out: what is
/// said of the second has no place in the variant. It stays on the instance,
/// and the rest goes.
#[test]
fn a_change_a_variant_can_not_say_stays() {
    let arm = r#"(name: "arm", children: [(name: "blade")])"#;
    let post = house("post", &[arm, arm, r#"(name: "base")"#]);
    let red = variant(POST, r#"(target: "arm", removed: true)"#);
    let hide = |part: &str| format!(r#"(target: "{part}", visible: Some(false))"#);
    let why = "`arm/blade` can not be changed in `prefabs/red`, a variant, where no override can";

    // With nothing else, it is an error, and nothing moves.
    let mut lib = post_and_red(&post);
    lib.insert_prefab(RED, red.clone());
    let mut s = two(RED, &hide("arm/blade"));
    let was = (s.clone(), lib.prefabs.clone());
    let e = lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap_err();
    assert!(e.starts_with(why), "{e}");
    assert_eq!((&s, &lib.prefabs), (&was.0, &was.1));

    // With another one, that one goes.
    let mut s = two(RED, &[hide("arm/blade"), hide("base")].join(", "));
    let before = tree(&s, &lib, 0);
    let given = lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
    assert!(given.kept[0].starts_with(why), "{:?}", given.kept);
    assert_eq!((given.kept.len(), given.stale.len()), (1, 0));
    assert_eq!(changes(&s, 0), ["arm/blade: visibility"]);
    assert_eq!(tree(&s, &lib, 0), before);
    assert!(!tree(&s, &lib, 1).children[1].visible);

    // A part taken out that has no place there stays out of the instance.
    let mut lib = post_and_red(&post);
    lib.insert_prefab(RED, red.clone());
    let mut s = two(
        RED,
        &format!(r#"(target: "arm", removed: true), {}"#, hide("base")),
    );
    let before = tree(&s, &lib, 0);
    let given = lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
    assert!(given.kept[0].starts_with("`arm` can not"), "{given:?}");
    assert_eq!((given.kept.len(), given.stale.len()), (1, 0));
    assert_eq!(changes(&s, 0), ["arm: removed"]);
    assert_eq!(tree(&s, &lib, 0), before);

    // The part it is of taken out too, it says nothing: on the instance it
    // would be of the next one of that name.
    let two_arms = arm.replace(
        "[(name: \"blade\")",
        "[(name: \"blade\"), (name: \"blade\")",
    );
    let post = house("post", &[&two_arms, arm]);
    let mut lib = post_and_red(&post);
    lib.insert_prefab(
        RED,
        variant(POST, r#"(target: "arm/blade", removed: true)"#),
    );
    let all = [&hide("arm/blade"), r#"(target: "arm", removed: true)"#];
    let mut s = two(RED, &all.join(", "));
    let before = tree(&s, &lib, 0);
    let given = lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
    assert_eq!((given.kept.len(), changes(&s, 0).len()), (0, 0));
    assert_eq!(tree(&s, &lib, 0), before);
    assert_eq!(before.children.len(), 1);

    // Nor is it of one of that name that the variant adds.
    let mut lib = post_and_red(&house("post", &[arm]));
    let adds = format!(r#"(target: "", added: [{arm}])"#);
    lib.insert_prefab(RED, variant(POST, &adds));
    let all = [r#"(target: "arm", removed: true)"#, &hide("arm/blade")];
    let mut s = two(RED, &all.join(", "));
    let before = tree(&s, &lib, 0);
    lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap();
    assert_eq!(tree(&s, &lib, 0), before);
    assert!(before.children[0].children[0].visible);

    // What would name what stays is no part of a file.
    let named = arm_and_hook("", "tags: []")
        .replace("\"arm\"", "\"base\"")
        .replace("children: [", &format!("children: [{arm}, {arm}, "));
    let mut lib = post_and_red(&named);
    lib.insert_prefab(RED, red);
    let both = r#"(target: "arm", added: [(name: "hook")]),
        (target: "base", props: [(key: "to", value: Entity("./arm/hook"))])"#;
    let mut s = two(RED, both);
    bakes(&s, &lib);
    let was = (s.clone(), lib.prefabs.clone(), lib.variants.clone());
    let e = lib.apply_overrides_to_prefab(&mut s, &[0]).unwrap_err();
    assert!(
        e.starts_with("`base` refers to `./arm/hook`, which other"),
        "{e}"
    );
    assert_eq!((&s, &lib.prefabs, &lib.variants), (&was.0, &was.1, &was.2));
}

// ---- an open instance and the entities beside it

/// The open instance is gone and an entity with parts like its is in its
/// place: it is not that one renamed. Nothing is touched, whether there would
/// be something to refuse or not, and with another of the old name beside it.
#[test]
fn another_with_the_same_parts_is_not_the_open_one() {
    let lib = library();
    let tagged =
        r#"(name: "b", children: [(name: "post", children: [(name: "mine", tags: ["t"])])])"#;
    let parts = format!("(name: \"b\", children: [{PARTS}])");
    let twin = parts.replace("\"b\"", "\"a\"");
    let inst = instance("a", POST, "");
    for other in [tagged, &parts] {
        for more in ["", &inst, &twin] {
            let mut s = scene(&format!("{inst}, {other}, {more}"));
            let opened = lib.open_instance(&mut s, &[0]).unwrap();
            s.entities.remove(0);
            let left = s.clone();
            let e = lib.close_instance(&mut s, &opened).unwrap_err();
            assert!(e.contains("not at the path it was opened at"), "{e}");
            assert_eq!(s, left);
            // Called something else since, too: one that was there is not, with
            // another of its old name made since or not. (One that is the same
            // in all could be it.)
            s.entities[0].name = "c".into();
            for _ in 0..1 + usize::from(other == tagged) {
                let left = s.clone();
                lib.close_instance(&mut s, &opened).unwrap_err();
                assert_eq!(s, left);
                s.entities.push(Entity::new("b"));
            }
        }
    }
    // An instance of the same prefab, unpacked in the meantime.
    let mut s = scene(&format!("{inst}, {}", instance("b", POST, "")));
    let opened = lib.open_instance(&mut s, &[0]).unwrap();
    s.entities.remove(0);
    let b = &mut s.entities[0];
    let (parts, _) = lib.expand(&b.prefab.take().unwrap()).unwrap();
    b.children.push(parts);
    let left = s.clone();
    lib.close_instance(&mut s, &opened).unwrap_err();
    assert_eq!(s, left);
}

/// The open one is gone, or not where it was, and who is at its path was there
/// before, or can not be told from another: refused, and nothing is touched.
#[test]
fn who_may_be_another_is_not_the_open_one() {
    let lib = library();
    let copy = |name: &str| house(name, &[PARTS]);
    let moved = |name: &str| at(5.0, &copy(name));
    let entity = |text: &str| scene(text).entities.remove(0);
    let inst = instance("a", POST, "");
    type Work<'a> = &'a dyn Fn(&mut Scene);
    let cases: [(&str, String, Work); 7] = [
        (
            "another, renamed, and one with its old name",
            moved("b"),
            &|s| {
                s.entities.remove(0);
                s.entities[0].name = "c".into();
                s.entities.push(Entity::new("b"));
            },
        ),
        (
            "one made since with no part like its",
            String::new(),
            &|s| {
                let other = house("e", &[&house("post", &["(name: \"mine\")"])]);
                s.entities = vec![entity(&other)];
            },
        ),
        ("one of two made since", String::new(), &|s| {
            s.entities = vec![entity(&moved("x")), entity(&moved("y"))];
        }),
        (
            "one made since, and it is beside it",
            "(name: \"c\")".into(),
            &|s| {
                s.entities.remove(1);
                s.entities[0].name = "c".into();
                s.entities.insert(0, entity(&moved("b")));
            },
        ),
        ("one that had no parts", "(name: \"b\")".into(), &|s| {
            s.entities.remove(0);
            s.entities[0] = entity(&moved("b"));
        }),
        (
            "an instance, unpacked and renamed",
            instance("b", POST, ""),
            &|s| {
                s.entities.remove(0);
                s.entities[0] = entity(&moved("c"));
            },
        ),
        (
            "one of its name with no parts",
            "(name: \"a\")".into(),
            &|s| {
                s.entities.remove(0);
            },
        ),
    ];
    for (who, beside, work) in cases {
        let mut s = scene(&format!("{inst}, {beside}"));
        let opened = lib.open_instance(&mut s, &[0]).unwrap();
        work(&mut s);
        let left = s.clone();
        assert!(lib.close_instance(&mut s, &opened).is_err(), "{who}");
        assert_eq!(s, left, "{who}");
    }
    // A copy that was beside it, in its place, keeps nobody from being moved.
    for name in ["a", "gate"] {
        let mut s = scene(&format!("{inst}, {}", copy("b")));
        let opened = lib.open_instance(&mut s, &[0]).unwrap();
        s.entities[0].name = name.into();
        s.entities[0].transform.pos[0] = 3.0;
        lib.close_instance(&mut s, &opened).unwrap();
        assert!(s.entities[0].prefab.is_some());
    }
}

/// One with its name, and parts like its, was beside it. Where only that one
/// is left it is not closed; where it has been worked on there is no telling,
/// and a refusal does not write over it.
#[test]
fn a_twin_of_the_open_one_is_not_written_over() {
    let lib = library();
    let twin = format!("(name: \"a\", tags: [\"mine\"], children: [{PARTS}])");
    let text = format!("{}, {twin}", instance("a", POST, ""));
    let mut s = scene(&text);
    let opened = lib.open_instance(&mut s, &[0]).unwrap();
    // (Its path is the other's, with something gone before them, or it is gone.)
    for swap in [true, false] {
        let mut s = s.clone();
        match swap {
            true => s.entities.swap(0, 1),
            false => drop(s.entities.remove(0)),
        }
        let left = s.clone();
        lib.close_instance(&mut s, &opened).unwrap_err();
        assert_eq!(s, left);
    }
    s.entities.remove(0);
    s.entities[0].children[0].tags.push("more".into());
    let left = s.clone();
    let e = lib.close_instance(&mut s, &opened).unwrap_err();
    assert!(e.contains("can not have its own tags"), "{e}");
    assert_eq!(s, left);

    // The other one gone, worked on or not, the open one is closed.
    for work in [false, true] {
        let mut s = scene(&text);
        let opened = lib.open_instance(&mut s, &[0]).unwrap();
        s.entities.remove(1);
        s.entities[0].children[0].children[1].visible = !work;
        lib.close_instance(&mut s, &opened).unwrap();
        assert_eq!(changes(&s, 0).len(), usize::from(work));
    }
    // And with it there, a refusal gives the instance back as it was.
    let mut s = scene(&text);
    let opened = lib.open_instance(&mut s, &[0]).unwrap();
    s.entities[0].children[0].tags.push("more".into());
    lib.close_instance(&mut s, &opened).unwrap_err();
    assert_eq!(s, scene(&text));
}

/// An entity with its name and its parts under another parent is another one
/// while the open one is where it was.
#[test]
fn the_same_name_under_another_parent_is_another() {
    let lib = library();
    let plain = format!("(name: \"a\", children: [{PARTS}])");
    let text = [
        house("one", &[&instance("a", POST, "")]),
        house("two", &[&plain]),
    ];
    let mut s = scene(&text.join(", "));
    let mut opened = lib.open_instance(&mut s, &[0, 0]).unwrap();
    s.entities.swap(0, 1);
    let left = s.clone();
    lib.close_instance(&mut s, &opened).unwrap_err();
    assert_eq!(s, left);
    // Its own parent has another name now: it is where the path says.
    opened.path = vec![1, 0];
    s.entities[1].name = "first".into();
    lib.close_instance(&mut s, &opened).unwrap();
    assert!(s.entities[1].children[0].prefab.is_some());
}

/// A plain entity that has the open one's name does not keep it open when it is
/// renamed.
#[test]
fn a_renamed_open_instance_with_a_namesake_is_closed() {
    let lib = library();
    let namesake = r#"(name: "a", tags: ["t"])"#;
    let twin = format!("(name: \"a\", children: [{PARTS}])");
    for other in [namesake, &twin, &instance("a", POST, "")] {
        let mut s = scene(&format!("{}, {other}", instance("a", POST, "")));
        let beside = s.entities[1].clone();
        let opened = lib.open_instance(&mut s, &[0]).unwrap();
        s.entities[0].name = "gate".into();
        lib.close_instance(&mut s, &opened).unwrap();
        assert!(s.entities[0].prefab.is_some());
        assert_eq!(s.entities[1], beside);
    }
}

/// Renamed and moved, or with what is its own changed, it is the open one
/// still. A refusal gives back the one that has nothing else new, and leaves
/// the others as they are: they may be made since.
#[test]
fn a_renamed_open_instance_is_moved_too() {
    let lib = library();
    let own = r#"children: [(name: "sign")]"#;
    for inst in [instance("a", POST, ""), with(&instance("a", POST, ""), own)] {
        for (moved, refused) in [(false, false), (true, false), (false, true), (true, true)] {
            let text = format!("{inst}, (name: \"b\")");
            let mut s = scene(&text);
            let opened = lib.open_instance(&mut s, &[0]).unwrap();
            let a = &mut s.entities[0];
            a.name = "gate".into();
            match a.children.len() {
                _ if !moved => {}
                1 => a.transform.pos[0] = 7.0,
                _ => a.children[0].visible = false,
            }
            if refused {
                a.children.last_mut().unwrap().tags.push("t".into());
            }
            let left = s.clone();
            let done = lib.close_instance(&mut s, &opened);
            assert_eq!(done.is_err(), refused, "{done:?}");
            match (refused, moved) {
                (true, true) => assert_eq!(s, left),
                (true, false) => assert_eq!(s, scene(&text)),
                (false, _) => {
                    assert!(s.entities[0].prefab.is_some());
                    let _ = lib.open_instance(&mut s, &[0]).unwrap();
                    let left = left.to_ron().replace("\"a/post/", "\"gate/post/");
                    assert_eq!(s.to_ron(), left);
                }
            }
        }
    }
}

// ---- a prefab that changes while an instance is open

/// `edit` on the arm of `a`, which says `said` already, while the prefab
/// becomes `new`: what `a` says then, and the notes.
fn followed(
    lib: &mut Library,
    said: &str,
    new: &str,
    edit: impl FnOnce(&mut Entity),
) -> (Scene, Vec<String>) {
    let mut s = post(said);
    let opened = lib.open_instance(&mut s, &[0]).unwrap();
    lib.insert_prefab(POST, prefab(new));
    edit(&mut s.entities[0].children[opened.at].children[0]);
    let done = lib.close_instance(&mut s, &opened).unwrap();
    assert_eq!(done.changed, s != post(said));
    (s, done.notes)
}

/// A change that the new prefab has no place for is told, whatever the
/// instance said of the part before.
#[test]
fn a_change_with_no_place_is_told_beside_an_older_one() {
    let no_lamp = PARTS.replace(r#"(name: "lamp", model: Some((path: "models/lamp"))),"#, "");
    let tint = r#"(target: "arm/lamp", tint: Some((1, 2, 3, 255)))"#;
    let gone = "the prefab changed while it was open: `arm/lamp` is not in `prefabs/post`";
    for said in ["", tint] {
        let hide = |arm: &mut Entity| arm.children[0].visible = false;
        let (_, notes) = followed(&mut library(), said, &no_lamp, hide);
        assert_eq!(notes, [gone], "{said}");
    }
    // An edit somewhere else says nothing of it.
    let hide = |arm: &mut Entity| arm.visible = false;
    let (_, notes) = followed(&mut library(), tint, &no_lamp, hide);
    assert_eq!(notes, NONE);
    // One more entity in the part, beside one it had.
    let had = r#"(target: "arm/lamp", added: [(name: "x")])"#;
    for more in [false, true] {
        let add = |arm: &mut Entity| {
            arm.visible = false;
            let more = more.then(|| Entity::new("y"));
            arm.children[0].children.extend(more);
        };
        let (_, notes) = followed(&mut library(), had, &no_lamp, add);
        assert_eq!(notes.len(), usize::from(more));
    }

    // The same of a prop that the new one has not, changed twice.
    let no_reach = PARTS.replace(r#"(key: "reach", value: F32(2.0)), "#, "");
    let three = r#"(target: "arm", props: [(key: "reach", value: F32(3.0))])"#;
    for said in ["", three] {
        let set = |arm: &mut Entity| {
            let props = arm.blocks_mut().next().unwrap();
            props.fields[0].value = PropValue::F32(9.0);
        };
        let (_, notes) = followed(&mut library(), said, &no_reach, set);
        assert_eq!(
            notes,
            [
                "the prefab changed while it was open: override of `arm` sets the prop `reach`, \
                 which the prefab does not have"
            ],
            "{said}"
        );
    }
}

/// The part gets another block before the one that was edited, with the same
/// key: the value is still the edited one's. What the instance said before is
/// not touched.
#[test]
fn a_value_stays_in_the_block_it_was_set_in() {
    let bell = |kind: &str| {
        let first = format!(r#"(kind: "{kind}", fields: [(key: "reach", value: F32(1.0))])"#);
        let parts = PARTS.replace("props: Some((kind", &format!("blocks: [{first}, (kind"));
        parts.replace(r#"Entity("./arm/lamp"))]))"#, r#"Entity("./arm/lamp"))])]"#)
    };
    let set = |arm: &mut Entity| {
        let props = arm.blocks_mut().next().unwrap();
        props.fields[0].value = PropValue::F32(9.0);
    };
    assert_ne!(bell("bell"), PARTS);
    for said in [
        "",
        r#"(target: "arm", props: [(key: "reach", value: F32(3.0))])"#,
    ] {
        let mut lib = library();
        let (s, notes) = followed(&mut lib, said, &bell("bell"), set);
        assert_eq!(notes, NONE);
        assert_eq!(changes(&s, 0), ["arm: swing: reach"]);
        let arm = &tree(&s, &lib, 0).children[0];
        let reach: Vec<_> = arm.blocks().map(|b| b.fields[0].value.clone()).collect();
        assert_eq!(reach, [PropValue::F32(1.0), PropValue::F32(9.0)]);
    }
    let old = r#"(target: "arm", props: [(key: "reach", value: F32(3.0))])"#;
    let hide = |arm: &mut Entity| arm.visible = false;
    let (s, _) = followed(&mut library(), old, &bell("bell"), hide);
    assert_eq!(changes(&s, 0), ["arm: visibility", "arm: reach"]);
    // One of the same kind before it: no name tells them apart, and it is said.
    let (_, notes) = followed(&mut library(), "", &bell("swing"), set);
    assert!(
        notes.len() == 1 && notes[0].contains("not as many blocks"),
        "{notes:?}"
    );
}

/// Another part of that name comes first in the new prefab: the change is of
/// that one, and it is told. After it, there is nothing to tell.
#[test]
fn a_part_that_is_the_second_of_its_name_now_is_told() {
    let lamp = r#"(name: "lamp", model: Some((path: "models/lamp"))),"#;
    let new = lamp.replace("models/lamp", "models/new");
    for (both, told) in [([&*new, lamp], true), ([lamp, &*new], false)] {
        let parts = PARTS.replace(lamp, &both.concat());
        let hide = |arm: &mut Entity| arm.children[0].visible = false;
        let (s, notes) = followed(&mut library(), "", &parts, hide);
        assert_eq!(changes(&s, 0), ["arm/lamp: visibility"]);
        assert_eq!(notes.len(), usize::from(told), "{notes:?}");
        let said = "not as many parts called `arm/lamp` in `prefabs/post`";
        assert!(!told || notes[0].contains(said), "{notes:?}");
    }
}

/// A part that the new prefab has not, taken out by hand too: there is nothing
/// left to say, and the scene bakes.
#[test]
fn a_part_gone_in_both_places_is_not_said() {
    let no_lamp = PARTS
        .replace(r#"(name: "lamp", model: Some((path: "models/lamp"))),"#, "")
        .replace("./arm/lamp", "");
    for said in ["", r#"(target: "arm/lamp", visible: Some(false))"#] {
        let mut lib = library();
        let take = |arm: &mut Entity| {
            arm.children.clear();
            arm.blocks_mut().next().unwrap().fields[1].value = PropValue::Entity(String::new());
        };
        let (s, notes) = followed(&mut lib, said, &no_lamp, take);
        assert_eq!(notes, NONE);
        assert_eq!(changes(&s, 0), ["arm: lamp"]);
        bakes(&s, &lib);
    }
    // With nothing else, the edit changed nothing.
    let mut lib = post_and_red(&house("post", &["(name: \"arm\")", "(name: \"hook\")"]));
    let mut s = two(POST, "");
    let opened = lib.open_instance(&mut s, &[0]).unwrap();
    s.entities[0].children[0].children.pop();
    lib.insert_prefab(POST, prefab(&house("post", &["(name: \"arm\")"])));
    let done = lib.close_instance(&mut s, &opened).unwrap();
    assert_eq!((done.changed, done.notes.len()), (false, 0));
    assert_eq!(changes(&s, 0), NONE);
}
