//! What a drag can land on: the vertices and the surfaces of everything in
//! the scene that is not being dragged (vertex and surface snap).
//!
//! It is worked out when a drag asks for it and dropped when the drag ends:
//! a box in the world per entity ([`Targets::new`]), then for each place of
//! the mouse the boxes its ray goes through, nearest first, and the triangles
//! or the vertices of those alone. [`Work`] counts them, for the tests that
//! hold this on a big scene.
//!
//! An entity is its model's triangles as they are at rest; one with no model
//! is its collider. In the colliders-only view everything is its collider.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::rc::Rc;

use eframe::egui::{Pos2, Vec2};
use trino_core::physics::{Solid, raycast_solids};
use trino_core::render3d::Mesh;
use trino_core::{Aabb, Blend, Mat34, SpriteId, SubmeshSurface, Vec3};
use trino_scene::{DrawItem, Resolved};

use super::group;
use super::snap::Snap;
use super::turn::{self, M3, V3, apply, dot, transposed, v3, vec3};
use crate::gizmo::{Proj, inverse, translation};
use crate::project::{ModelAsset, Project};

/// How near the mouse a vertex takes the drag, screen pixels.
pub const VERTEX_PX: f32 = 16.0;
/// Two vertices this near to one another on screen are one place: the one
/// in front is meant.
const SAME_PX: f32 = 2.0;
/// Past this many vertices, what rests on a surface is its models' boxes.
const BODY_VERTICES: usize = 100_000;
/// How many vertices a place of the mouse looks for behind the surfaces, and
/// how many of them of one thing: half are those nearest the mouse, half
/// those nearest the eye.
const LOOKS: usize = 128;
const LOOKS_EACH: usize = 16;
/// Once there is a vertex, how many more are read for a nearer one.
const MORE_VERTICES: usize = 32_768;
/// How many triangles a ray skips at once.
const GROUP: usize = 32;
/// The ground counts this many times as far as the pivot, no farther: past
/// it a pixel is kilometres.
const FAR: f32 = 100.0;

/// What was looked at, since the editor started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Work {
    /// Entities a drag gathered ([`Targets::new`], [`Body::new`]).
    pub gathered: usize,
    /// Boxes held against the mouse's ray.
    pub boxes: usize,
    pub triangles: usize,
    pub vertices: usize,
    /// Vertices looked for behind the surfaces.
    pub looks: usize,
    /// Things the Shape tool gave dots ([`super::knobs`]).
    pub dotted: usize,
}

/// A mesh's points and triangles, read once.
struct Shape {
    points: Vec<Vec3>,
    /// Corners, and which way its vertex normals say it faces against the
    /// order of the corners: 1, -1, or 0 for one with no normals.
    tris: Vec<([u16; 3], i8)>,
    /// The box around each [`GROUP`] of them, in their order (which is a
    /// mesh's, one next to the other).
    groups: Vec<Aabb>,
    /// Its submeshes, or all of it as one.
    parts: Vec<Baked>,
}

/// A submesh as it was baked.
struct Baked {
    tris: Range<usize>,
    /// Every color it has is opaque.
    opaque: bool,
    texture: Option<SpriteId>,
}

/// How a mesh or a submesh is drawn, as far as something behind it shows
/// ([`trino_core::render3d::pc_translucent`]).
#[derive(Clone, Copy)]
struct Paint {
    /// Only its own colors and its texture can let something through.
    opaque: bool,
    /// Instead of the baked one.
    texture: Option<SpriteId>,
}

impl Paint {
    fn of(s: &SubmeshSurface, water: bool) -> Paint {
        Paint {
            opaque: !water && s.blend == Blend::Alpha && !s.flags.blend() && s.tint.a == 255,
            texture: s.texture,
        }
    }
}

/// Does the view draw it?
enum Drawn {
    /// A collider, in the view of models.
    No,
    /// A collider, in the view of those.
    Outline,
    /// All of it one way, or each submesh its own.
    Model(Paint, Vec<Paint>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Key {
    Model(u32),
    Collision(u32),
}

/// The meshes read so far, for the asset generation they were read from.
#[derive(Default)]
pub struct Shapes {
    generation: u64,
    read: HashMap<Key, Option<Rc<Shape>>>,
    /// The textures looked at: is every texel opaque?
    opaque: HashMap<u32, bool>,
}

impl Shapes {
    /// Forget them all: the drag is over.
    pub fn clear(&mut self) {
        self.read.clear();
        self.opaque.clear();
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.read.len()
    }

    fn get(&mut self, project: &Project, key: Key) -> Option<Rc<Shape>> {
        if self.generation != project.generation {
            self.generation = project.generation;
            self.clear();
        }
        self.read
            .entry(key)
            .or_insert_with(|| Shape::read(project, key).map(Rc::new))
            .clone()
    }

    fn texture_opaque(&mut self, project: &Project, id: SpriteId) -> bool {
        *self.opaque.entry(id.0).or_insert_with(|| {
            let sprite = project.sprites.values().find(|s| s.id == id.0);
            sprite.is_none_or(|s| s.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255))
        })
    }
}

impl Shape {
    fn new(points: Vec<Vec3>, tris: Vec<([u16; 3], i8)>) -> Shape {
        let around = |group: &[([u16; 3], i8)]| {
            let corners = group.iter().flat_map(|t| t.0);
            let boxes = corners
                .map(|i| points[usize::from(i)])
                .map(|p| Aabb::new(p, p));
            let all = boxes
                .reduce(|a, b| a.union(&b))
                .unwrap_or(Aabb::new(Vec3::ZERO, Vec3::ZERO));
            // (A flat one keeps a little depth, for a ray's last digits.)
            let half = all.half();
            let pad = half.x.max(half.y).max(half.z) * 1e-3;
            let pad = Vec3::new(pad, pad, pad);
            Aabb::new(all.min - pad, all.max + pad)
        };
        let groups = tris.chunks(GROUP).map(around).collect();
        let parts = vec![Baked {
            tris: 0..tris.len(),
            opaque: true,
            texture: None,
        }];
        Shape {
            points,
            tris,
            groups,
            parts,
        }
    }

    fn read(project: &Project, key: Key) -> Option<Shape> {
        match key {
            Key::Model(id) => {
                let model = project.model_by_id(trino_core::ModelId(id))?;
                let mesh = Mesh::from_tmdl(&model.tmdl).ok()?;
                let points: Vec<Vec3> = (0..mesh.vertex_count).map(|i| mesh.position(i)).collect();
                let tris = (0..mesh.index_count / 3)
                    .map(|t| {
                        let tri = [0, 1, 2].map(|c| mesh.index(t * 3 + c));
                        let [a, b, c] = tri.map(|i| points[usize::from(i)]);
                        let says = tri
                            .iter()
                            .fold(Vec3::ZERO, |n, &i| n + mesh.normal(usize::from(i)));
                        let faces = (b - a).cross(c - a).dot(says);
                        (tri, (faces > 0.0) as i8 - (faces < 0.0) as i8)
                    })
                    .collect();
                let mut shape = Shape::new(points, tris);
                let whole = &mut shape.parts[0];
                whole.opaque = mesh.opaque_colors();
                whole.texture = mesh.default_texture();
                if mesh.submesh_count() > 0 {
                    let parts = (0..mesh.submesh_count()).filter_map(|i| mesh.submesh(i));
                    let parts = parts.map(|s| {
                        let first = s.first_index as usize / 3;
                        Baked {
                            tris: first..first + s.index_count as usize / 3,
                            opaque: s.opaque,
                            texture: s.texture.or(mesh.default_texture()),
                        }
                    });
                    shape.parts = parts.collect();
                }
                Some(shape)
            }
            Key::Collision(id) => {
                let mesh = project.collision_mesh(id)?;
                Some(Shape::new(
                    (0..mesh.vertex_count()).map(|i| mesh.vertex(i)).collect(),
                    (0..mesh.triangle_count())
                        .map(|t| (mesh.tri(t), 0))
                        .collect(),
                ))
            }
        }
    }
}

#[derive(Clone, Copy)]
enum What {
    /// A mesh; its back faces show too.
    Mesh(Key, bool),
    /// A collider's box or wedge, and its box in its own space.
    Solid(Solid, Aabb),
}

struct Thing {
    /// In the world.
    bounds: Aabb,
    matrix: Mat34,
    what: What,
    drawn: Drawn,
}

type Models<'a> = HashMap<u32, &'a ModelAsset>;

fn models(project: &Project) -> Models<'_> {
    project.models.values().map(|m| (m.id, m)).collect()
}

fn corners(b: &Aabb) -> [Vec3; 8] {
    std::array::from_fn(|i| {
        let pick = |bit: usize, lo: f32, hi: f32| if i & bit == 0 { lo } else { hi };
        Vec3::new(
            pick(1, b.min.x, b.max.x),
            pick(2, b.min.y, b.max.y),
            pick(4, b.min.z, b.max.z),
        )
    })
}

impl Thing {
    fn of(models: &Models, item: &DrawItem, colliders: bool) -> Option<Thing> {
        let model = item.model.as_ref().filter(|_| !colliders);
        if let Some((id, _)) = model {
            let m = models.get(&id.0)?;
            let v = |p: [f32; 3]| Vec3::new(p[0], p[1], p[2]);
            let both = item.params.double_sided || item.surfaces.iter().any(|s| s.double_sided);
            let water = item.params.water.is_some();
            let paint = |s: &SubmeshSurface| Paint::of(s, water);
            return Some(Thing {
                drawn: Drawn::Model(
                    paint(&SubmeshSurface::of(&item.params)),
                    item.surfaces.iter().map(paint).collect(),
                ),
                bounds: Aabb::new(v(m.min), v(m.max)).transformed(&item.matrix),
                matrix: item.matrix,
                what: What::Mesh(Key::Model(id.0), both),
            });
        }
        // (A trigger is nothing to stand on.)
        let col = item.collider.filter(|c| !c.trigger)?;
        let what = match (col.shape, col.world_solid(&item.matrix)) {
            (trino_core::physics::Shape::Mesh { mesh, .. }, _) => {
                What::Mesh(Key::Collision(mesh), true)
            }
            (_, solid) => What::Solid(solid?, col.local_aabb()),
        };
        Some(Thing {
            drawn: if colliders { Drawn::Outline } else { Drawn::No },
            bounds: col.world_aabb(&item.matrix),
            matrix: item.matrix,
            what,
        })
    }

    /// Its vertices in the world, a solid's corners.
    fn vertices(&self, project: &Project, shapes: &mut Shapes) -> Vec<Vec3> {
        let points = |p: &[Vec3]| p.iter().map(|p| self.matrix.transform_point(*p)).collect();
        match self.what {
            What::Solid(_, own) => points(&corners(&own)),
            What::Mesh(key, _) => shapes
                .get(project, key)
                .map(|s| points(&s.points))
                .unwrap_or_default(),
        }
    }
}

impl Thing {
    /// Its vertices near the mouse, those nearest it first, and how many it
    /// has.
    fn near(
        &self,
        project: &Project,
        shapes: &mut Shapes,
        proj: &Proj,
        mouse: Pos2,
    ) -> (Vec<Near>, usize) {
        // (A pixel more than asked: `Near` has the last word.)
        let within = proj.within(&self.matrix, mouse, VERTEX_PX + 1.0);
        let pick = |points: &[Vec3]| {
            let mut near: Vec<Near> = points
                .iter()
                .filter(|p| within(**p))
                .filter_map(|p| Near::of(proj, mouse, self.matrix.transform_point(*p)))
                .collect();
            near.sort_by(|a, b| a.px.total_cmp(&b.px));
            (near, points.len())
        };
        match self.what {
            What::Solid(_, own) => pick(&corners(&own)),
            What::Mesh(key, _) => shapes
                .get(project, key)
                .map(|s| pick(&s.points))
                .unwrap_or_default(),
        }
    }

    /// Where a ray (`dir` a unit vector) meets its surface, and the normal
    /// there, toward the ray's start.
    fn raycast(
        &self,
        project: &Project,
        shapes: &mut Shapes,
        from: Vec3,
        dir: Vec3,
        work: &mut Work,
    ) -> Option<(f32, Vec3)> {
        match self.what {
            // (From inside a solid it is all around: not a surface.)
            What::Solid(solid, _) => raycast_solids(from, dir, f32::MAX, u16::MAX, &[solid])
                .filter(|h| h.t > 0.0)
                .map(|h| (h.t, turn::unit(h.normal))),
            What::Mesh(key, both) => shapes
                .get(project, key)
                .and_then(|s| s.raycast(&self.matrix, from, dir, both, None, work)),
        }
    }

    /// How far a ray goes before something of it that the view draws opaque.
    fn covers(
        &self,
        project: &Project,
        shapes: &mut Shapes,
        from: Vec3,
        dir: Vec3,
        work: &mut Work,
    ) -> Option<f32> {
        let (all, each) = match &self.drawn {
            Drawn::No => return None,
            Drawn::Outline => {
                let hit = self.raycast(project, shapes, from, dir, work);
                return hit.map(|h| h.0);
            }
            Drawn::Model(all, each) => (all, each),
        };
        let What::Mesh(key, both) = self.what else {
            return None;
        };
        let shape = shapes.get(project, key)?;
        let parts = shape.parts.iter().enumerate().filter(|(i, part)| {
            let paint = each.get(*i).unwrap_or(all);
            let texture = paint.texture.or(part.texture);
            paint.opaque && part.opaque && texture.is_none_or(|t| shapes.texture_opaque(project, t))
        });
        let only: Vec<Range<usize>> = parts.map(|(_, p)| p.tris.clone()).collect();
        let hit = shape.raycast(&self.matrix, from, dir, both, Some(&only), work);
        hit.map(|h| h.0)
    }
}

/// A vertex near the mouse.
#[derive(Clone, Copy)]
struct Near {
    /// From the mouse, pixels.
    px: f32,
    depth: f32,
    at: Vec3,
}

impl Near {
    fn of(proj: &Proj, mouse: Pos2, at: Vec3) -> Option<Near> {
        let px = (proj.project(at)? - mouse).length();
        let depth = proj.depth(at);
        (px <= VERTEX_PX).then_some(Near { px, depth, at })
    }

    /// Is it meant rather than `other`: nearer the mouse, or in front of it
    /// at the same place?
    fn beats(&self, other: &Near) -> bool {
        self.px < other.px - SAME_PX || self.px <= other.px + SAME_PX && self.depth < other.depth
    }
}

/// Where a ray enters a box: 0 from inside it.
fn enters(from: Vec3, dir: Vec3, b: &Aabb, grow: f32) -> Option<f32> {
    let (from, dir) = ([from.x, from.y, from.z], [dir.x, dir.y, dir.z]);
    let (lo, hi) = ([b.min.x, b.min.y, b.min.z], [b.max.x, b.max.y, b.max.z]);
    let (mut near, mut far) = (0.0f32, f32::MAX);
    for i in 0..3 {
        let (lo, hi) = (lo[i] - grow, hi[i] + grow);
        if dir[i] == 0.0 {
            if from[i] < lo || from[i] > hi {
                return None;
            }
            continue;
        }
        let (a, b) = ((lo - from[i]) / dir[i], (hi - from[i]) / dir[i]);
        near = near.max(a.min(b));
        far = far.min(a.max(b));
    }
    (near <= far).then_some(near)
}

/// Where a ray meets a triangle's plane inside it.
fn meets(from: Vec3, dir: Vec3, [a, b, c]: [Vec3; 3]) -> Option<f32> {
    let (ab, ac) = (b - a, c - a);
    let p = dir.cross(ac);
    let det = ab.dot(p);
    if det == 0.0 {
        return None;
    }
    let s = from - a;
    let u = s.dot(p) / det;
    let q = s.cross(ab);
    let v = dir.dot(q) / det;
    let t = ac.dot(q) / det;
    (u >= 0.0 && v >= 0.0 && u + v <= 1.0 && t > 0.0).then_some(t)
}

/// Those of `things` whose box the mouse's ray goes through, nearest first.
/// `px` widens the ray to that many pixels.
fn along<'a>(
    things: &'a [Thing],
    proj: &Proj,
    mouse: Pos2,
    px: f32,
    work: &mut Work,
) -> Vec<(f32, &'a Thing)> {
    let (from, dir) = proj.ray(mouse);
    work.boxes += things.len();
    let mut met: Vec<(f32, &Thing)> = things
        .iter()
        .filter_map(|t| {
            // As wide as it is at the box's far side.
            let half = t.bounds.half();
            let deep = proj.depth(t.bounds.center()) + half.dot(half).sqrt();
            let grow = if px > 0.0 && deep > 0.0 {
                proj.world_per_px(from + proj.forward() * deep, px)
            } else {
                0.0
            };
            Some((enters(from, dir, &t.bounds, grow)?, t))
        })
        .collect();
    met.sort_by(|a, b| a.0.total_cmp(&b.0));
    met
}

/// The vertex of `things` nearest the mouse on screen, within [`VERTEX_PX`]:
/// of those at one place there, the one in front. One behind something that
/// is drawn opaque is not meant, unless everything is seen `through`.
///
/// Things are read nearest first, and what a place of the mouse costs has
/// its limits: [`LOOKS`], [`LOOKS_EACH`], [`MORE_VERTICES`].
fn vertex_of(
    things: &[Thing],
    project: &Project,
    shapes: &mut Shapes,
    proj: &Proj,
    mouse: Pos2,
    through: bool,
    work: &mut Work,
) -> Option<Vec3> {
    let met = along(things, proj, mouse, VERTEX_PX, work);
    let mut best: Option<Near> = None;
    let (mut looks, mut more) = (LOOKS, MORE_VERTICES);
    // What hid the last one often hides the next.
    let mut wall: Option<&Thing> = None;
    for (_, thing) in &met {
        if more == 0 || looks == 0 {
            break;
        }
        let (mut near, read) = thing.near(project, shapes, proj, mouse);
        work.vertices += read;
        if !through {
            // (A hard corner is a vertex for each of its faces.)
            let mut seen = HashSet::new();
            near.retain(|n| seen.insert([n.at.x, n.at.y, n.at.z].map(f32::to_bits)));
            if near.len() > LOOKS_EACH {
                near[LOOKS_EACH / 2..].sort_by(|a, b| a.depth.total_cmp(&b.depth));
            }
        }
        if best.is_some() {
            more = more.saturating_sub(read);
        }
        let mut each = LOOKS_EACH;
        for n in near {
            if best.is_some_and(|b| !n.beats(&b)) {
                continue;
            }
            if !through {
                if looks == 0 || each == 0 {
                    break;
                }
                (looks, each) = (looks - 1, each - 1);
                work.looks += 1;
                let hides = |t: &&Thing| hides(t, project, shapes, proj, n.at, work);
                // (Not those that begin beyond it: `met` goes by that.)
                let far = turn::len(turn::between(proj.eye, n.at)) as f32;
                let before = met.iter().take_while(|m| m.0 <= far).map(|m| m.1);
                if let Some(by) = wall.into_iter().chain(before).find(hides) {
                    wall = Some(by);
                    continue;
                }
            }
            best = Some(n);
        }
    }
    best.map(|b| b.at)
}

/// Is something opaque of `thing` between the eye and `at`?
fn hides(
    thing: &Thing,
    project: &Project,
    shapes: &mut Shapes,
    proj: &Proj,
    at: Vec3,
    work: &mut Work,
) -> bool {
    let way = at - proj.eye;
    let dir = turn::unit(way);
    // (Short of it by a pixel's worth: the faces it is on do not hide it.)
    let far = way.dot(dir) - proj.world_per_px(at, 1.0);
    enters(proj.eye, dir, &thing.bounds, 0.0).is_some_and(|t| t < far)
        && thing
            .covers(project, shapes, proj.eye, dir, work)
            .is_some_and(|t| t < far)
}

/// A place on a surface.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    pub at: Vec3,
    /// Out of the surface, toward the eye.
    pub normal: Vec3,
}

/// Everything a drag can land on.
pub struct Targets {
    things: Vec<Thing>,
}

impl Targets {
    /// All of `items` but those of the entities at `moving` and below them.
    pub fn new(
        items: &[DrawItem],
        project: &Project,
        moving: &[Vec<usize>],
        colliders: bool,
        work: &mut Work,
    ) -> Targets {
        let models = models(project);
        let moving: HashSet<&[usize]> = moving.iter().map(Vec::as_slice).collect();
        let still = |i: &&DrawItem| !(1..=i.owner.len()).any(|n| moving.contains(&i.owner[..n]));
        let things: Vec<Thing> = items
            .iter()
            .filter(still)
            .filter_map(|i| Thing::of(&models, i, colliders))
            .collect();
        work.gathered += items.len();
        Targets { things }
    }

    /// The surface under the mouse.
    pub fn surface(
        &self,
        project: &Project,
        shapes: &mut Shapes,
        proj: &Proj,
        mouse: Pos2,
        work: &mut Work,
    ) -> Option<Hit> {
        let (from, dir) = proj.ray(mouse);
        let mut best: Option<(f32, Vec3)> = None;
        for (enters, thing) in along(&self.things, proj, mouse, 0.0, work) {
            if best.is_some_and(|(t, _)| t <= enters) {
                break;
            }
            let hit = thing.raycast(project, shapes, from, dir, work);
            if let Some((t, n)) = hit
                && best.is_none_or(|(b, _)| t < b)
            {
                best = Some((t, n));
            }
        }
        best.map(|(t, normal)| Hit {
            at: from + dir * t,
            normal,
        })
    }

    /// The vertex under the mouse; one that is hidden only with everything
    /// seen `through`.
    pub fn vertex(
        &self,
        project: &Project,
        shapes: &mut Shapes,
        proj: &Proj,
        mouse: Pos2,
        through: bool,
        work: &mut Work,
    ) -> Option<Vec3> {
        vertex_of(&self.things, project, shapes, proj, mouse, through, work)
    }
}

impl Shape {
    /// The nearest face the ray meets from its front (of the triangles in
    /// `only`): how far, and its normal in the world.
    fn raycast(
        &self,
        world: &Mat34,
        from: Vec3,
        dir: Vec3,
        both: bool,
        only: Option<&[Range<usize>]>,
        work: &mut Work,
    ) -> Option<(f32, Vec3)> {
        let inv = inverse(world);
        // (Not made a unit vector again: `t` is the world's.)
        let (o, d) = (inv.transform_point(from), inv.transform_dir(dir));
        let mut best: Option<(f32, Vec3)> = None;
        for (g, (group, around)) in self.tris.chunks(GROUP).zip(&self.groups).enumerate() {
            let nearest = best.map_or(f32::MAX, |b| b.0);
            if enters(o, d, around, 0.0).is_none_or(|t| t >= nearest) {
                continue;
            }
            work.triangles += group.len();
            for (i, (tri, faces)) in group.iter().enumerate() {
                let i = g * GROUP + i;
                if only.is_some_and(|only| !only.iter().any(|r| r.contains(&i))) {
                    continue;
                }
                let tri = tri.map(|i| self.points[usize::from(i)]);
                let Some(t) = meets(o, d, tri) else { continue };
                if best.is_some_and(|(b, _)| t >= b) {
                    continue;
                }
                let n = (tri[1] - tri[0]).cross(tri[2] - tri[0]);
                let front = n.dot(d) * f32::from(*faces) <= 0.0;
                if front || both {
                    best = Some((t, n));
                }
            }
        }
        let (t, n) = best?;
        let n = turn::unit(world.transform_normal(n));
        Some((t, if n.dot(dir) > 0.0 { -n } else { n }))
    }
}

/// The entities being dragged, as one body: whose vertices a vertex drag
/// takes, whose middle the pivot can be, and what rests on a surface.
pub struct Body {
    things: Vec<Thing>,
    /// Where each selected entity is.
    origins: Vec<Vec3>,
}

impl Body {
    /// What is drawn in `all` of the entities at `paths` and below them.
    pub fn new(
        all: &Resolved,
        project: &Project,
        paths: &[Vec<usize>],
        colliders: bool,
        work: &mut Work,
    ) -> Body {
        let models = models(project);
        let selected: HashSet<&[usize]> = paths.iter().map(Vec::as_slice).collect();
        let mut body = Body {
            things: Vec::new(),
            origins: Vec::new(),
        };
        // (Each once, in the scene's order.)
        let mut from = 0;
        for path in trino_scene::clip::top_level(paths) {
            let part = all.under_from(from, &path);
            from = part.end;
            work.gathered += part.len();
            for item in &all.items[part] {
                if selected.contains(item.owner.as_slice()) && !item.from_prefab {
                    body.origins.push(translation(&item.matrix));
                }
                // (One with no collider is still as big as it is.)
                let thing = Thing::of(&models, item, colliders);
                let thing = thing.or_else(|| Thing::of(&models, item, false));
                body.things.extend(thing);
            }
        }
        body
    }

    /// The middle of the box around it all, the entities that draw nothing
    /// counting as the points they are at.
    pub fn center(&self) -> Option<Vec3> {
        let things = self.things.iter().map(|t| t.bounds);
        group::center(things.chain(self.origins.iter().map(|&p| Aabb::new(p, p))))
    }

    /// Its vertex under the mouse, a hidden one too: it is to be taken, not
    /// to be found.
    pub fn vertex(
        &self,
        project: &Project,
        shapes: &mut Shapes,
        proj: &Proj,
        mouse: Pos2,
        work: &mut Work,
    ) -> Option<Vec3> {
        // Where an entity is comes after its models' own vertices.
        vertex_of(&self.things, project, shapes, proj, mouse, true, work).or_else(|| {
            let origins = self.origins.iter();
            let near = origins.filter_map(|p| Near::of(proj, mouse, *p));
            let best = near.reduce(|a, b| if b.beats(&a) { b } else { a })?;
            Some(best.at)
        })
    }

    /// Its points around `pivot`: what [`rest`] rests.
    pub fn around(&self, project: &Project, shapes: &mut Shapes, pivot: Vec3) -> Vec<V3> {
        let mut points: Vec<V3> = Vec::new();
        for thing in &self.things {
            let mut own = thing.vertices(project, shapes);
            if points.len() + own.len() > BODY_VERTICES {
                own = corners(&thing.bounds).to_vec();
            }
            points.extend(own.into_iter().map(|p| turn::between(pivot, p)));
        }
        points
    }
}

/// The ground (y = 0) under the mouse: where there is nothing else.
pub fn ground(proj: &Proj, mouse: Pos2, pivot: Vec3) -> Option<Hit> {
    let at = proj.ground_point(mouse, 0.0)?;
    let (far, pivot) = (at - proj.eye, pivot - proj.eye);
    (far.dot(far) <= FAR * FAR * pivot.dot(pivot)).then_some(Hit {
        at,
        normal: Vec3::new(0.0, 1.0, 0.0),
    })
}

/// What puts a body on a surface: the turn it takes about its pivot, and
/// where the pivot goes.
///
/// The body touches the surface and is all on its outer side, the pivot over
/// `hit`. `body` is around its pivot; with `up` (a direction that turns
/// with it) it is turned so that points out of the surface. With snapping,
/// `active` (the active entity's place, from the pivot, and where it was) is
/// put on the steps along the two world axes most along the surface.
pub fn rest(
    hit: &Hit,
    body: &[V3],
    up: Option<Vec3>,
    snap: &Snap,
    active: (V3, Vec3),
) -> (M3, Vec3) {
    let by = up.map_or(turn::IDENTITY, |up| turn::from_to(up, hit.normal));
    let n = v3(hit.normal);
    // The lowest point: along the normal as the body sees it.
    let seen = apply(&transposed(&by), n);
    let low = body.iter().map(|p| dot(*p, seen)).fold(f64::MAX, f64::min);
    let low = if body.is_empty() { 0.0 } else { low };
    let at = v3(hit.at);
    let mut pivot: V3 = std::array::from_fn(|i| at[i] - n[i] * low);
    if snap.on {
        // The world axis nearest the normal takes up what the two others
        // move, so the pivot stays as far from the surface.
        let k = (0..3).fold(0, |k, i| if n[i].abs() > n[k].abs() { i } else { k });
        let axes = [0, 1, 2].map(|i| group::Frame::WORLD.axes[i]);
        let across = [axes[(k + 1) % 3], axes[(k + 2) % 3]];
        let from_pivot = apply(&by, active.0);
        let now: V3 = std::array::from_fn(|i| pivot[i] + from_pivot[i]);
        let to = v3(snap.position(active.1, vec3(now), &across));
        let mut rise = 0.0;
        for i in [(k + 1) % 3, (k + 2) % 3] {
            pivot[i] += to[i] - now[i];
            rise += (to[i] - now[i]) * n[i];
        }
        pivot[k] -= rise / n[k];
    }
    (by, vec3(pivot))
}

/// A cross where a drag lands, and the surface's normal.
pub fn mark(painter: &eframe::egui::Painter, proj: &Proj, at: Vec3, normal: Option<Vec3>) {
    use crate::theme::c;
    use eframe::egui::Stroke;
    let Some(p) = proj.project(at) else { return };
    let stroke = Stroke::new(1.5, c::ACCENT_TEXT);
    for d in [Vec2::new(5.0, 5.0), Vec2::new(5.0, -5.0)] {
        painter.line_segment([p - d, p + d], stroke);
    }
    let tip = normal.map(|n| at + n * proj.world_per_px(at, 32.0));
    if let Some(q) = tip.and_then(|t| proj.project(t)) {
        painter.line_segment([p, q], stroke);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The boxes around the groups only skip: a ray meets what it would have
    /// met with every triangle looked at.
    #[test]
    fn a_skipped_group_is_never_the_one_met() {
        // A bumpy sheet, 24 by 24: over a thousand triangles, some groups
        // flat on an axis.
        const N: usize = 24;
        let points: Vec<Vec3> = (0..=N * (N + 2))
            .map(|i| ((i % (N + 1)) as f32, (i / (N + 1)) as f32))
            .map(|(x, z)| Vec3::new(x, if z < 9.0 { 0.0 } else { (x * 1.7 + z).sin() }, z))
            .collect();
        let corner = |i: usize| i as u16;
        let tris: Vec<([u16; 3], i8)> = (0..N * N)
            .map(|i| i / N * (N + 1) + i % N)
            .flat_map(|i| [[i, i + N + 1, i + 1], [i + 1, i + N + 1, i + N + 2]])
            .map(|t| (t.map(corner), 0))
            .collect();
        let shape = Shape::new(points.clone(), tris.clone());
        let (mut met, mut work) = (0, Work::default());
        for i in 0..2000 {
            let at = |k: f32| (i as f32 * k).fract() * 24.0;
            let from = Vec3::new(at(0.618), 6.0, at(0.414));
            let to = Vec3::new(at(0.733), 0.0, at(0.279));
            // (One in four straight down: flat against two of the axes.)
            let dir = if i % 4 == 0 {
                Vec3::new(0.0, -1.0, 0.0)
            } else {
                turn::unit(to - from)
            };
            let hit = shape.raycast(&Mat34::IDENTITY, from, dir, true, None, &mut work);
            // One after another, with nothing skipped.
            let want = tris
                .iter()
                .filter_map(|t| meets(from, dir, t.0.map(|i| points[usize::from(i)])))
                .reduce(f32::min);
            assert_eq!(hit.map(|h| h.0), want, "{from:?} {dir:?}");
            met += usize::from(hit.is_some());
        }
        assert!(met > 1900, "{met}");
        assert!(work.triangles * 4 < 2000 * tris.len(), "{work:?}");
    }
}
