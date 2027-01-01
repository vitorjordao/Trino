//! What a reference means is kept by a rename and a move, or the edit is
//! refused (issue #357, ADR 0112), on scenes made from a seed: few names, so
//! that many are alike; entities hidden, under hidden ones, hidden or left out
//! on one platform; cells and portals; instances of a prefab with parts added
//! to them. The resolver says what each reference means, on every platform,
//! before and after. A failure names its seed, and the same seed is the same
//! scene everywhere.

use trino_core::VisVolume;
use trino_core::props::NO_NODE;
use trino_scene::clip::Refs;
use trino_scene::follow::{Reshape, plan};
use trino_scene::{
    Entity, Library, Override, PlatformVariants, Prefab, PrefabInstance, PropField, PropValue,
    PropsComponent, Resolved, Scene, Target, Variant, VisComponent, resolve_for,
};

const SEEDS: u64 = 12_000;

const PREFAB: &str = "prefabs/p";

/// The parts of the prefab, before what an instance adds.
const PARTS: usize = 2;

struct Random(u64);

impl Random {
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

    fn name(&mut self) -> String {
        ["a", "b", "c", "a", "b", "a/b"][self.below(6)].to_string()
    }
}

fn tagged(name: &str, tag: &str) -> Entity {
    let mut e = Entity::new(name);
    e.tags = vec![tag.to_string()];
    e
}

fn cell(e: &mut Entity) {
    e.vis = Some(VisComponent::Cell {
        size: [1.0; 3],
        groups: Vec::new(),
        exterior: false,
        environment: None,
    });
}

/// `b(a, c)`: `a` a cell, `c` left out on the N64.
fn lib() -> Library {
    let mut a = tagged("a", "p0");
    cell(&mut a);
    let mut c = tagged("c", "p1");
    c.platforms.n64 = Some(Variant {
        disabled: true,
        ..Default::default()
    });
    let mut root = tagged("b", "root");
    root.children = vec![a, c];
    let mut lib = Library::default();
    lib.insert_prefab(PREFAB.to_string(), Prefab::new(root));
    lib
}

/// Every index path of the scene.
fn paths(s: &Scene) -> Vec<Vec<usize>> {
    let mut all = Vec::new();
    s.walk(|p, _| all.push(p.to_vec()));
    all
}

/// An entity or a part, shown or not: its name path, what tells it from every
/// other, and whether it is a cell.
struct Named {
    name: String,
    id: String,
    cell: bool,
}

/// All of `s`, in the order of the tree: the parts of an instance before what
/// is under it.
fn every(s: &Scene, lib: &Library) -> Vec<Named> {
    fn visit(e: &Entity, above: &str, of: Option<&str>, lib: &Library, all: &mut Vec<Named>) {
        let tag = e.tags.first().cloned().unwrap_or_default();
        let id = match of {
            Some(owner) => format!("{owner}:{tag}"),
            None => tag.clone(),
        };
        let name = format!("{above}{}", e.name);
        let below = format!("{name}/");
        all.push(Named {
            name,
            id,
            cell: matches!(e.vis, Some(VisComponent::Cell { .. })),
        });
        if let Some(inst) = &e.prefab {
            let (root, _) = lib.expand(inst).unwrap();
            visit(&root, &below, of.or(Some(&tag)), lib, all);
        }
        for c in &e.children {
            visit(c, &below, of, lib, all);
        }
    }
    let mut all = Vec::new();
    for e in &s.entities {
        visit(e, "", None, lib, &mut all);
    }
    all
}

/// An entity known by its one tag.
fn entity(random: &mut Random, i: usize) -> Entity {
    let mut e = tagged(&random.name(), &format!("t{i}"));
    // (Some are solid: hidden by a variant, such a one is still there to be
    // named, issue #381.)
    if i % 2 == 0 {
        e.collider = Some(Default::default());
    }
    e.visible = !random.often(20);
    if random.often(20) {
        let mut v = Variant::default();
        match random.below(3) {
            0 => v.disabled = true,
            1 => v.visible = Some(false),
            _ => v.visible = Some(true),
        }
        let mut on = PlatformVariants::default();
        let of = [
            &mut on.pc,
            &mut on.n64,
            &mut on.n3ds,
            &mut on.web,
            &mut on.n64_expanded,
            &mut on.n3ds_new,
        ];
        *of.into_iter().nth(random.below(6)).unwrap() = Some(v);
        e.platforms = on;
    }
    if random.often(15) {
        let mut inst = PrefabInstance::new(PREFAB);
        let added = (0..random.below(3))
            .map(|k| tagged(&random.name(), &format!("x{i}-{k}")))
            .collect::<Vec<_>>();
        if !added.is_empty() {
            inst.overrides = vec![Override {
                added,
                ..Default::default()
            }];
        }
        e.prefab = Some(inst);
    } else if random.often(30) {
        cell(&mut e);
    }
    e
}

/// A few entities, a holder that refers to some of them, and portals.
fn world(random: &mut Random, lib: &Library) -> Scene {
    let mut s = Scene::new("t");
    for i in 0..2 + random.below(6) {
        let e = entity(random, i);
        let all = paths(&s);
        match random.often(55) && !all.is_empty() {
            true => {
                let parent = &all[random.below(all.len())];
                s.get_mut(parent).unwrap().children.push(e);
            }
            false => s.entities.push(e),
        }
    }
    let all = every(&s, lib);
    let refs: Vec<String> = (0..4)
        .map(|_| all[random.below(all.len())].name.clone())
        .collect();
    let mut holder = tagged("holder", "holder");
    let mut block = PropsComponent::new("lever");
    let value = PropValue::Entities(refs);
    block.fields = vec![PropField {
        key: "to".into(),
        value,
    }];
    holder.set_blocks(vec![block]);
    let cells: Vec<&str> = all.iter().filter(|n| n.cell).map(|n| &n.name[..]).collect();
    if !cells.is_empty() {
        let end = |random: &mut Random| {
            let cell = cells[random.below(cells.len())];
            let names: Vec<&str> = cell.split('/').collect();
            names[random.below(names.len())..].join("/")
        };
        holder.vis = Some(VisComponent::Portal {
            size: [1.0; 3],
            a: end(random),
            b: end(random),
            open: true,
            preload: 8.0,
            limit: 2.0,
            stand_in: false,
        });
    }
    s.entities.push(holder);
    s
}

/// The holder's references and then its portal's two cells, as it writes them.
fn said(s: &Scene) -> (Vec<String>, Vec<String>) {
    let path = paths(s)
        .into_iter()
        .find(|p| s.get(p).unwrap().name == "holder")
        .unwrap();
    let e = s.get(&path).unwrap();
    let fields = e.blocks().flat_map(|b| &b.fields);
    let refs = fields.flat_map(|f| f.value.refs()).cloned().collect();
    let cells = match &e.vis {
        Some(VisComponent::Portal { a, b, .. }) => vec![a.clone(), b.clone()],
        _ => Vec::new(),
    };
    (refs, cells)
}

fn ends_so(name: &str, end: &str) -> bool {
    name == end || name.ends_with(&format!("/{end}"))
}

/// The scene as the resolver has it on one platform, and what tells each of
/// its items from the others.
struct Drawn {
    resolved: Resolved,
    ids: Vec<String>,
}

impl Drawn {
    fn of(s: &Scene, lib: &Library, target: Target) -> Drawn {
        let resolved = resolve_for(s, lib, 0.0, target);
        let ids = resolved.items.iter().map(|item| {
            let owner = s.get(&item.owner).unwrap().tags.first().unwrap();
            match item.tags.first() {
                Some(tag) if tag != owner => format!("{owner}:{tag}"),
                _ => owner.clone(),
            }
        });
        let ids = ids.collect();
        Drawn { resolved, ids }
    }

    /// The items a reference could be to.
    fn named(&self, name: &str) -> Vec<usize> {
        let items = self.resolved.items.iter().enumerate();
        let named = items.filter(|(_, i)| i.name == name);
        named.map(|(at, _)| at).collect()
    }

    /// Is the entity `id` drawn here as a cell?
    fn is_cell(&self, id: &str) -> bool {
        let mut items = self.resolved.items.iter().zip(&self.ids);
        items.any(|(i, of)| of == id && matches!(i.vis, Some(VisVolume::Cell { .. })))
    }

    /// The cell a portal that says `end` takes: the first that ends so.
    fn first_cell(&self, end: &str) -> Option<usize> {
        let items = self.resolved.items.iter().enumerate();
        let cells = items.filter(|(_, i)| matches!(i.vis, Some(VisVolume::Cell { .. })));
        let ending = cells.filter(|(_, i)| ends_so(&i.name, end));
        ending.min_by_key(|(_, i)| i.cell).map(|(at, _)| at)
    }

    /// What each reference and portal cell of the holder means: the rule of
    /// this test, held against what the resolver itself linked.
    fn meaning(&self, s: &Scene) -> Vec<Option<String>> {
        let (refs, cells) = said(s);
        let id = |at: Option<usize>| at.map(|at| self.ids[at].clone());
        let by_ref = refs.iter().map(|r| {
            let named = self.named(r);
            id(Some(named).filter(|n| n.len() == 1).map(|n| n[0]))
        });
        let mut all: Vec<Option<String>> = by_ref.collect();
        all.extend(cells.iter().map(|end| id(self.first_cell(end))));

        let items = &self.resolved.items;
        let Some(holder) = items.iter().position(|i| i.name.ends_with("holder")) else {
            return all;
        };
        // The nodes are the exported items, in order.
        let nodes: Vec<usize> = (0..items.len()).filter(|&i| items[i].exported()).collect();
        let props = self.resolved.props.iter();
        let mine = props.filter(|p| nodes[p.node as usize] == holder);
        let linked: Vec<u32> = mine
            .flat_map(|p| &p.fields)
            .flat_map(|f| match &f.value {
                PropValue::Entities(nodes) => nodes.clone(),
                _ => Vec::new(),
            })
            .collect();
        assert_eq!(linked.len(), refs.len());
        let linked = linked.iter().map(|&node| {
            let at = (node != NO_NODE).then(|| nodes[node as usize]);
            id(at)
        });
        assert_eq!(linked.collect::<Vec<_>>(), all[..refs.len()], "the links");
        if let Some(VisVolume::Portal { a, b, .. }) = items[holder].vis {
            let cell = |index: u8| {
                let is = |i: &usize| {
                    matches!(items[*i].vis, Some(VisVolume::Cell { .. })) && items[*i].cell == index
                };
                id((0..items.len()).find(is))
            };
            assert_eq!([cell(a), cell(b)], all[refs.len()..], "the portal");
        }
        all
    }
}

/// What a reference means on some platform, or, meaning nothing on all, the
/// only one there is of what it says, shown or not: all it may come to mean.
fn may_mean(before: &Scene, lib: &Library, drawn: &[Drawn]) -> Vec<Vec<String>> {
    let meanings: Vec<_> = drawn.iter().map(|d| d.meaning(before)).collect();
    let (refs, cells) = said(before);
    let all = every(before, lib);
    (0..refs.len() + cells.len())
        .map(|k| {
            let mut some: Vec<String> = meanings.iter().filter_map(|m| m[k].clone()).collect();
            if some.is_empty() {
                let of: Vec<&Named> = match k.checked_sub(refs.len()) {
                    None => all.iter().filter(|n| n.name == refs[k]).collect(),
                    Some(end) => all
                        .iter()
                        .filter(|n| n.cell && ends_so(&n.name, &cells[end]))
                        .collect(),
                };
                // (A portal takes the first; a reference only the one there is.)
                if of.len() == 1 || k >= refs.len() {
                    some.extend(of.first().map(|n| n.id.clone()));
                }
            }
            some
        })
        .collect()
}

/// An edit that was done.
struct Done {
    after: Scene,
    /// The references it wrote.
    written: usize,
    /// Was it of a part an instance adds?
    part: bool,
    what: String,
}

/// The edit of one seed. `None` when it was refused, or was no edit.
fn edit(random: &mut Random, before: &Scene, lib: &Library) -> Option<Done> {
    let all = paths(before);
    let mut after = before.clone();
    let path = all[random.below(all.len())].clone();
    let name = random.name();
    let second = all[random.below(all.len())].clone();
    let moved = match random.often(25) {
        true => vec![path.clone(), second],
        false => vec![path.clone()],
    };
    let parent = random
        .often(75)
        .then(|| all[random.below(all.len())].clone());
    let at = random.below(4);

    // A part added to an instance is renamed with the instance open.
    let added = |p: &&Vec<usize>| {
        let inst = before.get(p).unwrap().prefab.as_ref();
        inst.is_some_and(|i| i.overrides.iter().any(|o| !o.added.is_empty()))
    };
    let instances: Vec<&Vec<usize>> = all.iter().filter(added).collect();
    if !instances.is_empty() && random.often(35) {
        let instance = instances[random.below(instances.len())];
        let overrides = &before.get(instance).unwrap().prefab.as_ref()?.overrides;
        let k = random.below(overrides[0].added.len());
        let opened = lib.open_instance(&mut after, instance).unwrap();
        let part = [&instance[..], &[opened.at, PARTS + k]].concat();
        let reshape = Reshape::Rename {
            path: &part,
            name: &name,
        };
        let what = format!("{reshape:?}");
        let follow = plan(&after, reshape, Refs::Scene, lib).ok()?;
        follow.apply(&mut after);
        after.get_mut(&part).unwrap().name = name.clone();
        lib.close_instance(&mut after, &opened).ok()?;
        return Some(Done {
            after,
            written: follow.count(),
            part: true,
            what,
        });
    }

    let reshape = match random.below(2) {
        0 if before.get(&path).unwrap().name != "holder" => Reshape::Rename {
            path: &path,
            name: &name,
        },
        _ => Reshape::Move {
            paths: &moved,
            parent: parent.as_deref(),
            at,
        },
    };
    let what = format!("{reshape:?}");
    let follow = plan(before, reshape, Refs::Scene, lib).ok()?;
    follow.apply(&mut after);
    match reshape {
        Reshape::Rename { path, name } => after.get_mut(path).unwrap().name = name.into(),
        Reshape::Move { paths, parent, at } => _ = after.move_to(paths, parent, at)?,
    }
    Some(Done {
        after,
        written: follow.count(),
        part: false,
        what,
    })
}

#[test]
fn a_reference_means_the_same_entity_afterwards_or_the_edit_is_refused() {
    let lib = lib();
    let (mut done, mut refused, mut written, mut parts) = (0, 0, 0, 0);
    let mut failures = Vec::new();
    for seed in 1..SEEDS {
        let random = &mut Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let before = world(random, &lib);
        let Some(edit) = edit(random, &before, &lib) else {
            refused += 1;
            continue;
        };
        let Done { after, what, .. } = edit;
        done += 1;
        written += edit.written;
        parts += usize::from(edit.part);
        let draw = |s: &Scene| Target::EVERY.map(|t| Drawn::of(s, &lib, t));
        let (was_drawn, is_drawn) = (draw(&before), draw(&after));
        let may = may_mean(&before, &lib, &was_drawn);
        let (refs, cells) = said(&after);
        for (t, target) in Target::EVERY.iter().enumerate() {
            let was = was_drawn[t].meaning(&before);
            let drawn = &is_drawn[t];
            let is = drawn.meaning(&after);
            for (k, (was, is)) in was.iter().zip(&is).enumerate() {
                let kept = match (was, is) {
                    (Some(e), Some(now)) => e == now,
                    // (What the edit hides is named still, and nothing else is.
                    // A cell leaves with the look: a solid one that is hidden
                    // is still drawn, and is no cell, issue #381.)
                    (Some(e), None) => match k.checked_sub(refs.len()) {
                        None => drawn.named(&refs[k]).is_empty() && !drawn.ids.contains(e),
                        Some(end) => drawn.first_cell(&cells[end]).is_none() && !drawn.is_cell(e),
                    },
                    // (Nothing here, and something elsewhere: no stranger.)
                    (None, Some(now)) => may[k].is_empty() || may[k].contains(now),
                    (None, None) => true,
                };
                if !kept {
                    failures.push(format!(
                        "seed {seed}, {target:?}, reference {k}: {was:?} became {is:?} by {what}"
                    ));
                }
            }
        }
    }
    let shown = &failures[..failures.len().min(5)];
    assert!(
        failures.is_empty(),
        "{} failures: {shown:#?}",
        failures.len()
    );
    // (The test says nothing of a world where everything is refused.)
    assert!(
        done > refused * 2 && written > done / 4 && parts > 100,
        "{done} done, {refused} refused, {written} references written, {parts} of a part"
    );
}
