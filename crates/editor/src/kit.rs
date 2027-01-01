//! The Kit tab's state and what it does to the scene (issue #370, ADR 0126):
//! the part picked, where it would go under the pointer (a socket it may join,
//! else the kit's grid), turning, variants and replacing by another part of
//! the same kind. The math is `trino_scene::kit`; the panel is
//! `panels/kit.rs`.

use std::collections::HashMap;

use trino_core::{Mat34, ModelId, Vec3};
use trino_scene::kit::geom::{PartGeom, part_geom};
use trino_scene::kit::place::{Placement, placed};
use trino_scene::kit::snap::{Snapped, Standing, snap_to};
use trino_scene::kit::{self, Kit, Part};
use trino_scene::{Entity, PrefabInstance, Target};

use crate::app::{App, Cmd};

/// What the tab and its keys ask for.
#[derive(Clone, Debug, PartialEq)]
pub enum KitCmd {
    /// Pick this variant of a part.
    Arm(String, usize),
    /// Quarter turns of the picked part, or of the selected ones.
    Turn(i8),
    /// The next variant, of the picked part or of each selected one.
    Variant,
    /// The selected parts of its kind become the picked one.
    Replace,
    /// Put the picked part where the pointer is, in the world.
    Place(Vec3),
    Stop,
}

#[derive(Default)]
pub struct KitState {
    /// The chosen kit's file when it was read, and when it was last asked
    /// after.
    seen: Option<(Option<std::time::SystemTime>, f64)>,
    /// The kits of the project, by name.
    pub names: Vec<String>,
    /// The one the tab shows.
    pub chosen: Option<String>,
    pub loaded: Option<Result<Kit, String>>,
    /// The part and variant picked: the next click in the Scene view puts it.
    pub armed: Option<(String, usize)>,
    /// Quarter turns asked for.
    pub turns: u8,
    /// Where the picked part would go.
    pub ghost: Option<Snapped>,
    /// Each prefab's geometry in its own space, and the bake it is of.
    geoms: HashMap<String, Result<PartGeom, String>>,
    of: Option<(u64, u64)>,
}

impl KitState {
    pub fn disarm(&mut self) {
        self.armed = None;
        self.ghost = None;
        self.turns = 0;
    }
}

/// Read the kits again (the tab's Refresh, or a change on disk).
pub fn reload(app: &mut App) {
    let names: Vec<String> = kit::kit_files(&app.project.root)
        .into_iter()
        .map(|(n, _)| n)
        .collect();
    let chosen = app
        .kit
        .chosen
        .clone()
        .filter(|c| names.contains(c))
        .or_else(|| names.first().cloned());
    app.kit.loaded = chosen.as_ref().map(|name| {
        Kit::load(
            &app.project
                .root
                .join(kit::KITS_DIR)
                .join(format!("{name}{}", kit::KIT_EXT)),
        )
    });
    app.kit.names = names;
    app.kit.chosen = chosen;
    app.kit.geoms.clear();
    app.kit.of = None;
}

fn stamp(app: &App) -> Option<std::time::SystemTime> {
    let name = app.kit.chosen.as_ref()?;
    let file = app
        .project
        .root
        .join(kit::KITS_DIR)
        .join(format!("{name}{}", kit::KIT_EXT));
    std::fs::metadata(file).ok()?.modified().ok()
}

/// Read the kits on the tab's first frame, and again when the chosen file has
/// changed (looked at once a second at most).
pub fn follow(app: &mut App, now: f64) {
    match app.kit.seen {
        None => reload(app),
        Some((seen, checked)) => {
            if now - checked < 1.0 {
                return;
            }
            if stamp(app) != seen {
                reload(app);
            }
        }
    }
    app.kit.seen = Some((stamp(app), now));
}

pub fn apply(app: &mut App, cmd: KitCmd) {
    match cmd {
        KitCmd::Arm(part, variant) => {
            app.kit.armed = Some((part, variant));
            app.kit.ghost = None;
        }
        KitCmd::Turn(quarters) => turn(app, quarters),
        KitCmd::Variant => {
            for (path, logical) in next_variant(app) {
                app.cmds.push(Cmd::ReplaceWith {
                    paths: vec![path],
                    logical,
                    keep: true,
                });
            }
        }
        KitCmd::Replace => {
            if let Some((part, logical)) = armed_prefab(app) {
                let paths = replaceable(app, &part.name);
                if !paths.is_empty() {
                    app.cmds.push(Cmd::ReplaceWith {
                        paths,
                        logical,
                        keep: true,
                    });
                    app.kit.disarm();
                }
            }
        }
        KitCmd::Place(pointer) => {
            if let Some(entity) = entity_at(app, pointer) {
                app.cmds.push(Cmd::Create {
                    parent: None,
                    entity: Box::new(entity),
                });
            }
        }
        KitCmd::Stop => app.kit.disarm(),
    }
}

/// The chosen kit, when it loads.
pub fn chosen(app: &App) -> Option<&Kit> {
    app.kit.loaded.as_ref()?.as_ref().ok()
}

/// The prefab of the picked part.
pub fn armed_prefab(app: &App) -> Option<(Part, String)> {
    let (name, variant) = app.kit.armed.as_ref()?;
    let part = chosen(app)?.part(name)?;
    let prefab = part.prefabs.get(*variant % part.prefabs.len())?;
    Some((part.clone(), prefab.clone()))
}

/// `prefab`'s geometry in its own space.
fn geom(app: &mut App, prefab: &str) -> Result<PartGeom, String> {
    // (A new bake or an edited prefab makes it again.)
    let of = (app.project.generation, app.lib.rev());
    if app.kit.of != Some(of) {
        app.kit.geoms.clear();
        app.kit.of = Some(of);
    }
    if let Some(g) = app.kit.geoms.get(prefab) {
        return g.clone();
    }
    let models: HashMap<u32, &[u8]> = app
        .project
        .models
        .iter()
        .map(|(logical, m)| (trino_core::asset_id(logical), &m.tmdl[..]))
        .collect();
    let made = part_geom(&app.lib, prefab, Target::Pc, &|id: ModelId| {
        models.get(&id.0).copied()
    });
    app.kit.geoms.insert(prefab.to_string(), made.clone());
    made
}

/// The turn and place of `m`, when it is a move and a turn about Y only.
fn upright(m: &Mat34) -> Option<Placement> {
    let y = [m.m[0][1], m.m[1][1], m.m[2][1]];
    let length = |x: usize| (m.m[0][x].powi(2) + m.m[2][x].powi(2)).sqrt();
    let is = |a: f32, b: f32| (a - b).abs() < 1e-3;
    (is(y[0], 0.0) && is(y[1], 1.0) && is(y[2], 0.0) && is(length(0), 1.0) && is(length(2), 1.0))
        .then(|| Placement {
            cos: m.m[0][0],
            sin: m.m[0][2],
            at: Vec3::new(m.m[0][3], m.m[1][3], m.m[2][3]),
        })
}

/// Every instance of a part of `kit` in the scene: its place in the tree, its
/// part and prefab, and where it stands.
pub fn parts_in(scene: &[Entity], kit: &Kit) -> Vec<(Vec<usize>, Part, String, Placement)> {
    fn walk(
        list: &[Entity],
        kit: &Kit,
        parent: &Mat34,
        path: &mut Vec<usize>,
        out: &mut Vec<(Vec<usize>, Part, String, Placement)>,
    ) {
        for (i, e) in list.iter().enumerate() {
            path.push(i);
            let world = parent.mul(&e.transform.matrix());
            if let Some(p) = &e.prefab
                && let Some(part) = kit.part_of(&p.path)
                && let Some(at) = upright(&world)
            {
                out.push((path.clone(), part.clone(), p.path.clone(), at));
            }
            walk(&e.children, kit, &world, path, out);
            path.pop();
        }
    }
    let mut out = Vec::new();
    walk(scene, kit, &Mat34::IDENTITY, &mut Vec::new(), &mut out);
    out
}

/// The parts standing, with their geometry in the world.
fn standing<'k>(app: &mut App, kit: &'k Kit) -> Vec<Standing<'k>> {
    let all = parts_in(&app.doc.scene.entities, kit);
    let mut out = Vec::new();
    for (_, part, prefab, at) in all {
        let Some(part) = kit.part(&part.name) else {
            continue;
        };
        if let Ok(g) = geom(app, &prefab) {
            out.push(Standing {
                part,
                geom: placed(&g, &at),
            });
        }
    }
    out
}

/// The nearest point of a ray on a standing part's faces.
fn hit(standing: &[Standing], from: Vec3, dir: Vec3) -> Option<Vec3> {
    let mut best: Option<f32> = None;
    for tri in standing.iter().flat_map(|s| &s.geom.tris) {
        let [a, b, c] = tri.0;
        let (e1, e2) = (b - a, c - a);
        let p = dir.cross(e2);
        let det = e1.dot(p);
        if det.abs() < 1e-9 {
            continue;
        }
        let s = from - a;
        let u = s.dot(p) / det;
        let q = s.cross(e1);
        let v = dir.dot(q) / det;
        let t = e2.dot(q) / det;
        if u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 0.0 && best.is_none_or(|b| t < b) {
            best = Some(t);
        }
    }
    best.map(|t| from + dir * t)
}

/// Where the pointer's ray points: on a part, else on the ground.
pub fn pointed(app: &mut App, from: Vec3, dir: Vec3) -> Option<Vec3> {
    let kit = chosen(app)?.clone();
    let standing = standing(app, &kit);
    hit(&standing, from, dir).or_else(|| {
        (dir.y < -1e-4).then(|| {
            let mut p = from + dir * (-from.y / dir.y);
            p.y = 0.0;
            p
        })
    })
}

/// Where the picked part goes with the pointer at `pointer`.
pub fn snap(app: &mut App, pointer: Vec3) -> Option<Snapped> {
    let (part, prefab) = armed_prefab(app)?;
    let kit = chosen(app)?.clone();
    let local = geom(app, &prefab).ok()?;
    let standing = standing(app, &kit);
    let part = kit.part(&part.name)?;
    Some(snap_to(
        &kit,
        &standing,
        part,
        &local,
        pointer,
        app.kit.turns,
    ))
}

/// The entity that puts the picked part at `pointer` (one undo step when the
/// app creates it).
pub fn entity_at(app: &mut App, pointer: Vec3) -> Option<Entity> {
    let (part, prefab) = armed_prefab(app)?;
    let at = snap(app, pointer)?.at;
    let round = |v: f32| (v * 1000.0).round() / 1000.0 + 0.0;
    let mut e = Entity::new(part.name.clone());
    e.prefab = Some(PrefabInstance::new(prefab));
    e.transform.pos = [round(at.at.x), round(at.at.y), round(at.at.z)];
    e.transform.rot = [0.0, at.yaw_degrees(), 0.0];
    Some(e)
}

/// The edges of the picked part's box where it would go, and a mark at the
/// socket it joins: what the Scene view draws.
pub fn ghost_lines(app: &mut App) -> Vec<[Vec3; 2]> {
    let Some((_, prefab)) = armed_prefab(app) else {
        return Vec::new();
    };
    let Some(ghost) = app.kit.ghost else {
        return Vec::new();
    };
    let Ok(local) = geom(app, &prefab) else {
        return Vec::new();
    };
    let (a, b) = (local.min, local.max);
    let corner = |i: usize| {
        let pick = |bit: usize, lo: f32, hi: f32| if i & bit != 0 { hi } else { lo };
        ghost.at.point(Vec3::new(
            pick(1, a.x, b.x),
            pick(2, a.y, b.y),
            pick(4, a.z, b.z),
        ))
    };
    let mut lines = Vec::with_capacity(15);
    for i in 0..8 {
        for bit in [1, 2, 4] {
            if i & bit == 0 {
                lines.push([corner(i), corner(i | bit)]);
            }
        }
    }
    if let Some(s) = ghost.socket {
        let d = 0.2;
        for axis in [
            Vec3::new(d, 0.0, 0.0),
            Vec3::new(0.0, d, 0.0),
            Vec3::new(0.0, 0.0, d),
        ] {
            lines.push([s - axis, s + axis]);
        }
    }
    lines
}

/// The selected instances of the chosen kit's parts.
fn selected(app: &App) -> Vec<(Vec<usize>, Part, String, Placement)> {
    let Some(kit) = chosen(app) else {
        return Vec::new();
    };
    let sel = app.doc.selection();
    parts_in(&app.doc.scene.entities, kit)
        .into_iter()
        .filter(|(path, ..)| sel.contains(path))
        .collect()
}

/// Turn the picked part, or the selected ones, by `quarters`.
pub fn turn(app: &mut App, quarters: i8) {
    if app.kit.armed.is_some() {
        app.kit.turns = (app.kit.turns as i8 + quarters).rem_euclid(4) as u8;
        app.kit.ghost = None;
        return;
    }
    let paths: Vec<Vec<usize>> = selected(app).into_iter().map(|s| s.0).collect();
    for path in paths {
        if let Some(e) = app.doc.scene.get_mut(&path) {
            let mut yaw = e.transform.rot[1] + 90.0 * quarters as f32;
            if yaw > 180.0 {
                yaw -= 360.0;
            }
            if yaw <= -180.0 {
                yaw += 360.0;
            }
            e.transform.rot[1] = yaw;
            e.transform.quat = None;
        }
    }
}

/// The next variant: of the picked part, or of each selected one (its
/// overrides kept). Returns what to replace with what.
pub fn next_variant(app: &mut App) -> Vec<(Vec<usize>, String)> {
    if let Some((name, variant)) = app.kit.armed.clone() {
        let n = chosen(app)
            .and_then(|k| k.part(&name))
            .map_or(1, |p| p.prefabs.len());
        app.kit.armed = Some((name, (variant + 1) % n.max(1)));
        return Vec::new();
    }
    selected(app)
        .into_iter()
        .filter_map(|(path, part, prefab, _)| {
            let at = part.prefabs.iter().position(|p| *p == prefab)?;
            let next = part.prefabs.get((at + 1) % part.prefabs.len())?;
            (*next != prefab).then(|| (path, next.clone()))
        })
        .collect()
}

/// The selected parts that `part` can take the place of: those of its kind.
pub fn replaceable(app: &App, part: &str) -> Vec<Vec<usize>> {
    let Some(kind) = chosen(app)
        .and_then(|k| k.part(part))
        .map(|p| p.kind.clone())
    else {
        return Vec::new();
    };
    selected(app)
        .into_iter()
        .filter(|(_, p, ..)| p.kind == kind)
        .map(|(path, ..)| path)
        .collect()
}
