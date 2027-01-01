//! What an instance changes in its prefab (issue #334, ADR 0103), on worlds
//! made from a seed: a prefab with parts, blocks and references, a variant of
//! it and one of that, and an instance of one of them that changes some of it.
//! Whatever they are, the four edits keep what they promise. A failure names
//! its seed, and the same seed is the same world everywhere.

use std::collections::BTreeSet;

use trino_core::VisVolume;
use trino_scene::prefab::find_by_name_path_ref;
use trino_scene::{
    BlockOverride, Changed, ColliderComponent, Entity, Library, LightComponent, ModelComponent,
    Override, Prefab, PrefabInstance, PropField, PropValue, PropsComponent, Scene, ShadowComponent,
    ShapeDef, Swap, Target, Transform, Variant, VisComponent, authored, bake, resolve, resolve_for,
};

const SEEDS: u64 = 1000;

struct Random(u64);

impl Random {
    fn new(seed: u64, of: u64) -> Random {
        Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ of | 1)
    }

    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 11) % n as u64) as usize
    }

    /// True `percent` times in a hundred.
    fn often(&mut self, percent: usize) -> bool {
        self.below(100) < percent
    }

    fn pick<'a, T: ?Sized>(&mut self, list: &[&'a T]) -> &'a T {
        list[self.below(list.len())]
    }

    fn number(&mut self) -> f32 {
        self.below(9) as f32 - 4.0
    }

    fn place(&mut self) -> [f32; 3] {
        [self.number(), self.number(), self.number()]
    }

    /// One written as angles, as a quaternion with them, as one that has other
    /// angles beside it, or as another one beside the angles there were.
    fn turn(&mut self, t: &mut Transform) {
        let angles = [self.number() * 10.0, self.number() * 10.0, 0.0];
        match self.below(4) {
            0 => t.set_rot(angles),
            1 => (t.rot, t.quat) = (angles, None),
            2 => t.quat = [None, Some([0.0, 0.6, 0.0, 0.8])][self.below(2)],
            _ => (t.rot, t.quat) = (angles, Some([0.0, 0.6, 0.0, 0.8])),
        }
    }

    fn model(&mut self) -> ModelComponent {
        let material = self.pick(&["materials/a", "materials/b"]).to_string();
        ModelComponent {
            material: self.often(40).then_some(material),
            tint: self.often(40).then(|| [self.below(4) as u8, 2, 3, 255]),
            ..ModelComponent::new(self.pick(&["models/a", "models/b"]))
        }
    }

    fn collider(&mut self) -> ColliderComponent {
        ColliderComponent {
            shape: ShapeDef::Sphere {
                radius: 1.0 + self.below(3) as f32,
            },
            offset: self.place(),
            trigger: self.often(50),
            layer: None,
            one_way: false,
        }
    }

    fn light(&mut self) -> LightComponent {
        LightComponent {
            radius: 1.0 + self.below(5) as f32,
            ..LightComponent::default()
        }
    }

    fn shadow(&mut self) -> ShadowComponent {
        ShadowComponent {
            radius: 1.0 + self.below(5) as f32,
            ..ShadowComponent::default()
        }
    }

    fn to(&mut self, refs: &[&str]) -> PropValue {
        PropValue::Entity(self.pick(refs).to_string())
    }

    /// An entity with some of everything an override can change, and of what
    /// it can not. What it refers to is one of `refs`.
    fn entity(&mut self, name: &str, refs: &[&str]) -> Entity {
        let mut e = Entity::new(name).at(self.place());
        if self.often(40) {
            self.turn(&mut e.transform);
        }
        e.model = self.often(70).then(|| self.model());
        e.collider = self.often(25).then(|| self.collider());
        e.light = self.often(25).then(|| self.light());
        e.shadow = self.often(25).then(|| self.shadow());
        e.visible = self.often(85);
        if self.often(10) {
            e.tags = vec!["tag".into()];
        }
        if self.often(10) {
            e.platforms.n64 = Some(Variant {
                scale: Some([2.0; 3]),
                visible: self.often(40).then_some(false),
                ..Variant::default()
            });
        }
        let blocks = (0..self.below(4)).map(|_| PropsComponent {
            enabled: self.often(80),
            fields: vec![
                field("x", PropValue::F32(self.number())),
                field("to", self.to(refs)),
                field("all", PropValue::Entities(vec![self.pick(refs).into()])),
            ],
            ..PropsComponent::new(self.pick(&["ka", "kb"]))
        });
        let blocks = blocks.collect();
        e.set_blocks(blocks);
        e
    }

    /// The same with parts, some of them instances. With `twins`, several
    /// parts may have one name.
    fn tree(&mut self, name: &str, depth: usize, refs: &[&str], twins: bool) -> Entity {
        let mut e = self.entity(name, refs);
        if self.often(15) {
            let mut part = of(self.pick(&["", "u", "w"]));
            part.visible = Some(false);
            // (There `./u` is `small`'s: nobody is to touch it.)
            part.added = vec![Entity::new("in")];
            part.added[0].set_blocks(vec![PropsComponent {
                fields: vec![field("to", self.to(&["", "./u"]))],
                ..PropsComponent::new("ka")
            }]);
            e.prefab = Some(PrefabInstance {
                path: "prefabs/small".into(),
                overrides: vec![part],
            });
        }
        if depth > 0 {
            for name in &["u", "w", "z"][..self.below(4)] {
                let name = if twins && self.often(30) { "u" } else { name };
                e.children.push(self.tree(name, depth - 1, refs, twins));
            }
        }
        e
    }

    /// Up to `n` overrides of the parts of `root`, every one of which does
    /// something it can do.
    fn overrides(&mut self, root: &Entity, n: usize, refs: &[&str]) -> Vec<Override> {
        let mut all: Vec<Override> = Vec::new();
        let parts = parts(root);
        for _ in 0..self.below(n + 1) {
            let target = &parts[self.below(parts.len())];
            if all.iter().any(|o| o.target == *target) {
                continue;
            }
            let part = find_by_name_path_ref(root, target).unwrap();
            let mut o = of(target);
            for _ in 0..1 + self.below(3) {
                self.change(&mut o, part, refs);
            }
            all.extend((!o.is_empty()).then_some(o));
        }
        all
    }

    fn change(&mut self, o: &mut Override, part: &Entity, refs: &[&str]) {
        let swap = self.often(70);
        let has_model = part.model.is_some() && o.model != Some(Swap::Remove);
        match self.below(13) {
            0 if swap || part.model.is_none() => o.model = Some(Swap::Replace(self.model())),
            0 => (o.model, o.material, o.tint) = (Some(Swap::Remove), None, None),
            1 if has_model => o.material = Some("materials/z".into()),
            2 if has_model => o.tint = Some([9, 9, self.below(9) as u8, 255]),
            3 => o.visible = Some(self.often(50)),
            4 => o.transform.pos = Some(self.place()),
            5 => {
                let mut t = Transform::default();
                self.turn(&mut t);
                o.transform.set_rotation(&t);
            }
            6 => o.transform.scale = Some([1.0 + self.below(3) as f32; 3]),
            7 => o.shadow = Some(self.shadow()),
            8 if swap || part.collider.is_none() => {
                o.collider = Some(Swap::Replace(self.collider()));
            }
            8 => o.collider = Some(Swap::Remove),
            9 if swap || part.light.is_none() => o.light = Some(Swap::Replace(self.light())),
            9 => o.light = Some(Swap::Remove),
            10 => {
                let blocks: Vec<_> = trino_scene::props::numbered(part.blocks()).collect();
                if blocks.is_empty() {
                    return;
                }
                let (nth, block) = blocks[self.below(blocks.len())];
                let x = field("x", PropValue::F32(self.number()));
                let to = field("to", self.to(refs));
                let known = |b: &BlockOverride| (&b.kind, b.nth) == (&block.kind, nth);
                // (One value said once: `props` is the first block's.)
                let first = part.blocks().next().map(|b| &b.kind);
                let is_first = |b: &BlockOverride| b.nth == 0 && Some(&b.kind) == first;
                if self.often(40) && !o.blocks.iter().any(is_first) {
                    o.props = vec![x];
                } else if nth == 0 && Some(&block.kind) == first && !o.props.is_empty() {
                } else if !o.blocks.iter().any(known) {
                    o.blocks.push(BlockOverride {
                        kind: block.kind.clone(),
                        nth,
                        enabled: self.often(50).then(|| self.often(50)),
                        fields: if self.often(70) { vec![to] } else { vec![x] },
                    });
                }
                o.blocks.retain(|b| !b.is_empty());
            }
            11 => o.removed = !o.target.is_empty(),
            12 => {
                let name = self.pick(&["n1", "n2", "n3"]);
                if !o.added.iter().any(|a| a.name == name) {
                    let mut new = self.tree(name, 1, refs, false);
                    if self.often(20) {
                        // (Its own prefab again, under a part of it.)
                        new.prefab = Some(PrefabInstance::new(POST));
                    }
                    o.added.push(new);
                }
            }
            _ => {}
        }
    }
}

fn field(key: &str, value: PropValue) -> PropField {
    PropField {
        key: key.into(),
        value,
    }
}

fn of(target: &str) -> Override {
    Override {
        target: target.into(),
        ..Override::default()
    }
}

/// The name path of every part that can be named.
fn parts(root: &Entity) -> Vec<String> {
    fn walk(e: &Entity, at: &str, out: &mut Vec<String>) {
        for c in &e.children {
            let path = format!("{at}{}", c.name);
            if !out.contains(&path) {
                out.push(path.clone());
                walk(c, &format!("{path}/"), out);
            }
        }
    }
    let mut out = vec![String::new()];
    walk(root, "", &mut out);
    out
}

const POST: &str = "prefabs/post";
const A: [usize; 2] = [0, 0];

struct World {
    lib: Library,
    /// `in/a` is an instance that changes something, `in/b` one that does not.
    scene: Scene,
    /// Their prefab.
    prefab: String,
    twins: bool,
}

impl World {
    fn new(r: &mut Random, twins: bool) -> World {
        let mut lib = Library::default();
        let refs = ["", ".", "./u", "./w", "./u/w"];
        let mut small = r.entity("small", &refs[..3]);
        small.children = vec![Entity::new("u"), Entity::new("w")];
        lib.insert_prefab("prefabs/small", Prefab::new(small));
        lib.insert_prefab(POST, Prefab::new(r.tree("post", 2, &refs, twins)));
        for (name, base) in [("prefabs/red", POST), ("prefabs/blue", "prefabs/red")] {
            // (What a variant adds is no instance of its base's variants.)
            let overrides = r.overrides(&lib.prefabs[base].root, 3, &refs);
            let base = PrefabInstance {
                path: base.into(),
                overrides,
            };
            lib.insert_prefab(name, Prefab::variant(base));
        }
        let prefab = r.pick(&[POST, "prefabs/red", "prefabs/blue"]).to_string();
        let refs = [
            "",
            "./u",
            "in/a/post/u",
            "guard",
            "in/a",
            "in/a/post/n1",
            "./u/n2",
        ];
        let overrides = r.overrides(&lib.prefabs[&prefab].root, 4, &refs);
        let mut a = Entity::new("a").at(r.place());
        r.turn(&mut a.transform);
        a.children = vec![Entity::new("sign")];
        a.prefab = Some(PrefabInstance {
            path: prefab.clone(),
            overrides,
        });
        let mut b = Entity::new("b");
        b.prefab = Some(PrefabInstance::new(&prefab));
        let mut top = Entity::new("in");
        top.children = vec![a, b];
        let mut guard = Entity::new("guard");
        guard.set_blocks(vec![PropsComponent {
            fields: vec![field("to", PropValue::Entity("in/a/post/u".into()))],
            ..PropsComponent::new("ka")
        }]);
        let mut scene = Scene::new("s");
        scene.entities = vec![top, guard];
        World {
            lib,
            scene,
            prefab,
            twins,
        }
    }

    fn instance(&self) -> &PrefabInstance {
        self.scene.get(&A).unwrap().prefab.as_ref().unwrap()
    }

    /// What `a` is, its names from its root.
    fn tree(&self) -> Entity {
        let mut tree = self.lib.expand(self.instance()).unwrap().0;
        from_root(&mut tree);
        tree
    }

    /// The names in `in/{name}` that lead nowhere, or to several.
    fn broken(&self, name: &str) -> BTreeSet<String> {
        let all = authored(&self.scene, &self.lib);
        let of = format!("in/{name}/");
        let mut out = BTreeSet::new();
        for (i, e) in all.entities.iter().enumerate() {
            if !e.name.starts_with(&of) {
                continue;
            }
            for f in e.entity.blocks().flat_map(|b| &b.fields) {
                for why in f
                    .value
                    .refs()
                    .into_iter()
                    .filter_map(|r| all.target(i, r).err())
                {
                    out.insert(format!("{}: {why}", e.name).replace(&of, ""));
                }
            }
        }
        out
    }

    /// What stops a bake for some platform in `in/{name}`, its names from its
    /// parts' root.
    fn stops(&self, name: &str) -> BTreeSet<String> {
        let of = format!("in/{name}/");
        let all = Target::EVERY.iter();
        let all = all.flat_map(|t| resolve_for(&self.scene, &self.lib, 0.0, *t).warnings);
        let all = all.filter(|w| w.starts_with(&of));
        all.map(|w| w.replace(&of, "")).collect()
    }

    /// What is wrong in the prefab's own file, when it is a variant.
    fn wrong(&self) -> Vec<String> {
        let variant = self.lib.variants.get(&self.prefab).into_iter();
        let all = variant.flat_map(|v| v.problems.iter().chain(&v.props));
        all.cloned().collect()
    }

    /// What every platform draws of `a`.
    fn drawn(&self) -> Vec<Vec<u8>> {
        let mut s = self.scene.clone();
        s.entities[0].children.truncate(1);
        s.entities.truncate(1);
        let all = Target::ALL.iter();
        all.map(|t| bake::to_tscn_for(&s, &self.lib, *t).0)
            .collect()
    }
}

/// Each world of a test.
fn worlds(of: u64) -> impl Iterator<Item = (u64, Random, World)> {
    (1..SEEDS).map(move |seed| {
        let mut r = Random::new(seed, of);
        let world = World::new(&mut r, seed % 4 == 0);
        (seed, r, world)
    })
}

/// The names of `a`'s parts as they write one another.
fn from_root(e: &mut Entity) {
    for f in e.blocks_mut().flat_map(|b| &mut b.fields) {
        f.value.each_ref_mut("", &mut |_, r| {
            if let Some(rest) = r.strip_prefix("in/a/post") {
                *r = format!(".{rest}");
            }
        });
    }
    e.children.iter_mut().for_each(from_root);
}

/// `e` with everything under it in one order.
fn sorted(e: &Entity) -> Entity {
    let mut e = e.clone();
    e.children = e.children.iter().map(sorted).collect();
    e.children.sort_by_key(|c| format!("{c:?}"));
    e
}

/// Is there an instance of `prefab` in `e`?
fn has(e: &Entity, prefab: &str) -> bool {
    let it = e.prefab.as_ref().is_some_and(|i| i.path == prefab);
    it || e.children.iter().any(|c| has(c, prefab))
}

/// Every entity of `e` by its index path, itself first.
fn places(e: &Entity) -> Vec<Vec<usize>> {
    let mut out = vec![Vec::new()];
    for (i, c) in e.children.iter().enumerate() {
        out.extend(places(c).into_iter().map(|p| [vec![i], p].concat()));
    }
    out
}

fn at<'a>(e: &'a mut Entity, path: &[usize]) -> &'a mut Entity {
    path.iter().fold(e, |e, i| &mut e.children[*i])
}

/// One edit somebody makes in a part of the open instance. Says whether it is
/// of the part's own values.
fn edit(r: &mut Random, tree: &mut Entity) -> bool {
    let refs = ["", "in/a/post/u", "guard", "in/a/post", "in/b/post/u"];
    let places = places(tree);
    let path = &places[r.below(places.len())];
    let e = at(tree, path);
    match r.below(14) {
        0 => e.model = r.often(75).then(|| r.model()),
        1 => {
            if let Some(m) = &mut e.model {
                m.material = r.often(50).then(|| "materials/q".into());
            }
        }
        2 => {
            if let Some(m) = &mut e.model {
                m.tint = r.often(50).then_some([3, 3, 3, 255]);
            }
        }
        3 => e.visible = !e.visible,
        4 => e.transform.pos = r.place(),
        5 => r.turn(&mut e.transform),
        6 => e.transform.scale = [5.0, 1.0, 1.0],
        7 => e.collider = r.often(60).then(|| r.collider()),
        8 => e.light = r.often(60).then(|| r.light()),
        9 => e.shadow = r.often(60).then(|| r.shadow()),
        10 | 11 => {
            let n = e.blocks().count();
            if let Some(b) = e.blocks_mut().nth(r.below(n.max(1))) {
                match r.below(3) {
                    0 => b.enabled = !b.enabled,
                    1 => b.fields[0].value = PropValue::F32(r.number()),
                    _ => b.fields[1].value = r.to(&refs),
                }
            }
        }
        12 => {
            if r.often(20) {
                e.tags.push("more".into()); // (No override says it.)
            } else if let Some((last, up)) = path.split_last() {
                at(tree, up).children.remove(*last);
            }
            return false;
        }
        _ => {
            let name = r.pick(&["new1", "new2"]);
            if !e.children.iter().any(|c| c.name == name) {
                e.children.push(Entity::new(name).at(r.place()));
            }
            return false;
        }
    }
    true
}

/// An open instance is closed as what it looked like, or refused with the
/// scene as it was. Only what was edited is said: nothing for no edit, and no
/// more than before when it is all put back.
#[test]
fn an_edited_instance_is_closed_as_it_was_left() {
    let (mut closed, mut refused) = (0, 0);
    for (seed, mut r, mut w) in worlds(1) {
        let before = w.scene.clone();
        let opened = w.lib.open_instance(&mut w.scene, &A).unwrap();
        let mut parts = A.to_vec();
        parts.push(opened.at);
        let was = w.scene.get(&parts).unwrap().clone();
        let edits = r.below(4);
        let tree = w.scene.get_mut(&parts).unwrap();
        let values_only = (0..edits).fold(true, |all, _| edit(&mut r, tree) && all);
        let edited = tree.clone();
        let done = match w.lib.close_instance(&mut w.scene, &opened) {
            Ok(done) => done,
            Err(why) => {
                assert!(edits > 0, "{seed}: {why}");
                assert_eq!(w.scene, before, "{seed}: {why}");
                refused += 1;
                continue;
            }
        };
        closed += 1;
        if edited == was {
            assert_eq!((done.changed, &w.scene), (false, &before), "{seed}");
        }
        let opened = w.lib.open_instance(&mut w.scene, &A).unwrap();
        let tree = w.scene.get_mut(&parts).unwrap();
        // (A part removed in the middle, and one put back, change the order.)
        if values_only {
            assert_eq!(*tree, edited, "{seed}");
        }
        assert_eq!(sorted(tree), sorted(&edited), "{seed}");
        *tree = was;
        let done = w.lib.close_instance(&mut w.scene, &opened);
        if values_only {
            done.unwrap_or_else(|why| panic!("{seed}: {why}"));
            // (A whole model has its material and its tint in it.)
            let said = |s: &Scene| -> usize {
                let all = s.get(&A).unwrap().prefab.as_ref().unwrap().changes();
                let of = |c: &Changed| if *c == Changed::Model { 3 } else { 1 };
                all.iter().map(|c| of(&c.what)).sum()
            };
            assert!(said(&w.scene) <= said(&before), "{seed}");
        }
    }
    assert!(closed > 800 && refused > 30, "{closed}, {refused}");
}

/// One change given to the prefab: the instance looks the same, the prefab is
/// itself with that change, and the file says so. Refused, nothing moved.
#[test]
fn a_change_goes_to_the_prefab_alone() {
    let (mut given, mut refused, mut told) = (0, 0, 0);
    for (seed, mut r, mut w) in worlds(2) {
        let instance = w.instance().clone();
        let changes = instance.changes();
        if changes.is_empty() {
            continue;
        }
        let change = &changes[r.below(changes.len())];
        let (prefabs, scene) = (w.lib.prefabs.clone(), w.scene.clone());
        let (tree, drawn) = (w.tree(), w.drawn());
        let (known, stopped) = (
            &w.broken("a") | &w.broken("b"),
            [w.stops("a"), w.stops("b")],
        );
        let mut alone = PrefabInstance::new(&w.prefab);
        alone.overrides = vec![instance.clone().take(change).unwrap()];
        let mut want = w.lib.expand(&alone).unwrap().0;
        from_root(&mut want);
        let done = w.lib.apply_change_to_prefab(&mut w.scene, &A, change);
        let Ok(done) = done else {
            assert_eq!(w.scene, scene, "{seed}: {change}");
            assert_eq!(w.lib.prefabs, prefabs, "{seed}: {change}");
            refused += 1;
            continue;
        };
        given += 1;
        if matches!(change.what, Changed::Added { .. }) || w.twins {
            // (Before the others that are the instance's still: ADR 0103.)
            assert_eq!(sorted(&w.tree()), sorted(&tree), "{seed}: {change}");
        } else {
            assert_eq!(w.tree(), tree, "{seed}: {change}");
            // (An instance of the same prefab among what it adds follows.)
            assert!(
                has(&tree, &w.prefab) || w.drawn() == drawn,
                "{seed}: {change}"
            );
        }
        let now = &w.lib.prefabs[&w.prefab];
        assert_eq!(sorted(&now.root), sorted(&want), "{seed}: {change}");
        assert_eq!(w.wrong(), [""; 0], "{seed}: {change}");
        // Nothing stops the bake of `a`, and what stops the other's is in the
        // answer: nothing that the change itself names.
        // (Of an instance that `a` adds, it is the other's.)
        let follows = has(&tree, &w.prefab);
        for why in &w.stops("a") - &stopped[0] {
            let said = done.breaks.iter().any(|b| is_said(b, &why));
            assert!(
                follows && said,
                "{seed}: {change}: {why}: {:?}",
                done.breaks
            );
        }
        let new = &w.stops("b") - &stopped[1];
        told += usize::from(!new.is_empty());
        for why in &new {
            let said = done.breaks.iter().any(|b| b.starts_with(why));
            assert!(said, "{seed}: {change}: {why}: {:?}", done.breaks);
        }
        let refers = match &change.what {
            Changed::Prop(key) | Changed::Field { key, .. } => key != "x",
            Changed::Added { .. } => false, // (It may be the second of a name.)
            _ => false,
        };
        assert!(!refers || new.is_empty(), "{seed}: {change}: {new:?}");
        if !matches!(change.what, Changed::Removed | Changed::Visible) && !w.twins {
            // (An instance it adds has the mistakes of its own prefab.)
            let mut new = &w.broken("b") - &known;
            new.retain(|why| !known.iter().any(|k| is_said(k, why)));
            assert_eq!(new, none(), "{seed}: {change}");
        }
        let mut read = w.lib.clone();
        let file = Prefab::from_ron(&done.content.to_ron()).unwrap();
        read.insert_prefab(&w.prefab, file);
        assert_eq!(read.prefabs, w.lib.prefabs, "{seed}: {change}");
        if change.what != Changed::Removed {
            let left = w.instance().changes();
            assert_eq!(left.len(), changes.len() - 1, "{seed}: {change}");
        }
    }
    let all = (given, refused, told);
    assert!(given > 350 && refused > 30 && told > 20, "{all:?}");
}

/// Does `told`, which names what is in any instance, say `why`, of one that is
/// among the parts of another?
fn is_said(told: &str, why: &str) -> bool {
    // (Without the path of the prefab it is in.)
    let bare = told.strip_prefix("in `").and_then(|t| t.split_once("`: "));
    let told = bare.map_or(told, |(_, told)| told);
    let mut ups = why.match_indices("/post").map(|(at, _)| &why[..at]);
    told.contains(why) || ups.any(|up| told.starts_with(&why.replace(&format!("{up}/"), "")))
}

fn none() -> BTreeSet<String> {
    BTreeSet::new()
}

/// The changes are all there is: one by one, in any order, they leave an
/// instance that says nothing, and together they are what it was. Given to
/// the prefab all at once they leave it the same.
#[test]
fn the_changes_of_an_instance_are_all_it_says() {
    let (mut given, mut kept) = (0, 0);
    for (seed, mut r, mut w) in worlds(3) {
        let whole = w.instance().clone();
        let mut left = whole.clone();
        let mut taken = PrefabInstance::new(&w.prefab);
        while !left.changes().is_empty() {
            let all = left.changes();
            let change = &all[r.below(all.len())];
            taken.overrides.push(left.take(change).unwrap());
            assert_eq!(left.changes().len(), all.len() - 1, "{seed}: {change}");
        }
        assert_eq!(left.overrides, [], "{seed}");
        let tree = |i: &PrefabInstance| sorted(&w.lib.expand(i).unwrap().0);
        assert_eq!(tree(&taken), tree(&whole), "{seed}");
        let (tree, scene, prefabs) = (w.tree(), w.scene.clone(), w.lib.prefabs.clone());
        let (known, stopped) = (w.broken("a"), [w.stops("a"), w.stops("b")]);
        match w.lib.apply_overrides_to_prefab(&mut w.scene, &A) {
            Ok(done) => {
                given += 1;
                assert_eq!((done.stale.len(), done.unfit.len()), (0, 0), "{seed}");
                // (What no override of a variant can name stays, and is told.)
                let left = w.instance().overrides.len();
                assert_eq!(left, done.kept.len(), "{seed}");
                assert!(left == 0 || w.twins, "{seed}: {:?}", done.kept);
                kept += usize::from(left > 0);
                assert_eq!(sorted(&w.tree()), sorted(&tree), "{seed}");
                assert_eq!(
                    (w.wrong(), w.broken("a")),
                    (vec![], known.clone()),
                    "{seed}"
                );
                assert!(left > 0 || w.broken("b") == known, "{seed}");
                for why in &w.stops("a") - &stopped[0] {
                    let said = done.breaks.iter().any(|b| is_said(b, &why));
                    assert!(
                        has(&tree, &w.prefab) && said,
                        "{seed}: {why}: {:?}",
                        done.breaks
                    );
                }
                for why in &w.stops("b") - &stopped[1] {
                    let said = done.breaks.iter().any(|b| b.starts_with(&why));
                    assert!(said, "{seed}: {why}: {:?}", done.breaks);
                }
            }
            Err(why) => {
                assert_eq!(w.scene, scene, "{seed}: {why}");
                assert_eq!(w.lib.prefabs, prefabs, "{seed}: {why}");
            }
        }
    }
    assert!(given > 300 && kept > 0, "{given}, {kept}");
}

/// Two copies made by hand of what an instance is, with names from one into
/// the other, become instances: every item is where it was, as it was, and
/// names the same. (What no override says is in the answer.)
#[test]
fn copies_that_become_instances_look_the_same() {
    /// The parts of `in/a` as entities of the scene under `in/{name}`.
    fn by_hand(e: &mut Entity, name: &str) {
        for f in e.blocks_mut().flat_map(|b| &mut b.fields) {
            f.value.each_ref_mut("", &mut |_, r| {
                if let Some(rest) = r.strip_prefix('.') {
                    *r = format!("in/{name}{rest}");
                }
            });
        }
        e.children.iter_mut().for_each(|c| by_hand(c, name));
    }
    let mut kept = 0;
    for (seed, mut r, mut w) in worlds(4) {
        if w.twins {
            continue;
        }
        let mut copies = Vec::new();
        for (i, name) in ["a", "b"].iter().enumerate() {
            let instance = w.scene.entities[0].children[i].clone();
            let mut e = w.lib.expand(instance.prefab.as_ref().unwrap()).unwrap().0;
            from_root(&mut e);
            by_hand(&mut e, name);
            e.name = name.to_string();
            let places = places(&e);
            let part = at(&mut e, &places[r.below(places.len())]);
            if let Some(b) = part.blocks_mut().next() {
                b.fields[1].value = r.to(&["in/a/u", "in/a", "in/b/w", "in/b"]);
            }
            copies.push(e);
        }
        w.scene.entities[0].children = copies;
        let guard = w.scene.entities[1].blocks_mut().next().unwrap();
        guard.fields[0].value = PropValue::Entity("in/a/u".into());
        // What there is to see and to name, wherever the parts' root is.
        let seen = |s: &Scene| {
            let r = resolve(s, &w.lib, 0.0);
            let mut all = Vec::new();
            for i in r.items {
                let mut i = i.clone();
                let empty = i.model.is_none() && i.collider.is_none() && i.light.is_none();
                let holder = ["in/a", "in/b", "in/a/post", "in/b/post"].contains(&&*i.name);
                if holder && empty && i.blocks().count() == 0 {
                    continue; // The entity an instance is.
                }
                (i.owner, i.from_prefab) = (Vec::new(), false);
                let text = format!("{i:?}");
                all.push(
                    text.replace("in/a/post", "in/a")
                        .replace("in/b/post", "in/b"),
                );
            }
            all.sort();
            (all, r.warnings.len())
        };
        let before = seen(&w.scene);
        let paths = [A.to_vec(), vec![0, 1]];
        let done = w.lib.replace_with(&mut w.scene, &paths, &w.prefab, true);
        let done = done.unwrap();
        if done.iter().all(|d| d.lost.is_empty()) {
            kept += 1;
            let after = seen(&w.scene);
            for (after, before) in after.0.iter().zip(&before.0) {
                assert_eq!(after, before, "{seed}");
            }
            assert_eq!(
                (after.0.len(), after.1),
                (before.0.len(), before.1),
                "{seed}"
            );
        }
    }
    assert!(kept > 450, "{kept}");
}

/// Changes that mean nothing among the others: all together, those are named
/// and in no file, and every instance has the rest.
#[test]
fn what_means_nothing_is_left_out_of_the_file() {
    let mut given = 0;
    for (seed, mut r, mut w) in worlds(5) {
        let root = w.lib.prefabs[&w.prefab].root.clone();
        let parts = parts(&root);
        let mut nonsense = Vec::new();
        for _ in 0..1 + r.below(3) {
            let target = &parts[r.below(parts.len())];
            let part = find_by_name_path_ref(&root, target).unwrap();
            let mut o = of(target);
            match r.below(5) {
                0 if part.light.is_none() => o.light = Some(Swap::Remove),
                1 if part.collider.is_none() => o.collider = Some(Swap::Remove),
                2 if part.model.is_none() => o.tint = Some([1, 1, 1, 255]),
                3 if part.blocks().next().is_some() => {
                    o.props = vec![field("none", PropValue::Bool(true))];
                }
                _ => (o.target, o.removed) = (String::new(), true),
            }
            o.visible = r.often(30).then(|| r.often(50));
            nonsense.push(o);
        }
        // (Before the others: what those say of the same things counts.)
        let own = w.scene.get_mut(&A).unwrap().prefab.as_mut().unwrap();
        own.overrides.splice(0..0, nonsense);
        let tree = w.tree();
        let Ok(done) = w.lib.apply_overrides_to_prefab(&mut w.scene, &A) else {
            continue;
        };
        assert!(done.kept.is_empty() || w.twins, "{seed}: {:?}", done.kept);
        given += usize::from(!done.unfit.is_empty());
        assert_eq!(sorted(&w.tree()), sorted(&tree), "{seed}");
        assert_eq!(w.wrong(), [""; 0], "{seed}");
    }
    assert!(given > 500, "{given}");
}

/// Rooms and doors: whatever goes in an instance and in whatever order it is
/// drawn then, each door joins the rooms it did, or the answer says that it
/// does not.
#[test]
fn doors_join_the_rooms_they_did() {
    /// Rooms of a few names, no two of one size, and doors among them.
    fn house(r: &mut Random, name: &str, depth: usize, size: &mut f32) -> Entity {
        let mut e = Entity::new(name);
        some_out(r, &mut e);
        *size += 1.0;
        if r.often(45) {
            e.vis = Some(VisComponent::Cell {
                size: [*size, 1.0, 1.0],
                groups: Vec::new(),
                exterior: false,
                environment: None,
            });
        }
        if r.often(20) {
            e.children.push(door(r, &format!("door{size}")));
        }
        if r.often(15) {
            e.prefab = Some(PrefabInstance::new("prefabs/small"));
        }
        if depth > 0 {
            for name in &["u", "w", "z"][r.below(3)..] {
                e.children.push(house(r, name, depth - 1, size));
            }
        }
        e
    }
    fn door(r: &mut Random, name: &str) -> Entity {
        let rooms = [
            "u",
            "w",
            "z",
            "a/u",
            "u/w",
            "a/w/z",
            "hall",
            "yard",
            "small/hall",
        ];
        let [a, b] = [0; 2].map(|_| r.pick(&rooms).to_string());
        let mut e = Entity::new(name);
        some_out(r, &mut e);
        let size = [1.0; 3];
        e.vis = Some(VisComponent::Portal {
            size,
            a,
            b,
            open: true,
            preload: 8.0,
            limit: 2.0,
            stand_in: false,
        });
        e
    }
    /// Now and then it is not there on a platform.
    fn some_out(r: &mut Random, e: &mut Entity) {
        let out = |r: &mut Random| {
            r.often(6).then(|| Variant {
                visible: Some(false),
                ..Variant::default()
            })
        };
        (e.platforms.pc, e.platforms.n64) = (out(r), out(r));
        e.platforms.n3ds_new = out(r);
    }
    fn room(name: &str, size: f32) -> Entity {
        let mut e = Entity::new(name);
        let size = [size, 1.0, 1.0];
        e.vis = Some(VisComponent::Cell {
            size,
            groups: Vec::new(),
            exterior: false,
            environment: None,
        });
        e
    }
    /// Each door, by its own name, with the sizes of its rooms.
    fn joined(s: &Scene, lib: &Library, on: Target) -> Vec<(String, Option<[f32; 2]>)> {
        let items = resolve_for(s, lib, 0.0, on).items;
        let rooms = items.iter().filter_map(|i| match i.vis {
            Some(VisVolume::Cell { half }) => Some(half.x),
            _ => None,
        });
        let rooms: Vec<f32> = rooms.collect();
        let doors = items.iter().filter(|i| i.name.contains("door"));
        let mut all: Vec<_> = doors
            .map(|i| {
                let to = match i.vis {
                    Some(VisVolume::Portal { a, b, .. }) => {
                        Some([rooms[a as usize], rooms[b as usize]])
                    }
                    _ => None,
                };
                (i.name.rsplit('/').next().unwrap().to_string(), to)
            })
            .collect();
        all.sort_by(|a, b| a.0.cmp(&b.0));
        all
    }
    let (mut doors, mut kept, mut stopped) = (0, 0, 0);
    for seed in 1..SEEDS {
        let mut r = Random::new(seed, 6);
        let mut lib = Library::default();
        let mut small = Entity::new("small");
        small.children = vec![room("hall", 500.0)];
        lib.insert_prefab("prefabs/small", Prefab::new(small));
        let mut a = house(&mut r, "a", 2, &mut 0.0);
        let mut post = a.clone();
        post.name = "post".into();
        for _ in 0..r.below(4) {
            // The copy is not quite the prefab: a part has something no
            // override says, is another room, is one of them's alone.
            let places = places(&post);
            let path = &places[r.below(places.len())];
            match r.below(4) {
                0 => at(&mut post, path).tags.push("tag".into()),
                1 if at(&mut post, path).vis.is_none() => {
                    at(&mut post, path).vis = room("", 300.0).vis;
                }
                2 | 3 => {
                    let Some((last, up)) = path.split_last() else {
                        continue;
                    };
                    let tree = if r.often(50) { &mut a } else { &mut post };
                    if places.len() > 1 && has_place(tree, path) {
                        at(tree, up).children.remove(*last);
                    }
                }
                _ => {}
            }
        }
        lib.insert_prefab(POST, Prefab::new(post));
        let mut gate = Entity::new("gate");
        gate.children = vec![door(&mut r, "doorgate")];
        lib.insert_prefab("prefabs/gate", Prefab::new(gate));
        let mut b = Entity::new("b");
        b.prefab = Some(PrefabInstance::new("prefabs/gate"));
        let mut s = Scene::new("s");
        let mut all = vec![
            a,
            house(&mut r, "c", 1, &mut 100.0),
            room("yard", 600.0),
            door(&mut r, "door"),
        ];
        all.extend(r.often(50).then_some(b));
        let first = r.below(all.len());
        all.rotate_left(first);
        let at = all.iter().position(|e| e.name == "a").unwrap();
        s.entities = all;
        let before = Target::EVERY.map(|on| joined(&s, &lib, on));
        let done = lib.replace_with(&mut s, &[vec![at]], POST, true).unwrap();
        for (on, before) in Target::EVERY.into_iter().zip(before) {
            let after = joined(&s, &lib, on);
            // (A part another platform draws differently goes whole.)
            assert_eq!(before.len(), after.len(), "{seed}");
            for ((name, was), (_, now)) in before.iter().zip(&after) {
                doors += usize::from(was.is_some());
                let here = |l: &str| match l.rsplit_once(" now (") {
                    Some((_, on_these)) => {
                        let these = on_these.trim_end_matches(')').split(", ");
                        these.into_iter().any(|t| t == on.label())
                    }
                    None => true,
                };
                let all = done[0].lost.iter();
                let said = all
                    .clone()
                    .any(|l| l.contains(&format!("{name}`")) && here(l));
                assert!(
                    was == now || was.is_none() || said,
                    "{seed}: {on:?} {name} {was:?} {now:?} {:?}",
                    done[0].lost
                );
                kept += usize::from(was.is_some() && was == now);
                // (The gate's names are in a file.)
                let ours = name != "doorgate" && was.is_some();
                stopped += usize::from(ours && now.is_none());
            }
        }
    }
    assert_eq!(stopped, 0, "no door finds none");
    assert!(doors > 1000 && kept * 100 > doors * 97, "{kept} of {doors}");
}

fn has_place(e: &Entity, path: &[usize]) -> bool {
    match path.split_first() {
        None => true,
        Some((i, rest)) => e.children.get(*i).is_some_and(|c| has_place(c, rest)),
    }
}

/// An instance is opened, and it and the entities beside it come, go, move and
/// are called something else before it is closed: whatever the answer, nobody
/// who was there is touched, and what is closed is the open one. (Or, when that
/// one is gone, one made since at its place with parts like its; a refusal
/// touches not even that.)
#[test]
fn nobody_else_is_closed_in_its_place() {
    let mut lib = Library::default();
    let mut post = Entity::new("post");
    post.children = vec![Entity::new("arm")];
    lib.insert_prefab(POST, Prefab::new(post.clone()));
    let (mut closed, mut refused, mut lost, mut taken) = (0, 0, 0, 0);
    for seed in 1..SEEDS {
        let mut r = Random::new(seed, 7);
        // Each is known by a child of its own.
        let one = |r: &mut Random, id: usize| {
            let mut e = Entity::new(r.pick(&["a", "a", "b", "c"]));
            e.children = vec![Entity::new(format!("id{id}"))];
            match r.below(4) {
                0 | 1 => e.prefab = Some(PrefabInstance::new(POST)),
                2 => e.children.push(post.clone()),
                _ => {}
            }
            e
        };
        let id = |e: &Entity| e.children.first().map(|c| c.name.clone());
        let mut s = Scene::new("s");
        s.entities = (0..1 + r.below(4)).map(|i| one(&mut r, i)).collect();
        let at = r.below(s.entities.len());
        s.entities[at].prefab = Some(PrefabInstance::new(POST));
        s.entities[at].children.truncate(1);
        let mut opened = lib.open_instance(&mut s, &[at]).unwrap();
        let open = id(&s.entities[at]);
        for n in 0..r.below(4) {
            let i = r.below(s.entities.len().max(1));
            let is_open = s.entities.get(i).is_some_and(|e| id(e) == open);
            match r.below(6) {
                0 if !s.entities.is_empty() => drop(s.entities.remove(i)),
                1 => {
                    let mut new = one(&mut r, 10 + n);
                    if r.often(30) {
                        new.name = "e".into();
                    }
                    s.entities.insert(i, new);
                }
                2 if !s.entities.is_empty() => s.entities.swap(0, i),
                // (Another one that takes its name is not told from it.)
                3 if is_open => s.entities[i].name = r.pick(&["b", "c", "d"]).into(),
                3 if i < s.entities.len() => s.entities[i].name = r.pick(&["f", "g"]).into(),
                4 if is_open => s.entities[i].children[1].children[0].visible = false,
                5 if is_open => s.entities[i].children[1].tags.push("no".into()),
                _ => {}
            }
        }
        let now = s.entities.iter().position(|e| id(e) == open);
        if let Some(now) = now.filter(|_| r.often(60)) {
            opened.path = vec![now];
        }
        let before = s.clone();
        let done = lib.close_instance(&mut s, &opened);
        let is_new = |e: &Entity| id(e).is_some_and(|id| id.len() > "id9".len());
        for (i, (was, new)) in before.entities.iter().zip(&s.entities).enumerate() {
            let in_place = done.is_ok() && now.is_none() && [i] == opened.path[..] && is_new(was);
            assert!(
                id(was) == open || was == new || in_place,
                "{seed}: {done:?}\n{was:?}\n{new:?}"
            );
        }
        match (done, now) {
            (Ok(_), Some(now)) => {
                assert!(s.entities[now].prefab.is_some(), "{seed}");
                closed += 1;
            }
            (Ok(_), None) => {
                // (It is what it was, as an instance.)
                let _ = lib.open_instance(&mut s, &opened.path).unwrap();
                assert_eq!(s, before, "{seed}");
                taken += 1;
            }
            (Err(_), None) => lost += 1,
            (Err(_), Some(_)) => refused += 1,
        }
    }
    let all = (closed, refused, lost, taken);
    assert!(
        closed > 300 && refused > 100 && lost > 50 && taken > 0,
        "{all:?}"
    );
}
