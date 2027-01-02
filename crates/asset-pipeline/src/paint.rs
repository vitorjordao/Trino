//! Painted masks per placed instance (issue #372, ADR 0128).
//!
//! A `.tpnt` file holds what was painted on **one placed instance** of a
//! model: per vertex of the baked mesh, a value and a coverage for each
//! painted channel. It carries the mesh it was painted on (positions and
//! indices), so that a model changed since then gets its paint carried over
//! ([`transfer`]) instead of scattered over the new vertex order.
//!
//! ```text
//! TPNT  u16 version  u16 channels  u64 mesh hash
//!       u32 vertices  u32 indices  u32 raw length
//!       LZ4 block of:
//!         positions  vertices x 3 f32
//!         indices    indices x u16
//!         per channel: u8 id, vertices x (u8 value, u8 coverage)
//! ```
//!
//! The channels are the bytes of a vertex's surface values: entry, dirt,
//! occlusion, wet. A value is an **amount** (occlusion 200 is a dark corner);
//! [`paint_over`] turns amounts into the surface's bytes. Where nothing is
//! covered the surface stays as the model and the automatic masks left it.
//!
//! Everything here is pure and uses only `+ - * /` and `sqrt`, so a mask is
//! the same bytes on every machine.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use trino_core::paint::{TPNM_HEADER, TPNM_MAGIC, TPNM_VERSION};
use trino_core::{Mat34, ModelId};

use crate::model::MeshData;

pub const PAINT_MAGIC: &[u8; 4] = b"TPNT";
pub const PAINT_VERSION: u16 = 1;
/// A baked mesh has 16-bit indices.
pub const MAX_VERTICES: usize = 1 << 16;
pub const MAX_INDICES: usize = 3 << 18;
const HEADER: usize = 28;

/// A surface value of a vertex: byte 0, 1, 2 and 3 of its four.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Channel {
    /// Which palette entry (0..=15).
    Entry,
    Dirt,
    Occlusion,
    /// Wet, and moss: the surface has one byte for both.
    Wet,
}

impl Channel {
    pub const ALL: [Channel; 4] = [
        Channel::Entry,
        Channel::Dirt,
        Channel::Occlusion,
        Channel::Wet,
    ];

    pub fn byte(self) -> usize {
        self as usize
    }

    pub fn name(self) -> &'static str {
        ["entry", "dirt", "occlusion", "wet"][self.byte()]
    }

    pub fn from_name(name: &str) -> Result<Channel, String> {
        Channel::ALL
            .into_iter()
            .find(|c| c.name() == name)
            .ok_or_else(|| {
                format!("no channel `{name}` (there are entry, dirt, occlusion and wet)")
            })
    }

    fn from_byte(b: u8) -> Option<Channel> {
        Channel::ALL.get(b as usize).copied()
    }
}

/// What one vertex holds of one channel.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Texel {
    pub value: u8,
    /// 0: not painted; 255: the value alone.
    pub cover: u8,
}

/// The geometry paint lives on: a model's own (what the file keeps) or a
/// placed instance's, in the world ([`PaintMesh::placed`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PaintMesh {
    pub positions: Vec<[f32; 3]>,
    /// Unit normals, one per vertex.
    pub normals: Vec<[f32; 3]>,
    pub indices: Vec<u16>,
}

impl PaintMesh {
    pub fn of(mesh: &MeshData) -> PaintMesh {
        let positions = mesh.positions.clone();
        let indices: Vec<u16> = mesh.indices.iter().map(|&i| i as u16).collect();
        let normals = if mesh.normals.len() == positions.len() {
            mesh.normals.clone()
        } else {
            vertex_normals(&positions, &indices)
        };
        PaintMesh {
            positions,
            normals,
            indices,
        }
    }

    pub fn from_tmdl(bytes: &[u8]) -> Result<PaintMesh, String> {
        MeshData::from_tmdl(bytes).map(|m| PaintMesh::of(&m))
    }

    /// The same mesh where `matrix` puts it (a mirrored one too: normals
    /// keep pointing out).
    pub fn placed(&self, matrix: &Mat34) -> PaintMesh {
        let m = &matrix.m;
        let positions = self
            .positions
            .iter()
            .map(|p| core::array::from_fn(|r| dot(row3(m[r]), *p) + m[r][3]))
            .collect();
        // The cofactors of the 3x3 part: the inverse transpose times the
        // determinant, whose sign a mirror flips.
        let c = [
            cross(row3(m[1]), row3(m[2])),
            cross(row3(m[2]), row3(m[0])),
            cross(row3(m[0]), row3(m[1])),
        ];
        let sign = if dot(row3(m[0]), c[0]) < 0.0 {
            -1.0
        } else {
            1.0
        };
        let normals = self
            .normals
            .iter()
            .map(|n| unit(core::array::from_fn(|r| sign * dot(c[r], *n))))
            .collect();
        PaintMesh {
            positions,
            normals,
            indices: self.indices.clone(),
        }
    }

    pub fn hash(&self) -> u64 {
        mesh_hash(&self.positions, &self.indices)
    }

    /// The diagonal of its box.
    pub fn diagonal(&self) -> f32 {
        let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
        for p in &self.positions {
            for k in 0..3 {
                lo[k] = lo[k].min(p[k]);
                hi[k] = hi[k].max(p[k]);
            }
        }
        if self.positions.is_empty() {
            return 0.0;
        }
        length(sub(hi, lo))
    }
}

/// What ties a file to the mesh it was painted on: FNV-1a 64 of the
/// positions' bits and the indices.
pub fn mesh_hash(positions: &[[f32; 3]], indices: &[u16]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let mut eat = |bytes: &[u8]| {
        for &b in bytes {
            h = (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3);
        }
    };
    eat(&(positions.len() as u32).to_le_bytes());
    for p in positions {
        for x in p {
            eat(&x.to_le_bytes());
        }
    }
    for i in indices {
        eat(&i.to_le_bytes());
    }
    h
}

/// One instance's paint.
#[derive(Clone, Debug, PartialEq)]
pub struct Paint {
    /// [`mesh_hash`] of the mesh below.
    pub mesh: u64,
    /// The model's own positions and indices, as painted.
    pub positions: Vec<[f32; 3]>,
    pub indices: Vec<u16>,
    /// Each as long as `positions`.
    channels: BTreeMap<Channel, Vec<Texel>>,
}

impl Paint {
    /// Nothing painted on `mesh` (the model's own, not a placed one).
    pub fn new(mesh: &PaintMesh) -> Paint {
        Paint {
            mesh: mesh.hash(),
            positions: mesh.positions.clone(),
            indices: mesh.indices.clone(),
            channels: BTreeMap::new(),
        }
    }

    pub fn vertices(&self) -> usize {
        self.positions.len()
    }

    /// Was it painted on exactly this mesh?
    pub fn matches(&self, mesh: &PaintMesh) -> bool {
        self.positions.len() == mesh.positions.len() && self.mesh == mesh.hash()
    }

    pub fn channels(&self) -> impl Iterator<Item = (Channel, &[Texel])> {
        self.channels.iter().map(|(c, t)| (*c, t.as_slice()))
    }

    pub fn texel(&self, channel: Channel, vertex: usize) -> Texel {
        self.channels
            .get(&channel)
            .and_then(|t| t.get(vertex))
            .copied()
            .unwrap_or_default()
    }

    /// The channel's texels, made (uncovered) when there are none.
    pub fn channel_mut(&mut self, channel: Channel) -> &mut Vec<Texel> {
        let n = self.positions.len();
        self.channels
            .entry(channel)
            .or_insert_with(|| vec![Texel::default(); n])
    }

    /// How many vertices `channel` covers at all.
    pub fn covered(&self, channel: Channel) -> usize {
        self.channels
            .get(&channel)
            .map_or(0, |t| t.iter().filter(|t| t.cover > 0).count())
    }

    /// Does it change any vertex?
    pub fn is_empty(&self) -> bool {
        Channel::ALL.iter().all(|&c| self.covered(c) == 0)
    }

    /// Drops the channels that cover nothing, and the values under no
    /// coverage: two paints that look the same are the same bytes.
    pub fn trim(&mut self) {
        for texels in self.channels.values_mut() {
            for t in texels.iter_mut().filter(|t| t.cover == 0) {
                t.value = 0;
            }
        }
        self.channels.retain(|_, t| t.iter().any(|t| t.cover > 0));
    }

    /// The part of the file LZ4 holds.
    fn raw(&self) -> Vec<u8> {
        let mut raw = Vec::new();
        for p in &self.positions {
            for x in p {
                raw.extend_from_slice(&x.to_le_bytes());
            }
        }
        for i in &self.indices {
            raw.extend_from_slice(&i.to_le_bytes());
        }
        for (channel, texels) in &self.channels {
            raw.push(channel.byte() as u8);
            for t in texels {
                raw.extend_from_slice(&[t.value, t.cover]);
            }
        }
        raw
    }

    /// The file's bytes ([`Paint::trim`]med).
    pub fn write(&self) -> Vec<u8> {
        let mut paint = self.clone();
        paint.trim();
        let raw = paint.raw();
        let mut out = Vec::new();
        out.extend_from_slice(PAINT_MAGIC);
        out.extend_from_slice(&PAINT_VERSION.to_le_bytes());
        out.extend_from_slice(&(paint.channels.len() as u16).to_le_bytes());
        out.extend_from_slice(&paint.mesh.to_le_bytes());
        for n in [paint.positions.len(), paint.indices.len(), raw.len()] {
            out.extend_from_slice(&(n as u32).to_le_bytes());
        }
        out.extend_from_slice(&crate::lz4::compress(&raw));
        out
    }

    pub fn parse(bytes: &[u8]) -> Result<Paint, String> {
        let head = bytes.get(..HEADER).ok_or("too short for a .tpnt file")?;
        if &head[..4] != PAINT_MAGIC {
            return Err("not a .tpnt file".into());
        }
        let half = |at: usize| u16::from_le_bytes([head[at], head[at + 1]]);
        let word = |at: usize| {
            u32::from_le_bytes([head[at], head[at + 1], head[at + 2], head[at + 3]]) as usize
        };
        let version = half(4);
        if version != PAINT_VERSION {
            return Err(format!(
                ".tpnt version {version}: this engine reads {PAINT_VERSION}"
            ));
        }
        let channels = half(6) as usize;
        let mut mesh = [0u8; 8];
        mesh.copy_from_slice(&head[8..16]);
        let mesh = u64::from_le_bytes(mesh);
        let (vertices, indices, length) = (word(16), word(20), word(24));
        if vertices > MAX_VERTICES {
            return Err(format!("{vertices} vertices (at most {MAX_VERTICES})"));
        }
        if indices > MAX_INDICES || !indices.is_multiple_of(3) {
            return Err(format!("{indices} indices"));
        }
        if channels > Channel::ALL.len() {
            return Err(format!("{channels} channels"));
        }
        // Before anything is allocated: the length the counts ask for, and
        // no more than the block could decode to.
        let expect = vertices * 12 + indices * 2 + channels * (1 + vertices * 2);
        let body = &bytes[HEADER..];
        if length != expect || length > body.len().saturating_mul(255) {
            return Err(format!("the counts ask for {expect} bytes, not {length}"));
        }
        let mut raw = vec![0u8; length];
        trino_core::lz4::decompress_exact(body, &mut raw).map_err(|e| e.label().to_string())?;
        let (positions, rest) = raw.split_at(vertices * 12);
        let (index_bytes, mut rest) = rest.split_at(indices * 2);
        let positions: Vec<[f32; 3]> = positions
            .as_chunks::<12>()
            .0
            .iter()
            .map(|p| {
                core::array::from_fn(|k| {
                    f32::from_le_bytes([p[k * 4], p[k * 4 + 1], p[k * 4 + 2], p[k * 4 + 3]])
                })
            })
            .collect();
        if positions.iter().flatten().any(|x| !x.is_finite()) {
            return Err("a position is not a number".into());
        }
        let indices: Vec<u16> = index_bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|i| u16::from_le_bytes(*i))
            .collect();
        if indices.iter().any(|&i| i as usize >= vertices) {
            return Err("an index names no vertex".into());
        }
        if mesh != mesh_hash(&positions, &indices) {
            return Err("the mesh hash does not match the mesh in the file".into());
        }
        let mut out = BTreeMap::new();
        let mut last = None;
        for _ in 0..channels {
            let (head, tail) = rest.split_at(1 + vertices * 2);
            rest = tail;
            let channel =
                Channel::from_byte(head[0]).ok_or_else(|| format!("channel {}", head[0]))?;
            if last.is_some_and(|l| l >= channel) {
                return Err("channels out of order".into());
            }
            last = Some(channel);
            let texels = head[1..]
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&[value, cover]| Texel { value, cover })
                .collect();
            out.insert(channel, texels);
        }
        Ok(Paint {
            mesh,
            positions,
            indices,
            channels: out,
        })
    }
}

// ---------------------------------------------------------------------------
// Fill, by a condition

/// Which vertices a fill reaches: comparisons joined by `&&`, on a vertex's
/// place (`x`, `y`, `z`) and normal (`nx`, `ny`, `nz`) in the world, as
/// `y < 0.5 && ny > 0.7`.
#[derive(Clone, Debug, PartialEq)]
pub struct Where(Vec<(usize, Compare, f32)>);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Compare {
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
}

const NAMES: [&str; 6] = ["x", "y", "z", "nx", "ny", "nz"];

impl Where {
    pub fn parse(text: &str) -> Result<Where, String> {
        let mut terms = Vec::new();
        for term in text.split("&&") {
            let term = term.trim();
            let (name, compare, number) = [
                ("<=", Compare::LessEqual),
                (">=", Compare::GreaterEqual),
                ("<", Compare::Less),
                (">", Compare::Greater),
            ]
            .into_iter()
            .find_map(|(op, c)| term.split_once(op).map(|(a, b)| (a.trim(), c, b.trim())))
            .ok_or_else(|| {
                format!("`{term}`: write a comparison such as `y < 0.5` (`<`, `<=`, `>`, `>=`)")
            })?;
            let axis = NAMES
                .iter()
                .position(|n| *n == name)
                .ok_or_else(|| format!("`{term}`: `{name}` is none of x, y, z, nx, ny, nz"))?;
            let number: f32 = number
                .parse()
                .ok()
                .filter(|n: &f32| n.is_finite())
                .ok_or_else(|| format!("`{term}`: `{number}` is not a number"))?;
            terms.push((axis, compare, number));
        }
        Ok(Where(terms))
    }

    pub fn test(&self, position: [f32; 3], normal: [f32; 3]) -> bool {
        self.0.iter().all(|&(axis, compare, number)| {
            let v = match axis < 3 {
                true => position[axis],
                false => normal[axis - 3],
            };
            match compare {
                Compare::Less => v < number,
                Compare::LessEqual => v <= number,
                Compare::Greater => v > number,
                Compare::GreaterEqual => v >= number,
            }
        })
    }
}

/// Sets `channel` to `texel` on every vertex `filter` accepts (all of them
/// without one); `world` is the placed mesh. How many it set.
pub fn fill(
    paint: &mut Paint,
    world: &PaintMesh,
    channel: Channel,
    texel: Texel,
    filter: Option<&Where>,
) -> usize {
    let texels = paint.channel_mut(channel);
    let mut set = 0;
    for (i, t) in texels.iter_mut().enumerate() {
        let (Some(&p), Some(&n)) = (world.positions.get(i), world.normals.get(i)) else {
            break;
        };
        if filter.is_none_or(|f| f.test(p, n)) {
            *t = texel;
            set += 1;
        }
    }
    paint.trim();
    set
}

// ---------------------------------------------------------------------------
// The brush

/// How strongly a dab reaches a vertex at `distance` from its centre: 1
/// inside `radius * (1 - falloff)`, then a smooth ramp to 0 at `radius`.
pub fn falloff(distance: f32, radius: f32, falloff: f32) -> f32 {
    // (A distance that is no number is not inside either.)
    if distance.partial_cmp(&radius) != Some(std::cmp::Ordering::Less) {
        return 0.0;
    }
    let inner = radius * (1.0 - falloff.clamp(0.0, 1.0));
    if distance <= inner {
        return 1.0;
    }
    let t = (radius - distance) / (radius - inner);
    t * t * (3.0 - 2.0 * t)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Tool {
    /// Lays the value over what is there.
    #[default]
    Paint,
    /// Takes coverage away.
    Erase,
    /// Evens a vertex out with its neighbours.
    Smooth,
}

/// One press of the brush, wherever it is dragged. A vertex takes the
/// strongest dab that reached it, so a brush held still does not pile up and
/// a stroke looks the same at any frame rate.
#[derive(Clone, Debug)]
pub struct Stroke {
    channel: Channel,
    tool: Tool,
    value: u8,
    before: Vec<Texel>,
    reached: Vec<f32>,
    /// For smoothing: each vertex's neighbours, welded by place.
    near: Vec<Vec<u32>>,
}

impl Stroke {
    pub fn new(paint: &Paint, channel: Channel, tool: Tool, value: u8) -> Stroke {
        let n = paint.vertices();
        Stroke {
            channel,
            tool,
            value,
            before: (0..n).map(|i| paint.texel(channel, i)).collect(),
            reached: vec![0.0; n],
            near: match tool {
                Tool::Smooth => neighbours(&paint.positions, &paint.indices),
                _ => Vec::new(),
            },
        }
    }

    /// One dab on the placed mesh `world`: a sphere at `center`. With `eye`,
    /// only vertices that face it (the "through" switch off). Did it change
    /// anything?
    #[allow(clippy::too_many_arguments)]
    pub fn dab(
        &mut self,
        paint: &mut Paint,
        world: &PaintMesh,
        center: [f32; 3],
        radius: f32,
        soft: f32,
        strength: f32,
        eye: Option<[f32; 3]>,
    ) -> bool {
        let mut changed = false;
        let texels = paint.channel_mut(self.channel);
        let n = texels
            .len()
            .min(world.positions.len())
            .min(self.before.len());
        for i in 0..n {
            let p = world.positions[i];
            let w = falloff(length(sub(p, center)), radius, soft) * strength.clamp(0.0, 1.0);
            if w <= self.reached[i] {
                continue;
            }
            if let Some(eye) = eye
                && dot(world.normals[i], sub(eye, p)) <= 0.0
            {
                continue;
            }
            self.reached[i] = w;
            let old = self.before[i];
            let new = match self.tool {
                Tool::Paint => over(
                    old,
                    Texel {
                        value: self.value,
                        cover: unit_byte(w),
                    },
                    self.channel,
                ),
                Tool::Erase => Texel {
                    value: old.value,
                    cover: unit_byte(old.cover as f32 / 255.0 * (1.0 - w)),
                },
                Tool::Smooth => {
                    let mean = mean(&self.before, &self.near[i], old);
                    Texel {
                        value: match self.channel {
                            // (An index is not averaged.)
                            Channel::Entry => old.value,
                            _ => between(old.value, mean.value, w),
                        },
                        cover: between(old.cover, mean.cover, w),
                    }
                }
            };
            changed |= texels[i] != new;
            texels[i] = new;
        }
        changed
    }
}

/// `top` laid over `under`.
fn over(under: Texel, top: Texel, channel: Channel) -> Texel {
    let (a, b) = (top.cover as u32, under.cover as u32);
    // In 255ths of 255ths.
    let left = b * (255 - a);
    let cover = a * 255 + left;
    if cover == 0 {
        return Texel::default();
    }
    let value = match channel {
        Channel::Entry => top.value,
        _ => ((top.value as u32 * a * 255 + under.value as u32 * left + cover / 2) / cover) as u8,
    };
    Texel {
        value,
        cover: ((cover + 127) / 255) as u8,
    }
}

/// The coverage-weighted mean of a vertex and its neighbours.
fn mean(texels: &[Texel], near: &[u32], own: Texel) -> Texel {
    let (mut value, mut cover, mut n) = (own.value as u32 * own.cover as u32, own.cover as u32, 1);
    for &j in near {
        let t = texels[j as usize];
        value += t.value as u32 * t.cover as u32;
        cover += t.cover as u32;
        n += 1;
    }
    Texel {
        value: (value + cover / 2).checked_div(cover).unwrap_or(0) as u8,
        cover: ((cover + n / 2) / n) as u8,
    }
}

/// Each vertex's neighbours over the triangles' edges, vertices at one place
/// taken as one (a hard edge splits them in the mesh).
fn neighbours(positions: &[[f32; 3]], indices: &[u16]) -> Vec<Vec<u32>> {
    let mut places: BTreeMap<[u32; 3], Vec<u32>> = BTreeMap::new();
    for (i, p) in positions.iter().enumerate() {
        places
            .entry(p.map(|x| (x + 0.0).to_bits()))
            .or_default()
            .push(i as u32);
    }
    let mut sets = vec![BTreeSet::new(); positions.len()];
    for tri in indices.as_chunks::<3>().0 {
        for k in 0..3 {
            let (a, b) = (tri[k] as usize, tri[(k + 1) % 3] as usize);
            sets[a].insert(b as u32);
            sets[b].insert(a as u32);
        }
    }
    for same in places.values().filter(|s| s.len() > 1) {
        let mut union = BTreeSet::new();
        for &i in same {
            union.extend(sets[i as usize].iter().copied());
        }
        union.extend(same.iter().copied());
        for &i in same {
            sets[i as usize] = union.clone();
        }
    }
    sets.iter()
        .enumerate()
        .map(|(i, s)| s.iter().copied().filter(|&j| j != i as u32).collect())
        .collect()
}

// ---------------------------------------------------------------------------
// The surface a vertex ends with

pub use trino_core::paint::{PLAIN_SURF as PLAIN, painted_color as look};

/// What each of `tmdl`'s `vertices` has of its own: a palette model's `SURF`,
/// else [`PLAIN`].
pub fn own_surfaces(tmdl: &[u8], vertices: usize) -> Vec<[u8; 4]> {
    (trino_core::render3d::Mesh::from_tmdl(tmdl).ok())
        .filter(|mesh| mesh.has_surf() && mesh.vertex_count == vertices)
        .map_or_else(
            || vec![PLAIN; vertices],
            |mesh| (0..vertices).filter_map(|i| mesh.surf(i)).collect(),
        )
}

/// An automatic mask's `amount` on a vertex's surface: a mask only adds.
pub fn add_mask(surf: &mut [u8; 4], channel: Channel, amount: u8) {
    match channel {
        Channel::Entry => {}
        Channel::Occlusion => surf[2] = surf[2].min(255 - amount),
        c => surf[c.byte()] = surf[c.byte()].max(amount),
    }
}

/// Vertex `vertex`'s surface with the paint over it.
pub fn paint_over(surf: &mut [u8; 4], paint: &Paint, vertex: usize) {
    for (channel, texels) in paint.channels() {
        let Some(&t) = texels.get(vertex) else {
            continue;
        };
        let byte = channel.byte();
        let lerp = |a: u8| {
            ((a as u32 * (255 - t.cover as u32) + t.value as u32 * t.cover as u32 + 127) / 255)
                as u8
        };
        match channel {
            // (Half covered or more: an index is not blended.)
            Channel::Entry if t.cover >= 128 => surf[byte] = t.value.min(15),
            Channel::Entry => {}
            Channel::Occlusion => surf[byte] = 255 - lerp(255 - surf[byte]),
            _ => surf[byte] = lerp(surf[byte]),
        }
    }
}

/// A painted instance's `TPNM` mask ([`trino_core::paint::MaskBlob`]).
pub fn mask_blob(model: ModelId, surf: &[[u8; 4]]) -> Vec<u8> {
    let mut out = Vec::with_capacity(TPNM_HEADER + surf.len() * 4);
    out.extend_from_slice(TPNM_MAGIC);
    out.extend_from_slice(&TPNM_VERSION.to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&model.0.to_le_bytes());
    out.extend_from_slice(&(surf.len() as u32).to_le_bytes());
    out.extend(surf.iter().flatten());
    out
}

/// Add to a [`mask_blob`] the surfaces of another mesh the instance draws, a
/// level of detail's.
pub fn push_mask(blob: &mut Vec<u8>, model: ModelId, surf: &[[u8; 4]]) {
    blob.extend_from_slice(&model.0.to_le_bytes());
    blob.extend_from_slice(&(surf.len() as u32).to_le_bytes());
    blob.extend(surf.iter().flatten());
}

/// A copy of a baked model with `colors` for its vertices' (a console's
/// painted instance): every other byte, sections and all, is the model's.
pub fn recolored(tmdl: &[u8], colors: &[[u8; 4]]) -> Option<Vec<u8>> {
    let word = |at: usize| {
        let b = tmdl.get(at..at + 4)?;
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
    };
    let vertices = word(4)?;
    // Header, then positions and normals of 12 bytes a vertex, then colors.
    let at = vertices.checked_mul(24)?.checked_add(12)?;
    let mut out = tmdl.to_vec();
    let end = at.checked_add(vertices.checked_mul(4)?)?;
    let target = out.get_mut(at..end)?;
    if colors.len() != vertices {
        return None;
    }
    target.copy_from_slice(colors.as_flattened());
    Some(out)
}

// ---------------------------------------------------------------------------
// The automatic masks, from what was measured on a vertex

/// Dirt rising from the ground: all of it at the ground, none `height` above
/// it; `above` is `None` where there is no ground below.
pub fn ground_amount(above: Option<f32>, height: f32, strength: f32) -> u8 {
    let Some(above) = above else {
        return 0;
    };
    if height <= 0.0 {
        return 0;
    }
    unit_byte((1.0 - (above / height).max(0.0)).max(0.0) * strength)
}

/// `hidden`: how much of what a vertex sees is taken by neighbours, 0 to 1.
pub fn occlusion_amount(hidden: f32, strength: f32) -> u8 {
    unit_byte(hidden * strength)
}

/// Wet under the world height `below`.
pub fn wet_amount(y: f32, below: f32, strength: f32) -> u8 {
    if y <= below { unit_byte(strength) } else { 0 }
}

/// On faces that look up (`up`: the least of the normal's Y) and north
/// (`north`: the least of its -Z).
pub fn moss_amount(normal: [f32; 3], up: f32, north: f32, strength: f32) -> u8 {
    if normal[1] >= up && -normal[2] >= north {
        unit_byte(strength)
    } else {
        0
    }
}

// ---------------------------------------------------------------------------
// One file per instance

/// Where an instance's paint goes. The file its `paint:` line names while
/// nothing else names it (`taken`); else `wanted`, `wanted-2`, and so on, the
/// first that nothing names and no file holds (`exists`): a duplicate, a
/// renamed entity's successor and two entities whose names spell the same
/// path never paint each other's file.
pub fn instance_path(
    named: Option<&str>,
    wanted: &str,
    taken: impl Fn(&str) -> bool,
    exists: impl Fn(&str) -> bool,
) -> String {
    if let Some(path) = named
        && !taken(path)
    {
        return path.to_string();
    }
    let mut path = wanted.to_string();
    let mut n = 1;
    while named == Some(path.as_str()) || taken(&path) || exists(&path) {
        n += 1;
        path = format!("{wanted}-{n}");
    }
    path
}

/// The texts of `files` (scenes and prefabs) that are none of `own`.
pub fn texts_without(files: &[PathBuf], own: &[PathBuf]) -> Vec<String> {
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let own: Vec<PathBuf> = own.iter().map(|p| real(p)).collect();
    (files.iter())
        .filter(|f| !own.contains(&real(f)))
        .filter_map(|f| std::fs::read_to_string(f).ok())
        .collect()
}

/// Every `"paint/.."` and `"assets/.."` string of `texts`: what [`named_in`]
/// finds, once for many instances.
pub fn named_paths(texts: &[String]) -> std::collections::HashSet<&str> {
    let mut out = std::collections::HashSet::new();
    for text in texts {
        for start in ["\"paint/", "\"assets/"] {
            for (at, _) in text.match_indices(start) {
                let rest = &text[at + 1..];
                if let Some(end) = rest.find('"') {
                    out.insert(&rest[..end]);
                }
            }
        }
    }
    out
}

/// Whether one of `texts` names the paint `path`.
pub fn named_in(texts: &[String], path: &str) -> bool {
    let quoted = format!("\"{path}\"");
    texts.iter().any(|t| t.contains(&quoted))
}

/// Every file under `dir` whose name ends in `suffix`. Build trees, hidden
/// folders, dependencies and an engine checked out in the project are left
/// out.
pub fn files_ending(dir: &Path, suffix: &str) -> Vec<PathBuf> {
    fn walk(dir: &Path, suffix: &str, depth: usize, out: &mut Vec<PathBuf>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let name = e.file_name();
            let name = name.to_string_lossy();
            let path = e.path();
            if e.file_type().is_ok_and(|t| t.is_dir()) {
                let skipped = name.starts_with('.')
                    || matches!(&*name, "target" | "node_modules" | "dist")
                    || (depth == 0 && name == "engine" && path.join("crates/core").is_dir());
                if depth < 8 && !skipped {
                    walk(&path, suffix, depth + 1, out);
                }
            } else if name.ends_with(suffix) {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    // (An empty path is the working directory.)
    let start = match dir.as_os_str().is_empty() {
        true => Path::new("."),
        false => dir,
    };
    walk(start, suffix, 0, &mut out);
    out.sort();
    out
}

// ---------------------------------------------------------------------------
// A model that changed

/// What carrying paint to a changed mesh did.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Transfer {
    /// Vertices of the new mesh.
    pub vertices: usize,
    /// Found at the same place, facing the same way, as one of the old.
    pub exact: usize,
    /// Painted vertices that took their paint from somewhere else on the old
    /// surface.
    pub moved: usize,
    /// The farthest any of those was from the old surface, meters.
    pub farthest: f32,
    /// Vertices with no old surface within reach: left unpainted.
    pub unreached: usize,
    /// Painted vertices of the old mesh whose paint the new one does not
    /// show where it was.
    pub lost: usize,
}

impl Transfer {
    /// Nothing changed but the order, or nothing at all: every new vertex is
    /// one of the old and every painted old one is still shown.
    pub fn is_lossless(&self) -> bool {
        self.exact == self.vertices && self.lost == 0
    }

    pub fn message(&self) -> String {
        format!(
            "{} of {} vertices found as they were, {} painted ones carried from up to {:.3} m \
             away, {} out of reach, {} painted vertices of the old mesh lost",
            self.exact, self.vertices, self.moved, self.farthest, self.unreached, self.lost
        )
    }
}

/// The largest difference of `value x coverage` (in 255ths) a carried paint
/// may show at an old vertex and still count as kept.
const KEPT: i32 = 24;

/// `old`'s paint on `new` (the model's own mesh): a vertex that is where an
/// old one was takes its texels; another takes them from the nearest point of
/// the old surface, preferring one that faces the same way.
pub fn transfer(old: &Paint, new: &PaintMesh) -> (Paint, Transfer) {
    let mut out = Paint::new(new);
    let mut report = Transfer {
        vertices: new.positions.len(),
        ..Transfer::default()
    };
    let old_mesh = PaintMesh {
        positions: old.positions.clone(),
        normals: vertex_normals(&old.positions, &old.indices),
        indices: old.indices.clone(),
    };
    let size = old_mesh.diagonal().max(new.diagonal());
    let reach = (size * 0.1).max(0.05);
    let near = (size * 0.002).max(1e-4);
    // Both meshes' normals from their triangles: the file keeps no others.
    let normals = vertex_normals(&new.positions, &new.indices);
    let grid = Grid::new(&old_mesh, reach);
    let same = places(&old_mesh.positions);
    let painted = |v: usize| old.channels().any(|(_, t)| t[v].cover > 0);
    for (v, (&p, &n)) in new.positions.iter().zip(&normals).enumerate() {
        // The same vertex: at the same place and within 60 degrees of it. A
        // face added behind a wall is not the wall.
        let twin = same
            .get(&place(p))
            .into_iter()
            .flatten()
            .filter(|&&u| same_side(old_mesh.normals[u], n, 0.5))
            .map(|&u| (u, dot(old_mesh.normals[u], n)))
            .max_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((u, _)) = twin {
            report.exact += 1;
            for (channel, texels) in old.channels() {
                out.channel_mut(channel)[v] = texels[u];
            }
            continue;
        }
        let Some(hit) = grid.nearest(&old_mesh, p, n, reach) else {
            report.unreached += 1;
            continue;
        };
        let tri = hit.corners.map(usize::from);
        if !tri.into_iter().any(painted) {
            continue;
        }
        report.moved += 1;
        report.farthest = report.farthest.max(hit.distance);
        for (channel, texels) in old.channels() {
            out.channel_mut(channel)[v] = blend(tri.map(|i| texels[i]), hit.weights, channel);
        }
    }
    // What the new mesh shows where the old paint was.
    let grid = Grid::new(new, reach);
    for u in (0..old.vertices()).filter(|&u| painted(u)) {
        let shown = grid.nearest(new, old.positions[u], old_mesh.normals[u], near.max(reach));
        let kept = shown
            .filter(|h| h.distance <= near.max(0.01))
            .is_some_and(|hit| {
                old.channels().all(|(channel, texels)| {
                    let there = blend(
                        hit.corners.map(|i| out.texel(channel, i as usize)),
                        hit.weights,
                        channel,
                    );
                    let amount = |t: Texel| (t.value.max(1) as i32 * t.cover as i32) / 255;
                    (amount(there) - amount(texels[u])).abs() <= KEPT
                })
            });
        report.lost += usize::from(!kept);
    }
    out.trim();
    (out, report)
}

/// Three texels by barycentric weights.
fn blend(texels: [Texel; 3], weights: [f32; 3], channel: Channel) -> Texel {
    let cover: f32 = (0..3).map(|k| texels[k].cover as f32 * weights[k]).sum();
    if cover <= 0.0 {
        return Texel::default();
    }
    let value = match channel {
        Channel::Entry => {
            let strongest = (0..3).max_by(|&a, &b| {
                (texels[a].cover as f32 * weights[a])
                    .total_cmp(&(texels[b].cover as f32 * weights[b]))
            });
            texels[strongest.unwrap_or(0)].value
        }
        _ => {
            let sum: f32 = (0..3)
                .map(|k| texels[k].value as f32 * texels[k].cover as f32 * weights[k])
                .sum();
            (sum / cover + 0.5).clamp(0.0, 255.0) as u8
        }
    };
    Texel {
        value,
        cover: (cover + 0.5).clamp(0.0, 255.0) as u8,
    }
}

/// Do two unit normals look the same way, their cosine over `least`? One that
/// is none (a degenerate triangle's) says nothing against it.
fn same_side(a: [f32; 3], b: [f32; 3], least: f32) -> bool {
    dot(a, a) < 0.5 || dot(b, b) < 0.5 || dot(a, b) > least
}

/// A place rounded to a tenth of a millimeter, to find a vertex again.
fn place(p: [f32; 3]) -> [i64; 3] {
    p.map(|x| (x as f64 * 1e4).round() as i64)
}

fn places(positions: &[[f32; 3]]) -> BTreeMap<[i64; 3], Vec<usize>> {
    let mut out: BTreeMap<[i64; 3], Vec<usize>> = BTreeMap::new();
    for (i, p) in positions.iter().enumerate() {
        out.entry(place(*p)).or_default().push(i);
    }
    out
}

/// Area-weighted normals from the triangles.
fn vertex_normals(positions: &[[f32; 3]], indices: &[u16]) -> Vec<[f32; 3]> {
    let mut sums = vec![[0.0f32; 3]; positions.len()];
    for tri in indices.as_chunks::<3>().0 {
        let [a, b, c] = tri.map(|i| positions[i as usize]);
        let n = cross(sub(b, a), sub(c, a));
        for &i in tri {
            sums[i as usize] = add(sums[i as usize], n);
        }
    }
    sums.into_iter().map(unit).collect()
}

/// The nearest point of a mesh's surface, found.
struct Hit {
    corners: [u16; 3],
    weights: [f32; 3],
    distance: f32,
}

/// A mesh's triangles in cells, for nearest-point questions.
struct Grid {
    cell: f32,
    cells: BTreeMap<[i32; 3], Vec<u32>>,
}

impl Grid {
    fn new(mesh: &PaintMesh, reach: f32) -> Grid {
        let cell = (mesh.diagonal() / 32.0).max(reach / 4.0).max(1e-3);
        let mut cells: BTreeMap<[i32; 3], Vec<u32>> = BTreeMap::new();
        for (t, tri) in mesh.indices.as_chunks::<3>().0.iter().enumerate() {
            let [a, b, c] = tri.map(|i| mesh.positions[i as usize]);
            let lo: [i32; 3] =
                core::array::from_fn(|k| (a[k].min(b[k]).min(c[k]) / cell).floor() as i32);
            let hi: [i32; 3] =
                core::array::from_fn(|k| (a[k].max(b[k]).max(c[k]) / cell).floor() as i32);
            for x in lo[0]..=hi[0] {
                for y in lo[1]..=hi[1] {
                    for z in lo[2]..=hi[2] {
                        cells.entry([x, y, z]).or_default().push(t as u32);
                    }
                }
            }
        }
        Grid { cell, cells }
    }

    /// The nearest point within `reach` of `p` on a face that looks the way
    /// `normal` does; among equally near ones the one that looks most like it.
    fn nearest(&self, mesh: &PaintMesh, p: [f32; 3], normal: [f32; 3], reach: f32) -> Option<Hit> {
        let lo: [i32; 3] = core::array::from_fn(|k| ((p[k] - reach) / self.cell).floor() as i32);
        let hi: [i32; 3] = core::array::from_fn(|k| ((p[k] + reach) / self.cell).floor() as i32);
        let mut seen = BTreeSet::new();
        let mut best: Option<(f32, Hit)> = None;
        for x in lo[0]..=hi[0] {
            for y in lo[1]..=hi[1] {
                for z in lo[2]..=hi[2] {
                    for &t in self.cells.get(&[x, y, z]).into_iter().flatten() {
                        if !seen.insert(t) {
                            continue;
                        }
                        let at = t as usize * 3;
                        let corners =
                            [mesh.indices[at], mesh.indices[at + 1], mesh.indices[at + 2]];
                        let [a, b, c] = corners.map(|i| mesh.positions[i as usize]);
                        let weights = closest(p, a, b, c);
                        let q: [f32; 3] = core::array::from_fn(|k| {
                            a[k] * weights[0] + b[k] * weights[1] + c[k] * weights[2]
                        });
                        let distance = length(sub(p, q));
                        if distance > reach {
                            continue;
                        }
                        let face = unit(cross(sub(b, a), sub(c, a)));
                        if !same_side(face, normal, 0.0) {
                            continue;
                        }
                        // A thousandth of the reach at most: a tie break.
                        let score = distance + (1.0 - dot(face, normal)) * reach * 5e-4;
                        if best.as_ref().is_none_or(|(s, _)| score < *s) {
                            best = Some((
                                score,
                                Hit {
                                    corners,
                                    weights,
                                    distance,
                                },
                            ));
                        }
                    }
                }
            }
        }
        best.map(|(_, hit)| hit)
    }
}

/// The barycentric weights of the point of triangle `abc` closest to `p`.
fn closest(p: [f32; 3], a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> [f32; 3] {
    let (ab, ac, ap) = (sub(b, a), sub(c, a), sub(p, a));
    let (d1, d2) = (dot(ab, ap), dot(ac, ap));
    if d1 <= 0.0 && d2 <= 0.0 {
        return [1.0, 0.0, 0.0];
    }
    let bp = sub(p, b);
    let (d3, d4) = (dot(ab, bp), dot(ac, bp));
    if d3 >= 0.0 && d4 <= d3 {
        return [0.0, 1.0, 0.0];
    }
    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return [1.0 - v, v, 0.0];
    }
    let cp = sub(p, c);
    let (d5, d6) = (dot(ab, cp), dot(ac, cp));
    if d6 >= 0.0 && d5 <= d6 {
        return [0.0, 0.0, 1.0];
    }
    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return [1.0 - w, 0.0, w];
    }
    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return [0.0, 1.0 - w, w];
    }
    let sum = va + vb + vc;
    if sum == 0.0 {
        return [1.0, 0.0, 0.0];
    }
    let (v, w) = (vb / sum, vc / sum);
    [1.0 - v - w, v, w]
}

fn unit_byte(x: f32) -> u8 {
    (x.clamp(0.0, 1.0) * 255.0 + 0.5) as u8
}

/// `a` moved `t` of the way to `b`.
fn between(a: u8, b: u8, t: f32) -> u8 {
    (a as f32 + (b as f32 - a as f32) * t + 0.5).clamp(0.0, 255.0) as u8
}

fn row3(r: [f32; 4]) -> [f32; 3] {
    [r[0], r[1], r[2]]
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn length(a: [f32; 3]) -> f32 {
    dot(a, a).sqrt()
}

fn unit(a: [f32; 3]) -> [f32; 3] {
    let len = length(a);
    if len < 1e-12 {
        return [0.0; 3];
    }
    a.map(|x| x / len)
}
