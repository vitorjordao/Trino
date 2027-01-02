//! What a stage reads of the scene: the original items and their meshes
//! (ADR 0129, design §1.4). Every stage reads these, never a mesh an earlier
//! stage made, so stages do not depend on each other's rounding.

use super::foliage::{is_leaf, within};
use std::collections::BTreeMap;
use std::sync::OnceLock;

use trino_core::physics::Aabb;
use trino_core::{Blend, Mat34, Mesh, Vec3};
use trino_scene::{DrawItem, Resolved};

use super::MeshSource;
use crate::model::MeshData;

/// Side of a grid cell, metres (X and Z).
pub const GRID_CELL: f32 = 4.0;

/// What [`World::triangles`] calls: positions, normals and colors of the
/// corners, and the submesh.
pub type TriangleSink<'a> = dyn FnMut([Vec3; 3], [Vec3; 3], [[u8; 4]; 3], u8) + 'a;

/// A [`TriangleSink`] that takes the corners' texture coordinates too.
pub type MappedSink<'a> = dyn FnMut([Vec3; 3], [Vec3; 3], [[u8; 4]; 3], [[f32; 2]; 3], u8) + 'a;

/// The one way a product places a vertex of an original: a decal cut from a
/// mesh and a cluster that holds it end at the same bits.
pub fn place(m: &Mat34, v: Vec3) -> Vec3 {
    m.transform_point(v)
}

/// One mesh of one item, placed.
pub struct Placed<'a> {
    pub item: u32,
    pub mesh: &'a MeshData,
    pub matrix: Mat34,
    /// The submesh to take, `None` for all.
    pub submesh: Option<u8>,
}

/// A model's baked bytes, what its bind pose holds, and the parsed mesh once
/// a stage asked for it.
struct Model {
    bytes: Vec<u8>,
    bounds: Option<(Vec3, Vec3)>,
    opaque: bool,
    data: OnceLock<Option<MeshData>>,
}

/// A receiver (a mark or a plant can lie on it): a model that stands still,
/// opaque or cut out, and no water, liquid or added light. `mesh_opaque`:
/// every vertex color of its mesh is opaque.
pub(crate) fn solid_item(item: &DrawItem, mesh_opaque: bool) -> bool {
    item.model.is_some()
        && item.params.anim.is_none()
        && item.anim_graph.is_none()
        && item.character.is_none()
        && item.params.water.is_none()
        && item.liquid.is_none()
        && item.params.blend == Blend::Alpha
        && (item.alpha_cutoff.is_some() || (item.params.tint.a == 255 && mesh_opaque))
}

/// The parsed box and opacity of a baked model, `None` for bytes that are no
/// TMDL.
pub(crate) fn facts(bytes: &[u8]) -> Option<(Option<(Vec3, Vec3)>, bool)> {
    let mesh = Mesh::from_tmdl(bytes).ok()?;
    Some((mesh.aabb(), mesh.opaque_colors()))
}

pub struct World<'a> {
    resolved: &'a Resolved,
    models: BTreeMap<String, Option<Model>>,
    /// Per item: its box in the world, when it has a model.
    boxes: Vec<Option<Aabb>>,
    /// XZ cell -> the items whose box meets it, ascending.
    grid: BTreeMap<(i32, i32), Vec<u32>>,
    /// The items over more of the grid than it holds: asked of every query.
    wide: Vec<u32>,
    /// Per item, once asked: whether it goes when a door opens.
    doors: OnceLock<Vec<bool>>,
}

impl<'a> World<'a> {
    pub fn new(resolved: &'a Resolved, meshes: &dyn MeshSource) -> World<'a> {
        let mut models: BTreeMap<String, Option<Model>> = BTreeMap::new();
        let mut boxes = Vec::with_capacity(resolved.items.len());
        let mut grid: BTreeMap<(i32, i32), Vec<u32>> = BTreeMap::new();
        let mut wide = Vec::new();
        for (i, item) in resolved.items.iter().enumerate() {
            let model = item.model.as_ref().and_then(|(_, name)| {
                models
                    .entry(name.clone())
                    .or_insert_with(|| {
                        let bytes = meshes.tmdl(name)?.into_owned();
                        let (bounds, opaque) = facts(&bytes)?;
                        Some(Model {
                            bytes,
                            bounds,
                            opaque,
                            data: OnceLock::new(),
                        })
                    })
                    .as_ref()
            });
            let b = model
                .and_then(|m| m.bounds)
                .map(|(lo, hi)| world_box(&item.matrix, lo, hi));
            if let Some(b) = &b {
                match cells(b) {
                    Some(over) => {
                        for key in over {
                            grid.entry(key).or_default().push(i as u32);
                        }
                    }
                    None => wide.push(i as u32),
                }
            }
            boxes.push(b);
        }
        World {
            resolved,
            models,
            boxes,
            grid,
            wide,
            doors: OnceLock::new(),
        }
    }

    /// Per item, whether it goes when a door opens: a doorway's card or a
    /// door's leaf, and what is on them.
    pub(super) fn doors(&self) -> &[bool] {
        self.doors
            .get_or_init(|| within(&self.resolved.items, |i| i.stand_in() || is_leaf(i)))
    }

    pub fn resolved(&self) -> &'a Resolved {
        self.resolved
    }

    /// The item's box in the world; `None` with no model or no mesh for it.
    pub fn bounds(&self, item: u32) -> Option<Aabb> {
        self.boxes.get(item as usize).copied().flatten()
    }

    fn model(&self, item: u32) -> Option<&Model> {
        let (_, name) = self.resolved.items.get(item as usize)?.model.as_ref()?;
        self.models.get(name)?.as_ref()
    }

    /// The item's mesh, parsed on the first ask.
    pub fn mesh(&self, item: u32) -> Option<&MeshData> {
        let m = self.model(item)?;
        m.data
            .get_or_init(|| MeshData::from_tmdl(&m.bytes).ok())
            .as_ref()
    }

    /// A receiver (see [`solid_item`]).
    pub fn solid(&self, item: u32) -> bool {
        match (self.resolved.items.get(item as usize), self.model(item)) {
            (Some(it), Some(m)) => solid_item(it, m.opaque),
            _ => false,
        }
    }

    /// The items whose box meets `b`, ascending, appended to `out`.
    pub fn in_box(&self, b: &Aabb, out: &mut Vec<u32>) {
        let start = out.len();
        out.extend_from_slice(&self.wide);
        let (ax, az) = cell_of(b.min.x, b.min.z);
        let (bx, bz) = cell_of(b.max.x, b.max.z);
        // (A box over more of the grid than there is asks the other way.)
        if (bx as i64 - ax as i64 + 1) * (bz as i64 - az as i64 + 1) > self.grid.len() as i64 {
            for ((x, z), items) in &self.grid {
                if (ax..=bx).contains(x) && (az..=bz).contains(z) {
                    out.extend_from_slice(items);
                }
            }
        } else {
            for x in ax..=bx {
                for z in az..=bz {
                    if let Some(items) = self.grid.get(&(x, z)) {
                        out.extend_from_slice(items);
                    }
                }
            }
        }
        let mut found = out.split_off(start);
        found.sort_unstable();
        found.dedup();
        found.retain(|&i| self.bounds(i).is_some_and(|x| meets(&x, b)));
        out.append(&mut found);
    }

    /// Each triangle of the item's mesh in the world: positions, normals,
    /// colors and its submesh.
    pub fn triangles(&self, item: u32, f: &mut TriangleSink<'_>) {
        self.triangles_mapped(item, &mut |p, n, c, _, sub| f(p, n, c, sub));
    }

    /// [`World::triangles`] with each corner's texture coordinate (zero for
    /// a mesh without).
    pub fn triangles_mapped(&self, item: u32, f: &mut MappedSink<'_>) {
        let (Some(it), Some(mesh)) = (self.resolved.items.get(item as usize), self.mesh(item))
        else {
            return;
        };
        let m = it.matrix;
        let mirrors = m.mirrors();
        let normals = m.normal_map();
        let mut sub = 0;
        for (t, tri) in mesh.indices.as_chunks::<3>().0.iter().enumerate() {
            let first = (t * 3) as u32;
            while sub + 1 < mesh.submeshes.len() && mesh.submeshes[sub + 1].first_index <= first {
                sub += 1;
            }
            let mut i = [tri[0] as usize, tri[1] as usize, tri[2] as usize];
            if mirrors {
                i.swap(1, 2);
            }
            let p = i.map(|v| place(&m, vec3(mesh.positions[v])));
            let n = i.map(|v| normals.apply(vec3(mesh.normals[v])).normalized());
            let c = i.map(|v| mesh.colors[v]);
            let uv = i.map(|v| mesh.uvs.get(v).copied().unwrap_or_default());
            f(p, n, c, uv, sub as u8);
        }
    }

    /// The nearest triangle `o + d·t` hits with `0 <= t <= max` among the
    /// items `filter` takes: `(t, item, face normal)`.
    pub fn ray(
        &self,
        o: Vec3,
        d: Vec3,
        max: f32,
        filter: &dyn Fn(u32) -> bool,
    ) -> Option<(f32, u32, Vec3)> {
        let end = Vec3::new(o.x + d.x * max, o.y + d.y * max, o.z + d.z * max);
        let b = Aabb {
            min: Vec3::new(o.x.min(end.x), o.y.min(end.y), o.z.min(end.z)),
            max: Vec3::new(o.x.max(end.x), o.y.max(end.y), o.z.max(end.z)),
        };
        // (The items over the ray's box: a coarse walk, exact below.)
        let mut near = Vec::new();
        self.in_box(&b, &mut near);
        let mut best: Option<(f32, u32, Vec3)> = None;
        for &item in near.iter().filter(|&&i| filter(i)) {
            self.triangles(item, &mut |p, _, _, _| {
                if let Some((t, n)) = hit(o, d, p)
                    && t <= max
                    && best.is_none_or(|(b, _, _)| t < b)
                {
                    best = Some((t, item, n));
                }
            });
        }
        best
    }
}

fn vec3(v: [f32; 3]) -> Vec3 {
    Vec3::new(v[0], v[1], v[2])
}

fn sub(a: Vec3, b: Vec3) -> Vec3 {
    Vec3::new(a.x - b.x, a.y - b.y, a.z - b.z)
}

/// Möller-Trumbore, both faces: the distance along `d` and the face normal
/// (of the winding).
fn hit(o: Vec3, d: Vec3, p: [Vec3; 3]) -> Option<(f32, Vec3)> {
    let (e1, e2) = (sub(p[1], p[0]), sub(p[2], p[0]));
    let h = d.cross(e2);
    let det = e1.dot(h);
    if det.abs() < 1e-12 {
        return None;
    }
    let inv = 1.0 / det;
    let s = sub(o, p[0]);
    let u = s.dot(h) * inv;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = s.cross(e1);
    let v = d.dot(q) * inv;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let t = e2.dot(q) * inv;
    (t >= 0.0).then(|| (t, e1.cross(e2).normalized()))
}

/// The world box around a model's box under `m`.
fn world_box(m: &Mat34, lo: Vec3, hi: Vec3) -> Aabb {
    let mut min = Vec3::new(f32::MAX, f32::MAX, f32::MAX);
    let mut max = Vec3::new(f32::MIN, f32::MIN, f32::MIN);
    for corner in 0..8 {
        let p = place(
            m,
            Vec3::new(
                if corner & 1 == 0 { lo.x } else { hi.x },
                if corner & 2 == 0 { lo.y } else { hi.y },
                if corner & 4 == 0 { lo.z } else { hi.z },
            ),
        );
        min = Vec3::new(min.x.min(p.x), min.y.min(p.y), min.z.min(p.z));
        max = Vec3::new(max.x.max(p.x), max.y.max(p.y), max.z.max(p.z));
    }
    Aabb { min, max }
}

fn cell_of(x: f32, z: f32) -> (i32, i32) {
    // (`floor` without the host's libm; a NaN is cell 0.)
    let down = |v: f32| {
        let v = v / GRID_CELL;
        let t = v as i32;
        if (t as f32) > v {
            t.saturating_sub(1)
        } else {
            t
        }
    };
    (down(x), down(z))
}

/// The grid cells a box meets, `None` for one past 256 cells (1024 m) a side.
fn cells(b: &Aabb) -> Option<impl Iterator<Item = (i32, i32)>> {
    const MOST: i64 = 256;
    let (ax, az) = cell_of(b.min.x, b.min.z);
    let (bx, bz) = cell_of(b.max.x, b.max.z);
    if bx as i64 - ax as i64 >= MOST || bz as i64 - az as i64 >= MOST {
        return None;
    }
    Some((ax..=bx).flat_map(move |x| (az..=bz).map(move |z| (x, z))))
}

fn meets(a: &Aabb, b: &Aabb) -> bool {
    a.min.x <= b.max.x
        && a.max.x >= b.min.x
        && a.min.y <= b.max.y
        && a.max.y >= b.min.y
        && a.min.z <= b.max.z
        && a.max.z >= b.min.z
}
