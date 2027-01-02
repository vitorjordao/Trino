//! Static merging: clusters of what never moves (issue #378, ADR 0134).
//!
//! Each `static` item is cut into *parts* (one per submesh it draws). Parts of
//! the same cell (and proxy root, or square outside) and the same material
//! state become one mesh with the transforms baked in, up to the target's
//! [`Limits`]. What the target would draw is what is baked: the matrix places
//! the vertices, and the normals and windings follow the target's own rules
//! ([`baked`]), so the picture is the same merged or not.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};

use trino_core::math3d::sqrt;
use trino_core::quality::QualitySettings;
use trino_core::scene::LOD_RETURN;
use trino_core::shadow::{ShadowCast, ShadowTier};
use trino_core::{
    Blend, LayersId, Mat34, Mesh, ModelParams, NO_CELL, Shading, SpriteAlpha, SpriteId, Surface,
    Vec3, asset_id,
};
use trino_scene::art::MergeDef;
use trino_scene::{DrawItem, LodDraw, Target};

use super::{
    Edit, GenModel, GenNode, Input, Kind, MeshSource, Products, Request, StageReport, Stages,
    gen_name, groups_for, held_by, key, proxy,
};
use crate::model::{MeshData, lost_section};
use crate::simplify::SOCKET;

/// How far a cluster reaches, per target (design §7.5): small enough that
/// culling still works, and on the N64 that the whole-mesh sphere still
/// removes it and it stays on the RSP.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Limits {
    /// Side of the grid square outside every cell and proxy, metres.
    pub square: f32,
    /// Half-diagonal of a cluster's box, metres.
    pub radius: f32,
    pub vertices: usize,
    /// The largest piece (half-diagonal of its box, metres) that joins
    /// others where the platform draws with a depth sort (PC and Web).
    pub piece: f32,
}

/// On the consoles a draw is CPU time whatever its size, and what they merge
/// is decided by their memory budget. The N64's clusters are small, since a
/// draw the camera or a lamp reaches is the CPU's whole. The 3DS's are larger:
/// only a draw with a vertex at the near plane is. On the PC and the Web a
/// draw is cheap and its place in the front-to-back order is not: a big piece
/// in a cluster is shaded behind what is nearer, which costs more than its
/// draw (ADR 0134, "Measured"). So only small pieces merge there.
pub fn limits(target: Target) -> Limits {
    let (square, radius, vertices, piece) = match target.base() {
        Target::N64 => (8.0, 8.0, 1_536, 8.0),
        Target::N3ds => (16.0, 16.0, 8_192, 16.0),
        _ => (8.0, 6.0, u16::MAX as usize, 2.0),
    };
    Limits {
        square,
        radius,
        vertices,
        piece,
    }
}

/// The most copies of one mesh a PC or Web scene may have for them to be
/// merged: past it they are better left to draw as instanced calls.
const MOST_COPIES: u32 = 8;

/// What a call costs the CPU, microseconds, measured on the reference street
/// (ADR 0134, "Measured"): the PC's from the draw zone of a trace, WebGL2's
/// in Chromium from the frame. The N64's is the cost model's.
const PC_US_PER_DRAW: f32 = 0.6;
const WEB_US_PER_DRAW: f32 = 1.5;

/// The budget of a scene's merged copies and proxies, KB (`[products]
/// merge_kb` of `trino.toml`): memory on a console, memory and download on
/// the PC and the Web.
fn default_merge_kb(target: Target) -> u64 {
    match target {
        Target::N64 => 64,
        Target::N64Expanded => 256,
        Target::Pc => 16_384,
        Target::Web => 4_096,
        _ => 512,
    }
}

/// `[products] merge_kb` of the project's `trino.toml`: one number for every
/// console, or a table by target (`n64`, `n64_expanded`, `3ds`, `n3ds_new`,
/// `pc`, `web`).
pub(crate) fn merge_kb(meshes: &dyn MeshSource, target: Target) -> Result<u64, String> {
    let default = default_merge_kb(target);
    let Some(text) = meshes.side("trino.toml") else {
        return Ok(default);
    };
    let text = std::str::from_utf8(&text).map_err(|e| format!("trino.toml: {e}"))?;
    let table: toml::Table = toml::from_str(text).map_err(|e| format!("trino.toml: {e}"))?;
    let Some(value) = table.get("products").and_then(|p| p.get("merge_kb")) else {
        return Ok(default);
    };
    let bad = || {
        "trino.toml: `[products] merge_kb` must be a whole number or a table of them".to_string()
    };
    let number = |v: &toml::Value| {
        v.as_integer()
            .and_then(|n| u64::try_from(n).ok())
            .ok_or_else(bad)
    };
    match value.as_table() {
        None => {
            let all = number(value)?;
            let console = matches!(target.base(), Target::N64 | Target::N3ds);
            Ok(if console { all } else { default })
        }
        Some(by) => {
            const KEYS: [&str; 6] = ["n64", "n64_expanded", "3ds", "n3ds_new", "pc", "web"];
            if let Some(unknown) = by.keys().find(|k| !KEYS.contains(&k.as_str())) {
                return Err(format!(
                    "trino.toml: `[products] merge_kb` has no target `{unknown}` (n64, n64_expanded, 3ds, n3ds_new, pc, web)"
                ));
            }
            match by.get(target.key()) {
                Some(v) => number(v),
                None => Ok(default),
            }
        }
    }
}

/// The textures an item's own params name: what the key hashes with
/// [`mesh_textures`].
pub(crate) fn textures_of(item: &DrawItem, out: &mut BTreeSet<u32>) {
    out.extend(item.params.texture.map(|t| t.0));
    out.extend(item.surfaces.iter().filter_map(|s| s.texture.map(|t| t.0)));
}

/// The textures a model was baked with.
pub(crate) fn mesh_textures(mesh: &Mesh<'_>, out: &mut BTreeSet<u32>) {
    out.extend(mesh.default_texture().map(|t| t.0));
    let subs = (0..mesh.submesh_count()).filter_map(|i| mesh.submesh(i));
    out.extend(subs.filter_map(|s| s.texture.map(|t| t.0)));
}

/// The bytes of the master the sprite `id` is drawn from on the target.
/// `None`: no sprite of the manifest has that handle.
pub(crate) fn texture_source(req: &Request<'_>, id: u32) -> Option<Vec<u8>> {
    let (_, decl) = req
        .manifest
        .sprites
        .iter()
        .find(|(name, _)| asset_id(&format!("sprites/{name}")) == id)?;
    let platform = crate::Platform::of(req.target);
    let chain = std::iter::once(platform).chain(platform.fallback());
    let mut places: Vec<String> = chain
        .map(|p| format!("assets/{}/{}", p.key(), decl.file))
        .collect();
    places.push(format!("assets/shared/{}", decl.file));
    places
        .iter()
        .find_map(|p| req.meshes.side(p))
        .map(|b| b.into_owned())
}

/// Whether the texture `id` blends (so the draws that sample it are drawn
/// back to front and can't be joined). One whose master can't be read is
/// taken to.
fn texture_blends(req: &Request<'_>, id: u32, seen: &mut BTreeMap<u32, bool>) -> bool {
    *seen.entry(id).or_insert_with(|| {
        !matches!(
            texture_alpha(req, id),
            Some(SpriteAlpha::Opaque | SpriteAlpha::Cutout)
        )
    })
}

/// What the alpha of the texture `id`'s master is; `None` when it can't be
/// read.
pub(super) fn texture_alpha(req: &Request<'_>, id: u32) -> Option<SpriteAlpha> {
    let bytes = texture_source(req, id)?;
    let (_, _, rgba) = crate::bake::decode_png_bytes(&bytes, "texture").ok()?;
    Some(SpriteAlpha::of_rgba(&rgba))
}

/// A model of the stage: its bytes and its parsed mesh.
pub(super) struct Source {
    pub(super) bytes: Vec<u8>,
    pub(super) data: MeshData,
    /// A section it has that a joined mesh would lose ([`MERGEABLE`]).
    pub(super) extra: Option<[u8; 4]>,
}

/// The TMDL sections a joined mesh keeps or can do without: the bounds are
/// made again, a skeleton keeps a model apart before this, and no entity with
/// a toon surface is taken. A list of what is allowed, so that a section a
/// later format adds (palette surfaces, leaf flutter) keeps its model as it is
/// until merge learns to carry it.
pub(super) const MERGEABLE: [&[u8]; 8] = [
    b"BNDS", b"SUBM", b"TXUV", b"TXID", b"SLOT", b"MRKR", b"TOON", b"RLFW",
];

#[derive(Default)]
pub(super) struct Sources(BTreeMap<String, Option<Source>>);

impl Sources {
    pub(super) fn load(&mut self, req: &Request<'_>, name: &str) {
        self.0.entry(name.to_string()).or_insert_with(|| {
            let bytes = req.meshes.tmdl(name)?.into_owned();
            let data = MeshData::from_tmdl(&bytes).ok()?;
            let extra = lost_section(&bytes, &MERGEABLE);
            Some(Source { bytes, data, extra })
        });
    }

    pub(super) fn get(&self, name: &str) -> Option<&Source> {
        self.0.get(name)?.as_ref()
    }
}

/// The index range of submesh `sub` (`None`: all of it).
pub(super) fn range(data: &MeshData, sub: Option<usize>) -> (usize, usize) {
    match sub.and_then(|s| data.submeshes.get(s)) {
        Some(s) => (s.first_index as usize, s.index_count as usize),
        None if sub.is_none() || sub == Some(0) => (0, data.indices.len()),
        None => (0, 0),
    }
}

/// The texture a part of `data` would sample, by [`ModelParams::texture`]'s
/// rule: the draw's, else the submesh's, else the model's; none without UVs.
pub(super) fn effective_texture(
    data: &MeshData,
    sub: Option<usize>,
    draw: Option<SpriteId>,
) -> Option<u32> {
    if data.uvs.is_empty() {
        return None;
    }
    let own = sub
        .and_then(|s| data.submeshes.get(s))
        .and_then(|s| s.texture);
    draw.map(|t| t.0).or(own).or(data.texture)
}

/// One level of a part past its first: what it draws there.
#[derive(Clone)]
struct Level {
    /// `lod: Auto` (its start follows the picture).
    auto: bool,
    distance: f32,
    reach: f32,
    /// The model and the submesh of it; `None`: culled.
    mesh: Option<(String, Option<usize>)>,
    texture: Option<u32>,
}

/// One part of a static item: a submesh it draws, with its state.
#[derive(Clone)]
struct Part {
    item: u32,
    sub: Option<usize>,
    mesh: String,
    texture: Option<u32>,
    /// The maps and layers of this submesh (ADR 0121), which the merged
    /// node is drawn with.
    surface: Option<Surface>,
    levels: Vec<Level>,
    /// The state with the texture out of it (the merged mesh carries it).
    params: ModelParams,
    cutoff: Option<u8>,
    always: bool,
    /// Everything that keeps two parts apart, written out.
    state: String,
    /// The part's own box in the world, at its first level.
    lo: Vec3,
    hi: Vec3,
    vertices: usize,
    /// A caster that joins no other: a cluster of its own, about the pivot of
    /// its proxy.
    alone: bool,
    /// On the consoles, the scene's lights that reach the part: a lit draw
    /// is the CPU's.
    lit: Vec<usize>,
}

/// A local light of the scene: where it is and how far it reaches.
pub(super) type Lamp = (Vec3, f32);

/// Whether a local light takes a draw it reaches off the target's fast path.
pub(super) fn lights_matter(target: Target) -> bool {
    matches!(target.base(), Target::N64 | Target::N3ds)
}

/// What the PC and the Web draw as one instanced call, wherever the copies
/// stand: a mesh, its submesh and the texture it samples, as `scene budget`
/// counts calls.
type Call = (String, Option<usize>, Option<u32>);

/// The calls a part takes, at each of its levels of detail (which copy is at
/// which is the camera's, which the bake does not know).
fn calls_of(p: &Part) -> impl Iterator<Item = Call> + '_ {
    let levels = p.levels.iter().filter_map(|l| {
        let (mesh, sub) = l.mesh.as_ref()?;
        Some((mesh.clone(), *sub, l.texture))
    });
    std::iter::once((p.mesh.clone(), p.sub, p.texture)).chain(levels)
}

/// The meshes a cluster of `p` and its like is baked into: a call each.
fn meshes_of(p: &Part) -> isize {
    1 + p.levels.iter().filter(|l| l.mesh.is_some()).count() as isize
}

/// The calls of what the scene draws besides the items in `merging`: those
/// items may share, and how many are one item's alone. An item an earlier
/// stage edits draws its first mesh by itself (a mask, a copy of its own), so
/// that keeps no shared call alive; its other levels may.
fn calls_of_others(
    items: &[DrawItem],
    req: &Request<'_>,
    sources: &mut Sources,
    merging: &BTreeSet<u32>,
    edits: &[(u32, Edit)],
) -> (BTreeSet<Call>, u32) {
    let mut out = BTreeSet::new();
    let mut alone = 0u32;
    for (i, item) in items.iter().enumerate() {
        let Some((_, model)) = &item.model else {
            continue;
        };
        if item.stand_in() || merging.contains(&(i as u32)) {
            continue;
        }
        // (The levels a copy of its own draws, if it has one: a level no
        // source knows is a generated copy, which nothing shares.)
        let mut lod = &item.lod;
        let mut own = false;
        for (_, edit) in edits.iter().filter(|(e, _)| *e == i as u32) {
            match edit {
                Edit::Model { lod: copied, .. } => (lod, own) = (copied, true),
                Edit::Mask { .. } => own = true,
                _ => {}
            }
        }
        if own {
            sources.load(req, model);
            let draws = sources.get(model).map(|s| drawn_subs(item, &s.data).len());
            alone += draws.unwrap_or(1) as u32;
        }
        let levels = lod.iter().filter_map(|l| match &l.draw {
            LodDraw::Model(_, name) => Some(name),
            _ => None,
        });
        for name in (!own).then_some(model).into_iter().chain(levels) {
            sources.load(req, name);
            let Some(source) = sources.get(name) else {
                continue;
            };
            for (sub, params) in drawn_subs(item, &source.data) {
                let texture = effective_texture(&source.data, sub, params.texture);
                out.insert((name.clone(), sub, texture));
            }
        }
    }
    (out, alone)
}

/// Whether `lamp` reaches the sphere around the box `lo`..`hi`.
fn reaches(lamp: &Lamp, lo: Vec3, hi: Vec3) -> bool {
    let (half, to) = ((hi - lo) * 0.5, (lo + hi) * 0.5 - lamp.0);
    sqrt(to.dot(to)) < lamp.1 + sqrt(half.dot(half))
}

/// The longest edge of what `sub` of `data` draws under `matrix`.
fn longest_edge(data: &MeshData, sub: Option<usize>, matrix: &Mat34) -> f32 {
    let (first, count) = range(data, sub);
    let corners = data.indices[first..first + count].as_chunks::<3>().0;
    let at = |i: u32| {
        let [x, y, z] = data.positions[i as usize];
        matrix.transform_point(Vec3::new(x, y, z))
    };
    corners.iter().fold(0.0f32, |most, t| {
        let [a, b, c] = t.map(at);
        [a - b, b - c, c - a]
            .iter()
            .fold(most, |most, e| most.max(sqrt(e.dot(*e))))
    })
}

/// The matrix that only moves to `p`.
pub(super) fn translation(p: Vec3) -> Mat34 {
    let one = Vec3::new(1.0, 1.0, 1.0);
    Mat34::from_rotation_scale_translation(Vec3::ZERO, one, p)
}

/// The maps and layers a submesh is drawn with: its own, else the model's.
pub(super) fn surface_of(item: &DrawItem, sub: Option<usize>) -> Option<Surface> {
    let own = sub.filter(|_| !item.surfaces.is_empty());
    let set = item.sets.get(own.unwrap_or(0)).copied().flatten();
    set.or(item.surface)
}

/// The place of the item, what LOD distances are measured from.
pub(super) fn origin(m: &Mat34) -> Vec3 {
    Vec3::new(m.m[0][3], m.m[1][3], m.m[2][3])
}

/// A level measured from a cluster's or a proxy's pivot, `away` metres from
/// the origin it was measured from, so that it never starts before the one it
/// stands for. An automatic level (`reach` > 0) takes the metres in its reach,
/// which nothing scales; one placed by hand takes them in its distance, which
/// the quality's LOD bias does (down to Low's where a player picks the
/// quality). Both by [`LOD_RETURN`], at which a level already taken comes back.
pub(super) fn farther(distance: f32, reach: f32, away: f32, target: Target) -> (f32, f32) {
    let away = away / LOD_RETURN;
    if reach > 0.0 {
        return (distance, reach + away);
    }
    let bias = match target.base() {
        Target::N64 | Target::N3ds => 1.0,
        _ => QualitySettings::LOW.lod_bias,
    };
    (distance + away / bias, reach)
}

/// Whether the target draws a mirrored or stretched mesh with its normals
/// along the inverse transpose and its winding put right (`Caps::any_scale`:
/// the PC and the Web), or as the matrix turns them (the consoles, which show
/// a mirrored mesh inside out: a merged one must too).
pub(super) fn any_scale(target: Target) -> bool {
    trino_scene::budget::caps_of(target).any_scale
}

/// Whether a cast shadow of the target would change when its casters are
/// joined: the consoles' blob and planar tiers take one receiver and one
/// sphere per caster. A shadow map takes the triangles.
fn merges_casters(target: Target) -> bool {
    trino_scene::budget::caps_of(target).shadow_tier == ShadowTier::Map
}

/// The vertices of one part placed in the world as the target would draw
/// them: positions, normals and the winding.
pub(super) struct Baked {
    pub(super) positions: Vec<[f32; 3]>,
    pub(super) normals: Vec<[f32; 3]>,
    pub(super) colors: Vec<[u8; 4]>,
    pub(super) uvs: Vec<[f32; 2]>,
    pub(super) slots: Vec<u8>,
    /// The march's weights, 255 for a part that has none.
    pub(super) relief: Vec<u8>,
    pub(super) indices: Vec<u32>,
}

impl Baked {
    fn push(&mut self, o: Baked) {
        let first = self.positions.len() as u32;
        self.indices.extend(o.indices.iter().map(|i| i + first));
        self.positions.extend(o.positions);
        self.normals.extend(o.normals);
        self.colors.extend(o.colors);
        self.uvs.extend(o.uvs);
        self.slots.extend(o.slots);
        self.relief.extend(o.relief);
    }

    fn empty() -> Baked {
        Baked {
            positions: Vec::new(),
            normals: Vec::new(),
            colors: Vec::new(),
            uvs: Vec::new(),
            slots: Vec::new(),
            relief: Vec::new(),
            indices: Vec::new(),
        }
    }
}

/// `source`'s submesh `sub` under `matrix`, its positions relative to
/// `pivot`. `textured` keeps UVs, for a texture or for surface maps (a part
/// without them in such a cluster can't happen: its state says neither);
/// `slots` keeps color slots.
pub(super) fn baked(
    source: &Source,
    sub: Option<usize>,
    matrix: &Mat34,
    pivot: Vec3,
    target: Target,
    textured: bool,
    slots: bool,
) -> Baked {
    let data = &source.data;
    let (first, count) = range(data, sub);
    let any = any_scale(target);
    let mirror = any && matrix.mirrors();
    // (What the PC's renderer asks of the original before it takes the
    // inverse transpose: `Mesh::skewed_by`.)
    let skewed = any && Mesh::from_tmdl(&source.bytes).is_ok_and(|m| m.skewed_by(matrix));
    let map = matrix.normal_map();
    let mut out = Baked::empty();
    let mut of_old: Vec<u32> = vec![u32::MAX; data.positions.len()];
    for tri in data.indices[first..first + count].as_chunks::<3>().0 {
        let mut tri = *tri;
        if mirror {
            tri.swap(1, 2);
        }
        for v in tri {
            let v = v as usize;
            if of_old[v] == u32::MAX {
                of_old[v] = out.positions.len() as u32;
                let p = data.positions[v];
                let p = matrix.transform_point(Vec3::new(p[0], p[1], p[2])) - pivot;
                out.positions.push([p.x, p.y, p.z]);
                let n = data.normals[v];
                let n = Vec3::new(n[0], n[1], n[2]);
                let n = if skewed {
                    map.apply(n)
                } else {
                    matrix.transform_dir(n)
                };
                let len2 = n.dot(n);
                let n = if len2 > 0.0 {
                    n * (1.0 / sqrt(len2))
                } else {
                    Vec3::ZERO
                };
                out.normals.push([n.x, n.y, n.z]);
                out.colors.push(data.colors[v]);
                out.relief.push(data.relief.get(v).copied().unwrap_or(255));
                if textured {
                    out.uvs.push(data.uvs.get(v).copied().unwrap_or_default());
                }
                if slots {
                    out.slots.push(data.slots.get(v).copied().unwrap_or(0));
                }
            }
            out.indices.push(of_old[v]);
        }
    }
    out
}

/// The vertices submesh `sub` of `data` uses, and their box under `matrix`.
fn extent(data: &MeshData, sub: Option<usize>, matrix: &Mat34) -> Option<(Vec3, Vec3, usize)> {
    let (first, count) = range(data, sub);
    let used: BTreeSet<u32> = data.indices[first..first + count].iter().copied().collect();
    let mut lo = Vec3::new(f32::MAX, f32::MAX, f32::MAX);
    let mut hi = Vec3::new(f32::MIN, f32::MIN, f32::MIN);
    for &v in &used {
        let p = data.positions[v as usize];
        let p = matrix.transform_point(Vec3::new(p[0], p[1], p[2]));
        lo = Vec3::new(lo.x.min(p.x), lo.y.min(p.y), lo.z.min(p.z));
        hi = Vec3::new(hi.x.max(p.x), hi.y.max(p.y), hi.z.max(p.z));
    }
    (!used.is_empty()).then_some((lo, hi, used.len()))
}

/// Whether every vertex the submesh uses is opaque.
fn opaque(data: &MeshData, sub: Option<usize>) -> bool {
    let (first, count) = range(data, sub);
    data.indices[first..first + count]
        .iter()
        .all(|&v| data.colors[v as usize][3] == 255)
}

/// The submeshes of `data` an item draws with `surfaces`, by the renderer's
/// rule ([`trino_core::Renderer::draw_model_submeshes`]).
pub(super) fn drawn_subs(item: &DrawItem, data: &MeshData) -> Vec<(Option<usize>, ModelParams)> {
    let subs = data.submeshes.len();
    if !item.surfaces.is_empty() {
        return item
            .surfaces
            .iter()
            .enumerate()
            .filter(|&(i, _)| i < subs.max(1))
            .map(|(i, s)| {
                // (The renderer casts the whole model from the first draw;
                // clusters cast each their own triangles, so every part
                // keeps the item's.)
                ((subs > 0).then_some(i), s.over(&item.params))
            })
            .collect();
    }
    let p = item.params;
    match p.submesh {
        0 if subs >= 2 => (0..subs).map(|i| (Some(i), p)).collect(),
        0 => vec![(None, p)],
        n => {
            let i = n as usize - 1;
            if i < subs {
                vec![(Some(i), p)]
            } else if subs == 0 && i == 0 {
                vec![(None, p)]
            } else {
                Vec::new()
            }
        }
    }
}

/// Why a mesh with the section `tag` stays as it is.
fn lost(has: &str, tag: [u8; 4]) -> Cow<'static, str> {
    let tag = String::from_utf8_lossy(&tag);
    format!("{has} mesh data a merged mesh would lose (a `{tag}` section)").into()
}

/// The parts of a static item, or why it stays as it is.
fn parts_of(
    item: &DrawItem,
    index: u32,
    req: &Request<'_>,
    sources: &mut Sources,
    textures: &mut BTreeMap<u32, bool>,
    lamps: &[Lamp],
) -> Result<Vec<Part>, Cow<'static, str>> {
    let art = item.art.as_ref().ok_or("is not static")?;
    let Some((_, model)) = &item.model else {
        return Err("has no model".into());
    };
    let moving =
        item.params.anim.is_some() || item.anim_graph.is_some() || item.character.is_some();
    let why = [
        (art.merge == MergeDef::Never, "`merge: Never`"),
        (moving, "moves"),
        (
            item.stand_in(),
            "is a doorway's stand_in, which the game draws",
        ),
        (
            item.tags.iter().any(|t| t.starts_with("leaf:")),
            "is a door's leaf, which a game moves",
        ),
        (item.params.water.is_some(), "is water"),
        (item.liquid.is_some(), "is a liquid"),
        (item.toon.is_some(), "has a toon surface"),
        (item.outline.is_some(), "has an outline"),
        (item.semantic != [0; 4], "has semantic colors"),
        (
            item.glow.is_some() && !item.lod.is_empty(),
            "glows and has levels of detail",
        ),
    ];
    if let Some((_, why)) = why.iter().find(|(is, _)| *is) {
        return Err((*why).into());
    }
    // (The PC bake adds a graded twin of such a model for its console
    // looks; a joined mesh would have none.)
    let graded = model
        .strip_prefix("models/")
        .and_then(|name| req.manifest.models.get(name));
    if req.target == Target::Pc && graded.is_some_and(|d| d.grading.is_some()) {
        return Err("is graded for the consoles, whose looks on the PC draw it apart".into());
    }
    sources.load(req, model);
    let Some(source) = sources.get(model) else {
        return Err("has a model that does not bake".into());
    };
    if Mesh::from_tmdl(&source.bytes).is_ok_and(|m| m.joint_count() > 0) {
        return Err("has a skeleton".into());
    }
    if let Some(tag) = source.extra {
        return Err(lost("has", tag));
    }
    // (A caster casts its whole model, whatever submesh it draws.)
    let one_of_many =
        item.surfaces.is_empty() && item.params.submesh != 0 && source.data.submeshes.len() >= 2;
    if one_of_many && item.params.shadow != ShadowCast::None {
        return Err("casts the shadow of submeshes it does not draw".into());
    }
    // (A kit's sockets say where two parts meet while a scene is authored; any
    // other marker a game asks for by the node's model.)
    let asked = |m: Mesh| m.markers().any(|k| !k.name.starts_with(SOCKET));
    if Mesh::from_tmdl(&source.bytes).is_ok_and(asked) {
        return Err("has markers, which a game asks for by the node's model".into());
    }
    let drawn = drawn_subs(item, &source.data);
    if drawn.is_empty() {
        return Err("draws no submesh".into());
    }
    // The levels past the first: which model, what kind.
    let mut levels: Vec<PastFirst> = Vec::new();
    for l in &item.lod {
        let draw = match &l.draw {
            LodDraw::Cull => None,
            LodDraw::Impostor(..) => return Err("has an impostor level".into()),
            LodDraw::Model(id, name) => Some((name.clone(), item.is_own(*id))),
        };
        if let Some((_, own)) = &draw
            && !item.surfaces.is_empty()
            && !*own
        {
            return Err("has materials per submesh and a level of another model".into());
        }
        levels.push((l.reach > 0.0, l.distance, l.reach, draw));
    }
    let limit = limits(req.target);
    let mut out = Vec::new();
    let drawn_parts = drawn.len();
    for (sub, params) in drawn {
        let mut params = params;
        if params.blend != Blend::Alpha || params.flags.blend() {
            return Err("blends".into());
        }
        if params.flags.decal() {
            return Err("is a decal".into());
        }
        if params.layers != LayersId::NONE {
            return Err("has texture layers".into());
        }
        let source = sources.get(model).ok_or("has a model that does not bake")?;
        if params.tint.a < 255 || !opaque(&source.data, sub) {
            return Err("is translucent".into());
        }
        // A mesh without texture coordinates ignores its maps.
        let maps = surface_of(item, sub).filter(|_| !source.data.uvs.is_empty());
        if item.surfaces.is_empty()
            && let Some(s) = maps
        {
            params.detail = s.detail.or(params.detail);
        }
        // (A baked scene keeps a node's detail layer in its set.)
        let surface = maps.map(|s| Surface {
            detail: params.detail,
            ..s
        });
        let texture = effective_texture(&source.data, sub, params.texture);
        if let Some(t) = texture
            && texture_blends(req, t, textures)
        {
            return Err("samples a texture that blends".into());
        }
        // A caster that may not join another still moves to its proxy's pivot,
        // alone, to leave on the proxy's frame.
        let caster = match params.shadow {
            ShadowCast::None => None,
            ShadowCast::Blob { .. } => Some("casts a blob, one a caster"),
            _ => (!merges_casters(req.target)).then_some("casts a shadow"),
        };
        if let Some(why) = caster
            && (art.proxy_root.is_none() || drawn_parts > 1)
        {
            return Err((*why).into());
        }
        let Some((lo, hi, vertices)) = extent(&source.data, sub, &item.matrix) else {
            return Err("draws no triangles".into());
        };
        let half = (hi - lo) * 0.5;
        let size = sqrt(half.dot(half));
        if size > limit.radius || vertices > limit.vertices {
            return Err("is too big to merge".into());
        }
        if size > limit.piece && art.merge != MergeDef::Always {
            return Err("is too big to gain: its draw costs less than its overdraw would".into());
        }
        let draw_texture = params.texture;
        let mut most = vertices;
        let mut part_levels = Vec::with_capacity(levels.len());
        for (auto, distance, reach, draw) in &levels {
            let (mesh, texture) = match draw {
                None => (None, None),
                Some((name, own)) => {
                    sources.load(req, name);
                    let Some(level) = sources.get(name) else {
                        return Err("has a level that does not bake".into());
                    };
                    if let Some(tag) = level.extra {
                        return Err(lost("has a level with", tag));
                    }
                    // A level of the bake keeps the model's submeshes; a level
                    // of another model draws whole, with the entity's params.
                    let lsub = if *own {
                        sub
                    } else if sub.is_some() && item.surfaces.is_empty() {
                        sub.filter(|&s| s < level.data.submeshes.len())
                    } else {
                        None
                    };
                    if !*own && sub.is_some() && lsub.is_none() {
                        return Err("has a level with other submeshes".into());
                    }
                    if surface.is_some() && level.data.uvs.is_empty() {
                        return Err("has a level without texture coordinates".into());
                    }
                    if !opaque(&level.data, lsub) {
                        return Err("has a translucent level".into());
                    }
                    let t = effective_texture(&level.data, lsub, draw_texture);
                    if let Some(t) = t
                        && texture_blends(req, t, textures)
                    {
                        return Err("samples a texture that blends".into());
                    }
                    most = most.max(extent(&level.data, lsub, &item.matrix).map_or(0, |e| e.2));
                    (Some((name.clone(), lsub)), t)
                }
            };
            part_levels.push(Level {
                auto: *auto,
                distance: *distance,
                reach: *reach,
                mesh,
                texture,
            });
        }
        if most > limit.vertices {
            return Err("is too big to merge".into());
        }
        // The N64 draws a long edge in a textured or fogged draw on the CPU,
        // split, and the whole draw with it. The bake knows neither the fog
        // nor the camera, so such a piece joins nothing.
        let n64 = req.target.base() == Target::N64 && art.merge != MergeDef::Always;
        if n64 {
            let meshes = std::iter::once(Some((model.clone(), sub)))
                .chain(part_levels.iter().map(|l| l.mesh.clone()));
            let long = meshes.flatten().any(|(name, sub)| {
                sources.get(&name).is_some_and(|s| {
                    longest_edge(&s.data, sub, &item.matrix) > trino_core::render3d::DEPTH_SPLIT
                })
            });
            if long {
                return Err(
                    "has an edge long enough to be split, which takes a draw off the RSP".into(),
                );
            }
        }
        // Likewise a local light: what it reaches is the CPU's, on the N64's
        // RSP and on the 3DS's GPU.
        let lamplit = lights_matter(req.target)
            && art.merge != MergeDef::Always
            && params.shading != Shading::Unlit;
        let lit: Vec<usize> = (0..lamps.len())
            .filter(|&i| lamplit && reaches(&lamps[i], lo, hi))
            .collect();
        params.texture = None;
        params.submesh = 0;
        params.anim = None;
        let always = art.merge == MergeDef::Always;
        // (A start placed by hand is kept: one culled at 10 m and one at 100 m
        // share nothing. The bake's own differ with every mesh.)
        let shape: Vec<(bool, bool, Option<u32>, Option<u32>)> = part_levels
            .iter()
            .map(|l| {
                let hand = (!l.auto || l.mesh.is_none()).then_some(l.distance.to_bits());
                (l.auto, l.mesh.is_some(), l.texture, hand)
            })
            .collect();
        // (No product spans two cells: a room's pieces hide with it.)
        let state = format!(
            "{params:?}{texture:?}{surface:?}{:?}{shape:?}{always}{}{:?}{lit:?}",
            item.alpha_cutoff,
            item.cell,
            caster.map(|_| index),
        );
        out.push(Part {
            item: index,
            sub,
            mesh: model.clone(),
            texture,
            surface,
            levels: part_levels,
            params,
            cutoff: item.alpha_cutoff,
            always,
            state,
            lo,
            hi,
            vertices: most,
            alone: caster.is_some(),
            lit,
        });
    }
    Ok(out)
}

/// A level past the first: whether the bake placed it, its distance and reach,
/// and the model with whether it is the item's own (`None`: culled).
type PastFirst = (bool, f32, f32, Option<(String, bool)>);

/// What products of the proxy root `root` are named after: its name, with its
/// place in the scene when another root has the name too.
pub(super) fn root_name(items: &[DrawItem], root: u32) -> String {
    let Some(item) = items.get(root as usize) else {
        return String::new();
    };
    let shared = items.iter().enumerate().any(|(i, other)| {
        let is_root = other
            .art
            .as_ref()
            .is_some_and(|a| a.proxy_root == Some(i as u32));
        is_root && i as u32 != root && other.name == item.name
    });
    match shared {
        true => format!("{}#{:?}", item.name, item.owner),
        false => item.name.clone(),
    }
}

/// Where a cluster belongs: a proxy root, else a cell, else a square.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord)]
enum Place {
    Root(u32),
    Cell(u8),
    Square(i32, i32),
}

fn place_of(part: &Part, item: &DrawItem, limit: &Limits) -> Place {
    if let Some(root) = item.art.as_ref().and_then(|a| a.proxy_root) {
        return Place::Root(root);
    }
    if item.cell != NO_CELL {
        return Place::Cell(item.cell);
    }
    let c = (part.lo + part.hi) * 0.5;
    let square = |v: f32| (v / limit.square).floor() as i32;
    Place::Square(square(c.x), square(c.z))
}

/// Interleaved bits of a position in metres: parts near in the world are near
/// in the order.
fn morton(c: Vec3) -> u64 {
    let axis = |v: f32| ((v.floor() as i64).clamp(-32_768, 32_767) + 32_768) as u64;
    let spread = |mut v: u64| {
        v &= 0xffff;
        v = (v | (v << 16)) & 0x0000_ffff_0000_ffff;
        v = (v | (v << 8)) & 0x00ff_00ff_00ff_00ff;
        v = (v | (v << 4)) & 0x0f0f_0f0f_0f0f_0f0f;
        v = (v | (v << 2)) & 0x3333_3333_3333_3333;
        (v | (v << 1)) & 0x5555_5555_5555_5555
    };
    spread(axis(c.x)) | (spread(axis(c.z)) << 1)
}

/// A cluster: indices into the parts of one place and state, in order.
struct Cluster {
    place: Place,
    parts: Vec<usize>,
    /// Its place in the group of its place and state.
    nth: usize,
}

/// Parts of one place and state, packed in Morton order while the box and the
/// vertices stay under the limits.
fn pack(parts: &[Part], items: &[DrawItem], skip: &BTreeSet<u32>, limit: &Limits) -> Vec<Cluster> {
    let mut groups: BTreeMap<(Place, &str), Vec<usize>> = BTreeMap::new();
    for (i, p) in parts.iter().enumerate() {
        if skip.contains(&p.item) {
            continue;
        }
        let place = place_of(p, &items[p.item as usize], limit);
        groups.entry((place, &p.state)).or_default().push(i);
    }
    let mut out = Vec::new();
    for ((place, _), mut group) in groups {
        group.sort_by_key(|&i| {
            let p = &parts[i];
            let c = (p.lo + p.hi) * 0.5;
            (morton(c), (c.y * 16.0).floor() as i64, p.item, p.sub)
        });
        let mut nth = 0;
        let mut now: Vec<usize> = Vec::new();
        let mut bounds = (Vec3::ZERO, Vec3::ZERO);
        let mut verts = 0;
        for i in group {
            let p = &parts[i];
            let (lo, hi) = match now.is_empty() {
                true => (p.lo, p.hi),
                false => (
                    Vec3::new(
                        bounds.0.x.min(p.lo.x),
                        bounds.0.y.min(p.lo.y),
                        bounds.0.z.min(p.lo.z),
                    ),
                    Vec3::new(
                        bounds.1.x.max(p.hi.x),
                        bounds.1.y.max(p.hi.y),
                        bounds.1.z.max(p.hi.z),
                    ),
                ),
            };
            let half = (hi - lo) * 0.5;
            let full = !now.is_empty()
                && (sqrt(half.dot(half)) > limit.radius || verts + p.vertices > limit.vertices);
            if full {
                out.push(Cluster {
                    place: place.clone(),
                    parts: std::mem::take(&mut now),
                    nth,
                });
                nth += 1;
                bounds = (p.lo, p.hi);
                verts = p.vertices;
            } else {
                bounds = (lo, hi);
                verts += p.vertices;
            }
            now.push(i);
        }
        out.push(Cluster {
            place,
            parts: now,
            nth,
        });
    }
    out
}

/// What a cluster is baked into.
struct Made {
    models: Vec<GenModel>,
    node: GenNode,
    bytes: u64,
    identity: String,
}

fn box_of(parts: &[Part], c: &Cluster) -> (Vec3, Vec3) {
    c.parts.iter().fold(
        (
            Vec3::new(f32::MAX, f32::MAX, f32::MAX),
            Vec3::new(f32::MIN, f32::MIN, f32::MIN),
        ),
        |(lo, hi), &i| {
            let p = &parts[i];
            (
                Vec3::new(lo.x.min(p.lo.x), lo.y.min(p.lo.y), lo.z.min(p.lo.z)),
                Vec3::new(hi.x.max(p.hi.x), hi.y.max(p.hi.y), hi.z.max(p.hi.z)),
            )
        },
    )
}

/// The cluster's meshes and node.
fn build(
    c: &Cluster,
    parts: &[Part],
    input: &Input<'_, '_>,
    sources: &Sources,
) -> Result<Made, String> {
    let resolved = input.resolved;
    let req = input.req;
    let first = &parts[c.parts[0]];
    // Under a proxy every cluster shares its root's place, so that they all
    // switch on the same frame (design §7.7); else the middle of the box, on
    // a 1/16 m step.
    let pivot = match c.place {
        Place::Root(root) => resolved
            .items
            .get(root as usize)
            .map_or(Vec3::ZERO, |r| origin(&r.matrix)),
        _ => {
            let (lo, hi) = box_of(parts, c);
            let step = |v: f32| (v * 16.0).floor() / 16.0;
            let m = (lo + hi) * 0.5;
            Vec3::new(step(m.x), step(m.y), step(m.z))
        }
    };
    let (place, cell) = match c.place {
        Place::Root(root) => (
            root_name(&resolved.items, root),
            resolved.items[first.item as usize].cell,
        ),
        Place::Cell(cell) => (format!("cell{cell}"), cell),
        Place::Square(x, z) => (format!("sq:{x},{z}"), NO_CELL),
    };
    let identity = format!("{place}|{:08x}|{}", asset_id(&first.state), c.nth);
    let scene = format!("scenes/{}", req.scene);
    let groups = groups_for(req.manifest, &scene, &resolved.cell_groups, Some(cell));
    let slots = first.params.palette.is_some();
    let items: BTreeSet<u32> = c.parts.iter().map(|&i| parts[i].item).collect();
    let mut models = Vec::new();
    let mut bytes = 0;
    // Level `k`: 0 is the first mesh, then one a level of the chain.
    let mut mesh_of = |k: usize, texture: Option<u32>| -> Result<usize, String> {
        let mut all = Baked::empty();
        for &i in &c.parts {
            let p = &parts[i];
            let (name, sub) = match k.checked_sub(1) {
                None => (&p.mesh, p.sub),
                Some(l) => match &p.levels[l].mesh {
                    Some((name, sub)) => (name, *sub),
                    None => continue,
                },
            };
            let source = sources.get(name).ok_or("a level's model was not loaded")?;
            let matrix = &resolved.items[p.item as usize].matrix;
            all.push(baked(
                source,
                sub,
                matrix,
                pivot,
                req.target,
                texture.is_some() || first.surface.is_some(),
                slots,
            ));
        }
        let data = MeshData {
            positions: all.positions,
            normals: all.normals,
            colors: all.colors,
            uvs: all.uvs,
            indices: all.indices,
            texture,
            // (The maps need the coordinates without a texture too.)
            keep_uvs: first.surface.is_some(),
            slots: all.slots,
            // (Written only where some part's strip takes a share.)
            relief: match all.relief.iter().any(|&w| w != 255) {
                true => all.relief,
                false => Vec::new(),
            },
            ..MeshData::default()
        };
        let tmdl = data
            .encode()
            .map_err(|e| format!("cluster {identity}: {e}"))?;
        let name = match k {
            0 => gen_name(req.scene, Kind::Cluster, &identity),
            k => gen_name(req.scene, Kind::Cluster, &format!("{identity}|lod{k}")),
        };
        let mut h = key::Fnv::new();
        h.bytes(&tmdl);
        bytes += tmdl.len() as u64;
        models.push(GenModel {
            id: trino_core::ModelId(asset_id(&name)),
            name,
            kind: Kind::Cluster,
            hash: h.0,
            tris: (data.indices.len() / 3) as u32,
            from: items.len() as u32,
            tmdl,
            groups: groups.clone(),
        });
        Ok(models.len() - 1)
    };
    let base = mesh_of(0, first.texture)?;
    let mut lod = Vec::new();
    for (l, level) in first.levels.iter().enumerate() {
        let mut distance = 0.0f32;
        let mut reach = 0.0f32;
        for &i in &c.parts {
            let p = &parts[i];
            let at = &p.levels[l];
            // How far the item stands from where the cluster is measured.
            let d = origin(&resolved.items[p.item as usize].matrix) - pivot;
            let (d, r) = farther(at.distance, at.reach, sqrt(d.dot(d)), req.target);
            distance = distance.max(d);
            reach = reach.max(r);
        }
        let mesh = match &level.mesh {
            Some(_) => Some(mesh_of(l + 1, level.texture)?),
            None => None,
        };
        lod.push((distance, reach, mesh));
    }
    let material = {
        let mut names = c
            .parts
            .iter()
            .map(|&i| &resolved.items[parts[i].item as usize].material);
        let first = names.next().cloned().flatten();
        names.all(|m| *m == first).then_some(first).flatten()
    };
    let node = GenNode {
        name: format!("gen/cluster-{:08x}", asset_id(&identity)),
        matrix: translation(pivot),
        model: Some(base),
        cell,
        material,
        params: first.params,
        lod,
        blob: None,
        alpha_cutoff: first.cutoff,
        surface: first.surface,
        root: match c.place {
            Place::Root(root) => Some(root),
            _ => None,
        },
        authored: None,
    };
    Ok(Made {
        models,
        node,
        bytes,
        identity,
    })
}

/// Of one cluster: whether it is baked (`None`: one part outside every
/// proxy, which is baked only beside the rest of its item), and what to say
/// of it.
type Verdict = (Option<bool>, String);

/// The lone clusters each item brings when it merges: its other parts, each a
/// new mesh of its own.
fn lone_parts(
    made: &[(Cluster, Made)],
    out: &[Verdict],
    parts: &[Part],
) -> BTreeMap<u32, Vec<usize>> {
    let mut lone: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for (i, ((c, _), v)) in made.iter().zip(out).enumerate() {
        if v.0.is_none() {
            lone.entry(parts[c.parts[0]].item).or_default().push(i);
        }
    }
    lone
}

/// On the PC and the Web a merge is taken only where it lowers the scene's
/// calls. The copies of a mesh are one call as long as one of them stays, so
/// what counts is the calls that leave the scene altogether, against the
/// meshes the clusters add; `alive` are the calls something else draws.
///
/// Returns the clusters of `open` that are left apart: one whose absence adds
/// no call, and every one of a group that shares meshes and would not save a
/// call together. A `fixed` cluster is baked whatever this says.
fn costing_calls(
    made: &[(Cluster, Made)],
    parts: &[Part],
    alive: &BTreeSet<Call>,
    fixed: &[bool],
    open: &[bool],
    lone: &[bool],
) -> BTreeSet<usize> {
    let calls: Vec<Vec<Call>> = parts.iter().map(|p| calls_of(p).collect()).collect();
    let meshes: Vec<isize> = (made.iter())
        .map(|(c, _)| meshes_of(&parts[c.parts[0]]))
        .collect();
    let items: Vec<BTreeSet<u32>> = (made.iter())
        .map(|(c, _)| c.parts.iter().map(|&p| parts[p].item).collect())
        .collect();
    let mut taken: Vec<bool> = (0..made.len()).map(|i| open[i] && !fixed[i]).collect();
    // How many clusters that are baked hold each item: a part alone in its
    // cluster is baked while one does.
    let mut holders: BTreeMap<u32, u32> = BTreeMap::new();
    let mut alone: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
    for i in 0..made.len() {
        if taken[i] || fixed[i] {
            for &item in &items[i] {
                *holders.entry(item).or_default() += 1;
            }
        }
        if lone[i] {
            let item = parts[made[i].0.parts[0]].item;
            alone.entry(item).or_default().push(i);
        }
    }
    let baked = |i: usize, taken: &[bool], holders: &BTreeMap<u32, u32>| {
        let held = || holders.get(&parts[made[i].0.parts[0]].item) > Some(&0);
        taken[i] || fixed[i] || (lone[i] && held())
    };
    // The parts still drawn as their items have them, by call.
    let mut standing: BTreeMap<&Call, u32> = BTreeMap::new();
    for (i, (c, _)) in made.iter().enumerate() {
        if !baked(i, &taken, &holders) {
            for call in c.parts.iter().flat_map(|&p| &calls[p]) {
                *standing.entry(call).or_default() += 1;
            }
        }
    }
    loop {
        // The cluster that leaving out costs the fewest calls.
        let worst = (0..made.len())
            .filter(|&i| taken[i])
            .map(|i| {
                let freed: Vec<usize> = (items[i].iter())
                    .filter(|item| holders[item] == 1)
                    .filter_map(|item| alone.get(item))
                    .flatten()
                    .copied()
                    .collect();
                let back: BTreeSet<&Call> = (freed.iter().chain([&i]))
                    .flat_map(|&c| &made[c].0.parts)
                    .flat_map(|&p| &calls[p])
                    .filter(|c| !alive.contains(c) && !standing.contains_key(c))
                    .collect();
                let gone: isize = freed.iter().chain([&i]).map(|&c| meshes[c]).sum();
                let costs = back.len() as isize - gone;
                (costs, &made[i].1.identity, i, freed)
            })
            .min();
        let Some((costs, _, i, freed)) = worst else {
            break;
        };
        if costs > 0 {
            break;
        }
        taken[i] = false;
        for &c in freed.iter().chain([&i]) {
            for call in made[c].0.parts.iter().flat_map(|&p| &calls[p]) {
                *standing.entry(call).or_default() += 1;
            }
        }
        for item in &items[i] {
            *holders.entry(*item).or_default() -= 1;
        }
    }
    // Groups that share an item or a call that leaves: each must save.
    let mut group: Vec<usize> = (0..made.len()).collect();
    fn top(group: &mut [usize], mut i: usize) -> usize {
        while group[i] != i {
            group[i] = group[group[i]];
            i = group[i];
        }
        i
    }
    let moving: Vec<usize> = (0..made.len())
        .filter(|&i| !fixed[i] && baked(i, &taken, &holders))
        .collect();
    let mut by_call: BTreeMap<&Call, usize> = BTreeMap::new();
    let mut by_item: BTreeMap<u32, usize> = BTreeMap::new();
    for &i in &moving {
        for &p in &made[i].0.parts {
            let mut joins = vec![*by_item.entry(parts[p].item).or_insert(i)];
            for call in &calls[p] {
                if !alive.contains(call) && !standing.contains_key(call) {
                    joins.push(*by_call.entry(call).or_insert(i));
                }
            }
            for other in joins {
                let (a, b) = (top(&mut group, i), top(&mut group, other));
                group[a] = b;
            }
        }
    }
    let mut saves: BTreeMap<usize, isize> = BTreeMap::new();
    for &i in &moving {
        *saves.entry(top(&mut group, i)).or_default() -= meshes[i];
    }
    for &i in by_call.values() {
        *saves.entry(top(&mut group, i)).or_default() += 1;
    }
    (0..made.len())
        .filter(|&i| open[i] && !fixed[i])
        .filter(|&i| !taken[i] || saves[&top(&mut group, i)] <= 0)
        .collect()
}

/// Which clusters are baked, within `budget` KB less the `reserved` bytes the
/// proxies take.
fn decide(
    made: &[(Cluster, Made)],
    parts: &[Part],
    req: &Request<'_>,
    budget: u64,
    reserved: u64,
    lamps: &[Lamp],
    alive: Option<&BTreeSet<Call>>,
) -> Vec<Verdict> {
    let describe = |m: &Made, n: usize| {
        let mut s = format!(
            "{}: {n} parts into 1 draw, {:.1} KB",
            m.identity,
            m.bytes as f64 / 1024.0
        );
        if req.target.base() == Target::N64 {
            let us = trino_core::perf::N64_COST.us_per_rsp_draw;
            s += &format!(", saves {:.1} us of N64 CPU", us * (n - 1) as f32);
        }
        s
    };
    // The clusters the budget decides, below, in the order of what they buy.
    let mut open = vec![false; made.len()];
    let mut out: Vec<Verdict> = made
        .iter()
        .enumerate()
        .map(|(i, (c, m))| {
            let n = c.parts.len();
            let first = &parts[c.parts[0]];
            let moved = n == 1 && first.alone;
            if n < 2 && !moved {
                return (None, String::new());
            }
            if moved {
                open[i] = true;
                let said = format!(
                    "{}: a caster moved to its proxy's pivot, {:.1} KB",
                    m.identity,
                    m.bytes as f64 / 1024.0
                );
                return (Some(false), said);
            }
            if first.always {
                let said = format!("merged {} (`merge: Always`)", describe(m, n));
                return (Some(true), said);
            }
            // (Its members share the lamps that reach them; the joined box
            // may reach one that none of them does.)
            let (lo, hi) = box_of(parts, c);
            let lit = lights_matter(req.target)
                && first.params.shading != Shading::Unlit
                && (0..lamps.len()).any(|l| !first.lit.contains(&l) && reaches(&lamps[l], lo, hi));
            if lit {
                let why = "a light would reach the joined draw and take it off the RSP";
                let said = format!("kept apart {}: {why}", describe(m, n));
                return (Some(false), said);
            }
            open[i] = true;
            (Some(false), describe(m, n))
        })
        .collect();
    if let Some(alive) = alive {
        let fixed: Vec<bool> = (made.iter().zip(&out))
            .map(|((c, _), v)| {
                v.0 == Some(true)
                    || (v.0.is_some() && c.parts.len() == 1 && parts[c.parts[0]].alone)
            })
            .collect();
        let lone: Vec<bool> = out.iter().map(|v| v.0.is_none()).collect();
        for i in costing_calls(made, parts, alive, &fixed, &open, &lone) {
            open[i] = false;
            let (c, m) = &made[i];
            let why = "would not lower the scene's calls";
            out[i] = (
                Some(false),
                format!("kept apart {}: {why}", describe(m, c.parts.len())),
            );
        }
    }
    let lone = lone_parts(made, &out, parts);
    // The lone parts a cluster's items bring that none brought before.
    let brings = |i: usize, paid: &BTreeSet<usize>| -> BTreeSet<usize> {
        let items = made[i].0.parts.iter().map(|&p| parts[p].item);
        items
            .filter_map(|item| lone.get(&item))
            .flatten()
            .copied()
            .filter(|l| !paid.contains(l))
            .collect()
    };
    let cost = |i: usize, brought: &BTreeSet<usize>| -> u64 {
        made[i].1.bytes + brought.iter().map(|&l| made[l].1.bytes).sum::<u64>()
    };
    let room = budget.saturating_mul(1024).saturating_sub(reserved);
    let mut paid: BTreeSet<usize> = BTreeSet::new();
    let mut used = 0u64;
    for (i, v) in out.iter().enumerate() {
        if v.0 == Some(true) {
            let brought = brings(i, &paid);
            used += cost(i, &brought);
            paid.extend(brought);
        }
    }
    let mut order: Vec<usize> = (0..made.len()).filter(|&i| open[i]).collect();
    // Most draws saved per byte first.
    order.sort_by_cached_key(|&i| {
        let saved = (made[i].0.parts.len() - 1) as u64;
        let bytes = cost(i, &brings(i, &BTreeSet::new())).max(1);
        (
            std::cmp::Reverse(saved * (1 << 32) / bytes),
            made[i].1.identity.clone(),
        )
    });
    for i in order {
        let brought = brings(i, &paid);
        let bytes = cost(i, &brought);
        let said = std::mem::take(&mut out[i].1);
        out[i] = if used + bytes <= room {
            used += bytes;
            paid.extend(brought);
            match made[i].0.parts.len() {
                1 => (Some(true), said),
                _ => (Some(true), format!("merged {said}")),
            }
        } else {
            let said = format!("kept apart {said}: over the {budget} KB merge budget");
            (Some(false), said)
        };
    }
    for l in paid {
        out[l].1 = format!(
            "{}: a part baked alone beside its item's merged ones, {:.1} KB",
            made[l].1.identity,
            made[l].1.bytes as f64 / 1024.0
        );
    }
    out
}

pub(crate) fn run(input: &Input<'_, '_>, out: &mut Products) {
    let resolved = input.resolved;
    let req = input.req;
    let budget = match merge_kb(req.meshes, req.target) {
        Ok(kb) => kb,
        Err(message) => {
            out.problems.push(super::Problem {
                owner: Vec::new(),
                message,
            });
            return;
        }
    };
    let mut sources = Sources::default();
    let mut textures = BTreeMap::new();
    let lamps: Vec<Lamp> = (resolved.items.iter())
        .filter_map(|i| i.light.map(|l| l.at(&i.matrix)))
        .map(|l| (l.pos, l.radius))
        .collect();
    // (The proxies' meshes come out of the budget first.)
    let reserved = match req.stages.has(Stages::PROXIES) {
        true => proxy::bytes(input.proxies()),
        false => 0,
    };
    let mut parts: Vec<Part> = Vec::new();
    let mut alone: BTreeMap<Cow<'static, str>, u32> = BTreeMap::new();
    let mut candidates = 0u32;
    // Draws the candidates make as they are.
    let mut before = 0u32;
    let mut tris_in = 0u64;
    let edited: BTreeSet<u32> = out.edits.iter().map(|(i, _)| *i).collect();
    for (i, item) in resolved.items.iter().enumerate() {
        let Some(art) = &item.art else { continue };
        if !art.fixed || item.model.is_none() {
            continue;
        }
        candidates += 1;
        // A burned decal or a painted mask of an earlier stage is on the item
        // itself: merging would lose it.
        if edited.contains(&(i as u32)) {
            *alone
                .entry("has a burned decal or a painted mask of its own".into())
                .or_default() += 1;
            before += 1;
            continue;
        }
        match parts_of(item, i as u32, req, &mut sources, &mut textures, &lamps) {
            Ok(found) => {
                before += found.len() as u32;
                for p in &found {
                    if let Some(s) = sources.get(&p.mesh) {
                        tris_in += range(&s.data, p.sub).1 as u64 / 3;
                    }
                }
                parts.extend(found);
            }
            Err(why) => {
                *alone.entry(why).or_default() += 1;
                before += 1;
            }
        }
    }
    if candidates == 0 {
        return;
    }
    // On the PC and the Web the copies of a mesh instance wherever they
    // are: joining some would only add draws and memory.
    let mut repeated = 0u32;
    if !matches!(req.target.base(), Target::N64 | Target::N3ds) {
        let mut copies: BTreeMap<(&str, Option<usize>, Option<u32>), u32> = BTreeMap::new();
        for p in &parts {
            *copies.entry((&p.mesh, p.sub, p.texture)).or_default() += 1;
        }
        let out_of: BTreeSet<u32> = (parts.iter())
            .filter(|p| !p.always && copies[&(p.mesh.as_str(), p.sub, p.texture)] > MOST_COPIES)
            .map(|p| p.item)
            .collect();
        if !out_of.is_empty() {
            *alone
                .entry("is one of many copies of a mesh, which instance as they are".into())
                .or_default() += out_of.len() as u32;
            repeated = parts.iter().filter(|p| out_of.contains(&p.item)).count() as u32
                - out_of.len() as u32;
            parts.retain(|p| !out_of.contains(&p.item));
        }
    }
    // What the PC and the Web draw whatever merges.
    let console = matches!(req.target.base(), Target::N64 | Target::N3ds);
    let (elsewhere, by_itself) = match console {
        true => (BTreeSet::new(), 0),
        false => {
            let merging = parts.iter().map(|p| p.item).collect();
            calls_of_others(&resolved.items, req, &mut sources, &merging, &out.edits)
        }
    };
    let limit = limits(req.target);
    let mut skip: BTreeSet<u32> = BTreeSet::new();
    let mut said = Vec::new();
    let (made, verdicts, merged) = loop {
        let mut made = Vec::new();
        for cluster in pack(&parts, &resolved.items, &skip, &limit) {
            match build(&cluster, &parts, input, &sources) {
                Ok(m) => made.push((cluster, m)),
                Err(message) => {
                    out.problems.push(super::Problem {
                        owner: Vec::new(),
                        message,
                    });
                    return;
                }
            }
        }
        let alive = (!console).then(|| {
            let mut alive = elsewhere.clone();
            let stays = parts.iter().filter(|p| skip.contains(&p.item));
            alive.extend(stays.flat_map(calls_of));
            alive
        });
        let verdicts = decide(&made, &parts, req, budget, reserved, &lamps, alive.as_ref());
        // An item is merged whole or not at all: one with a part in a cluster
        // that stays apart leaves, and the rest are packed again.
        let mut merged: BTreeSet<u32> = BTreeSet::new();
        let mut out_of: BTreeSet<u32> = BTreeSet::new();
        for ((c, _), (yes, _)) in made.iter().zip(&verdicts) {
            let items = c.parts.iter().map(|&i| parts[i].item);
            match yes {
                Some(true) => merged.extend(items),
                Some(false) => out_of.extend(items),
                None => {}
            }
        }
        if out_of.is_empty() {
            break (made, verdicts, merged);
        }
        // (The rejected clusters' lines are said once, before they leave.)
        said.extend(
            verdicts
                .into_iter()
                .filter(|(yes, _)| *yes == Some(false))
                .map(|(_, line)| line),
        );
        skip.extend(out_of);
    };
    let mut report = StageReport {
        stage: "merge".into(),
        decisions: said,
        ..StageReport::default()
    };
    report.inputs = candidates;
    report.tris_in = tris_in;
    report.draws_before = before;
    let models_before = out.models.len();
    let mut draws_merged = 0u32;
    let mut items_merged: BTreeSet<u32> = BTreeSet::new();
    let referred = key::referred(resolved);
    for ((cluster, m), (yes, line)) in made.into_iter().zip(verdicts) {
        // A cluster of one part is baked only for an item that is merged.
        let alone = yes.is_none() && !merged.contains(&parts[cluster.parts[0]].item);
        if alone {
            continue;
        }
        if !line.is_empty() {
            report.decisions.push(line);
        }
        draws_merged += 1;
        items_merged.extend(cluster.parts.iter().map(|&i| parts[i].item));
        let base = out.models.len();
        report.bytes += m.bytes;
        report.tris_out += m.models.first().map_or(0, |g| g.tris as u64);
        out.models.extend(m.models);
        let mut node = m.node;
        node.model = node.model.map(|m| m + base);
        for (_, _, level) in &mut node.lod {
            *level = level.map(|l| l + base);
        }
        out.nodes.push(node);
    }
    // What stays as it was: the parts of items that aren't merged.
    let apart = parts
        .iter()
        .filter(|p| !items_merged.contains(&p.item))
        .count() as u32;
    report.draws_after = draws_merged + apart + repeated + alone.values().sum::<u32>();
    for &i in &items_merged {
        let item = &resolved.items[i as usize];
        let edit = match held_by(item, referred.contains(&(i as usize))) {
            None => Edit::Drop,
            Some(_) => Edit::NoModel,
        };
        out.edits.push((i, edit));
    }
    if lights_matter(req.target) && !items_merged.is_empty() {
        report.decisions.push(
            "a merged draw that reaches the near plane or the edge of what the hardware clips is \
             the CPU's whole: that depends on the camera, which the bake does not know"
                .into(),
        );
    }
    for (why, n) in &alone {
        report.decisions.push(format!(
            "left alone: {n} static entit{} {why}",
            if *n == 1 { "y" } else { "ies" }
        ));
    }
    let mut summary = format!(
        "{} of {candidates} static entities merged: {} draws into {}, {:.1} KB",
        items_merged.len(),
        report.draws_before,
        report.draws_after,
        report.bytes as f64 / 1024.0
    );
    if !console {
        let calls = |left: &dyn Fn(&Part) -> bool| {
            let mut all: BTreeSet<Call> = elsewhere.clone();
            all.extend(parts.iter().filter(|p| left(p)).flat_map(calls_of));
            all.len() as u32 + by_itself
        };
        let before = calls(&|_| true);
        let added = (out.models.len() - models_before) as u32;
        let after = calls(&|p| !items_merged.contains(&p.item)) + added;
        let (us, on) = match req.target.base() {
            Target::Web => (WEB_US_PER_DRAW, "Web"),
            _ => (PC_US_PER_DRAW, "PC"),
        };
        summary += &format!(
            "; the scene's calls {before} into {after} (about {:.1} us of {on} CPU)",
            us * before.saturating_sub(after) as f32
        );
    }
    report.decisions.insert(0, summary);
    out.report.stages.push(report);
}
