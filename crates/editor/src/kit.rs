//! The Kit tab's state and what it does to the scene (issue #370, ADR 0126):
//! the part picked, where it would go under the pointer (a socket it may join,
//! else the kit's grid), turning, variants and replacing by another part of
//! the same kind. The math is `trino_scene::kit`; the panel is
//! `panels/kit.rs`.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::Arc;

use eframe::egui;

use trino_core::{Mat34, ModelId, Vec3};
use trino_scene::clip::top_level;
use trino_scene::kit::geom::{PartGeom, part_geom};
use trino_scene::kit::place::{Placement, placed};
use trino_scene::kit::snap::{Snapped, Standing, snap_to};
use trino_scene::kit::{Kit, Part};
use trino_scene::{Entity, PrefabInstance, Target};

use crate::app::{App, Cmd};
use crate::kept::Content;
use crate::later::Later;
use crate::log::Level;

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
    /// Arrange › Loosen the selection.
    Loosen,
    Stop,
}

#[derive(Default)]
pub struct KitState {
    /// The kit the tab shows, by name.
    pub chosen: Option<String>,
    /// The part and variant picked: the next click in the Scene view puts it.
    pub armed: Option<(String, usize)>,
    /// Quarter turns asked for.
    pub turns: u8,
    /// Where the picked part would go.
    pub ghost: Option<Snapped>,
    /// The chosen kit's prefabs, each one's geometry in its own space, and
    /// the kit, library revision and bake they are of ([`read`]).
    geoms: HashMap<String, Result<Rc<PartGeom>, String>>,
    of: Option<Content>,
    job: Later<HashMap<String, Result<PartGeom, String>>>,
    /// The chosen kit's parts standing in the scene, and what they were read
    /// from.
    standing: Option<(Read, Rc<[Here]>)>,
}

/// What the standing parts were read from: the document and its revision, the
/// bake, the library's revision and the kit.
type Read = (u64, u64, u64, u64, String);

impl KitState {
    /// The kit's parts were read: a test waits for it.
    #[cfg(test)]
    pub fn ready(&self) -> bool {
        !self.geoms.is_empty()
    }

    pub fn disarm(&mut self) {
        self.armed = None;
        self.ghost = None;
        self.turns = 0;
    }
}

/// The names of the project's kits that load.
pub fn names(app: &App) -> Vec<String> {
    let all = app.lib.kits.keys();
    all.filter_map(|k| Some(k.strip_prefix("kits/")?.to_string()))
        .collect()
}

/// The chosen kit's name in the library (`kits/<name>`), the first one until
/// another is chosen.
pub fn chosen_key(app: &App) -> Option<String> {
    let named = app.kit.chosen.as_ref().map(|c| format!("kits/{c}"));
    named
        .filter(|k| app.lib.kits.contains_key(k))
        .or_else(|| app.lib.kits.keys().next().cloned())
}

/// The chosen kit.
pub fn chosen(app: &App) -> Option<&Kit> {
    app.lib.kits.get(&chosen_key(app)?)
}

/// The kits changed: nothing read from them is kept.
pub fn changed(app: &mut App) {
    app.kit.geoms.clear();
    app.kit.of = None;
    app.kit.standing = None;
    app.kit.ghost = None;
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
                // (What is under another one goes with it, and stays what it
                // was.)
                let paths = top_level(&replaceable(app, &part.name));
                if !paths.is_empty() {
                    // Now, not as a command of the next frame: the prefab and
                    // what each is a part of are one step of undo.
                    if let Err(e) = app.replace_with(&paths, &logical, true) {
                        app.log.toast(Level::Error, e);
                        return;
                    }
                    if let Some(kit) = chosen_key(app) {
                        for path in &paths {
                            if let Some(e) = app.doc.scene.get_mut(path) {
                                e.kit = Some(trino_scene::art::KitRef {
                                    kit: kit.clone(),
                                    part: part.name.clone(),
                                });
                            }
                        }
                    }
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
        KitCmd::Loosen => loosen(app),
        KitCmd::Stop => app.kit.disarm(),
    }
}

/// Arrange › Loosen: a seeded turn, offset and scale on the selected
/// entities, kept on each (`loosen`) so it can be done again or taken off.
/// The limits are what a part of its kit hides.
fn loosen(app: &mut App) {
    use trino_scene::kit::loosen::{Limits, held};
    let usual = Limits {
        turn: 2.0,
        offset: 0.03,
        scale: 0.02,
    };
    for path in app.doc.selection() {
        let Some(e) = app.doc.scene.get(&path) else {
            continue;
        };
        let hide = (e.kit.as_ref())
            .and_then(|k| app.lib.kits.get(&k.kit))
            .map(Kit::hide);
        let limits = match hide {
            Some(hide) => held(&usual, &trino_scene::kit::scene::corners(&app.lib, e), hide),
            None => usual,
        };
        // (Again: the next seed.)
        let seed = e.loosen.map_or(1, |l| l.seed.wrapping_add(1));
        if let Some(e) = app.doc.scene.get_mut(&path) {
            e.loosen = Some(trino_scene::art::LoosenDef {
                seed,
                turn: limits.turn,
                offset: limits.offset,
                scale: limits.scale,
            });
        }
    }
}

/// Take the selected entities' loosening off.
pub fn tighten(app: &mut App) {
    for path in app.doc.selection() {
        if let Some(e) = app.doc.scene.get_mut(&path)
            && e.loosen.is_some()
        {
            e.loosen = None;
        }
    }
}

/// The prefab of the picked part.
pub fn armed_prefab(app: &App) -> Option<(Part, String)> {
    let (name, variant) = app.kit.armed.as_ref()?;
    let part = chosen(app)?.part(name)?;
    let prefab = part.prefabs.get(*variant % part.prefabs.len())?;
    Some((part.clone(), prefab.clone()))
}

/// Read the chosen kit's prefabs from their bake, once per bake, library
/// revision and kit, on a thread of its own: their meshes are too much for a
/// frame. Until they come the ones before stay. Asked every frame.
pub fn read(app: &mut App, ctx: &egui::Context) {
    let Some(key) = chosen_key(app) else {
        return;
    };
    // (The kit stands where `Content` has the document's revision: the parts
    // are read from the library and the bake, whatever the document says.)
    let content = (
        u64::from(trino_core::asset_id(&key)),
        app.lib.rev(),
        app.project.generation,
    );
    let have = app.kit.of;
    let made = app.kit.job.frame(ctx, content, have, || {
        let lib = app.lib.clone();
        let prefabs: Vec<String> = (lib.kits.get(&key).into_iter())
            .flat_map(|k| k.parts.iter().flat_map(|p| p.prefabs.clone()))
            .collect();
        let models: HashMap<u32, Arc<Vec<u8>>> = (app.project.models.iter())
            .map(|(logical, m)| (trino_core::asset_id(logical), m.tmdl.clone()))
            .collect();
        move || {
            let meshes = |id: ModelId| models.get(&id.0).map(|m| m.as_slice());
            prefabs
                .into_iter()
                .map(|p| {
                    let geom = part_geom(&lib, &p, Target::Pc, &meshes);
                    (p, geom)
                })
                .collect::<HashMap<_, _>>()
        }
    });
    if let Some((of, geoms)) = made {
        app.kit.of = Some(of);
        app.kit.geoms = (geoms.into_iter())
            .map(|(p, g)| (p, g.map(Rc::new)))
            .collect();
        app.kit.standing = None;
        app.kit.ghost = None;
    }
}

/// `prefab`'s geometry in its own space, as [`read`] gave it.
fn geom(state: &KitState, prefab: &str) -> Result<Rc<PartGeom>, String> {
    let read = state.geoms.get(prefab).cloned();
    read.unwrap_or_else(|| Err(format!("{prefab} is not read yet")))
}

/// The turn and place of `m`, when it is a move and a turn about Y only.
fn upright(m: &Mat34) -> Option<Placement> {
    let y = [m.m[0][1], m.m[1][1], m.m[2][1]];
    // (A mirror is no turn: its sockets would be looked for on the wrong side.)
    let mirrored = m.m[0][0] * m.m[2][2] - m.m[0][2] * m.m[2][0] < 0.0;
    let length = |x: usize| (m.m[0][x].powi(2) + m.m[2][x].powi(2)).sqrt();
    let is = |a: f32, b: f32| (a - b).abs() < 1e-3;
    (!mirrored
        && is(y[0], 0.0)
        && is(y[1], 1.0)
        && is(y[2], 0.0)
        && is(length(0), 1.0)
        && is(length(2), 1.0))
    .then(|| Placement {
        cos: m.m[0][0],
        sin: m.m[0][2],
        at: Vec3::new(m.m[0][3], m.m[1][3], m.m[2][3]),
    })
}

/// Every instance of a part of `kit` in the scene: its part and prefab, and
/// where it stands.
fn parts_in<'a>(scene: &'a [Entity], kit: &'a Kit) -> Vec<(&'a Part, &'a str, Placement)> {
    fn walk<'a>(
        list: &'a [Entity],
        kit: &'a Kit,
        parent: &Mat34,
        out: &mut Vec<(&'a Part, &'a str, Placement)>,
    ) {
        for e in list {
            let world = parent.mul(&e.transform.matrix());
            if let Some(p) = &e.prefab
                && let Some(part) = kit.part_of(&p.path)
                && let Some(at) = upright(&world)
            {
                out.push((part, p.path.as_str(), at));
            }
            walk(&e.children, kit, &world, out);
        }
    }
    let mut out = Vec::new();
    walk(scene, kit, &Mat34::IDENTITY, &mut out);
    out
}

/// A part of the scene: which of the kit's it is, where it stands, its
/// geometry in its own space and its box in the world.
struct Here {
    part: usize,
    geom: Rc<PartGeom>,
    at: Placement,
    min: Vec3,
    max: Vec3,
}

/// The chosen kit's parts standing in the scene. The whole scene is walked
/// once per change of it, not on every move of the pointer.
fn here(app: &mut App, kit: &Kit) -> Rc<[Here]> {
    // (A part placed a moment ago is part of the scene.)
    app.doc.sync();
    let read: Read = (
        app.doc.id(),
        app.doc.rev(),
        app.project.generation,
        app.lib.rev(),
        chosen_key(app).unwrap_or_default(),
    );
    if let Some((of, standing)) = &app.kit.standing
        && *of == read
    {
        return standing.clone();
    }
    let mut out = Vec::new();
    for (part, prefab, at) in parts_in(&app.doc.scene.entities, kit) {
        let Some(part) = kit.parts.iter().position(|p| p.name == part.name) else {
            continue;
        };
        if let Ok(geom) = geom(&app.kit, prefab) {
            let (min, max) = around(&geom, &at);
            out.push(Here {
                part,
                geom,
                at,
                min,
                max,
            });
        }
    }
    let standing: Rc<[Here]> = out.into();
    app.kit.standing = Some((read, standing.clone()));
    standing
}

/// The box of `geom`'s box where `at` puts it.
fn around(geom: &PartGeom, at: &Placement) -> (Vec3, Vec3) {
    let mut min = Vec3::new(f32::MAX, f32::MAX, f32::MAX);
    let mut max = Vec3::new(f32::MIN, f32::MIN, f32::MIN);
    for x in [geom.min.x, geom.max.x] {
        for y in [geom.min.y, geom.max.y] {
            for z in [geom.min.z, geom.max.z] {
                let v = at.point(Vec3::new(x, y, z));
                min = Vec3::new(min.x.min(v.x), min.y.min(v.y), min.z.min(v.z));
                max = Vec3::new(max.x.max(v.x), max.y.max(v.y), max.z.max(v.z));
            }
        }
    }
    (min, max)
}

/// Whether the ray meets the box before `best`.
fn crosses(from: Vec3, dir: Vec3, min: Vec3, max: Vec3, best: f32) -> bool {
    let (mut near, mut far) = (0.0f32, best);
    for (o, d, lo, hi) in [
        (from.x, dir.x, min.x, max.x),
        (from.y, dir.y, min.y, max.y),
        (from.z, dir.z, min.z, max.z),
    ] {
        if d.abs() < 1e-9 {
            if o < lo || o > hi {
                return false;
            }
            continue;
        }
        let (a, b) = ((lo - o) / d, (hi - o) / d);
        near = near.max(a.min(b));
        far = far.min(a.max(b));
    }
    near <= far
}

/// The nearest point of a ray on a standing part's faces: the ray is turned
/// into each part's own space, and only where it meets its box.
fn hit(here: &[Here], from: Vec3, dir: Vec3) -> Option<Vec3> {
    let mut best = f32::MAX;
    for h in here {
        let (cos, sin) = (h.at.cos, h.at.sin);
        let back = |d: Vec3| Vec3::new(cos * d.x - sin * d.z, d.y, sin * d.x + cos * d.z);
        let (o, d) = (back(from - h.at.at), back(dir));
        if !crosses(o, d, h.geom.min, h.geom.max, best) {
            continue;
        }
        for tri in &h.geom.tris {
            let [a, b, c] = tri.0;
            let (e1, e2) = (b - a, c - a);
            let p = d.cross(e2);
            let det = e1.dot(p);
            if det.abs() < 1e-9 {
                continue;
            }
            let s = o - a;
            let u = s.dot(p) / det;
            let q = s.cross(e1);
            let v = d.dot(q) / det;
            let t = e2.dot(q) / det;
            if u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 0.0 && t < best {
                best = t;
            }
        }
    }
    (best < f32::MAX).then(|| from + dir * best)
}

/// The parts that can matter to one placed at `pointer`: those within `reach`
/// of it, in the world. Only these are turned into the world.
fn near<'k>(kit: &'k Kit, here: &[Here], pointer: Vec3, reach: f32) -> Vec<Standing<'k>> {
    here.iter()
        .filter(|h| {
            let (min, max) = (h.min, h.max);
            let d = |v: f32, lo: f32, hi: f32| (lo - v).max(v - hi).max(0.0);
            let (x, y, z) = (
                d(pointer.x, min.x, max.x),
                d(pointer.y, min.y, max.y),
                d(pointer.z, min.z, max.z),
            );
            x * x + y * y + z * z <= reach * reach
        })
        .map(|h| Standing {
            part: &kit.parts[h.part],
            geom: placed(&h.geom, &h.at),
        })
        .collect()
}

/// Where the pointer's ray points: on a part, else on the ground.
fn pointed(here: &[Here], from: Vec3, dir: Vec3) -> Option<Vec3> {
    hit(here, from, dir).or_else(|| {
        (dir.y < -1e-4).then(|| {
            let mut p = from + dir * (-from.y / dir.y);
            p.y = 0.0;
            p
        })
    })
}

/// Where the picked part goes with the pointer at `pointer`, among `here`.
fn snapped(app: &mut App, kit: &Kit, here: &[Here], pointer: Vec3) -> Option<Snapped> {
    let (part, prefab) = armed_prefab(app)?;
    let local = geom(&app.kit, &prefab).ok()?;
    // (A part it can join touches it, and it reaches within a grid step of
    // the pointer.)
    let across = local.max - local.min;
    let reach = kit.snap + across.dot(across).sqrt() + 1.0;
    Some(snap_to(
        kit,
        &near(kit, here, pointer, reach),
        kit.part(&part.name)?,
        &local,
        pointer,
        app.kit.turns,
    ))
}

/// The point the pointer's ray finds, and where the picked part would go
/// there.
pub fn aim(app: &mut App, from: Vec3, dir: Vec3) -> (Option<Vec3>, Option<Snapped>) {
    let Some(kit) = chosen(app).cloned() else {
        return (None, None);
    };
    let here = here(app, &kit);
    let at = pointed(&here, from, dir);
    let snap = at.and_then(|at| snapped(app, &kit, &here, at));
    (at, snap)
}

/// The entity that puts the picked part at `pointer` (one undo step when the
/// app creates it).
pub fn entity_at(app: &mut App, pointer: Vec3) -> Option<Entity> {
    let (part, prefab) = armed_prefab(app)?;
    let chosen_kit = chosen(app)?.clone();
    let standing = here(app, &chosen_kit);
    let at = snapped(app, &chosen_kit, &standing, pointer)?.at;
    let round = |v: f32| (v * 1000.0).round() / 1000.0 + 0.0;
    let kit = chosen_key(app)?;
    let mut e = Entity::new(part.name.clone());
    e.prefab = Some(PrefabInstance::new(prefab));
    e.kit = Some(trino_scene::art::KitRef {
        kit,
        part: part.name.clone(),
    });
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
    let Ok(local) = geom(&app.kit, &prefab) else {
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

/// The selected instances of the chosen kit's parts. (Each is walked to from
/// the root: the tab asks on every frame, whatever the scene holds.)
fn selected(app: &App) -> Vec<(Vec<usize>, Part, String)> {
    let Some(kit) = chosen(app) else {
        return Vec::new();
    };
    let found = |path: Vec<usize>| {
        let mut list = &app.doc.scene.entities;
        let mut world = Mat34::IDENTITY;
        let mut entity = None;
        for &i in &path {
            let e = list.get(i)?;
            world = world.mul(&e.transform.matrix());
            list = &e.children;
            entity = Some(e);
        }
        let prefab = &entity?.prefab.as_ref()?.path;
        let part = kit.part_of(prefab)?;
        upright(&world)?;
        Some((path, part.clone(), prefab.clone()))
    };
    app.doc.selection().into_iter().filter_map(found).collect()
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
        .filter_map(|(path, part, prefab)| {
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
        .filter(|(_, p, _)| p.kind == kind)
        .map(|(path, ..)| path)
        .collect()
}
