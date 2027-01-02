//! Surface palettes on the GPU (issue #367, ADR 0123): the two texture
//! arrays and the dirt of every palette a host uploaded, its numbers in a
//! uniform, and the frame's tint sets.

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use trino_core::Color;
use trino_core::dynamic_mesh::{DynVertex, DynamicMesh};
use trino_core::paint::wet_scale;
use trino_core::palette::{MAX_PALETTE_TRIS, MAX_TINTS, PaletteId, SurfacePalette};
use trino_core::render3d::Mesh;

use super::CompressedFormat;

/// Tint sets one frame draws a palette with; set 0 is the file's own.
pub(super) const TINT_SETS: usize = 32;
const ENTRIES: usize = trino_core::palette::MAX_ENTRIES;
/// `PalParams`: the entries, two vectors and the tints.
const UNIFORM_VECS: usize = ENTRIES + 2 + TINT_SETS * MAX_TINTS;
pub(super) const UNIFORM_BYTES: u64 = (UNIFORM_VECS * 16) as u64;

/// Which of a palette's two arrays a host uploads.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PaletteArray {
    Color,
    Maps,
}

fn tint_vecs(tints: [Color; MAX_TINTS]) -> [[f32; 4]; MAX_TINTS] {
    tints.map(|c| [c.r, c.g, c.b, c.a].map(|v| f32::from(v) / 255.0))
}

/// The uniform of a parsed palette, every tint set the file's own.
fn uniform_of(p: &SurfacePalette) -> Vec<[f32; 4]> {
    let mut out = vec![[0.0f32; 4]; UNIFORM_VECS];
    for (i, slot) in out.iter_mut().enumerate().take(p.slots()) {
        let Some(e) = p.entry(i) else {
            continue;
        };
        let packed = u32::from(e.layer) + 32 * (u32::from(e.untile) + 2 * u32::from(e.project));
        *slot = [e.uv_scale, e.gloss, f32::from(e.tint), packed as f32];
    }
    let vary = p.vary();
    let dirt = match (p.dirt(), p.dirt_projected()) {
        (None, _) => 0.0,
        (Some(_), false) => 1.0,
        (Some(_), true) => 3.0,
    };
    out[ENTRIES] = [1.0 / p.span_m(), p.blend(), p.dirt_scale(), dirt];
    out[ENTRIES + 1] = [1.0 / vary.scale_m, vary.brightness, vary.hue, 0.0];
    let own = tint_vecs(p.tints());
    for set in out[ENTRIES + 2..].as_chunks_mut::<MAX_TINTS>().0 {
        *set = own;
    }
    out
}

/// One palette a host gave the renderer.
pub(super) struct Loaded {
    pub blob: Vec<u8>,
    pub uniform: wgpu::Buffer,
    /// The two arrays, and their bytes.
    pub arrays: [Option<(wgpu::TextureView, u64)>; 2],
    /// The frame's tint sets past set 0.
    tints: Vec<[Color; MAX_TINTS]>,
}

impl Loaded {
    pub(super) fn palette(&self) -> SurfacePalette<'_> {
        SurfacePalette::parse(&self.blob).expect("parsed when it was uploaded")
    }

    /// Both arrays are there (and its dirt, when it names one, is the
    /// renderer's sprite).
    pub(super) fn ready(&self) -> bool {
        self.arrays.iter().all(Option::is_some)
    }

    /// The frame's set with these colors, or `None` with every set taken.
    pub(super) fn tint_set(
        &mut self,
        queue: &wgpu::Queue,
        tints: [Color; MAX_TINTS],
    ) -> Option<u32> {
        if tints == self.palette().tints() {
            return Some(0);
        }
        if let Some(i) = self.tints.iter().position(|t| *t == tints) {
            return Some(i as u32 + 1);
        }
        if self.tints.len() + 1 >= TINT_SETS {
            return None;
        }
        self.tints.push(tints);
        let set = self.tints.len();
        let at = (ENTRIES + 2 + set * MAX_TINTS) * 16;
        queue.write_buffer(
            &self.uniform,
            at as u64,
            bytemuck::cast_slice(&tint_vecs(tints)),
        );
        Some(set as u32)
    }
}

/// What a mesh's corners add up to by tint group (0: none): each corner's
/// mean surface color, darkened by its occlusion.
type Sums = [[f32; 3]; MAX_TINTS + 1];

fn sums_of(palette: &SurfacePalette, mesh: &Mesh) -> Sums {
    let mut sums = [[0.0f32; 3]; MAX_TINTS + 1];
    for k in 0..mesh.index_count {
        let [e, _, open, _] = surf_of(mesh, mesh.index(k) as usize);
        let Some(entry) = palette.entry(usize::from(e & 15)) else {
            continue;
        };
        let group = &mut sums[usize::from(entry.tint).min(MAX_TINTS)];
        let mean = [entry.mean.r, entry.mean.g, entry.mean.b];
        for (sum, mean) in group.iter_mut().zip(mean) {
            *sum += f32::from(mean) * f32::from(open) / 255.0;
        }
    }
    sums
}

/// Every palette of a renderer.
#[derive(Default)]
pub(super) struct Palettes {
    pub loaded: HashMap<PaletteId, Loaded>,
    /// In the order they came: a texture key names one by its place here,
    /// plus one (`TexKey::palette`).
    ids: Vec<PaletteId>,
    /// [`Sums`] by model and palette, until either is uploaded again.
    sums: HashMap<(u32, u32, PaletteId), Sums>,
}

impl Palettes {
    pub(super) fn ids(&self) -> &[PaletteId] {
        &self.ids
    }

    /// The GPU bytes of every palette's two arrays.
    pub(super) fn bytes(&self) -> u64 {
        let arrays = self.loaded.values().flat_map(|l| l.arrays.iter().flatten());
        arrays.map(|(v, _)| super::memory::view_bytes(v)).sum()
    }

    /// A mesh has new content.
    pub(super) fn forget_mesh(&mut self, model: u32) {
        self.sums.retain(|k, _| k.0 != model);
    }

    /// `tint` times the mean, over the corners of `mesh` (model `model`), of
    /// each one's surface color in `colors` (`None`: the file's), darkened by
    /// its occlusion: what a draw takes that the palette can't shade. Each
    /// submesh is walked once, counted in `walked`. A mesh whose vertices
    /// were let go (`kept`) asks for them and keeps `tint` until they are
    /// back.
    pub(super) fn mean_tint(
        &mut self,
        (model, submesh, id): (u32, u32, PaletteId),
        mesh: &Mesh,
        kept: &super::memory::KeptMeshes,
        colors: Option<[Color; MAX_TINTS]>,
        tint: Color,
        walked: &mut u32,
    ) -> Color {
        let Some(palette) = self.loaded.get(&id).map(Loaded::palette) else {
            return tint;
        };
        let colors = colors.unwrap_or_else(|| palette.tints());
        let sums = match self.sums.entry((model, submesh, id)) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => {
                if !kept.read(model) {
                    return tint;
                }
                *walked += 1;
                e.insert(sums_of(&palette, mesh))
            }
        };
        let mut sum = [0.0f32; 3];
        for (t, group) in sums.iter().enumerate() {
            let by = match t {
                0 => Color::WHITE,
                t => colors[t - 1],
            };
            for (k, by) in [by.r, by.g, by.b].into_iter().enumerate() {
                sum[k] += group[k] * f32::from(by) / 255.0;
            }
        }
        let n = mesh.index_count.max(1) as f32;
        let mul = |v: f32, by: u8| (v / n * f32::from(by) / 255.0 + 0.5) as u8;
        Color::rgba(
            mul(sum[0], tint.r),
            mul(sum[1], tint.g),
            mul(sum[2], tint.b),
            tint.a,
        )
    }

    /// Take (or replace) a palette's table; its arrays follow.
    pub(super) fn upload(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        id: PaletteId,
        blob: &[u8],
    ) -> Result<(), trino_core::palette::PaletteError> {
        let parsed = SurfacePalette::parse(blob)?;
        self.sums.retain(|k, _| k.2 != id);
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("trino-palette-params"),
            size: UNIFORM_BYTES,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&uniform, 0, bytemuck::cast_slice(&uniform_of(&parsed)));
        // A new table with the same layers keeps them (live reload).
        let arrays = match self.loaded.remove(&id) {
            Some(old) if old.palette().layers() == parsed.layers() => old.arrays,
            _ => [None, None],
        };
        if !self.ids.contains(&id) {
            self.ids.push(id);
        }
        self.loaded.insert(
            id,
            Loaded {
                blob: blob.to_vec(),
                uniform,
                arrays,
                tints: Vec::new(),
            },
        );
        Ok(())
    }

    /// The number a texture key names `id` by.
    pub(super) fn slot(&self, id: PaletteId) -> Option<u16> {
        let at = self.ids.iter().position(|i| *i == id)?;
        u16::try_from(at + 1).ok()
    }

    /// The palette a texture key's number names.
    pub(super) fn of_slot(&self, slot: u16) -> Option<&Loaded> {
        let id = self.ids.get(usize::from(slot).checked_sub(1)?)?;
        self.loaded.get(id)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.loaded.is_empty()
    }

    /// A new frame starts from the files' own tints.
    pub(super) fn begin_frame(&mut self) {
        for p in self.loaded.values_mut() {
            p.tints.clear();
        }
    }
}

/// An array of `layers`, each a chain of `levels` of blocks (`format`) or of
/// RGBA8 (`None`). `None` when they aren't alike or aren't the size said.
pub(super) fn array_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    (width, height): (u32, u32),
    format: Option<CompressedFormat>,
    layers: &[&[&[u8]]],
) -> Option<(wgpu::TextureView, u64)> {
    let levels = layers.first()?.len() as u32;
    if levels == 0 || levels > trino_core::mip::levels(width, height) {
        return None;
    }
    // Bytes of a row of level `l`, and its rows.
    let shape = |l: u32| {
        let (w, h) = trino_core::mip::level_size(width, height, l);
        match format {
            Some(f) => (w.div_ceil(4) * f.block_bytes(), h.div_ceil(4), w, h),
            None => (w * 4, h, w, h),
        }
    };
    let whole = |data: &&[&[u8]]| {
        data.len() as u32 == levels
            && (0..levels).all(|l| {
                let (row, rows, ..) = shape(l);
                data[l as usize].len() as u64 == u64::from(row) * u64::from(rows)
            })
    };
    if !layers.iter().all(whole) {
        return None;
    }
    // (wgpu panics on a texture past the device's limits.)
    let limits = device.limits();
    let side = limits.max_texture_dimension_2d;
    if width.max(height) > side || layers.len() as u32 > limits.max_texture_array_layers {
        eprintln!(
            "[trino] surface palette: {} layers of {width}x{height} are no array this GPU makes; not uploaded",
            layers.len()
        );
        return None;
    }
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("trino-palette-array"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: layers.len() as u32,
        },
        mip_level_count: levels,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: format.map_or(wgpu::TextureFormat::Rgba8Unorm, CompressedFormat::wgpu),
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let mut bytes = 0;
    for (layer, data) in layers.iter().enumerate() {
        for (l, level) in data.iter().enumerate() {
            let (row, rows, w, h) = shape(l as u32);
            // A compressed copy covers whole blocks.
            let (w, h) = match format {
                Some(_) => (w.div_ceil(4) * 4, h.div_ceil(4) * 4),
                None => (w, h),
            };
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: l as u32,
                    origin: wgpu::Origin3d {
                        x: 0,
                        y: 0,
                        z: layer as u32,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                level,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row),
                    rows_per_image: Some(rows),
                },
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
            bytes += level.len() as u64;
        }
    }
    let view = texture.create_view(&wgpu::TextureViewDescriptor {
        dimension: Some(wgpu::TextureViewDimension::D2Array),
        ..Default::default()
    });
    Some((view, bytes))
}

/// A corner of a palette mesh's stream on the GPU path (vertex buffer 2,
/// location 15 of `vs_mesh_lit` and `vs_mesh_linear`).
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Debug, bytemuck::Pod, bytemuck::Zeroable)]
pub struct SurfVertex {
    /// The triangle's three surfaces and which corner this is:
    /// `e0 | e1 << 4 | e2 << 8 | corner << 12`.
    pub surfaces: u32,
    /// `dirt | occlusion << 8 | darker << 16`: `darker`, out of 255, is what
    /// a painted instance's wet takes off the vertex color (0 on a mesh).
    pub masks: u32,
}

pub(super) const SURF_VERTEX_STRIDE: u64 = core::mem::size_of::<SurfVertex>() as u64;

/// A mesh's `SURF` values at a vertex: `[surface, dirt, occlusion, 0]`.
fn surf_of(mesh: &Mesh, i: usize) -> [u8; 4] {
    mesh.surf(i).unwrap_or([0, 0, 255, 0])
}

/// The surfaces a draw of `mesh` takes: a painted instance's (`painted`, a
/// mask over it, issue #372), else the mesh's.
fn surfaces<'a>(mesh: &'a Mesh, painted: Option<&'a [[u8; 4]]>) -> impl Fn(usize) -> [u8; 4] {
    let painted = painted.filter(|p| p.len() == mesh.vertex_count);
    move |i| painted.map_or_else(|| surf_of(mesh, i), |p| p[i])
}

/// The three surfaces of triangle `t` and its vertices.
fn triangle(mesh: &Mesh, surf: &impl Fn(usize) -> [u8; 4], t: usize) -> ([usize; 3], u32) {
    let at = [0, 1, 2].map(|k| mesh.index(t * 3 + k) as usize);
    let e = at.map(|i| u32::from(surf(i)[0] & 15));
    // Mostly on the strip of `relief_edges`, whose triangles are the relief:
    // the parallax leaves it alone. A triangle's yes or no (bit 14): a
    // palette draw's weights have no room for the share at each vertex.
    let strip = mesh.has_march_weights()
        && at
            .map(|i| u32::from(mesh.march_weight(i)))
            .iter()
            .sum::<u32>()
            < 3 * 128;
    (at, e[0] | e[1] << 4 | e[2] << 8 | u32::from(strip) << 14)
}

/// The stream of `mesh`, one entry per corner in `gpu_tnl::mesh_vertices`'
/// order: its own surfaces, or a painted instance's, with the wet that one
/// adds.
pub(super) fn surf_vertices(mesh: &Mesh, painted: Option<&[[u8; 4]]>) -> Vec<SurfVertex> {
    let surf = surfaces(mesh, painted);
    let tris = mesh.index_count / 3;
    let mut out = Vec::with_capacity(tris * 3);
    for t in 0..tris {
        let (at, three) = triangle(mesh, &surf, t);
        for (k, &i) in at.iter().enumerate() {
            let [_, dirt, occlusion, wet] = surf(i);
            let darker = 255 - wet_scale(surf_of(mesh, i)[3], wet);
            out.push(SurfVertex {
                surfaces: three | (k as u32) << 12,
                masks: u32::from(dirt) | u32::from(occlusion) << 8 | u32::from(darker) << 16,
            });
        }
    }
    out
}

/// A palette mesh as the CPU T&L draws it: one vertex per triangle corner, so
/// that each can carry its own barycentric weight. Filled by [`corners`].
#[derive(Default)]
pub(super) struct Corners {
    /// TMDL.
    pub blob: Vec<u8>,
    /// Per vertex: (255 or 0, 255 or 0, dirt): the first two barycentric
    /// weights of the corner and its dirt; alpha as the mesh's.
    pub weights: Vec<[u8; 4]>,
    /// Per vertex: (occlusion, e0 | e1 << 4, e2), alpha as the mesh's.
    pub entries: Vec<[u8; 4]>,
}

/// Fill `out` from `mesh` (posed and placed already), with its surfaces or a
/// painted instance's. `false`, and `out` as it was, for a mesh past
/// [`MAX_PALETTE_TRIS`].
pub(super) fn corners(mesh: &Mesh, painted: Option<&[[u8; 4]]>, out: &mut Corners) -> bool {
    let surf = surfaces(mesh, painted);
    let tris = mesh.index_count / 3;
    if tris == 0 || tris > MAX_PALETTE_TRIS {
        return false;
    }
    let mut vertices = Vec::with_capacity(tris * 3);
    out.weights.clear();
    out.entries.clear();
    for t in 0..tris {
        let (at, three) = triangle(mesh, &surf, t);
        for (k, &i) in at.iter().enumerate() {
            let color = mesh.color(i);
            vertices.push(DynVertex {
                position: mesh.position(i),
                normal: mesh.normal(i),
                color,
                uv: mesh.uv(i),
            });
            let [_, dirt, occlusion, _] = surf(i);
            out.weights.push([
                if k == 0 { 255 } else { 0 },
                if k == 1 { 255 } else { 0 },
                dirt,
                color.a,
            ]);
            let [pair, last, ..] = three.to_le_bytes();
            out.entries.push([occlusion, pair, last, color.a]);
        }
    }
    let indices: Vec<u16> = (0..vertices.len() as u16).collect();
    let shape = DynamicMesh {
        uvs: true,
        ..DynamicMesh::new(&vertices, &indices)
    };
    out.blob.clear();
    out.blob
        .resize(shape.tmdl_len().expect("under the vertex limit"), 0);
    shape
        .write_tmdl(&mut out.blob)
        .expect("a checked mesh's corners");
    true
}
