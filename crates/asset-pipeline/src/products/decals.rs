//! Decals (issue #373, ADR 0129): a material projected on what is behind an
//! entity.
//!
//! The cut is pure: the triangles of the static receivers in the projector's
//! box, clipped against its six sides, placed with [`world::place`] as every
//! product places them. Every edge is cut from its inside vertex, so two
//! triangles that share an edge get the same points on it. No offset: the
//! mesh draws with [`DrawFlags::DECAL`].
//!
//! A decal the platform's variant says `Burn` makes no mesh: its texel at
//! each receiver vertex is multiplied into that receiver's colors, and the
//! masks stage writes the copy.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use trino_core::math3d::cos;
use trino_core::physics::Aabb;
use trino_core::{DrawFlags, Mat34, ModelId, SpriteId, Vec3};
use trino_scene::art::DecalDef;
use trino_scene::{DrawItem, Target};

use super::key::{self, Fnv};
use super::merge::root_name;
use super::world::{World, place};
use super::{
    Edit, GenModel, GenNode, Input, Kind, Problem, Products, StageReport, Stages, gen_name, proxy,
};
use crate::model::MeshData;

/// The most triangles one decal may cut.
pub const MOST_TRIS: usize = 256;
/// On the N64, whose decals are CPU draws (ADR 0066).
pub const MOST_TRIS_N64: usize = 64;
/// Points closer than this are one.
const WELD: f32 = 1.0 / 1024.0;

/// The new colors of the receivers a burned decal lands on, by item.
pub(crate) type Burns = BTreeMap<u32, Vec<[u8; 4]>>;

/// What one projector cuts out of the world.
#[derive(Clone, Debug, Default)]
pub struct Cut {
    /// Positions in the world.
    pub mesh: MeshData,
    /// Per triangle, the cell of the receiver it lies on.
    pub cells: Vec<u8>,
    /// Per triangle, the item of the receiver it lies on.
    pub receivers: Vec<u32>,
    /// The receivers that are not `static` it would lie on, ascending: they
    /// move away from under it, and nothing of them is cut.
    pub loose: Vec<u32>,
    /// Per triangle, the marched surface under it, where the decal can march
    /// it too ([`Under`], issue #366): its coordinates are `mesh.uv2`.
    pub under: Vec<Option<Under>>,
    /// The receivers it is cut from where their material marches a parallax
    /// the decal cannot follow: the mark lies on the flat face, over the
    /// relief.
    pub marched: Vec<u32>,
    /// The receivers it lies on that have levels of detail, ascending: it
    /// is cut from their full meshes.
    pub levelled: Vec<u32>,
}

impl Cut {
    pub fn tris(&self) -> usize {
        self.mesh.indices.len() / 3
    }
}

/// The march of a surface under a decal: its height map and its parallax
/// (depth in millimetres, steps, fade, flags).
pub type Under = (u32, u16, u8, [u16; 2], u8);

/// What of `surface` a decal on it marches too: a parallax over one height
/// map. The height of layers or of a palette is a blend the decal's draw does
/// not have.
fn marched_alike(surface: &trino_core::Surface) -> Option<Under> {
    let p = surface.parallax.filter(|p| p.depth_mm > 0)?;
    let height = surface.maps.height;
    (surface.layers.is_none() && surface.palette.is_none() && height != trino_core::NO_MAP)
        .then_some((height.0, p.depth_mm, p.steps, p.fade_dm, p.flags))
}

/// Whether a decal of `material` can march what is under it: lit, and with no
/// layers or palette of its own.
fn can_march(material: &trino_scene::MaterialDef) -> bool {
    let own = material.surface().unwrap_or(trino_core::Surface::NONE);
    own.layers.is_none()
        && own.palette.is_none()
        && material.shading != trino_scene::ShadingDef::Unlit
}

/// The most repeats of a marched surface's picture one triangle of a decal
/// spans: the CPU path's vertex holds sixteen from the whole repeat under the
/// triangle's least coordinate.
const SPAN: f32 = 15.0;

/// A receiver whose triangle under a decal spans more than this many
/// [`SPAN`]s is not marched: a repeat of its picture is far under a pixel.
const MOST_SPANS: f32 = 16.0;

/// Whether submesh `sub` of `item` is drawn blended. Decals that march are
/// drawn before everything blended, so such a receiver would cover its mark.
/// (A texture with a mask and no `alpha_cutoff` blends on the CPU path.)
fn see_through(
    req: &super::Request<'_>,
    world: &World<'_>,
    item: u32,
    sub: u8,
    seen: &mut BTreeMap<u32, bool>,
) -> bool {
    let (Some(it), Some(mesh)) = (world.resolved().items.get(item as usize), world.mesh(item))
    else {
        return false;
    };
    let sub = usize::from(sub);
    let params = it
        .surfaces
        .get(sub)
        .map_or(it.params, |s| s.over(&it.params));
    if params.tint.a < 255 || params.flags.blend() || params.blend != trino_core::Blend::Alpha {
        return true;
    }
    if it.alpha_cutoff.is_some() {
        return false;
    }
    super::merge::effective_texture(mesh, Some(sub), params.texture).is_some_and(|id| {
        *seen.entry(id).or_insert_with(|| {
            super::merge::texture_alpha(req, id) != Some(trino_core::SpriteAlpha::Opaque)
        })
    })
}

/// The surface of a decal of `material` over `under`: its own maps, and the
/// march of the height under it (`Parallax::UNDER`).
fn over(material: &trino_scene::MaterialDef, under: Under) -> trino_core::Surface {
    let (height, depth_mm, steps, fade_dm, flags) = under;
    let mut surface = material.surface().unwrap_or(trino_core::Surface::NONE);
    surface.maps.height = SpriteId(height);
    surface.maps.relief_mm = 0;
    surface.parallax = Some(trino_core::Parallax {
        depth_mm,
        steps,
        fade_dm,
        flags: flags | trino_core::Parallax::UNDER,
    });
    surface
}

/// The box of a projector in its own space, and the way to it.
struct Projector {
    to_local: Mat34,
    half: [f32; 3],
    /// The world direction the projector comes from.
    from: Vec3,
    /// The least cosine between a face and `from`.
    least: f32,
    fade: f32,
    /// The part of the texture over the face: `(u0, v0, u1, v1)`.
    rect: [f32; 4],
    /// The box around it in the world.
    around: Aabb,
}

impl Projector {
    fn new(matrix: &Mat34, decal: &DecalDef) -> Projector {
        let half = decal.size.map(|s| s * 0.5);
        let mut around = Aabb {
            min: Vec3::new(f32::MAX, f32::MAX, f32::MAX),
            max: Vec3::new(f32::MIN, f32::MIN, f32::MIN),
        };
        for corner in 0..8 {
            let side = |bit: usize| {
                if corner & (1 << bit) == 0 {
                    -half[bit]
                } else {
                    half[bit]
                }
            };
            let p = place(matrix, Vec3::new(side(0), side(1), side(2)));
            around.min = Vec3::new(
                around.min.x.min(p.x),
                around.min.y.min(p.y),
                around.min.z.min(p.z),
            );
            around.max = Vec3::new(
                around.max.x.max(p.x),
                around.max.y.max(p.y),
                around.max.z.max(p.z),
            );
        }
        Projector {
            to_local: matrix.inverse(),
            half,
            from: matrix.transform_dir(Vec3::new(0.0, 0.0, 1.0)).normalized(),
            // (A face right at the limit is taken, whatever the last bit.)
            least: cos(decal.angle * core::f32::consts::PI / 180.0) - 1.0e-3,
            fade: decal.fade,
            rect: decal.rect.unwrap_or([0.0, 0.0, 1.0, 1.0]),
            around,
        }
    }

    fn local(&self, p: Vec3) -> [f32; 3] {
        let l = self.to_local.transform_point(p);
        [l.x, l.y, l.z]
    }

    /// `u` right, `v` down, the decal's part of the texture over the whole
    /// face of the box.
    fn uv(&self, l: [f32; 3]) -> [f32; 2] {
        let unit = |v: f32| v.clamp(0.0, 1.0);
        let [u0, v0, u1, v1] = self.rect;
        [
            u0 + (u1 - u0) * unit(l[0] / (2.0 * self.half[0]) + 0.5),
            v0 + (v1 - v0) * unit(0.5 - l[1] / (2.0 * self.half[1])),
        ]
    }

    /// What is left of the alpha at `l`: `fade` of the depth at either end
    /// goes to nothing.
    fn faded(&self, l: [f32; 3]) -> f32 {
        if self.fade <= 0.0 {
            return 1.0;
        }
        let band = self.fade * 2.0 * self.half[2];
        ((self.half[2] - l[2].abs()) / band).clamp(0.0, 1.0)
    }

    /// The local `z` the fade bends at: a face is cut there too, or one that
    /// crosses the box's depth takes every alpha from its two ends.
    fn bends(&self) -> impl Iterator<Item = f32> {
        let inner = self.half[2] * (1.0 - 2.0 * self.fade);
        let [a, b] = match (self.fade > 0.0, inner > 0.0) {
            (false, _) => [None, None],
            (true, false) => [Some(0.0), None],
            (true, true) => [Some(-inner), Some(inner)],
        };
        a.into_iter().chain(b)
    }
}

/// A corner of a polygon being clipped.
#[derive(Clone, Copy)]
struct Corner {
    local: [f32; 3],
    at: Vec3,
    normal: Vec3,
    color: [f32; 4],
    /// The receiver's texture coordinate.
    under: [f32; 2],
}

fn between(a: &Corner, b: &Corner, t: f32) -> Corner {
    let mix = |a: f32, b: f32| a + (b - a) * t;
    let three = |a: Vec3, b: Vec3| Vec3::new(mix(a.x, b.x), mix(a.y, b.y), mix(a.z, b.z));
    Corner {
        local: std::array::from_fn(|i| mix(a.local[i], b.local[i])),
        at: three(a.at, b.at),
        normal: three(a.normal, b.normal),
        color: std::array::from_fn(|i| mix(a.color[i], b.color[i])),
        under: std::array::from_fn(|i| mix(a.under[i], b.under[i])),
    }
}

/// Keep what of `poly` has `sign · local[axis] <= half`.
fn clip(poly: &[Corner], axis: usize, sign: f32, half: f32, out: &mut Vec<Corner>) {
    let inside = |c: &Corner| half - sign * c.local[axis];
    clip_by(poly, inside, |c| c.local[axis] = sign * half, out);
}

/// Keep what of `poly` has `inside >= 0`, `on` setting a new corner on the
/// edge exactly. An edge is cut from its inside end, whichever way the
/// polygon runs it.
fn clip_by(
    poly: &[Corner],
    inside: impl Fn(&Corner) -> f32,
    on: impl Fn(&mut Corner),
    out: &mut Vec<Corner>,
) {
    out.clear();
    for (i, a) in poly.iter().enumerate() {
        let b = &poly[(i + 1) % poly.len()];
        let da = inside(a);
        let db = inside(b);
        if da >= 0.0 {
            out.push(*a);
        }
        if (da >= 0.0) != (db >= 0.0) {
            let mut cut = if da >= 0.0 {
                between(a, b, da / (da - db))
            } else {
                between(b, a, db / (db - da))
            };
            on(&mut cut);
            out.push(cut);
        }
    }
}

/// Cut every piece that reaches both sides of `local[2] == z` in two there.
fn split(pieces: &mut Vec<Vec<Corner>>, z: f32) {
    for k in 0..pieces.len() {
        let piece = &pieces[k];
        if !(piece.iter().any(|c| c.local[2] < z) && piece.iter().any(|c| c.local[2] > z)) {
            continue;
        }
        let (mut under, mut over) = (Vec::new(), Vec::new());
        clip(piece, 2, 1.0, z, &mut under);
        clip(piece, 2, -1.0, -z, &mut over);
        pieces[k] = under;
        pieces.push(over);
    }
}

/// The least and greatest of the corners' coordinate `axis` of the surface
/// under them.
fn range(poly: &[Corner], axis: usize) -> (f32, f32) {
    let all = poly.iter().map(|c| c.under[axis]);
    all.fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(v), hi.max(v)))
}

/// Cut every piece that spans more than [`SPAN`] repeats of the surface under
/// it at the multiples of [`SPAN`].
fn narrow(pieces: &mut Vec<Vec<Corner>>, axis: usize) {
    let mut k = 0;
    while k < pieces.len() {
        let (lo, hi) = range(&pieces[k], axis);
        let at = ((lo / SPAN).floor() + 1.0) * SPAN;
        if hi - lo <= SPAN || at >= hi {
            k += 1;
            continue;
        }
        let (mut near, mut far) = (Vec::new(), Vec::new());
        let on = |c: &mut Corner| c.under[axis] = at;
        clip_by(&pieces[k], |c| at - c.under[axis], on, &mut near);
        clip_by(&pieces[k], |c| c.under[axis] - at, on, &mut far);
        pieces[k] = near;
        pieces.push(far);
    }
}

/// One point for every corner closer than [`Weld::within`], one vertex for
/// equal corners.
struct Weld {
    /// [`WELD`], less for a small box (a world drawn at 1/64).
    within: f32,
    points: BTreeMap<[i32; 3], Vec<Vec3>>,
    vertices: BTreeMap<[u32; 11], u32>,
}

impl Weld {
    /// For the box around `around` in the world.
    fn new(around: &Aabb) -> Weld {
        let size = around.max - around.min;
        let scale = (size.x.max(size.y).max(size.z) * 4.0).min(1.0);
        Weld {
            within: WELD * scale.max(1.0 / 1024.0),
            points: BTreeMap::new(),
            vertices: BTreeMap::new(),
        }
    }

    /// The least square of a triangle's cross product that is no sliver.
    fn sliver(&self) -> f32 {
        let scale = self.within / WELD;
        1.0e-10 * (scale * scale) * (scale * scale)
    }

    fn point(&mut self, p: Vec3) -> Vec3 {
        let down = |v: f32| {
            let v = v / self.within;
            let t = v as i32;
            if t as f32 > v { t.saturating_sub(1) } else { t }
        };
        let cell = [down(p.x), down(p.y), down(p.z)];
        for n in 0..27 {
            let at = [
                cell[0].saturating_add(n / 9 - 1),
                cell[1].saturating_add(n / 3 % 3 - 1),
                cell[2].saturating_add(n % 3 - 1),
            ];
            let near = self.points.get(&at).and_then(|found| {
                found.iter().find(|q| {
                    let d = Vec3::new(p.x - q.x, p.y - q.y, p.z - q.z);
                    d.dot(d) <= self.within * self.within
                })
            });
            if let Some(q) = near {
                return *q;
            }
        }
        self.points.entry(cell).or_default().push(p);
        p
    }

    fn vertex(
        &mut self,
        mesh: &mut MeshData,
        p: Vec3,
        n: Vec3,
        color: [u8; 4],
        (uv, under): ([f32; 2], [f32; 2]),
    ) -> u32 {
        let near = |v: f32| (v * 256.0) as i32 as u32;
        let id = [
            p.x.to_bits(),
            p.y.to_bits(),
            p.z.to_bits(),
            near(n.x),
            near(n.y),
            near(n.z),
            u32::from_le_bytes(color),
            uv[0].to_bits(),
            uv[1].to_bits(),
            under[0].to_bits(),
            under[1].to_bits(),
        ];
        *self.vertices.entry(id).or_insert_with(|| {
            mesh.positions.push([p.x, p.y, p.z]);
            mesh.normals.push([n.x, n.y, n.z]);
            mesh.colors.push(color);
            mesh.uvs.push(uv);
            mesh.uv2.push(under);
            mesh.positions.len() as u32 - 1
        })
    }
}

/// Whether `on` lets a decal land on `item`: one of its tags, or the name of
/// its collider's layer.
fn lands_on(item: &DrawItem, on: &[String], layers: &[String]) -> bool {
    on.is_empty()
        || on.iter().any(|want| {
            item.tags.contains(want)
                || layers
                    .iter()
                    .take(16)
                    .position(|l| l == want)
                    .is_some_and(|bit| item.collider.is_some_and(|c| c.layer & (1 << bit) != 0))
        })
}

/// The receivers a projector can meet, ascending.
fn receivers(world: &World<'_>, at: &Projector, on: &[String], layers: &[String]) -> Vec<u32> {
    let mut near = Vec::new();
    world.in_box(&at.around, &mut near);
    near.retain(|&i| {
        let item = &world.resolved().items[i as usize];
        world.solid(i) && !item.params.flags.decal() && lands_on(item, on, layers)
    });
    near
}

fn fixed(item: &DrawItem) -> bool {
    item.art.as_ref().is_some_and(|a| a.fixed)
}

/// [`cut`] of the decal item `item`: the editor's live drag. `None` when it
/// is no decal.
pub fn cut_one(world: &World<'_>, item: u32, layers: &[String]) -> Option<Cut> {
    let it = world.resolved().items.get(item as usize)?;
    let decal = it.art.as_ref()?.decal.as_ref()?;
    Some(cut(world, &it.matrix, decal, layers))
}

/// What the projector at `matrix` cuts out of `world`; `layers`: the names
/// of the collision layers, bit 0 first.
pub fn cut(world: &World<'_>, matrix: &Mat34, decal: &DecalDef, layers: &[String]) -> Cut {
    cut_marching(world, matrix, decal, layers, &mut |_, _| true)
}

/// [`cut`], marching only the receivers' submeshes `march` takes.
fn cut_marching(
    world: &World<'_>,
    matrix: &Mat34,
    decal: &DecalDef,
    layers: &[String],
    march: &mut dyn FnMut(u32, u8) -> bool,
) -> Cut {
    let at = Projector::new(matrix, decal);
    let mut out = Cut::default();
    let mut weld = Weld::new(&at.around);
    let (mut poly, mut next) = (Vec::new(), Vec::new());
    for item in receivers(world, &at, &decal.on, layers) {
        let stands = fixed(&world.resolved().items[item as usize]);
        let cell = world.resolved().items[item as usize].cell;
        let mut hit = false;
        let mut marched = false;
        world.triangles_mapped(item, &mut |p, n, c, uv, sub| {
            let face = (p[1] - p[0]).cross(p[2] - p[0]).normalized();
            if face.dot(at.from) < at.least {
                return;
            }
            poly.clear();
            poly.extend((0..3).map(|i| Corner {
                local: at.local(p[i]),
                at: p[i],
                normal: n[i],
                color: c[i].map(f32::from),
                under: uv[i],
            }));
            for (axis, &half) in at.half.iter().enumerate() {
                for sign in [1.0, -1.0] {
                    clip(&poly, axis, sign, half, &mut next);
                    std::mem::swap(&mut poly, &mut next);
                    if poly.len() < 3 {
                        return;
                    }
                }
            }
            let surface = surface_of(&world.resolved().items[item as usize], sub);
            let wide = (0..2).any(|axis| {
                let (lo, hi) = range(&poly, axis);
                hi - lo > SPAN * MOST_SPANS
            });
            let under = surface
                .and_then(marched_alike)
                .filter(|_| !wide && march(item, sub));
            let flat = under.is_none()
                && surface.is_some_and(|s| s.parallax.is_some_and(|p| p.depth_mm > 0));
            let mut pieces = vec![poly.clone()];
            for z in at.bends() {
                split(&mut pieces, z);
            }
            if under.is_some() {
                narrow(&mut pieces, 0);
                narrow(&mut pieces, 1);
            }
            for poly in &pieces {
                // (Welded before the slivers are told apart.)
                let points: Vec<Vec3> = poly.iter().map(|c| weld.point(c.at)).collect();
                let mut ids = Vec::new();
                for i in 1..poly.len().saturating_sub(1) {
                    let corners = [0, i, i + 1];
                    let [a, b, c] = corners.map(|k| points[k]);
                    let area = (b - a).cross(c - a);
                    if area.dot(area) <= weld.sliver() {
                        continue;
                    }
                    hit = true;
                    if !stands {
                        return;
                    }
                    if ids.is_empty() {
                        ids.resize(poly.len(), None);
                    }
                    for k in corners {
                        let id = *ids[k].get_or_insert_with(|| {
                            let v = &poly[k];
                            let mut color = v.color.map(|c| (c + 0.5) as u8);
                            color[3] = (v.color[3] * at.faded(v.local) + 0.5) as u8;
                            let normal = v.normal.normalized();
                            // (No march, no coordinate of it: equal
                            // corners stay one.)
                            let sheet = under.map_or([0.0; 2], |_| v.under);
                            let uvs = (at.uv(v.local), sheet);
                            weld.vertex(&mut out.mesh, points[k], normal, color, uvs)
                        });
                        out.mesh.indices.push(id);
                    }
                    out.cells.push(cell);
                    out.receivers.push(item);
                    out.under.push(under);
                    marched |= flat;
                }
            }
        });
        if marched {
            out.marched.push(item);
        }
        if hit && !stands {
            out.loose.push(item);
        } else if hit && !world.resolved().items[item as usize].lod.is_empty() {
            out.levelled.push(item);
        }
    }
    out
}

/// The surface submesh `sub` of `item` is drawn with, on the platforms that
/// draw surfaces.
fn surface_of(item: &DrawItem, sub: u8) -> Option<&trino_core::Surface> {
    match item.sets.is_empty() {
        true => item.surface.as_ref(),
        false => item.sets.get(usize::from(sub))?.as_ref(),
    }
}

/// Where a triangle of a decal is drawn: its receiver's cell, the proxy
/// that stands for it and the march under it.
type Place = (u8, Option<u32>, Option<Under>);

/// What one decal mesh holds: its `order`, material, place, cell and march.
type GroupKey<'a> = (i8, &'a str, u8, Option<u32>, Option<Under>);

impl Cut {
    /// The mesh in one part per place of what it lies on, its cell and the
    /// proxy that stands for it (`leaves`, by receiver): a decal is drawn,
    /// loaded and leaves with its receiver and not with its projector.
    fn by_place(self, leaves: &BTreeMap<u32, u32>) -> BTreeMap<Place, MeshData> {
        let places: Vec<Place> = (self.cells.iter().zip(&self.receivers).zip(&self.under))
            .map(|((&c, r), &under)| (c, leaves.get(r).copied(), under))
            .collect();
        let found: BTreeSet<Place> = places.iter().copied().collect();
        if found.len() < 2 {
            return found.into_iter().map(|p| (p, self.mesh.clone())).collect();
        }
        let from = &self.mesh;
        let part = |place: Place| {
            let mut to = MeshData::default();
            let mut moved = vec![None; from.positions.len()];
            let tris = from.indices.chunks(3).zip(&places);
            for (tri, _) in tris.filter(|(_, p)| **p == place) {
                for &i in tri {
                    let i = i as usize;
                    let id = *moved[i].get_or_insert_with(|| {
                        to.positions.push(from.positions[i]);
                        to.normals.push(from.normals[i]);
                        to.colors.push(from.colors[i]);
                        to.uvs.push(from.uvs[i]);
                        to.uv2.push(from.uv2[i]);
                        to.positions.len() as u32 - 1
                    });
                    to.indices.push(id);
                }
            }
            to
        };
        found.into_iter().map(|p| (p, part(p))).collect()
    }
}

/// A decal's texture, decoded.
struct Picture {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

impl Picture {
    fn texel(&self, uv: [f32; 2]) -> [u8; 4] {
        let at = |t: f32, n: u32| ((t * n as f32) as u32).min(n.saturating_sub(1));
        let i = (at(uv[1], self.height) * self.width + at(uv[0], self.width)) as usize * 4;
        self.rgba
            .get(i..i + 4)
            .map_or([255; 4], |p| [p[0], p[1], p[2], p[3]])
    }
}

/// The master the target bakes the sprite `path` (`sprites/x`) from, as a
/// project path, and its bytes.
pub(super) fn master(req: &super::Request<'_>, path: &str) -> Option<(String, Vec<u8>)> {
    let name = path.strip_prefix("sprites/")?;
    let file = &req.manifest.sprites.get(name)?.file;
    // (As `resolve_source` picks it: the Web takes the PC's override.)
    let platform = crate::Platform::of(req.target);
    let chain = std::iter::once(platform).chain(platform.fallback());
    chain.map(|p| p.key()).chain(["shared"]).find_map(|dir| {
        let at = format!("assets/{dir}/{file}");
        let bytes = req.meshes.side(&at)?.into_owned();
        Some((at, bytes))
    })
}

/// Multiply the decal's texel at each receiver vertex in its box into that
/// vertex's color. The number of vertices it changed, and a changed receiver
/// that has levels of detail (they keep their own colors).
fn burn(
    world: &World<'_>,
    matrix: &Mat34,
    decal: &DecalDef,
    layers: &[String],
    picture: Option<&Picture>,
    tint: [u8; 4],
    burns: &mut Burns,
) -> (usize, Option<u32>, Option<u32>) {
    let at = Projector::new(matrix, decal);
    let mut changed = 0;
    let (mut levelled, mut weighed) = (None, None);
    for item in receivers(world, &at, &decal.on, layers) {
        let it = &world.resolved().items[item as usize];
        if !fixed(it) {
            continue;
        }
        // (Its colors are layer weights: a burn would change the layers, not
        // the look.)
        if it.colors_weigh_layers() {
            weighed = weighed.or(Some(item));
            continue;
        }
        let Some(mesh) = world.mesh(item) else {
            continue;
        };
        let normals = it.matrix.normal_map();
        let colors = burns.get(&item).unwrap_or(&mesh.colors);
        let mut new = colors.clone();
        let before = changed;
        for (v, color) in new.iter_mut().enumerate() {
            let p = mesh.positions[v];
            let l = at.local(place(&it.matrix, Vec3::new(p[0], p[1], p[2])));
            if (0..3).any(|i| l[i].abs() > at.half[i] + WELD) {
                continue;
            }
            let n = mesh.normals[v];
            let n = normals.apply(Vec3::new(n[0], n[1], n[2])).normalized();
            if n.dot(at.from) < at.least {
                continue;
            }
            let texel = picture.map_or([255; 4], |p| p.texel(at.uv(l)));
            let unit = |v: u8| v as f32 / 255.0;
            let over = unit(texel[3]) * unit(tint[3]) * at.faded(l);
            let was = *color;
            for c in 0..3 {
                let full = was[c] as f32 * unit(texel[c]) * unit(tint[c]);
                color[c] = (was[c] as f32 + (full - was[c] as f32) * over + 0.5) as u8;
            }
            changed += (*color != was) as usize;
        }
        if changed > before {
            burns.insert(item, new);
            if !it.lod.is_empty() {
                levelled = levelled.or(Some(item));
            }
        }
    }
    (changed, levelled, weighed)
}

/// The meshes of one node.
#[derive(Default)]
struct Group {
    parts: Vec<MeshData>,
    decals: u32,
}

/// Join parts into meshes the 16-bit indices reach.
fn joined(parts: Vec<MeshData>) -> Vec<MeshData> {
    let mut out: Vec<MeshData> = Vec::new();
    for part in parts {
        let fits = out
            .last()
            .is_some_and(|m| m.positions.len() + part.positions.len() <= u16::MAX as usize);
        if !fits {
            out.push(MeshData::default());
        }
        let Some(mesh) = out.last_mut() else { continue };
        let base = mesh.positions.len() as u32;
        mesh.positions.extend(part.positions);
        mesh.normals.extend(part.normals);
        mesh.colors.extend(part.colors);
        mesh.uvs.extend(part.uvs);
        mesh.uv2.extend(part.uv2);
        mesh.indices.extend(part.indices.iter().map(|i| i + base));
    }
    out
}

/// The middle of a mesh, on whole sixteenths, taken off its positions.
fn centred(mesh: &mut MeshData) -> Vec3 {
    let mut lo = [f32::MAX; 3];
    let mut hi = [f32::MIN; 3];
    for p in &mesh.positions {
        for i in 0..3 {
            lo[i] = lo[i].min(p[i]);
            hi[i] = hi[i].max(p[i]);
        }
    }
    let mid: [f32; 3] =
        std::array::from_fn(|i| ((lo[i] + hi[i]) * 8.0) as i32 as f32 * (1.0 / 16.0));
    for p in &mut mesh.positions {
        for i in 0..3 {
            p[i] -= mid[i];
        }
    }
    Vec3::new(mid[0], mid[1], mid[2])
}

fn moved_to(at: Vec3) -> Mat34 {
    let mut m = Mat34::IDENTITY;
    (m.m[0][3], m.m[1][3], m.m[2][3]) = (at.x, at.y, at.z);
    m
}

/// The cell items: a room that is outdoors or turned included.
fn cells<'w>(input: &Input<'w, '_>) -> impl Iterator<Item = &'w DrawItem> {
    let items = input.resolved.items.iter();
    items.filter(|i| i.vis.is_some_and(|v| v.is_cell()))
}

/// A cell's name, by its index.
fn cell_name<'w>(input: &Input<'w, '_>, cell: u8) -> &'w str {
    let found = cells(input).find(|i| i.cell == cell);
    found.map_or("out", |i| i.name.as_str())
}

/// What a product's name says of its cell: the cell's name, with its index
/// when the name alone would not tell (two of one name, or one called `out`,
/// which is what no cell is called).
fn cell_id<'w>(input: &Input<'w, '_>, cell: u8) -> Cow<'w, str> {
    let name = cell_name(input, cell);
    let told = cell == trino_core::NO_CELL
        || (name != "out" && cells(input).filter(|i| i.name == name).count() == 1);
    match told {
        true => name.into(),
        false => format!("{name}#{cell}").into(),
    }
}

pub(crate) fn run(input: &Input<'_, '_>, out: &mut Products) -> Burns {
    let mut burns = Burns::new();
    // (By order first: the higher are added later, and drawn later where the
    // painter's sort has nothing else to go by.)
    let mut groups: BTreeMap<GroupKey, Group> = BTreeMap::new();
    // (A mark on what a proxy stands for leaves with it.)
    let leaves = match input.req.stages.has(Stages::PROXIES) {
        true => proxy::stood_for(input.proxies()),
        false => BTreeMap::new(),
    };
    let mut pictures: BTreeMap<&str, Option<Picture>> = BTreeMap::new();
    // (Per receiver's texture: whether it blends.)
    let mut blended = BTreeMap::new();
    let req = input.req;
    let layers = &req.lib.physics.layers;
    let most = match req.target {
        Target::N64 | Target::N64Expanded => MOST_TRIS_N64,
        _ => MOST_TRIS,
    };
    let referred = key::referred(input.resolved);
    let mut decals = 0;
    let mut meshes = 0;
    for (index, item) in input.resolved.items.iter().enumerate() {
        let Some((art, decal)) = item.art.as_ref().and_then(|a| Some((a, a.decal.as_ref()?)))
        else {
            continue;
        };
        decals += 1;
        // (It has no model: what is only a projector leaves the export.)
        if super::held_by(item, referred.contains(&index)).is_none() {
            out.edits.push((index as u32, Edit::Drop));
        }
        let mut say = |message: String| {
            out.problems.push(Problem {
                owner: item.owner.clone(),
                message: format!("{}: {message}", item.name),
            })
        };
        // (An unknown material is `resolve`'s to say.)
        let Some(material) = req.lib.materials.get(&decal.material) else {
            continue;
        };
        if material.water.is_some() || material.liquid.is_some() {
            say("a decal's material is neither water nor a liquid".into());
            continue;
        }
        if art.burn {
            let picture = material.texture.as_deref().and_then(|path| {
                let picture = pictures.entry(path).or_insert_with(|| {
                    let (at, bytes) = master(req, path)?;
                    let (width, height, rgba) = crate::bake::decode_png_bytes(&bytes, &at).ok()?;
                    Some(Picture {
                        width,
                        height,
                        rgba,
                    })
                });
                picture.as_ref()
            });
            if material.texture.is_some() && picture.is_none() {
                say("`Burn` cannot read the decal's texture".into());
                continue;
            }
            let tint = material.tint;
            let (changed, levelled, weighed) = burn(
                input.world,
                &item.matrix,
                decal,
                layers,
                picture,
                tint,
                &mut burns,
            );
            if changed == 0 && weighed.is_none() {
                say(
                    "`Burn` colors no vertex: the static surfaces have none in the box \
                     (subdivide them, or say `Cut`)"
                        .into(),
                );
            }
            if let Some(i) = weighed {
                let other = &input.resolved.items[i as usize].name;
                out.warnings.push(Problem {
                    owner: item.owner.clone(),
                    message: format!(
                        "{}: `{other}` blends layers by vertex color: `Burn` leaves it as it is",
                        item.name
                    ),
                });
            }
            if let Some(i) = levelled {
                let other = &input.resolved.items[i as usize].name;
                out.warnings.push(Problem {
                    owner: item.owner.clone(),
                    message: format!(
                        "{}: `{other}` has levels of detail: the burn is in its full mesh only, \
                         and goes at a lighter level",
                        item.name
                    ),
                });
            }
            continue;
        }
        // (Only a lit material of maps alone marches, over what is drawn
        // before it; and only where surfaces are drawn.)
        let marches = can_march(material);
        let cut = cut_marching(input.world, &item.matrix, decal, layers, &mut |i, sub| {
            marches && !see_through(req, input.world, i, sub, &mut blended)
        });
        // (What is not static is skipped. With nothing else under it the
        // decal shows nothing, and that is refused.)
        let loose = cut
            .loose
            .first()
            .map(|&i| &input.resolved.items[i as usize]);
        let leaf = loose.is_some_and(|i| input.resolved.of_a_leaf(i));
        match (cut.tris(), loose.map(|i| i.name.as_str())) {
            (0, Some(other)) if leaf => say(format!(
                "the decal would lie on `{other}`, a door's leaf: a mark would stay where the \
                 leaf was (narrow the decal with `on`)"
            )),
            (0, Some(other)) => say(format!(
                "the decal would lie on `{other}`, which is not `static` (make it static, or \
                 narrow the decal with `on`)"
            )),
            (0, None) => say("the decal touches nothing".into()),
            (_, Some(other)) => out.warnings.push(Problem {
                owner: item.owner.clone(),
                message: format!(
                    "{}: `{other}` is not `static`: the decal skips it",
                    item.name
                ),
            }),
            (_, None) => {}
        }
        if let Some(&i) = cut.marched.first() {
            let other = &input.resolved.items[i as usize].name;
            out.warnings.push(Problem {
                owner: item.owner.clone(),
                message: format!(
                    "{}: `{other}` has a parallax the decal does not march (it marches the one \
                     height map of a lit surface that is opaque or has an `alpha_cutoff` and \
                     repeats at most 240 times a triangle, with a lit material of maps alone): it lies on the flat face, over the relief \
                     by up to the parallax's depth",
                    item.name
                ),
            });
        }
        if let Some(&i) = cut.levelled.first() {
            let other = &input.resolved.items[i as usize].name;
            out.warnings.push(Problem {
                owner: item.owner.clone(),
                message: format!(
                    "{}: `{other}` has levels of detail: the decal is cut from its full mesh, \
                     floats or sinks at a lighter level, and stays when `{other}` is culled",
                    item.name
                ),
            });
        }
        if cut.tris() > most {
            say(format!(
                "the decal cuts {} triangles (at most {most}): make its box smaller",
                cut.tris()
            ));
        }
        let outside = cut.cells.iter().find(|&&c| {
            c != item.cell && c != trino_core::NO_CELL && item.cell != trino_core::NO_CELL
        });
        if let Some(&other) = outside {
            let (theirs, own) = (cell_name(input, other), cell_name(input, item.cell));
            out.warnings.push(Problem {
                owner: item.owner.clone(),
                message: format!(
                    "{}: the decal lies on a surface of cell `{theirs}`, outside its own cell \
                     `{own}`: that part is drawn with `{theirs}`",
                    item.name
                ),
            });
        }
        for ((cell, root, under), mesh) in cut.by_place(&leaves) {
            let group = groups
                .entry((decal.order, decal.material.as_str(), cell, root, under))
                .or_default();
            group.parts.push(mesh);
            group.decals += 1;
        }
    }
    let (mut tris, mut bytes) = (0, 0);
    for ((order, path, cell, root, under), group) in groups {
        let Some(material) = req.lib.materials.get(path) else {
            continue;
        };
        let mut params = material.params(None);
        // (The order counts among translucent draws on the PC's native
        // picture and the Web; ADR 0082.)
        params.flags = params
            .flags
            .with(DrawFlags::DECAL)
            .with(DrawFlags::BLEND)
            // (A picture opaque at an edge must not bleed in from the other.)
            .with(DrawFlags::CLAMP)
            .with_order(order);
        let texture = params.texture.map(|t: SpriteId| t.0);
        let maps = matches!(req.target, Target::Pc | Target::Web);
        let mut identity = format!("{path}|{}|{order}", cell_id(input, cell));
        if let Some(root) = root {
            identity = format!("{identity}|{}", root_name(&input.resolved.items, root));
        }
        if let Some(under) = under {
            identity = format!("{identity}|over {under:?}");
        }
        let groups_of = super::groups_for(
            req.manifest,
            &format!("scenes/{}", req.scene),
            &input.resolved.cell_groups,
            Some(cell),
        );
        for (n, mut mesh) in joined(group.parts).into_iter().enumerate() {
            let identity = match n {
                0 => identity.clone(),
                n => format!("{identity}|{n}"),
            };
            let name = gen_name(req.scene, Kind::Decal, &identity);
            let at = centred(&mut mesh);
            mesh.texture = texture;
            // (A march turns by both coordinates' change across the screen.)
            mesh.keep_uvs = under.is_some();
            if texture.is_none() && under.is_none() {
                mesh.uvs.clear();
            }
            if under.is_none() {
                mesh.uv2.clear();
            }
            let tmdl = match mesh.encode() {
                Ok(tmdl) => tmdl,
                Err(message) => {
                    out.problems.push(Problem {
                        owner: Vec::new(),
                        message: format!("{name}: {message}"),
                    });
                    continue;
                }
            };
            let mut hash = Fnv::new();
            hash.bytes(&tmdl);
            let count = (mesh.indices.len() / 3) as u32;
            tris += count as u64;
            bytes += tmdl.len() as u64;
            meshes += 1;
            out.nodes.push(GenNode {
                name: name.clone(),
                matrix: moved_to(at),
                model: Some(out.models.len()),
                cell,
                material: Some(path.to_string()),
                params,
                // (No console draws a surface with maps.)
                surface: match under {
                    None => material.surface().filter(|_| maps),
                    Some(under) => Some(over(material, under)),
                },
                lod: Vec::new(),
                blob: None,
                alpha_cutoff: None,
                root,
                authored: None,
            });
            out.models.push(GenModel {
                id: ModelId::from_path(&name),
                name,
                kind: Kind::Decal,
                tmdl,
                hash: hash.0,
                groups: groups_of.clone(),
                tris: count,
                from: group.decals,
            });
        }
    }
    if decals > 0 {
        out.report.stages.push(StageReport {
            stage: "decals".into(),
            inputs: decals,
            tris_in: tris,
            tris_out: tris,
            draws_before: decals,
            draws_after: meshes,
            bytes,
            decisions: Vec::new(),
        });
    }
    burns
}
