//! What a reference means is kept by a rename and a move, or the edit is
//! refused (issue #357, ADR 0112), on scenes made from a seed: few names, so
//! that many are alike; entities hidden, under hidden ones, hidden or left out
//! on one platform; cells and portals. The resolver says what each reference
//! means, on every platform, before and after. A failure names its seed, and
//! the same seed is the same scene everywhere.

use trino_scene::clip::Refs;
use trino_scene::follow::{Reshape, plan};
use trino_scene::{
    Entity, Library, PlatformVariants, PropField, PropValue, PropsComponent, Scene, Target,
    Variant, VisComponent, resolve_for,
};

const SEEDS: u64 = 40_000;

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

/// Every index path of the scene.
fn paths(s: &Scene) -> Vec<Vec<usize>> {
    let mut all = Vec::new();
    s.walk(|p, _| all.push(p.to_vec()));
    all
}

fn name_path(s: &Scene, path: &[usize]) -> String {
    let names = (1..=path.len()).map(|n| s.get(&path[..n]).unwrap().name.clone());
    names.collect::<Vec<_>>().join("/")
}

/// An entity known by its one tag.
fn entity(random: &mut Random, i: usize) -> Entity {
    let mut e = Entity::new(random.name());
    e.tags = vec![format!("t{i}")];
    e.visible = !random.often(20);
    if random.often(15) {
        let mut v = Variant::default();
        match random.below(3) {
            0 => v.disabled = true,
            1 => v.visible = Some(false),
            _ => v.visible = Some(true),
        }
        e.platforms = PlatformVariants::default();
        match random.below(2) {
            0 => e.platforms.pc = Some(v),
            _ => e.platforms.n64 = Some(v),
        }
    }
    if random.often(30) {
        e.vis = Some(VisComponent::Cell {
            size: [1.0; 3],
            groups: Vec::new(),
        });
    }
    e
}

/// A few entities, a holder that refers to some of them, and portals.
fn world(random: &mut Random) -> Scene {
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
    let all = paths(&s);
    let some = |random: &mut Random| name_path(&s, &all[random.below(all.len())]);
    let refs: Vec<String> = (0..4).map(|_| some(random)).collect();
    let mut holder = Entity::new("holder");
    let mut block = PropsComponent::new("lever");
    let value = PropValue::Entities(refs);
    block.fields = vec![PropField {
        key: "to".into(),
        value,
    }];
    holder.set_blocks(vec![block]);
    let cells: Vec<String> = all
        .iter()
        .filter(|p| s.get(p).unwrap().vis.is_some())
        .map(|p| name_path(&s, p))
        .collect();
    if !cells.is_empty() {
        let end = |random: &mut Random| {
            let cell = &cells[random.below(cells.len())];
            let names: Vec<&str> = cell.split('/').collect();
            names[random.below(names.len())..].join("/")
        };
        holder.vis = Some(VisComponent::Portal {
            size: [1.0; 3],
            a: end(random),
            b: end(random),
        });
    }
    s.entities.push(holder);
    s
}

/// What each reference of the holder means on `target`: the tag of the entity
/// the resolver takes, or none. The portal's two cells after the references.
fn meaning(s: &Scene, lib: &Library, target: Target) -> Vec<Option<String>> {
    let resolved = resolve_for(s, lib, 0.0, target);
    let tag = |owner: &[usize]| s.get(owner).unwrap().tags.first().cloned();
    let holder = paths(s)
        .into_iter()
        .find(|p| s.get(p).unwrap().name == "holder")
        .unwrap();
    let e = s.get(&holder).unwrap();
    let refs = e.blocks().flat_map(|b| &b.fields);
    let refs = refs.flat_map(|f| f.value.refs());
    let mut all: Vec<Option<String>> = refs
        .map(|r| {
            let mut named = resolved.items.iter().filter(|i| i.name == *r);
            let one = named.next().filter(|_| named.next().is_none());
            one.and_then(|i| tag(&i.owner))
        })
        .collect();
    if let Some(VisComponent::Portal { a, b, .. }) = &e.vis {
        let mut cells: Vec<_> = resolved
            .items
            .iter()
            .filter(|i| matches!(i.vis, Some(trino_core::VisVolume::Cell { .. })))
            .collect();
        cells.sort_by_key(|i| i.cell);
        for r in [a, b] {
            let ends = format!("/{r}");
            let found = cells
                .iter()
                .find(|c| c.name == *r || c.name.ends_with(&ends));
            all.push(found.and_then(|i| tag(&i.owner)));
        }
    }
    all
}

/// Is the entity of `tag` shown on `target`?
fn shown(s: &Scene, lib: &Library, target: Target, tag: &str) -> bool {
    let resolved = resolve_for(s, lib, 0.0, target);
    let mut owners = resolved.items.iter().map(|i| &i.owner);
    owners.any(|o| s.get(o).unwrap().tags.first().is_some_and(|t| t == tag))
}

#[test]
fn a_reference_means_the_same_entity_afterwards_or_the_edit_is_refused() {
    let lib = Library::default();
    let (mut done, mut refused, mut written) = (0, 0, 0);
    let mut failures = Vec::new();
    for seed in 1..SEEDS {
        let random = &mut Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
        let before = world(random);
        let all = paths(&before);
        let mut after = before.clone();
        let edit = random.below(2);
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
        let reshape = match edit {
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
        let Ok(follow) = plan(&before, reshape, Refs::Scene, &lib) else {
            refused += 1;
            continue;
        };
        follow.apply(&mut after);
        match reshape {
            Reshape::Rename { path, name } => after.get_mut(path).unwrap().name = name.into(),
            Reshape::Move { paths, parent, at } => {
                if after.move_to(paths, parent, at).is_none() {
                    continue;
                }
            }
        }
        done += 1;
        written += follow.count();
        for target in [Target::Pc, Target::N64] {
            let was = meaning(&before, &lib, target);
            let is = meaning(&after, &lib, target);
            for (k, (was, is)) in was.iter().zip(&is).enumerate() {
                let Some(e) = was else { continue };
                // (What the edit hides is named still, and nothing else is.)
                let hidden = is.is_none() && !shown(&after, &lib, target, e);
                if is.as_ref() != Some(e) && !hidden {
                    failures.push(format!(
                        "seed {seed}, {target:?}, reference {k}: {e} became {is:?} by {what}"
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
        done > refused * 2 && written > done / 4,
        "{done} done, {refused} refused, {written} references written"
    );
}
