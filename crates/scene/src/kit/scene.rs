//! A kit in a scene (issue #370): what the resolve needs to expand a run and
//! to loosen a part, read from the library alone, without a mesh.

use std::sync::Arc;

use trino_core::path::PathShape;
use trino_core::physics::{
    Aabb, BoxTurn, MeshCollider, MeshInstance, Shape, Solid, box_turn, raycast_solids,
};
use trino_core::{Mat34, Vec3};

use crate::art::{LoosenDef, RunDef, RunGround};
use crate::kit::Kit;
use crate::kit::loosen::{Limits, held, seed_for};
use crate::run::{Expanded, Follow, RunInput, expand};
use crate::{DrawItem, Entity, Library, PrefabInstance, PropValue, v3};

/// The tag and the collision layer that say what a run stands on and a
/// foundation must reach.
pub const GROUND: &str = "ground";

/// Is this a piece of the ground: tagged [`GROUND`], or on the layer of that
/// name?
pub fn is_ground(lib: &Library, tags: &[String], layer: Option<u16>) -> bool {
    tags.iter().any(|t| t == GROUND) || (layer.is_some() && layer == lib.physics.bit(GROUND))
}

/// What stands for a scene's ground: the boxes and ramps of the ground's
/// colliders, and the triangles of its mesh colliders.
#[derive(Clone, Debug, Default)]
pub struct Ground {
    solids: Vec<Solid>,
    /// A matrix and the `TCOL` it places.
    meshes: Vec<(Mat34, Arc<[u8]>)>,
}

impl Ground {
    /// Nothing to stand on.
    pub fn is_empty(&self) -> bool {
        self.solids.is_empty() && self.meshes.is_empty()
    }
}

/// The ground of the items (not a run's own pieces). A mesh collider is part
/// of it when the library has its triangles ([`Library::collision`]).
pub fn ground_of(lib: &Library, items: &[DrawItem]) -> Ground {
    let mut out = Ground::default();
    let ground = items
        .iter()
        .filter(|i| i.art.as_ref().is_none_or(|a| a.run.is_none()))
        .filter(|i| is_ground(lib, &i.tags, i.collider.map(|c| c.layer)));
    for item in ground {
        let Some(c) = item.collider.filter(|c| !c.trigger) else {
            continue;
        };
        match c.shape {
            Shape::Mesh { mesh, .. } => {
                if let Some(tcol) = lib.collision.get(&mesh) {
                    out.meshes.push((item.matrix, tcol.clone()));
                }
            }
            _ => out.solids.extend(c.world_solid(&item.matrix)),
        }
    }
    out
}

/// The seed and limits `entity`, whose name path is `name`, is loosened with:
/// the limits cut so that two parts of its kit (or of the run it is a piece
/// of, `hide`) never come apart by more than they hide.
pub fn loosening(
    lib: &Library,
    entity: &Entity,
    name: &str,
    def: &LoosenDef,
    hide: Option<f32>,
) -> (u32, Limits) {
    let asked = asked(def);
    let own = entity.kit.as_ref().and_then(|k| lib.kits.get(&k.kit));
    let limits = match own.map(Kit::hide).or(hide) {
        Some(hide) if asked.is_valid() => held(&asked, &corners(lib, entity), hide),
        _ => asked,
    };
    (seed_for(def.seed, name), limits)
}

fn asked(def: &LoosenDef) -> Limits {
    Limits {
        turn: def.turn,
        offset: def.offset,
        scale: def.scale,
    }
}

/// The limits `entity`'s `loosen` is cut to, `None` while it is applied as
/// written. A run's are those its first segment holds.
pub fn loosen_cut(lib: &Library, entity: &Entity) -> Option<Limits> {
    let def = entity.loosen.as_ref()?;
    let cut = match &entity.run {
        Some(run) => {
            let kit = lib.kits.get(&run.kit)?;
            let segment = kit.run(&run.name)?.segments.first()?;
            let mut piece = Entity::new("segment");
            piece.prefab = Some(PrefabInstance::new(segment.clone()));
            loosening(lib, &piece, "", def, Some(kit.hide())).1
        }
        None => loosening(lib, entity, "", def, None).1,
    };
    (cut != asked(def)).then_some(cut)
}

/// A [`Ground`] with its meshes read, to be asked many points: a run asks
/// one for each of its pieces' corners.
pub struct Standing<'a> {
    solids: &'a [Solid],
    meshes: Vec<MeshInstance<'a>>,
    /// Above everything of it, `None` when it is empty.
    top: Option<f32>,
}

impl Ground {
    /// Read the meshes (a damaged one is no ground: its bake says why).
    pub fn standing(&self) -> Standing<'_> {
        let meshes: Vec<MeshInstance> = self
            .meshes
            .iter()
            .filter_map(|(at, tcol)| Some(MeshInstance::new(MeshCollider::parse(tcol).ok()?, *at)))
            .collect();
        let tops = self.solids.iter().map(|s| s.aabb.max.y);
        let top = tops
            .chain(meshes.iter().map(|m| m.bounds().max.y))
            .reduce(f32::max)
            .map(|y| y + 1.0);
        Standing {
            solids: &self.solids,
            meshes,
            top,
        }
    }
}

impl Standing<'_> {
    /// The top of the ground under `p`, if any is there.
    pub fn height(&self, p: Vec3) -> Option<f32> {
        let top = self.top?;
        let from = Vec3::new(p.x, top, p.z);
        let down = Vec3::new(0.0, -1.0, 0.0);
        let solid = raycast_solids(from, down, 1.0e5, u16::MAX, self.solids).map(|h| h.t);
        let mesh = self
            .meshes
            .iter()
            .filter_map(|m| m.raycast(from, down, 1.0e5));
        solid
            .into_iter()
            .chain(mesh.map(|h| h.t))
            .reduce(f32::min)
            .map(|t| top - t)
    }
}

/// The box of the models `entity` draws, in the space `parent` takes it to.
fn bounds_under(lib: &Library, entity: &Entity, parent: &Mat34, depth: u8, out: &mut Option<Aabb>) {
    let at = parent.mul(&entity.transform.matrix());
    if let Some((min, max)) = entity
        .model
        .as_ref()
        .and_then(|m| lib.model_bounds.get(&m.path))
    {
        let b = Aabb {
            min: v3(*min),
            max: v3(*max),
        }
        .transformed(&at);
        *out = Some(match out {
            Some(a) => Aabb {
                min: Vec3::new(
                    a.min.x.min(b.min.x),
                    a.min.y.min(b.min.y),
                    a.min.z.min(b.min.z),
                ),
                max: Vec3::new(
                    a.max.x.max(b.max.x),
                    a.max.y.max(b.max.y),
                    a.max.z.max(b.max.z),
                ),
            },
            None => b,
        });
    }
    if depth < 8 {
        if let Some(inst) = &entity.prefab {
            prefab_under(lib, inst, &at, depth + 1, out);
        }
        for child in &entity.children {
            bounds_under(lib, child, &at, depth + 1, out);
        }
    }
}

fn prefab_under(
    lib: &Library,
    inst: &PrefabInstance,
    parent: &Mat34,
    depth: u8,
    out: &mut Option<Aabb>,
) {
    if let Ok((root, _)) = lib.expand(inst) {
        bounds_under(lib, &root, parent, depth, out);
    }
}

/// The lowest point, in the world, of what the item `at` draws: itself and
/// the parts of the prefab under it, which follow it in the list with its
/// owner. None when no model's bounds are known. The items say it, so a part
/// placed inside another prefab is measured like one placed in the scene.
pub fn lowest_drawn(lib: &Library, items: &[DrawItem], at: usize) -> Option<f32> {
    let item = items.get(at)?;
    let below = format!("{}/", item.name);
    let under = items[at + 1..]
        .iter()
        .take_while(|u| u.owner == item.owner && u.name.starts_with(&below));
    std::iter::once(item)
        .chain(under)
        .filter_map(|u| {
            let (min, max) = lib.model_bounds.get(&u.model.as_ref()?.1)?;
            let b = Aabb {
                min: v3(*min),
                max: v3(*max),
            };
            Some(b.transformed(&u.matrix).min.y)
        })
        .reduce(f32::min)
}

/// How far past a run piece's face the world bounds of one of its boxes may
/// stand, meters. The character controller meets a turned box as its bounds
/// (ADR 0035 §17), so a piece heading diagonally is cut into shorter boxes.
const BOUNDS_EXCESS: f32 = 0.25;

/// The most boxes one run piece is cut into.
const MAX_BOXES: u32 = 8;

/// The boxes a run piece's collider becomes, each its matrix and half extents,
/// or None when `world`'s own is exact and near enough to its bounds.
///
/// A segment on a slope is sheared, and a sheared (or sheared and stretched)
/// box would collide as its world bounds: a wall heading at 45 degrees would be
/// as thick as it is long. So it becomes the box turned about Y that holds the
/// drawn one: the same footprint along the segment, and as tall as the segment
/// plus its rise. A turned box longer than [`BOUNDS_EXCESS`] allows is cut
/// along its length into equal ones, each with its own share of the rise.
pub fn run_boxes(world: &Mat34, offset: Vec3, half: Vec3) -> Option<Vec<(Mat34, Vec3)>> {
    let sheared = matches!(box_turn(world, half), BoxTurn::Tilted | BoxTurn::Sheared);
    let m = &world.m;
    let column = |c: usize| Vec3::new(m[0][c], m[1][c], m[2][c]);
    let flat = Vec3::new(m[0][0], 0.0, m[2][0]);
    let u = match flat.dot(flat) > 1e-12 {
        true => flat.normalized(),
        false => Vec3::new(1.0, 0.0, 0.0),
    };
    let up = Vec3::new(0.0, 1.0, 0.0);
    let v = Vec3::new(-u.z, 0.0, u.x);
    let reach = |axis: Vec3| {
        column(0).dot(axis).abs() * half.x
            + column(1).dot(axis).abs() * half.y
            + column(2).dot(axis).abs() * half.z
    };
    let whole = Vec3::new(reach(u), reach(up), reach(v));
    // The bounds of a box of half length `l` turned by `a` stand `l sin 2a`
    // past its faces.
    let excess = whole.x * 2.0 * (u.x * u.z).abs();
    let cuts = ((excess / BOUNDS_EXCESS).ceil() as u32).clamp(1, MAX_BOXES);
    if cuts == 1 && !sheared {
        return None;
    }
    let along = column(0) * half.x;
    let shorter = 1.0 - 1.0 / cuts as f32;
    let each = Vec3::new(
        whole.x - along.dot(u).abs() * shorter,
        whole.y - along.y.abs() * shorter,
        whole.z,
    );
    let c = world.transform_point(offset);
    let boxes = (0..cuts).map(|k| {
        let at = c + along * ((2 * k + 1) as f32 / cuts as f32 - 1.0);
        let upright = Mat34 {
            m: [
                [u.x, 0.0, v.x, at.x],
                [u.y, 1.0, v.y, at.y],
                [u.z, 0.0, v.z, at.z],
            ],
        };
        (upright, each)
    });
    Some(boxes.collect())
}

/// The eight corners of what `entity` draws, from its own origin, its scale
/// and turn applied: none when no model's bounds are known.
pub fn corners(lib: &Library, entity: &Entity) -> Vec<Vec3> {
    let mut own = entity.clone();
    own.transform.pos = [0.0; 3];
    let mut out = None;
    bounds_under(lib, &own, &Mat34::IDENTITY, 0, &mut out);
    let Some(b) = out else {
        return Vec::new();
    };
    (0..8)
        .map(|i| {
            let pick = |bit: usize, lo: f32, hi: f32| if i & bit != 0 { hi } else { lo };
            Vec3::new(
                pick(1, b.min.x, b.max.x),
                pick(2, b.min.y, b.max.y),
                pick(4, b.min.z, b.max.z),
            )
        })
        .collect()
}

/// The path the `Vec3s` prop `key` of `entity` draws in the world, as the
/// editor places it (ADR 0108): the schema's gizmo says whether it is closed,
/// smooth and scaled, and where it starts.
fn path(
    lib: &Library,
    entity: &Entity,
    key: &str,
    world: &Mat34,
) -> Option<(Vec<Vec3>, PathShape, bool)> {
    let (block, points) = entity.blocks().find_map(|b| {
        b.fields.iter().find_map(|f| match &f.value {
            PropValue::Vec3s(v) if f.key == key => Some((b, v)),
            _ => None,
        })
    })?;
    let gizmo = lib
        .props_schema
        .as_ref()
        .and_then(|s| s.kind(&block.kind))
        .and_then(|k| k.field(key))
        .and_then(|f| f.gizmo.as_ref());
    let mut frame = *world;
    if !gizmo.is_some_and(|g| g.scaled) {
        for k in 0..3 {
            let len = Vec3::new(frame.m[0][k], frame.m[1][k], frame.m[2][k]);
            let len = trino_core::math3d::sqrt(len.dot(len));
            if len > 0.0 {
                for row in &mut frame.m {
                    row[k] /= len;
                }
            }
        }
    }
    let offset = gizmo
        .and_then(|g| g.offset.as_ref())
        .and_then(|key| block.fields.iter().find(|f| f.key == *key))
        .and_then(|f| match f.value {
            PropValue::Vec3(p) => Some(v3(p)),
            _ => None,
        })
        .unwrap_or(Vec3::ZERO);
    let points = points
        .iter()
        .map(|&p| frame.transform_point(v3(p) + offset))
        .collect();
    let shape = match gizmo {
        Some(g) if g.smooth.of(&block.fields) => PathShape::Smooth,
        _ => PathShape::Straight,
    };
    let closed = gizmo.is_some_and(|g| g.closed.of(&block.fields));
    Some((points, shape, closed))
}

/// The pieces of `entity`'s run, in the world. `world` is the entity's own
/// matrix and `ground` what it may stand on. Err names what is missing.
pub fn run_pieces(
    lib: &Library,
    entity: &Entity,
    run: &RunDef,
    world: &Mat34,
    ground: &Ground,
) -> Result<Expanded, String> {
    let kit = lib
        .kits
        .get(&run.kit)
        .ok_or_else(|| format!("unknown kit `{}`", run.kit))?;
    let def = kit
        .run(&run.name)
        .ok_or_else(|| format!("kit `{}` has no run `{}`", run.kit, run.name))?;
    // (A prop that is not there is `art::problems`' to say.)
    let Some((points, shape, closed)) = path(lib, entity, &run.points, world) else {
        return Ok(Expanded::default());
    };
    // How thick a piece is along Z, by its model.
    let thickness = |prefab: &String| {
        let mut b = None;
        let inst = PrefabInstance::new(prefab);
        prefab_under(lib, &inst, &Mat34::IDENTITY, 0, &mut b);
        b.map(|b| b.max.z - b.min.z)
    };
    // The run's word, else the first segment's model. With neither (no model
    // of it is baked for this platform) the footprint's depth stands in, and
    // the corners of this platform differ from the others'.
    let measured = def
        .depth
        .or_else(|| def.segments.first().and_then(thickness));
    let depth = measured.unwrap_or(kit.footprint[2]);
    let cap_depth = def.cap.as_ref().and_then(thickness).unwrap_or(0.0);
    // The first point of the path with no ground under it.
    let missed = std::cell::Cell::new(None);
    let standing = ground.standing();
    let under = |p: Vec3| {
        let found = standing.height(p);
        if found.is_none() && missed.get().is_none() {
            missed.set(Some(p));
        }
        found
    };
    let follow = match run.ground {
        RunGround::None => Follow::Path,
        RunGround::Step => Follow::Step,
        RunGround::Slope => Follow::Slope,
    };
    let mut out = expand(&RunInput {
        points: &points,
        shape,
        closed,
        run: def,
        length: def.length.unwrap_or(kit.footprint[0]),
        depth,
        cap_depth,
        seed: run.seed,
        follow,
        ground: Some(&under),
    });
    if measured.is_none() && !out.pieces.is_empty() {
        out.problems.push(format!(
            "run `{}`: its first segment has no model bounds here, so its corners assume \
             {depth} m of thickness: give the run a `depth`",
            def.name
        ));
    }
    if follow != Follow::Path
        && let Some(p) = missed.get()
    {
        let what = match run.ground {
            RunGround::Step => "Step",
            _ => "Slope",
        };
        out.problems.push(format!(
            "run `{}`: `ground: {what}` but there is no ground under ({:.1}, {:.1}), so the \
             path's own height is used there: tag what it stands on `{GROUND}` (a mesh \
             collider needs its model's `collision` key)",
            def.name, p.x, p.z
        ));
    }
    Ok(out)
}
