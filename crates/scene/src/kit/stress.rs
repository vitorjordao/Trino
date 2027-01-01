//! The assemblies that break kits, as one scene: every variant once, a closed
//! ring, a stack of three, every pair of corners and a stair on a 30 degree
//! slope. Deterministic: the same kit and parts give the same file.

use trino_core::Vec3;
use trino_core::math3d::{atan2, cos, sin, sqrt};

use super::geom::{Meshes, PartGeom, part_geom};
use super::place::{Placement, is_side, mate, placed};
use super::{Kit, Part};
use crate::{
    CameraComponent, ColliderComponent, Entity, Library, PrefabInstance, RampDirDef, Scene,
    ShapeDef, Target,
};

/// The slope the stair is built on, degrees.
const SLOPE: f32 = 30.0;

/// A scene and what it could not build.
#[derive(Clone, Debug)]
pub struct Stress {
    pub scene: Scene,
    /// The cameras of the assemblies, in order: one picture each.
    pub views: Vec<String>,
    pub notes: Vec<String>,
}

#[derive(Clone, Copy)]
struct Variant<'k, 'g> {
    part: &'k Part,
    prefab: &'k str,
    geom: &'g PartGeom,
}

/// One part in an assembly, in the assembly's own space.
struct Piece<'k> {
    part: &'k Part,
    prefab: &'k str,
    at: Placement,
    min: Vec3,
    max: Vec3,
}

struct Assembly<'k> {
    name: &'static str,
    pieces: Vec<Piece<'k>>,
    /// A ramp collider the assembly stands on: size, place.
    ramp: Option<([f32; 3], [f32; 3])>,
}

impl<'k> Assembly<'k> {
    fn new(name: &'static str) -> Self {
        Assembly {
            name,
            pieces: Vec::new(),
            ramp: None,
        }
    }

    fn add(&mut self, v: &Variant<'k, '_>, at: Placement) -> PartGeom {
        let g = placed(v.geom, &at);
        self.pieces.push(Piece {
            part: v.part,
            prefab: v.prefab,
            at,
            min: g.min,
            max: g.max,
        });
        g
    }

    fn bounds(&self) -> (Vec3, Vec3) {
        let mut min = Vec3::new(f32::MAX, f32::MAX, f32::MAX);
        let mut max = Vec3::new(f32::MIN, f32::MIN, f32::MIN);
        for p in &self.pieces {
            min = Vec3::new(min.x.min(p.min.x), min.y.min(p.min.y), min.z.min(p.min.z));
            max = Vec3::new(max.x.max(p.max.x), max.y.max(p.max.y), max.z.max(p.max.z));
        }
        (min, max)
    }
}

/// The two side sockets of a part, as indices.
fn sides(g: &PartGeom) -> Vec<usize> {
    (0..g.sockets.len())
        .filter(|&i| is_side(&g.sockets[i]))
        .collect()
}

/// Do any two side sockets of a part face each other this way? (A wall may
/// have a third, on its face, and the markers come in no order of use.)
fn two_sides(g: &PartGeom, fits: impl Fn(f32) -> bool) -> bool {
    let s = sides(g);
    s.iter().enumerate().any(|(n, &i)| {
        s[n + 1..]
            .iter()
            .any(|&j| fits(g.sockets[i].facing.dot(g.sockets[j].facing)))
    })
}

/// A part that goes straight on: two side sockets facing apart.
fn is_straight(g: &PartGeom) -> bool {
    two_sides(g, |dot| dot < -0.99)
}

/// A part that turns: two side sockets at a right angle and none facing apart.
fn is_turn(g: &PartGeom) -> bool {
    !is_straight(g) && two_sides(g, |dot| dot.abs() < 0.01)
}

/// May a side of `a` meet a side of `b`?
fn neighbors(kit: &Kit, a: &Variant, b: &Variant) -> bool {
    sides(a.geom).into_iter().any(|i| {
        sides(b.geom).into_iter().any(|j| {
            let (sa, sb) = (&a.geom.sockets[i], &b.geom.sockets[j]);
            kit.may_join(a.part, &sa.kind, b.part, &sb.kind)
        })
    })
}

/// The y of the cross product of two level directions: which way `b` turns
/// from `a`.
fn turn_sign(a: Vec3, b: Vec3) -> f32 {
    a.z * b.x - a.x * b.z
}

/// Attach `next` to the open socket `open` (of a part of type `of`): the
/// placement and the socket left open. With `turn`, only a way of attaching
/// that turns that way.
fn attach<'k, 'g>(
    kit: &Kit,
    of: (&'k Part, &str),
    open: &super::geom::Socket,
    next: &Variant<'k, 'g>,
    turn: Option<f32>,
) -> Option<(Placement, super::geom::Socket)> {
    let side = sides(next.geom);
    for &i in &side {
        let entry = &next.geom.sockets[i];
        if !kit.may_join(of.0, of.1, next.part, &entry.kind) {
            continue;
        }
        let Some(at) = mate(open, entry) else {
            continue;
        };
        for &j in side.iter().filter(|&&j| j != i) {
            let exit = at.socket(&next.geom.sockets[j]);
            let sign = turn_sign(open.facing, exit.facing);
            let fits = match turn {
                Some(t) => sign * t > 0.5,
                None => sign.abs() < 0.5,
            };
            if fits {
                return Some((at, exit));
            }
        }
    }
    None
}

fn variants_row<'k>(kit: &Kit, all: &[Variant<'k, '_>]) -> Assembly<'k> {
    let mut a = Assembly::new("variants");
    let mut x = 0.0;
    let per_row = 6;
    let [fx, _, fz] = kit.footprint;
    let mut row_z = 0.0;
    for (i, v) in all.iter().enumerate() {
        if i > 0 && i % per_row == 0 {
            x = 0.0;
            row_z += 2.0 * fz + 2.0;
        }
        let w = fx * v.part.cells[0] as f32;
        a.add(v, Placement::at(Vec3::new(x + w / 2.0, 0.0, row_z)));
        x += w + 1.0;
    }
    a
}

/// Corners and walls back to the start.
fn ring<'k>(
    kit: &Kit,
    walls: &[Variant<'k, '_>],
    corners: &[Variant<'k, '_>],
    notes: &mut Vec<String>,
) -> Option<Assembly<'k>> {
    if walls.is_empty() || corners.is_empty() {
        notes.push("no ring: the kit needs a straight part and a corner part with sockets".into());
        return None;
    }
    // Walls on each side of the ring.
    const PER_SIDE: usize = 2;
    for first in corners {
        let side = sides(first.geom);
        'out: for &out in &side {
            let mut a = Assembly::new("ring");
            a.add(first, Placement::default());
            let mut open = first.geom.sockets[out].clone();
            let closing = first.geom.sockets[*side.iter().find(|&&i| i != out)?].clone();
            let mut of: (&Part, String) = (first.part, open.kind.clone());
            let turn = turn_sign(-closing.facing, open.facing).signum();
            let mut wall = 0;
            for corner in 0..4 {
                for _ in 0..PER_SIDE {
                    let v = &walls[wall % walls.len()];
                    wall += 1;
                    let Some((at, exit)) = attach(kit, (of.0, &of.1), &open, v, None) else {
                        continue 'out;
                    };
                    a.add(v, at);
                    of = (v.part, exit.kind.clone());
                    open = exit;
                }
                if corner == 3 {
                    break;
                }
                let v = &corners[(corner + 1) % corners.len()];
                let Some((at, exit)) = attach(kit, (of.0, &of.1), &open, v, Some(turn)) else {
                    continue 'out;
                };
                a.add(v, at);
                of = (v.part, exit.kind.clone());
                open = exit;
            }
            let gap = open.pos - closing.pos;
            let gap = sqrt(gap.dot(gap));
            if gap > super::TOL {
                notes.push(format!("the ring does not close: {gap:.2} m apart"));
            }
            return Some(a);
        }
    }
    notes.push("no ring: no joins lead a straight part and a corner part back round".into());
    None
}

fn stack<'k>(kit: &Kit, of: &[Variant<'k, '_>]) -> Assembly<'k> {
    let mut a = Assembly::new("stack");
    let mut open = None;
    let mut y = 0.0;
    for i in 0..3 {
        let v = &of[i % of.len()];
        let bottom = v
            .geom
            .sockets
            .iter()
            .find(|s| !is_side(s) && s.facing.y < 0.0);
        let at = match (&open, bottom) {
            (Some(top), Some(b)) => mate(top, b),
            _ => None,
        }
        .unwrap_or_else(|| Placement::at(Vec3::new(0.0, y, 0.0)));
        a.add(v, at);
        open = v
            .geom
            .sockets
            .iter()
            .find(|s| !is_side(s) && s.facing.y > 0.0)
            .map(|s| at.socket(s));
        y = at.at.y + kit.footprint[1] * v.part.cells[1] as f32;
    }
    a
}

fn corner_pairs<'k>(
    kit: &Kit,
    walls: &[Variant<'k, '_>],
    corners: &[Variant<'k, '_>],
    notes: &mut Vec<String>,
) -> Option<Assembly<'k>> {
    if corners.is_empty() {
        notes.push("no corner pairs: the kit has no corner part".into());
        return None;
    }
    let mut a = Assembly::new("corners");
    let [fx, _, fz] = kit.footprint;
    let mut n = 0;
    for i in 0..corners.len() {
        for j in i..corners.len() {
            let (x, z) = ((n % 3) as f32 * fx * 3.0, (n / 3) as f32 * fz * 3.0);
            n += 1;
            let here = Placement::at(Vec3::new(x, 0.0, z));
            let (one, two) = (&corners[i], &corners[j]);
            let first = a.add(one, here);
            let side = sides(&first);
            // Directly, else with a wall between.
            let direct = side.iter().find_map(|&s| {
                let open = &first.sockets[s];
                sides(two.geom).into_iter().find_map(|k| {
                    let entry = &two.geom.sockets[k];
                    kit.may_join(one.part, &open.kind, two.part, &entry.kind)
                        .then(|| mate(open, entry))
                        .flatten()
                })
            });
            if let Some(at) = direct {
                a.add(two, at);
                continue;
            }
            let via = side.iter().find_map(|&s| {
                let open = &first.sockets[s];
                walls.iter().find_map(|w| {
                    let (at, exit) = attach(kit, (one.part, &open.kind), open, w, None)?;
                    let (end, _) = sides(two.geom).into_iter().find_map(|k| {
                        let entry = &two.geom.sockets[k];
                        kit.may_join(w.part, &exit.kind, two.part, &entry.kind)
                            .then(|| mate(&exit, entry))
                            .flatten()
                            .map(|at| (at, ()))
                    })?;
                    Some((w, at, end))
                })
            });
            match via {
                Some((w, wall_at, end)) => {
                    a.add(w, wall_at);
                    a.add(two, end);
                }
                None => notes.push(format!(
                    "corners `{}` and `{}` meet neither directly nor through a straight part",
                    one.part.name, two.part.name
                )),
            }
        }
    }
    Some(a)
}

fn stair<'k>(
    kit: &Kit,
    stairs: &[Variant<'k, '_>],
    foundations: &[Variant<'k, '_>],
    notes: &mut Vec<String>,
) -> Option<Assembly<'k>> {
    let (of, what) = if stairs.is_empty() {
        notes.push("no stair part: the slope is built of foundations".into());
        (foundations, "foundation")
    } else {
        (stairs, "stair")
    };
    if of.is_empty() {
        notes.push("nothing to put on the slope: no stair and no foundation part".into());
        return None;
    }
    let mut a = Assembly::new("stair");
    const STEPS: usize = 4;
    let rad = SLOPE.to_radians();
    let tan = sin(rad) / cos(rad);
    let depth = kit.footprint[2] * of[0].part.cells[2] as f32;
    let width = kit.footprint[0] * of[0].part.cells[0] as f32;
    for i in 0..STEPS {
        let v = &of[i % of.len()];
        // The floor of each is at the ground's height at its lower edge.
        let y = i as f32 * depth * tan;
        let at = Placement::at(Vec3::new(0.0, y, i as f32 * depth));
        a.add(v, at);
        if what == "stair" && !foundations.is_empty() {
            a.add(&foundations[i % foundations.len()], at);
        }
    }
    let length = STEPS as f32 * depth;
    let rise = length * tan;
    a.ramp = Some((
        [width, rise, length],
        [0.0, rise / 2.0, length / 2.0 - depth / 2.0],
    ));
    Some(a)
}

/// A camera looking at the box from above and to one side.
fn camera(name: &str, min: Vec3, max: Vec3, at: Vec3) -> Entity {
    let center = (min + max) * 0.5 + at;
    let half = (max - min) * 0.5;
    let radius = sqrt(half.dot(half)).max(1.0);
    const FOV: f32 = 45.0;
    let half_fov = (FOV / 2.0).to_radians();
    let distance = radius / sin(half_fov) * 0.95;
    let dir = Vec3::new(0.55, 0.5, -0.67).normalized();
    let eye = center + dir * distance;
    let look = center - eye;
    let pitch = atan2(-look.y, sqrt(look.x * look.x + look.z * look.z)).to_degrees();
    let yaw = atan2(look.x, look.z).to_degrees();
    let mut e = Entity::new(name);
    e.transform.pos = [round(eye.x), round(eye.y), round(eye.z)];
    e.transform.rot = [round(pitch), round(yaw), 0.0];
    e.camera = Some(CameraComponent {
        fov: FOV,
        ..CameraComponent::default()
    });
    e
}

fn round(v: f32) -> f32 {
    (v * 1000.0).round() / 1000.0 + 0.0
}

/// The stress scene of `kit` on the PC's geometry. An error when a part
/// cannot be read at all.
pub fn stress<'m>(
    name: &str,
    kit: &Kit,
    lib: &Library,
    meshes: &Meshes<'m>,
) -> Result<Stress, String> {
    let mut geoms = Vec::new();
    for part in &kit.parts {
        for prefab in &part.prefabs {
            geoms.push((
                part,
                prefab.as_str(),
                part_geom(lib, prefab, Target::Pc, meshes)?,
            ));
        }
    }
    let all: Vec<Variant> = geoms
        .iter()
        .map(|(part, prefab, geom)| Variant { part, prefab, geom })
        .collect();
    let pick = |f: &dyn Fn(&Variant) -> bool| -> Vec<Variant> {
        all.iter().filter(|v| f(v)).copied().collect()
    };
    let corners = pick(&|v| is_turn(v.geom) && v.part.kind != "foundation");
    // The walls of the ring and the stack: what goes straight on and, where
    // the kit has corners, meets one (a floor tile goes on but is no wall).
    let walls = pick(&|v| {
        v.part.kind != "corner"
            && v.part.kind != "foundation"
            && is_straight(v.geom)
            && (corners.is_empty() || corners.iter().any(|c| neighbors(kit, c, v)))
    });
    let stairs = pick(&|v| v.part.kind == "stair");
    let foundations = pick(&|v| v.part.kind == "foundation");
    let mut notes = Vec::new();
    let mut made = vec![variants_row(kit, &all)];
    made.extend(ring(kit, &walls, &corners, &mut notes));
    let stacked = if walls.is_empty() { &all } else { &walls };
    made.push(stack(kit, stacked));
    made.extend(corner_pairs(kit, &walls, &corners, &mut notes));
    made.extend(stair(kit, &stairs, &foundations, &mut notes));

    let mut scene = Scene::new(format!("{name}-stress"));
    let mut views = Vec::new();
    // The assemblies one after another along x.
    let mut x = 0.0;
    let mut cameras = Vec::new();
    for a in &made {
        if a.pieces.is_empty() {
            continue;
        }
        let (min, max) = a.bounds();
        let at = Vec3::new(round(x - min.x), 0.0, 0.0);
        x += max.x - min.x + 3.0 * kit.footprint[0];
        let mut group = Entity::new(a.name);
        group.transform.pos = [at.x, at.y, at.z];
        let mut count = std::collections::BTreeMap::new();
        for p in &a.pieces {
            let n = count.entry(p.part.name.as_str()).or_insert(0);
            *n += 1;
            let mut e = Entity::new(format!("{}-{n}", p.part.name));
            e.transform.pos = [round(p.at.at.x), round(p.at.at.y), round(p.at.at.z)];
            e.transform.rot = [0.0, p.at.yaw_degrees(), 0.0];
            e.prefab = Some(PrefabInstance::new(p.prefab));
            group.children.push(e);
        }
        if let Some((size, pos)) = a.ramp {
            let mut e = Entity::new("slope");
            e.transform.pos = pos.map(round);
            e.collider = Some(ColliderComponent {
                shape: ShapeDef::Ramp {
                    size: size.map(round),
                    dir: RampDirDef::PosZ,
                },
                ..ColliderComponent::default()
            });
            group.children.push(e);
        }
        scene.entities.push(group);
        let view = format!("view-{}", a.name);
        cameras.push(camera(&view, min, max, at));
        views.push(view);
    }
    scene.entities.extend(cameras);
    // (An overview for the editor: from where every assembly is seen.)
    let (lo, hi) =
        made.iter()
            .filter(|a| !a.pieces.is_empty())
            .fold((0.0f32, 0.0f32), |(lo, hi), a| {
                let (min, max) = a.bounds();
                (lo.min(min.y), hi.max(max.z - min.z))
            });
    scene.environment.camera.target = [round(x / 2.0), round(lo), 0.0];
    scene.environment.camera.eye = [round(x / 2.0), round(x * 0.4 + hi), round(-x * 0.55 - hi)];
    scene.environment.camera.fov = 45.0;
    Ok(Stress {
        scene,
        views,
        notes,
    })
}
