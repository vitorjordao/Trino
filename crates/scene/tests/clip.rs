//! Entities copied, pasted, duplicated and moved (issue #333, ADR 0110):
//! where they land, their names, and what their references name afterwards.

use trino_scene::clip::{Clip, Refs, top_level};
use trino_scene::{
    BlockOverride, BlockRef, Entity, Override, PrefabInstance, PropField, PropValue,
    PropsComponent, Scene, VisComponent,
};

fn field(key: &str, value: PropValue) -> PropField {
    let key = key.into();
    PropField { key, value }
}

fn block(kind: &str, fields: Vec<PropField>) -> PropsComponent {
    let mut p = PropsComponent::new(kind);
    p.fields = fields;
    p
}

fn to(name: &str) -> PropValue {
    PropValue::Entity(name.into())
}

fn with(name: &str, children: Vec<Entity>) -> Entity {
    let mut e = Entity::new(name);
    e.children = children;
    e
}

/// Every name path of the scene, in order.
fn names(s: &Scene) -> Vec<String> {
    let mut out = Vec::new();
    s.walk(|p, _| out.push(Refs::Scene.name(s, p).unwrap()));
    out
}

/// Every reference in the blocks of the entity at `path`, in order.
fn refs(s: &Scene, path: &[usize]) -> Vec<String> {
    let blocks = s.get(path).unwrap().blocks();
    let fields = blocks.flat_map(|p| &p.fields);
    fields.flat_map(|f| f.value.refs()).cloned().collect()
}

/// `yard(gate, lever)`, `guard`: the lever holds a reference of every kind
/// there is to the gate, to itself, to what is under the gate and to the guard.
fn yard() -> Scene {
    let mut s = Scene::new("t");
    let all = |r: &str| {
        let block = BlockRef {
            entity: r.into(),
            nth: 1,
        };
        vec![
            field("one", to(r)),
            field("list", PropValue::Entities(vec!["guard".into(), r.into()])),
            field("block", PropValue::Block(block.clone())),
            field("blocks", PropValue::Blocks(vec![block.clone()])),
            field("inside", PropValue::Struct(vec![field("deep", to(r))])),
            field(
                "stops",
                PropValue::Structs(vec![vec![], vec![field("b", PropValue::Block(block))]]),
            ),
        ]
    };
    let mut lever = Entity::new("lever");
    lever.set_blocks(vec![
        block("lever", all("yard/gate")),
        block("other", vec![field("me", to("yard/lever"))]),
        block("other", vec![field("hinge", to("yard/gate/hinge"))]),
    ]);
    let gate = with("gate", vec![Entity::new("hinge")]);
    s.entities = vec![with("yard", vec![gate, lever]), Entity::new("guard")];
    s
}

const OF_THE_LEVER: [&str; 9] = [
    "yard/gate-2",
    "guard",
    "yard/gate-2",
    "yard/gate-2",
    "yard/gate-2",
    "yard/gate-2",
    "yard/gate-2",
    "yard/lever-2",
    "yard/gate-2/hinge",
];

#[test]
fn what_is_copied_together_refers_to_the_copies() {
    let mut s = yard();
    let clip = Clip::of(&s, &[vec![0, 1], vec![0, 0]], Refs::Scene);
    assert_eq!(clip.from, ["yard/gate", "yard/lever"]);
    let text = clip.to_ron();
    assert!(text.starts_with("// trino copy from [\"yard/gate\",\"yard/lever\"]\n["));
    let read = Clip::from_ron(&text).unwrap();
    assert_eq!(read, clip);
    let new = read.paste(&mut s, Some(&[0]), usize::MAX, Refs::Scene);
    assert_eq!(new.unwrap(), [vec![0, 2], vec![0, 3]]);
    assert_eq!(refs(&s, &[0, 3]), OF_THE_LEVER);
    // Those that were copied are as they were.
    assert_eq!(s.entities[0].children[..2], yard().entities[0].children[..]);

    // Pasted under another parent, by the path they have there.
    let new = clip.paste(&mut s, Some(&[1]), 0, Refs::Scene).unwrap();
    assert_eq!(new, [vec![1, 0], vec![1, 1]]);
    assert_eq!(s.get(&[1, 0]).unwrap().name, "gate-3");
    assert_eq!(refs(&s, &[1, 1])[7], "guard/lever-3");
    assert_eq!(refs(&s, &[1, 1])[8], "guard/gate-3/hinge");
}

/// The lever alone: the gate it opens is not copied, and stays the one.
#[test]
fn a_reference_to_what_was_not_copied_is_kept() {
    let mut s = yard();
    let clip = Clip::of(&s, &[vec![0, 1]], Refs::Scene);
    // One entity is written alone: any reader of an entity reads it.
    let alone: Entity = ron::from_str(&clip.to_ron()).unwrap();
    assert_eq!(alone, s.entities[0].children[1]);
    clip.paste(&mut s, None, usize::MAX, Refs::Scene).unwrap();
    let mut kept = OF_THE_LEVER.map(|r| r.replace("gate-2", "gate"));
    kept[7] = "lever-2".into();
    assert_eq!(refs(&s, &[2]), kept);
}

/// The parent copied whole: a reference under it is found by the longest path
/// that was copied, not by a name that only starts the same.
#[test]
fn a_subtree_goes_with_its_own_references() {
    let mut s = yard();
    let mut other = Entity::new("yard-door");
    let near = vec![field("a", to("yard-door")), field("b", to("yard/lever"))];
    other.set_blocks(vec![block("x", near)]);
    s.entities.push(other);
    let picked = [vec![2], vec![0], vec![0, 1]];
    let clip = Clip::of(&s, &picked, Refs::Scene);
    assert_eq!(clip.from, ["yard", "yard-door"], "each once");
    let new = clip.paste(&mut s, None, 1, Refs::Scene).unwrap();
    assert_eq!(new, [vec![1], vec![2]]);
    assert_eq!(refs(&s, &[2]), ["yard-door-2", "yard-2/lever"]);
    assert_eq!(refs(&s, &[1, 1])[0], "yard-2/gate");
    assert_eq!(refs(&s, &[1, 1])[1], "guard");
}

/// In a prefab's document a reference is `./x`, and `.` is the root. The same
/// text goes from a prefab to a scene and back.
#[test]
fn a_prefab_refers_from_its_root() {
    let mut lamp = Scene::new("lamp");
    let mut switch = Entity::new("switch");
    let ways = vec![
        field("bulb", to("./arm/bulb")),
        field("root", to(".")),
        field("base", to("./base")),
        field("none", to("")),
    ];
    switch.set_blocks(vec![block("switch", ways)]);
    let arm = with("arm", vec![Entity::new("bulb"), switch]);
    lamp.entities = vec![with("lamp", vec![Entity::new("base"), arm])];

    let clip = Clip::of(&lamp, &[vec![0, 1]], Refs::Prefab);
    assert_eq!(clip.from, ["./arm"]);
    let mut there = lamp.clone();
    let pasted = clip.clone().paste(&mut there, Some(&[0]), 9, Refs::Prefab);
    assert_eq!(pasted.unwrap(), [vec![0, 2]]);
    let now = refs(&there, &[0, 2, 1]);
    assert_eq!(now, ["./arm-2/bulb", ".", "./base", ""]);

    // Into a scene, and the whole prefab, whose root has a name there.
    let mut s = Scene::new("s");
    clip.paste(&mut s, None, 0, Refs::Scene).unwrap();
    assert_eq!(refs(&s, &[0, 1])[0], "arm/bulb");
    let whole = Clip::of(&lamp, &[vec![0]], Refs::Prefab);
    whole.paste(&mut s, None, 1, Refs::Scene).unwrap();
    let now = refs(&s, &[1, 1, 1]);
    assert_eq!(now, ["lamp/arm/bulb", "lamp", "lamp/base", ""]);

    // And from the scene into the prefab.
    let back = Clip::of(&s, &[vec![0]], Refs::Scene);
    back.paste(&mut lamp, Some(&[0, 0]), 0, Refs::Prefab)
        .unwrap();
    assert_eq!(refs(&lamp, &[0, 0, 0, 1])[0], "./base/arm-2/bulb");
}

/// What an instance changes in its parts refers to entities of the scene by
/// their path, and to its own parts by `./x`, which is not the document's.
#[test]
fn the_overrides_of_an_instance_follow_too() {
    let mut inst = PrefabInstance::new("prefabs/lamp");
    let two = || vec![field("to", to("gate")), field("own", to("./gate"))];
    let blocks = BlockOverride {
        kind: "x".into(),
        fields: two(),
        ..Default::default()
    };
    inst.overrides.push(Override {
        target: "arm".into(),
        props: two(),
        blocks: vec![blocks],
        ..Default::default()
    });
    let mut lamp = Entity::new("lamp");
    lamp.prefab = Some(inst);
    let mut s = Scene::new("t");
    s.entities = vec![Entity::new("gate"), lamp];
    let both = [vec![0], vec![1]];
    let of = |e: &Entity| {
        let o = &e.prefab.as_ref().unwrap().overrides[0];
        let fields = o.props.iter().chain(&o.blocks[0].fields);
        let refs = fields.flat_map(|f| f.value.refs());
        refs.cloned().collect::<Vec<_>>()
    };
    s.duplicate(&both, Refs::Scene, |_| ());
    assert_eq!(names(&s), ["gate", "gate-2", "lamp", "lamp-2"]);
    let want = ["gate-2", "./gate", "gate-2", "./gate"];
    assert_eq!(of(&s.entities[3]), want);
    assert_eq!(of(&s.entities[2]), want.map(|r| r.replace("-2", "")));

    // In a prefab `./gate` is the document's, but not in an override.
    let mut root = Scene::new("p");
    root.entities = vec![with(
        "root",
        vec![Entity::new("gate"), s.entities[2].clone()],
    )];
    let kids = [vec![0, 0], vec![0, 1]];
    root.duplicate(&kids, Refs::Prefab, |_| ());
    assert_eq!(
        of(root.get(&[0, 3]).unwrap()),
        ["gate", "./gate", "gate", "./gate"]
    );
}

/// So does what an instance adds under a part (issue #334), with the portals in
/// it.
#[test]
fn what_an_instance_adds_follows_too() {
    let mut blade = with("blade", vec![Entity::new("tip")]);
    let two = vec![field("to", to("gate")), field("own", to("./arm"))];
    blade.children[0].props = Some(block("x", two));
    let mut hole = Entity::new("hole");
    hole.vis = Some(VisComponent::Portal {
        size: [1.0; 3],
        a: "gate".into(),
        b: "yard".into(),
    });
    let mut inst = PrefabInstance::new("prefabs/lamp");
    inst.overrides.push(Override {
        target: "arm".into(),
        added: vec![blade, hole],
        ..Default::default()
    });
    let mut lamp = Entity::new("lamp");
    lamp.prefab = Some(inst);
    let mut gate = Entity::new("gate");
    gate.vis = Some(VisComponent::Cell {
        size: [1.0; 3],
        groups: Vec::new(),
    });
    let mut s = Scene::new("t");
    s.entities = vec![gate, lamp];
    s.duplicate(&[vec![0], vec![1]], Refs::Scene, |_| ());
    let of = |at: usize| {
        let added = &s.entities[at].prefab.as_ref().unwrap().overrides[0].added;
        let fields = &added[0].children[0].props.as_ref().unwrap().fields;
        let mut all: Vec<String> = fields
            .iter()
            .flat_map(|f| f.value.refs())
            .cloned()
            .collect();
        if let Some(VisComponent::Portal { a, b, .. }) = &added[1].vis {
            all.extend([a.clone(), b.clone()]);
        }
        all
    };
    assert_eq!(of(2), ["gate", "./arm", "gate", "yard"]);
    assert_eq!(of(3), ["gate-2", "./arm", "gate-2", "yard"]);
}

/// A portal names its cells by the end of their paths.
#[test]
fn a_portal_joins_the_cells_copied_with_it() {
    let size = [2.0, 2.0, 2.0];
    let cell = |name: &str| {
        let mut e = Entity::new(name);
        let groups = Vec::new();
        e.vis = Some(VisComponent::Cell { size, groups });
        e
    };
    let portal = |a: &str, b: &str| {
        let mut e = Entity::new("door");
        let (a, b) = (a.into(), b.into());
        e.vis = Some(VisComponent::Portal { size, a, b });
        e
    };
    let mut inn = Entity::new("inn");
    inn.prefab = Some(PrefabInstance::new("prefabs/inn"));
    let mut s = Scene::new("t");
    s.entities = vec![
        with("house", vec![cell("room"), portal("room", "hall")]),
        cell("hall"),
        portal("house/room", "inn/inn/bar"),
        inn,
    ];
    let ends = |s: &Scene, path: &[usize]| match &s.get(path).unwrap().vis {
        Some(VisComponent::Portal { a, b, .. }) => [a.clone(), b.clone()],
        _ => panic!("no portal"),
    };
    let mut all = s.clone();
    let four: Vec<_> = (0..4).map(|i| vec![i]).collect();
    all.duplicate(&four, Refs::Scene, |_| ());
    assert_eq!(ends(&all, &[1, 1]), ["house-2/room", "hall-2"]);
    assert_eq!(ends(&all, &[5]), ["house-2/room", "inn-2/inn/bar"]);
    assert_eq!(ends(&all, &[0, 1]), ["room", "hall"]);
    // The house without the hall.
    s.duplicate(&[vec![0]], Refs::Scene, |_| ());
    assert_eq!(ends(&s, &[1, 1]), ["house-2/room", "hall"]);
}

#[test]
fn a_copy_written_by_hand_is_read() {
    let two = ["a", "b"].map(Entity::new).to_vec();
    let one = Clip::from_ron("(name: \"a\")").unwrap();
    assert_eq!(
        (one.entities, one.from),
        (two[..1].to_vec(), vec!["a".into()])
    );
    for text in [
        "[(name: \"a\"), (name: \"b\")]",
        "(name: \"a\"), (name: \"b\"),",
        " \n(name: \"a\"),\n// the second\n(name: \"b\") // here\n",
        // A first line that is not of as many.
        "// trino copy from [\"x/a\"]\n[(name: \"a\"), (name: \"b\")]",
        "// trino copy from what\n[(name: \"a\"), (name: \"b\")]",
    ] {
        let clip = Clip::from_ron(text).unwrap();
        assert_eq!((clip.entities, clip.from.len()), (two.clone(), 2), "{text}");
        assert_eq!(clip.from, ["a", "b"], "{text}");
    }
    for text in [
        "",
        "hello",
        "[]",
        "(nam: \"a\")",
        "[(name: \"a\"), 3]",
        "// a",
    ] {
        assert!(Clip::from_ron(text).is_err(), "{text}");
    }
    let wrong = Clip::from_ron("(name: 3)").unwrap_err();
    assert!(wrong.contains("1:8"), "{wrong}");
}

/// `a(a0 a1(x) a2) b(b0) c`.
fn tree() -> Scene {
    let new = |n: &str| Entity::new(n);
    let mut s = Scene::new("t");
    let a = vec![new("a0"), with("a1", vec![new("x")]), new("a2")];
    s.entities = vec![with("a", a), with("b", vec![new("b0")]), new("c")];
    s
}

#[test]
fn several_move_to_a_place_and_keep_their_order() {
    let moved = |paths: &[&[usize]], to: Option<&[usize]>, at: usize| {
        let mut s = tree();
        let paths: Vec<_> = paths.iter().map(|p| p.to_vec()).collect();
        let picked: Vec<String> = top_level(&paths)
            .iter()
            .map(|p| s.get(p).unwrap().name.clone())
            .collect();
        let new = s.move_to(&paths, to, at)?;
        let there = new.iter().map(|p| s.get(p).unwrap().name.clone());
        assert_eq!(there.collect::<Vec<_>>(), picked);
        Some(names(&s).join(" "))
    };
    // Between two, from before and from after, and from another parent.
    let is = |paths: &[&[usize]], to: Option<&[usize]>, at: usize, want: &str| {
        assert_eq!(moved(paths, to, at).as_deref(), Some(want));
    };
    let a = Some(&[0][..]);
    is(&[&[0, 0]], a, 2, "a a/a1 a/a1/x a/a0 a/a2 b b/b0 c");
    is(&[&[0, 2]], a, 0, "a a/a2 a/a0 a/a1 a/a1/x b b/b0 c");
    is(&[&[2], &[0, 0]], a, 2, "a a/a1 a/a1/x a/a0 a/c a/a2 b b/b0");
    is(&[&[1, 0], &[0, 1, 0]], None, 1, "a a/a0 a/a1 a/a2 x b0 b c");
    is(&[&[1], &[2]], None, 0, "b b/b0 c a a/a0 a/a1 a/a1/x a/a2");
    is(&[&[0], &[2]], None, 99, "b b/b0 a a/a0 a/a1 a/a1/x a/a2 c");
    // Where they are is nowhere else.
    let same = names(&tree()).join(" ");
    is(&[&[0, 1]], a, 1, &same);
    is(&[&[0, 1]], a, 2, &same);
    // Under one after those that go: its path is another afterwards.
    is(
        &[&[0], &[1, 0]],
        Some(&[2]),
        0,
        "b c c/a c/a/a0 c/a/a1 c/a/a1/x c/a/a2 c/b0",
    );
    is(
        &[&[0, 0]],
        Some(&[0, 1]),
        9,
        "a a/a1 a/a1/x a/a1/a0 a/a2 b b/b0 c",
    );
    // Into itself, under itself, and nowhere.
    assert_eq!(moved(&[&[0]], Some(&[0]), 0), None);
    assert_eq!(moved(&[&[2], &[0]], Some(&[0, 1]), 0), None);
    assert_eq!(moved(&[&[0]], Some(&[7]), 0), None);
}

#[test]
fn copies_come_right_after_their_own() {
    let mut s = tree();
    let of = [vec![2], vec![0, 0], vec![0, 1], vec![0, 1, 0], vec![9]];
    let new = s.duplicate(&of, Refs::Scene, |e| e.visible = false);
    let all = "a a/a0 a/a0-2 a/a1 a/a1/x a/a1-2 a/a1-2/x a/a2 b b/b0 c c-2";
    assert_eq!(names(&s).join(" "), all);
    assert_eq!(new, [vec![0, 1], vec![0, 3], vec![3]]);
    assert!(new.iter().all(|p| !s.get(p).unwrap().visible));

    // One in the list of another's parent.
    let mut s = tree();
    let new = s.duplicate(&[vec![0], vec![1, 0]], Refs::Scene, |_| ());
    assert_eq!(new, [vec![1], vec![2, 1]]);
    assert_eq!(s.get(&[2, 1]).unwrap().name, "b0-2");
    assert!(s.duplicate(&[], Refs::Scene, |_| ()).is_empty());
}

#[test]
fn what_is_taken_out_is_in_the_order_of_the_tree() {
    let mut s = tree();
    let paths = [
        vec![2],
        vec![0, 1],
        vec![0, 1, 0],
        vec![1, 0],
        vec![0, 0],
        vec![5],
    ];
    let out: Vec<String> = s.take(&paths).into_iter().map(|e| e.name).collect();
    assert_eq!(out, ["a0", "a1", "b0", "c"]);
    assert_eq!(names(&s).join(" "), "a a/a2 b");
}

/// A thousand copies of one entity, all with its name: quick, and none alike.
#[test]
fn many_copies_of_one_name() {
    let mut s = Scene::new("t");
    s.entities = vec![Entity::new("crate"), Entity::new("crate-3")];
    let clip = Clip {
        entities: vec![Entity::new("crate"); 5_000],
        from: vec!["crate".into(); 5_000],
    };
    clip.paste(&mut s, None, usize::MAX, Refs::Scene).unwrap();
    let mut all = names(&s);
    assert_eq!(all[2..5], ["crate-2", "crate-4", "crate-5"]);
    all.sort();
    all.dedup();
    assert_eq!(all.len(), 5_002);
}
