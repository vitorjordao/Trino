//! What a part of a kit is made of: its triangles and sockets, read from the
//! baked meshes its prefab resolves to on one platform.

use std::collections::BTreeSet;

use trino_core::render3d::Mesh;
use trino_core::{ModelId, Vec2, Vec3};

use super::socket_type;
use crate::{DrawItem, Entity, Library, PrefabInstance, Scene, Target, resolve_for};

/// A model's baked TMDL, by handle, as one platform bakes it.
pub type Meshes<'m> = dyn Fn(ModelId) -> Option<&'m [u8]> + 'm;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tri(pub [Vec3; 3]);

impl Tri {
    /// Unit normal and twice the area; `None` for a triangle of no area.
    pub fn normal(&self) -> Option<Vec3> {
        let [a, b, c] = self.0;
        let n = (b - a).cross(c - a);
        let len = trino_core::math3d::sqrt(n.dot(n));
        (len > 1e-8).then(|| n * (1.0 / len))
    }
}

/// A `snap.<type>` marker of a part, in the part's space.
#[derive(Clone, Debug, PartialEq)]
pub struct Socket {
    pub kind: String,
    /// The marker's whole name.
    pub name: String,
    pub pos: Vec3,
    /// Unit, the marker's local +Z.
    pub facing: Vec3,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PartGeom {
    pub tris: Vec<Tri>,
    pub sockets: Vec<Socket>,
    /// The box of its vertices.
    pub min: Vec3,
    pub max: Vec3,
    /// Draws one instance sends (a model's submeshes, one at least).
    pub draws: u32,
    pub materials: BTreeSet<String>,
    pub textures: BTreeSet<u32>,
    /// The triangles of its textured submeshes, with their UVs: what
    /// `texel_density` and `trims` are checked on.
    pub faces: Vec<PartFace>,
}

/// A textured triangle of a part, in the part's space.
#[derive(Clone, Debug, PartialEq)]
pub struct PartFace {
    pub model: String,
    /// 0-based; 0 for a model without submeshes.
    pub submesh: usize,
    /// The handle of the base texture it draws.
    pub texture: u32,
    pub positions: [Vec3; 3],
    /// As the engine samples them: 1.0 is the whole picture, V down.
    pub uvs: [Vec2; 3],
}

/// A scene with one instance of `prefab` at the origin.
fn alone(prefab: &str) -> Scene {
    let mut scene = Scene::new("kit-part");
    let mut e = Entity::new("part");
    e.prefab = Some(PrefabInstance::new(prefab));
    scene.entities.push(e);
    scene
}

/// The models `prefab` draws on `target`, by handle and logical path: what a
/// caller bakes before it asks for the geometry.
pub fn models_of(lib: &Library, prefab: &str, target: Target) -> Vec<(ModelId, String)> {
    resolve_for(&alone(prefab), lib, 0.0, target)
        .items
        .into_iter()
        .filter_map(|i| i.model)
        .collect()
}

/// The geometry of `prefab` on `target`.
pub fn part_geom<'m>(
    lib: &Library,
    prefab: &str,
    target: Target,
    meshes: &Meshes<'m>,
) -> Result<PartGeom, String> {
    let resolved = resolve_for(&alone(prefab), lib, 0.0, target);
    if let Some(w) = resolved.warnings.first() {
        return Err(w.clone());
    }
    let mut out = PartGeom {
        tris: Vec::new(),
        sockets: Vec::new(),
        min: Vec3::new(f32::MAX, f32::MAX, f32::MAX),
        max: Vec3::new(f32::MIN, f32::MIN, f32::MIN),
        draws: 0,
        materials: BTreeSet::new(),
        textures: BTreeSet::new(),
        faces: Vec::new(),
    };
    for item in &resolved.items {
        let Some((id, path)) = &item.model else {
            continue;
        };
        let blob = meshes(*id).ok_or_else(|| {
            format!(
                "model `{path}` has no baked mesh on {} (declare it in assets/manifest.toml)",
                target.key()
            )
        })?;
        let mesh = Mesh::from_tmdl(blob).map_err(|e| format!("model `{path}`: {e:?}"))?;
        let at = |i: usize| item.matrix.transform_point(mesh.position(i));
        for i in 0..mesh.vertex_count {
            let p = at(i);
            out.min = Vec3::new(out.min.x.min(p.x), out.min.y.min(p.y), out.min.z.min(p.z));
            out.max = Vec3::new(out.max.x.max(p.x), out.max.y.max(p.y), out.max.z.max(p.z));
        }
        for t in 0..mesh.index_count / 3 {
            let v = std::array::from_fn(|k| at(mesh.index(t * 3 + k) as usize));
            out.tris.push(Tri(v));
        }
        out.draws += mesh.submesh_draws().max(1) as u32;
        if let Some(m) = &item.material {
            out.materials.insert(m.clone());
        }
        for t in [item.params.texture, mesh.default_texture()]
            .into_iter()
            .flatten()
        {
            out.textures.insert(t.0);
        }
        for i in 0..mesh.submesh_count() {
            if let Some(t) = mesh.submesh(i).and_then(|s| s.texture) {
                out.textures.insert(t.0);
            }
        }
        faces(item, path, mesh, &mut out.faces);
        for m in mesh.markers() {
            let Some(kind) = socket_type(m.name) else {
                continue;
            };
            let Some(world) = mesh.marker_world(m.name, None, &item.matrix) else {
                continue;
            };
            let pos = world.transform_point(Vec3::ZERO);
            let facing = world.transform_dir(Vec3::new(0.0, 0.0, 1.0)).normalized();
            out.sockets.push(Socket {
                kind: kind.to_string(),
                name: m.name.to_string(),
                pos,
                facing,
            });
        }
    }
    if out.tris.is_empty() {
        return Err(format!("`{prefab}` draws no triangles on {}", target.key()));
    }
    Ok(out)
}

/// The textured triangles of `item`'s draw, split by submesh as a backend
/// splits it, each with its own material's texture over the baked one.
fn faces(item: &DrawItem, model: &str, mesh: Mesh, out: &mut Vec<PartFace>) {
    let split = item.params.submesh == 0 && mesh.submesh_count() > 0;
    let count = match (split, item.surfaces.is_empty()) {
        (false, _) => 1,
        (true, true) => mesh.submesh_count(),
        (true, false) => item.surfaces.len().min(mesh.submesh_count()),
    };
    for n in 0..count {
        let (submesh, part, params) = if split {
            let own = item
                .surfaces
                .get(n)
                .map_or(item.params, |s| s.over(&item.params));
            (n, mesh.with_submesh(n as u8 + 1), own)
        } else {
            let n = (item.params.submesh as usize).saturating_sub(1);
            (n, mesh.with_submesh(item.params.submesh), item.params)
        };
        let Some(texture) = part.texture_for(&params) else {
            continue;
        };
        for t in 0..part.index_count / 3 {
            let at = [0, 1, 2].map(|k| part.index(t * 3 + k) as usize);
            out.push(PartFace {
                model: model.to_string(),
                submesh,
                texture: texture.0,
                positions: at.map(|i| item.matrix.transform_point(part.position(i))),
                uvs: at.map(|i| part.uv(i)),
            });
        }
    }
}
