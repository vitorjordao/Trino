//! Painted instances: per-instance vertex masks (issue #372, ADR 0128).
//!
//! Per vertex of a placed item: what its model says of it (a palette model's
//! `SURF`, else nothing), its automatic masks from the scene around it, then
//! its `.tpnt` paint over them. The PC and the Web get the result as a `TPNM`
//! blob over the shared model ([`Edit::Mask`]); a console gets a copy of the
//! model with the result in its vertex colors ([`Edit::Model`]), a palette
//! model's with each entry's mean color folded in, as its own bake does.
//! Instances that end with the same mask share the blob or the copy.
//!
//! The merge stage runs after this one and leaves a painted instance as it
//! is: joined, it would lose what this stage put on it. A proxy takes the
//! model's own colors.

use std::cell::OnceCell;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use trino_core::paint::{own_section, painted_color, wetted_color};
use trino_core::{ModelId, asset_id};
use trino_scene::art::{AutoMask, MaskChannel};
use trino_scene::{DrawItem, LodDraw, LodItem, Target};

use super::decals::Burns;
use super::key::Fnv;
use super::world::World;
use super::{
    Edit, GenBlob, GenModel, Input, Kind, Problem, Products, Request, StageReport, gen_name,
};
use crate::ao::Bvh;
use crate::model::{MeshData, ModelOptions, folded_model, surfaces_mesh};
use crate::paint::{
    Channel, PLAIN, Paint, PaintMesh, add_mask, ground_amount, look, mask_blob, moss_amount,
    occlusion_amount, paint_over, push_mask, recolored, transfer, wet_amount,
};
use crate::palette::{self, PaletteBake, PaletteMemo};
use crate::record::{chain, model_inputs};

type Triangle = [[f32; 3]; 3];

/// The directions occlusion looks in, around the normal (`z`): four at 30
/// degrees over the surface and four at 60, a quarter turn apart.
const HEMISPHERE: [[f32; 3]; 8] = [
    [0.866_025_4, 0.0, 0.5],
    [0.0, 0.866_025_4, 0.5],
    [-0.866_025_4, 0.0, 0.5],
    [0.0, -0.866_025_4, 0.5],
    [0.353_553_4, 0.353_553_4, 0.866_025_4],
    [-0.353_553_4, 0.353_553_4, 0.866_025_4],
    [-0.353_553_4, -0.353_553_4, 0.866_025_4],
    [0.353_553_4, -0.353_553_4, 0.866_025_4],
];

/// Triangles around an item, ready for rays.
struct Around {
    tris: Vec<Triangle>,
    bvh: Bvh,
}

impl Around {
    fn new(tris: Vec<Triangle>) -> Around {
        let bvh = Bvh::new(&tris);
        Around { tris, bvh }
    }

    fn nearest(&self, from: [f32; 3], dir: [f32; 3], max: f32) -> Option<f32> {
        self.bvh.nearest(&self.tris, from, dir, max)
    }
}

/// Is `item` ground, what [`AutoMask::Ground`] measures from: tagged
/// `ground`, or named so, itself or a group it is in (`ground`, `ground-2`,
/// `yard/ground/tile_3`)?
pub fn is_ground(item: &DrawItem) -> bool {
    let named = |part: &str| {
        part.strip_prefix("ground")
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(|c: char| !c.is_alphabetic()))
    };
    item.tags.iter().any(|t| t == "ground") || item.name.split('/').any(named)
}

/// The automatic `masks` over `surfaces`, what `item`'s vertices have of
/// their own, placed as `mesh` ([`PaintMesh::placed`]). Only what stands
/// around counts: the item itself is no neighbour and no ground of its own.
pub fn auto_surfaces(
    world: &World<'_>,
    item: u32,
    mesh: &PaintMesh,
    masks: &[AutoMask],
    mut surfaces: Vec<[u8; 4]>,
) -> Vec<[u8; 4]> {
    // How far the ground and the neighbours are looked for.
    let reach = masks.iter().fold(0.0f32, |far, m| match *m {
        AutoMask::Ground { height, .. } => far.max(height * 2.0),
        AutoMask::Occlusion { distance, .. } => far.max(distance),
        AutoMask::Wet { .. } | AutoMask::Moss { .. } => far,
    });
    let (mut all, mut flat) = (Vec::new(), Vec::new());
    if reach > 0.0
        && let Some(mut region) = world.bounds(item)
    {
        for k in [
            (&mut region.min.x, -reach),
            (&mut region.min.y, -reach),
            (&mut region.min.z, -reach),
            (&mut region.max.x, reach),
            (&mut region.max.y, reach),
            (&mut region.max.z, reach),
        ] {
            *k.0 += k.1;
        }
        let mut near = Vec::new();
        world.in_box(&region, &mut near);
        // A door's leaf swings, and a doorway's card is there only while the
        // door is covered: neither darkens or soils what stands still.
        let gone = world.doors();
        let stands = |o: u32| o != item && world.solid(o) && !gone[o as usize];
        for &other in near.iter().filter(|&&o| stands(o)) {
            let ground = is_ground(&world.resolved().items[other as usize]);
            world.triangles(other, &mut |p, _, _, _| {
                let t = p.map(|v| [v.x, v.y, v.z]);
                let n = cross(sub(t[1], t[0]), sub(t[2], t[0]));
                // Of the ground, what lies flat enough to stand on,
                // whichever way it winds.
                if ground && n[1] * n[1] > 0.25 * dot(n, n) {
                    flat.push(t);
                }
                all.push(t);
            });
        }
    }
    let (all, flat) = (Around::new(all), Around::new(flat));
    for (v, surf) in surfaces.iter_mut().enumerate() {
        let (p, n) = (mesh.positions[v], mesh.normals[v]);
        for mask in masks {
            let (channel, amount) = match *mask {
                AutoMask::Ground {
                    height,
                    channel,
                    strength,
                } => {
                    // From `height` over the vertex, a little outward: ground
                    // that covers a foundation counts as ground at it.
                    let from = [p[0] + n[0] * 0.02, p[1] + height, p[2] + n[2] * 0.02];
                    let above = flat
                        .nearest(from, [0.0, -1.0, 0.0], height * 2.0)
                        .map(|t| t - height);
                    (
                        channel.unwrap_or(MaskChannel::Dirt),
                        ground_amount(above, height, strength),
                    )
                }
                AutoMask::Occlusion {
                    distance,
                    channel,
                    strength,
                } => (
                    channel.unwrap_or(MaskChannel::Occlusion),
                    occlusion_amount(hidden(&all, p, n, distance), strength),
                ),
                AutoMask::Wet {
                    below,
                    channel,
                    strength,
                } => (
                    channel.unwrap_or(MaskChannel::Wet),
                    wet_amount(p[1], below, strength),
                ),
                AutoMask::Moss {
                    up,
                    north,
                    channel,
                    strength,
                } => (
                    channel.unwrap_or(MaskChannel::Wet),
                    moss_amount(n, up, north, strength),
                ),
            };
            let channel = match channel {
                MaskChannel::Dirt => Channel::Dirt,
                MaskChannel::Occlusion => Channel::Occlusion,
                MaskChannel::Wet => Channel::Wet,
            };
            add_mask(surf, channel, amount);
        }
    }
    surfaces
}

/// How much of what `p` sees within `distance` its neighbours take, 0 to 1:
/// a nearer hit takes more.
fn hidden(around: &Around, p: [f32; 3], n: [f32; 3], distance: f32) -> f32 {
    if around.tris.is_empty() || distance <= 0.0 || dot(n, n) < 0.5 {
        return 0.0;
    }
    let side = if n[1].abs() < 0.9 {
        [0.0, 1.0, 0.0]
    } else {
        [1.0, 0.0, 0.0]
    };
    let t = unit(cross(side, n));
    let b = cross(n, t);
    const EPS: f32 = 0.005;
    let mut sum = 0.0;
    for d in HEMISPHERE {
        let dir: [f32; 3] = core::array::from_fn(|k| t[k] * d[0] + b[k] * d[1] + n[k] * d[2]);
        // A hair off the surface, and from a hair behind it along the ray, so
        // a vertex lying on a neighbour's plane still sees that neighbour.
        let from: [f32; 3] = core::array::from_fn(|k| p[k] + (n[k] - dir[k]) * EPS);
        if let Some(hit) = around.nearest(from, dir, distance) {
            sum += 1.0 - hit / distance;
        }
    }
    sum / HEMISPHERE.len() as f32
}

/// `paint` on the mesh the target draws. A mesh that is not the one painted
/// takes the paint by place; on the PC, whose meshes paint is made on, a
/// change that loses any of it is refused.
fn fit(
    paint: Paint,
    own: &PaintMesh,
    target: Target,
    name: &str,
    decisions: &mut Vec<String>,
) -> Result<Paint, String> {
    if paint.matches(own) {
        return Ok(paint);
    }
    let (carried, report) = transfer(&paint, own);
    if !report.is_lossless() && target == Target::Pc {
        return Err(format!(
            "the model changed since it was painted ({}): run `cargo xtask paint transfer` and \
             look at it",
            report.message()
        ));
    }
    decisions.push(format!("{name}: paint carried over ({})", report.message()));
    Ok(carried)
}

/// A palette model as paint goes over it.
struct Palette {
    /// The surfaces its palette has.
    bake: PaletteBake,
    /// A console holds no palette: its bake of the model with the surfaces
    /// kept, which a painted copy is folded from.
    console: Option<Console>,
}

struct Console {
    source: PathBuf,
    opts: ModelOptions,
    mesh: Arc<MeshData>,
    /// `mesh` folded with its own surfaces, once asked for.
    bare: OnceCell<Vec<u8>>,
}

impl Console {
    /// The model as it is folded with nothing painted: what a painted copy
    /// is compared with, and may equal (two surfaces of the same colors).
    fn bare(&self) -> Result<&[u8], String> {
        if let Some(bare) = self.bare.get() {
            return Ok(bare);
        }
        let bare = self.painted(&self.mesh.surf)?;
        Ok(self.bare.get_or_init(|| bare))
    }

    /// The console's model with `surf` for its surfaces.
    fn painted(&self, surf: &[[u8; 4]]) -> Result<Vec<u8>, String> {
        if surf.len() != self.mesh.surf.len() {
            return Err("its mesh and its paint disagree".to_string());
        }
        let mut mesh = MeshData::clone(&self.mesh);
        for ((color, own), s) in mesh.colors.iter_mut().zip(&self.mesh.surf).zip(surf) {
            *color = wetted_color(*color, own[3], s[3]);
        }
        folded_model(&self.source, &mesh, &self.opts, surf)
    }
}

/// What the manifest says of the palette of `models/<name>`.
fn palette_bake(
    req: &Request<'_>,
    name: &str,
    memo: &PaletteMemo,
) -> Result<Option<PaletteBake>, String> {
    let Some(decl) = (name.strip_prefix("models/")).and_then(|key| req.manifest.models.get(key))
    else {
        return Ok(None);
    };
    // (Meshes with no project behind them: a palette can't be read.)
    let Some(assets) = req.meshes.assets() else {
        return Ok(None);
    };
    let platform = crate::Platform::of(req.target);
    (req.manifest.palette_bake(&assets, platform, decl, memo)).map_err(|e| format!("`{name}`: {e}"))
}

/// A console's palette model as it is folded: its master, its bake's options
/// and its mesh with the surfaces kept (once per source that keeps them).
/// `None` for a name the manifest does not declare.
fn console_source(
    req: &Request<'_>,
    name: &str,
    memo: &PaletteMemo,
) -> Result<Option<(PathBuf, ModelOptions, Arc<MeshData>)>, String> {
    let manifest = req.manifest;
    let key = name.strip_prefix("models/").unwrap_or(name);
    let (Some(decl), Some(assets)) = (manifest.models.get(key), req.meshes.assets()) else {
        return Ok(None);
    };
    let platform = crate::Platform::of(req.target);
    let mut opts = manifest.model_options(&assets, platform, key, decl, memo)?;
    opts.grading = manifest.console_grading(&assets, platform, decl.grading.as_deref())?;
    let source = crate::resolve_source(&assets, platform, &decl.file)
        .map_err(|e| format!("`{name}`: {e}"))?;
    let mesh = match req.meshes.kept() {
        Some(kept) => kept.surfaces(name, || surfaces_mesh(&source, &opts))?,
        None => Arc::new(surfaces_mesh(&source, &opts)?),
    };
    Ok(Some((source, opts, mesh)))
}

/// The palette models asked about, by logical path.
#[derive(Default)]
struct Palettes {
    of: BTreeMap<String, Option<Rc<Palette>>>,
    memo: PaletteMemo,
}

impl Palettes {
    /// `None` for a model without a palette.
    fn of(&mut self, input: &Input<'_, '_>, name: &str) -> Result<Option<Rc<Palette>>, String> {
        if let Some(found) = self.of.get(name) {
            return Ok(found.clone());
        }
        let found = self.read(input, name)?.map(Rc::new);
        self.of.insert(name.to_string(), found.clone());
        Ok(found)
    }

    fn read(&self, input: &Input<'_, '_>, name: &str) -> Result<Option<Palette>, String> {
        // What the meshes' source keeps between runs, else this run's own.
        let memo = (input.req.meshes.kept()).map_or(&self.memo, |k| &k.palettes);
        let Some(bake) = palette_bake(input.req, name, memo)? else {
            return Ok(None);
        };
        if bake.console.is_none() {
            return Ok(Some(Palette {
                bake,
                console: None,
            }));
        }
        let Some((source, opts, mesh)) = console_source(input.req, name, memo)? else {
            return Ok(None);
        };
        Ok(Some(Palette {
            bake,
            console: Some(Console {
                source,
                opts,
                mesh,
                bare: OnceCell::new(),
            }),
        }))
    }
}

/// What the palettes of the painted items' models add to the products' key:
/// their surfaces and, for a console, every file a painted copy is folded
/// from (it may take a surface its model's own mesh never shows, and over the
/// wet the master says, which the console's mesh does not hold).
pub(super) fn hash_palettes(h: &mut Fnv, resolved: &trino_scene::Resolved, req: &Request<'_>) {
    let mut names = BTreeSet::new();
    for item in &resolved.items {
        if !is_painted(item) {
            continue;
        }
        names.extend(item.model.as_ref().map(|(_, name)| name.as_str()));
        names.extend(item.lod.iter().filter_map(|l| match &l.draw {
            LodDraw::Model(_, name) => Some(name.as_str()),
            _ => None,
        }));
    }
    let Some(assets) = req.meshes.assets() else {
        return;
    };
    let platform = crate::Platform::of(req.target);
    let console = !matches!(platform, crate::Platform::Pc | crate::Platform::Web);
    let mut said = String::new();
    let mut surfs = Vec::new();
    let mut files = BTreeSet::new();
    for name in names {
        let decl = name.strip_prefix("models/");
        let Some(decl) = decl.and_then(|key| req.manifest.models.get(key)) else {
            continue;
        };
        let Some(logical) = &decl.palette else {
            continue;
        };
        let _ = write!(said, "{name}{decl:?}");
        match palette::key_inputs(&assets, req.manifest, platform, logical) {
            Some((sprites, palette)) => {
                said.push_str(&sprites);
                files.extend(palette);
            }
            None => said.push_str("?unreadable"),
        }
        if !console {
            continue;
        }
        match model_inputs(&assets, platform, &decl.file) {
            Some(master) => files.extend(master),
            // The glTF names a file this can't follow (an escaped name): the
            // master itself, and the surfaces the fold reads through it.
            None => {
                files.extend(chain(&assets, platform, &decl.file).unwrap_or_default());
                let own = PaletteMemo::default();
                let memo = req.meshes.kept().map_or(&own, |k| &k.palettes);
                match console_source(req, name, memo) {
                    Ok(Some((.., mesh))) => surfs.extend(mesh.surf.as_flattened()),
                    Ok(None) => {}
                    Err(e) => said.push_str(&e),
                }
            }
        }
    }
    h.str(&said);
    h.bytes(&surfs);
    for file in files {
        h.str(&file);
        h.bytes(&std::fs::read(assets.join(&file)).unwrap_or_default());
    }
}

fn is_painted(item: &DrawItem) -> bool {
    (item.art.as_ref()).is_some_and(|a| a.paint.is_some() || !a.auto_masks.is_empty())
}

/// A mesh paint goes over: what it is drawn from and what each vertex has of
/// its own.
struct Own {
    /// A console's with its surfaces kept, for a palette model.
    mesh: PaintMesh,
    base: Vec<[u8; 4]>,
}

impl Own {
    fn new(mesh: &MeshData, palette: Option<&Palette>) -> Own {
        let mesh = match palette.and_then(|p| p.console.as_ref()) {
            Some(console) => &console.mesh,
            None => mesh,
        };
        let base = match palette {
            Some(_) if mesh.surf.len() == mesh.positions.len() => mesh.surf.clone(),
            _ => vec![PLAIN; mesh.positions.len()],
        };
        Own {
            mesh: PaintMesh::of(mesh),
            base,
        }
    }
}

/// The surfaces `item` is drawn with over `own`: its model's mesh, or (with
/// `level`) a lighter one of its levels of detail, which takes the paint by
/// place with nothing to say about it.
fn surfaces(
    input: &Input<'_, '_>,
    index: u32,
    item: &DrawItem,
    own: &Own,
    level: bool,
    decisions: &mut Vec<String>,
) -> Result<Vec<[u8; 4]>, String> {
    let mut out = own.base.clone();
    let Some(art) = &item.art else {
        return Ok(out);
    };
    let own = &own.mesh;
    if !art.auto_masks.is_empty() {
        let placed = own.placed(&item.matrix);
        out = auto_surfaces(input.world, index, &placed, &art.auto_masks, out);
    }
    if let Some(path) = &art.paint {
        let file = format!("{path}.tpnt");
        let bytes = input
            .req
            .meshes
            .side(&file)
            .ok_or_else(|| format!("no paint file `{file}`"))?;
        let paint = Paint::parse(&bytes).map_err(|e| format!("`{file}`: {e}"))?;
        let paint = match level {
            false => fit(paint, own, input.req.target, &item.name, decisions)?,
            true if paint.matches(own) => paint,
            true => transfer(&paint, own).0,
        };
        for (v, surf) in out.iter_mut().enumerate() {
            paint_over(surf, &paint, v);
        }
    }
    Ok(out)
}

/// An entry the paint put on a vertex is one the palette has.
fn known(palette: Option<&Palette>, own: &Own, surf: &[[u8; 4]]) -> Result<(), String> {
    let Some(palette) = palette else {
        return Ok(());
    };
    let unknown = (surf.iter().zip(&own.base))
        .find(|(s, b)| s[0] != b[0] && !palette.bake.has(s[0]))
        .map(|(s, _)| s[0]);
    match unknown {
        None => Ok(()),
        Some(entry) => {
            let has: Vec<String> = (palette.bake.surfaces.iter())
                .map(|(i, name)| format!("{i} `{name}`"))
                .collect();
            Err(format!(
                "its paint names surface {entry}, which `{}` does not have; it has {}",
                palette.bake.logical,
                has.join(", ")
            ))
        }
    }
}

fn hash(bytes: &[u8]) -> u64 {
    let mut h = Fnv::new();
    h.bytes(bytes);
    h.0
}

/// A lighter mesh the item's levels of detail draw, and its surfaces there.
struct Level {
    id: ModelId,
    name: String,
    mesh: MeshData,
    palette: Option<Rc<Palette>>,
    surf: Vec<[u8; 4]>,
    /// The mesh's own.
    own: Vec<[u8; 4]>,
    /// Its surfaces are not its own: the instance draws it painted.
    painted: bool,
}

/// The meshes of `item`'s levels, each painted by place: an instance keeps
/// its paint as it moves away (an impostor is a picture of the bare model).
fn levels(
    input: &Input<'_, '_>,
    index: u32,
    item: &DrawItem,
    palettes: &mut Palettes,
    decisions: &mut Vec<String>,
) -> Result<Vec<Level>, String> {
    let mut out: Vec<Level> = Vec::new();
    let own = item.model.as_ref().map(|(id, _)| id.0);
    for l in &item.lod {
        let LodDraw::Model(id, name) = &l.draw else {
            continue;
        };
        if own == Some(id.0) || out.iter().any(|o| o.id == *id) {
            continue;
        }
        let mesh = (input.req.meshes.tmdl(name))
            .ok_or_else(|| format!("its level `{name}` has no mesh to paint"))
            .and_then(|bytes| MeshData::from_tmdl(&bytes))?;
        let palette = palettes.of(input, name)?;
        let own = Own::new(&mesh, palette.as_deref());
        let surf = surfaces(input, index, item, &own, true, decisions)?;
        known(palette.as_deref(), &own, &surf)?;
        out.push(Level {
            id: *id,
            name: name.clone(),
            painted: surf != own.base,
            own: own.base.clone(),
            mesh,
            palette,
            surf,
        });
    }
    Ok(out)
}

/// The copy of the model `name` a console draws with `surf` over `mesh`'s
/// colors: its place in the products' models, `None` when nothing changes.
/// Equal copies are one.
#[allow(clippy::too_many_arguments)]
fn copy(
    input: &Input<'_, '_>,
    name: &str,
    mesh: &MeshData,
    palette: Option<&Palette>,
    surf: &[[u8; 4]],
    groups: &[String],
    out: &mut Products,
    report: &mut StageReport,
) -> Result<Option<usize>, String> {
    // (What the copy is named by: its colors, and for a palette model, whose
    // tint groups or surfaces change with them, all of it.)
    let (identity, tmdl) = match palette.map(|p| p.console.as_ref()) {
        Some(Some(console)) => {
            if surf == console.mesh.surf {
                return Ok(None);
            }
            let tmdl = console.painted(surf)?;
            if tmdl == console.bare()? {
                return Ok(None);
            }
            (tmdl.clone(), tmdl)
        }
        // On the PC and the Web the copy draws the palette too.
        Some(None) => {
            if surf == mesh.surf {
                return Ok(None);
            }
            let tmdl = repainted(mesh.clone(), &mesh.surf, surf)?;
            (tmdl.clone(), tmdl)
        }
        None => {
            let colors: Vec<[u8; 4]> = (mesh.colors.iter())
                .zip(surf)
                .map(|(&c, &s)| look(c, s))
                .collect();
            if colors == mesh.colors {
                return Ok(None);
            }
            let tmdl = (input.req.meshes.tmdl(name))
                .and_then(|bytes| recolored(&bytes, &colors))
                .ok_or_else(|| format!("`{name}`: its baked mesh and its colors disagree"))?;
            (colors.as_flattened().to_vec(), tmdl)
        }
    };
    let made = named(input, name, &identity, groups);
    if let Some(m) = out.models.iter().position(|m| m.name == made) {
        out.models[m].from += 1;
        return Ok(Some(m));
    }
    report.bytes += tmdl.len() as u64;
    out.models.push(GenModel {
        id: ModelId(asset_id(&made)),
        name: made,
        kind: Kind::Paint,
        hash: hash(&tmdl),
        tmdl,
        groups: groups.to_vec(),
        tris: (mesh.indices.len() / 3) as u32,
        from: 1,
    });
    Ok(Some(out.models.len() - 1))
}

/// A product's name, from what it holds: equal masks of one model are one.
fn named(input: &Input<'_, '_>, model: &str, bytes: &[u8], groups: &[String]) -> String {
    let identity = format!("{model}/{:016x}/{}", hash(bytes), groups.join(","));
    gen_name(input.req.scene, Kind::Paint, &identity)
}

/// `lod` drawing a painted copy of each of `levels`.
fn paint_levels(
    input: &Input<'_, '_>,
    levels: &[Level],
    lod: &mut [LodItem],
    groups: &[String],
    out: &mut Products,
    report: &mut StageReport,
) -> Result<(), String> {
    for l in levels.iter().filter(|l| l.painted) {
        let palette = l.palette.as_deref();
        let Some(m) = copy(
            input, &l.name, &l.mesh, palette, &l.surf, groups, out, report,
        )?
        else {
            continue;
        };
        let painted = LodDraw::Model(out.models[m].id, out.models[m].name.clone());
        for level in &mut *lod {
            if matches!(&level.draw, LodDraw::Model(id, _) if *id == l.id) {
                level.draw.clone_from(&painted);
            }
        }
    }
    Ok(())
}

const DISAGREE: &str = "its mesh and its paint disagree";

/// A PC or Web copy of a palette mesh, which draws the palette too: its
/// surfaces are `surf`, and the wet they add to `own` darkens its colors.
fn repainted(mut mesh: MeshData, own: &[[u8; 4]], surf: &[[u8; 4]]) -> Result<Vec<u8>, String> {
    if mesh.positions.len() != surf.len() || own.len() != surf.len() {
        return Err(DISAGREE.to_string());
    }
    for ((color, own), s) in mesh.colors.iter_mut().zip(own).zip(surf) {
        *color = wetted_color(*color, own[3], s[3]);
    }
    mesh.surf = surf.to_vec();
    mesh.encode()
}

/// The mesh of `there`, a copy an earlier stage made, with `surf` painted
/// over it: `None` when nothing changes.
fn painted_over(
    there: &[u8],
    own: &Own,
    palette: Option<&Palette>,
    surf: &[[u8; 4]],
) -> Result<Option<Vec<u8>>, String> {
    let disagree = || DISAGREE.to_string();
    let mesh = MeshData::from_tmdl(there)?;
    let Some(palette) = palette else {
        let colors: Vec<[u8; 4]> = (mesh.colors.iter())
            .zip(surf)
            .map(|(&c, &s)| look(c, s))
            .collect();
        if colors == mesh.colors {
            return Ok(None);
        }
        return recolored(there, &colors).ok_or_else(disagree).map(Some);
    };
    if surf == own.base {
        return Ok(None);
    }
    let Some(console) = &palette.console else {
        return repainted(mesh, &own.base, surf).map(Some);
    };
    // Its colors are already folded: what the earlier stage did to them
    // (a burn multiplies) goes over the painted ones.
    let painted = console.painted(surf)?;
    let bare = console.bare()?;
    if painted == bare {
        return Ok(None);
    }
    let bare = MeshData::from_tmdl(bare)?;
    let mut painted = MeshData::from_tmdl(&painted)?;
    if painted.colors.len() != mesh.colors.len() || bare.colors.len() != mesh.colors.len() {
        return Err(disagree());
    }
    let colors = painted.colors.iter_mut().zip(&mesh.colors);
    for ((color, &there), &bare) in colors.zip(&bare.colors) {
        for c in 0..3 {
            let was = bare[c] as u32;
            let over = (color[c] as u32 * there[c] as u32 + was / 2).checked_div(was);
            color[c] = over.map_or(there[c], |v| v.min(255) as u8);
        }
    }
    painted.encode().map(Some)
}

/// Paint `surf` over the copy the edit at `earlier` already draws.
#[allow(clippy::too_many_arguments)]
fn over(
    input: &Input<'_, '_>,
    earlier: usize,
    own: &Own,
    palette: Option<&Palette>,
    surf: &[[u8; 4]],
    levels: &[Level],
    groups: &[String],
    out: &mut Products,
    report: &mut StageReport,
) -> Result<(), String> {
    let Edit::Model { model, lod } = &out.edits[earlier].1 else {
        return Ok(());
    };
    let (mut model, mut lod) = (*model, lod.clone());
    let there = &out.models[model];
    let painted = painted_over(&there.tmdl, own, palette, surf)
        .map_err(|e| format!("`{}`: {e}", there.name))?;
    if let Some(tmdl) = painted {
        // One that stands for other items too stays theirs.
        if there.from > 1 {
            let name = named(input, &there.name, &tmdl, groups);
            let mut own = there.clone();
            (own.id, own.name, own.from) = (ModelId(asset_id(&name)), name, 1);
            out.models[model].from -= 1;
            model = out.models.len();
            out.models.push(own);
        }
        report.bytes += tmdl.len() as u64;
        out.models[model].hash = hash(&tmdl);
        out.models[model].tmdl = tmdl;
    }
    paint_levels(input, levels, &mut lod, groups, out, report)?;
    out.edits[earlier].1 = Edit::Model { model, lod };
    Ok(())
}

/// One painted item: its edit, and the blob or model copies it names.
fn one(
    input: &Input<'_, '_>,
    index: u32,
    item: &DrawItem,
    palettes: &mut Palettes,
    out: &mut Products,
    report: &mut StageReport,
) -> Result<(), String> {
    let Some((model, name)) = &item.model else {
        return Ok(());
    };
    let mesh = input
        .world
        .mesh(index)
        .ok_or_else(|| format!("`{name}` has no mesh to paint"))?;
    let palette = palettes.of(input, name)?;
    let palette = palette.as_deref();
    let own = Own::new(mesh, palette);
    report.inputs += 1;
    let surf = surfaces(input, index, item, &own, false, &mut report.decisions)?;
    known(palette, &own, &surf)?;
    let levels = levels(input, index, item, palettes, &mut report.decisions)?;
    // (An instance that says nothing its model doesn't draws as its model.)
    if surf == own.base && levels.iter().all(|l| !l.painted) {
        return Ok(());
    }
    let tris = (mesh.indices.len() / 3) as u64;
    report.tris_in += tris;
    let req = input.req;
    let groups = super::groups_for(
        req.manifest,
        &format!("scenes/{}", req.scene),
        &input.resolved.cell_groups,
        Some(item.cell),
    );
    if item.colors_weigh_layers() {
        report.decisions.push(format!(
            "{}: its material blends layers by vertex color: those parts draw unpainted on \
             the PC and the Web",
            item.name
        ));
    }
    // A copy an earlier stage made for the item (a burned decal's, issue
    // #373): the paint goes over it on every target, and the item keeps one
    // edit.
    let earlier =
        (out.edits.iter()).position(|(i, e)| *i == index && matches!(e, Edit::Model { .. }));
    if let Some(earlier) = earlier {
        report.tris_out += tris;
        return over(
            input, earlier, &own, palette, &surf, &levels, &groups, out, report,
        );
    }
    if matches!(req.target, Target::Pc | Target::Web) {
        let recolors = |s: &[u8; 4]| painted_color([255; 4], *s) != [255; 4];
        if palette.is_none() && !surf.iter().any(recolors) {
            report.decisions.push(format!(
                "{}: its paint changes no color here (an entry needs a palette)",
                item.name
            ));
        }
        // (Its model is drawn as it was: a mask changes no triangle.)
        report.tris_out += tris;
        let mut bytes = mask_blob(ModelId(model.0), &surf);
        if palette.is_some() {
            push_mask(&mut bytes, own_section(ModelId(model.0)), &own.base);
        }
        for l in levels.iter().filter(|l| l.painted) {
            push_mask(&mut bytes, l.id, &l.surf);
            if l.palette.is_some() {
                push_mask(&mut bytes, own_section(l.id), &l.own);
            }
        }
        let made = named(input, name, &bytes, &groups);
        let blob = match out.blobs.iter().position(|b| b.name == made) {
            Some(b) => b,
            None => {
                report.bytes += bytes.len() as u64;
                out.blobs.push(GenBlob {
                    id: asset_id(&made),
                    name: made,
                    format: "TPNM",
                    bytes,
                    groups,
                });
                out.blobs.len() - 1
            }
        };
        out.edits.push((index, Edit::Mask { blob }));
        return Ok(());
    }
    let Some(base) = copy(input, name, mesh, palette, &surf, &groups, out, report)? else {
        let why = match palette {
            Some(_) => "",
            None => " (an entry needs a palette)",
        };
        report.decisions.push(format!(
            "{}: its paint changes no color here{why}",
            item.name
        ));
        return Ok(());
    };
    // The levels it moves away to, painted too.
    let mut lod = item.lod.clone();
    paint_levels(input, &levels, &mut lod, &groups, out, report)?;
    report.tris_out += tris;
    out.edits.push((index, Edit::Model { model: base, lod }));
    Ok(())
}

/// A receiver a burned decal colored (issue #373) draws its own copy of its
/// mesh: the painted masks go over it, into the same copy.
fn burned(input: &Input<'_, '_>, burns: &Burns, out: &mut Products) {
    // (Pieces of a run share a name.)
    let mut named: BTreeMap<&str, u32> = BTreeMap::new();
    for (&index, colors) in burns {
        if input.stopped() {
            return;
        }
        let item = &input.resolved.items[index as usize];
        let Some(mesh) = input.world.mesh(index) else {
            continue;
        };
        let nth = named.entry(item.name.as_str()).or_default();
        let identity = match *nth {
            0 => item.name.clone(),
            n => format!("{}|{n}", item.name),
        };
        *nth += 1;
        let name = gen_name(input.req.scene, Kind::Paint, &identity);
        let mut mesh = mesh.clone();
        mesh.colors.clone_from(colors);
        let tmdl = match mesh.encode() {
            Ok(tmdl) => tmdl,
            Err(message) => {
                out.problems.push(Problem {
                    owner: item.owner.clone(),
                    message: format!("{}: {message}", item.name),
                });
                continue;
            }
        };
        out.edits.push((
            index,
            Edit::Model {
                model: out.models.len(),
                lod: item.lod.clone(),
            },
        ));
        out.models.push(GenModel {
            id: ModelId(asset_id(&name)),
            name,
            kind: Kind::Paint,
            hash: hash(&tmdl),
            groups: super::groups_for(
                input.req.manifest,
                &format!("scenes/{}", input.req.scene),
                &input.resolved.cell_groups,
                Some(item.cell),
            ),
            tris: (mesh.indices.len() / 3) as u32,
            tmdl,
            from: 1,
        });
    }
}

pub(crate) fn run(input: &Input<'_, '_>, burns: &Burns, out: &mut Products) {
    burned(input, burns, out);
    let mut report = StageReport {
        stage: "masks".to_string(),
        ..StageReport::default()
    };
    let (edits, blobs, models) = (out.edits.len(), out.blobs.len(), out.models.len());
    let mut palettes = Palettes::default();
    let asks_ground = |i: &DrawItem| {
        i.art
            .as_ref()
            .is_some_and(|a| (a.auto_masks.iter()).any(|m| matches!(m, AutoMask::Ground { .. })))
    };
    let items = &input.resolved.items;
    if items.iter().any(asks_ground) && !items.iter().any(is_ground) {
        report.decisions.push(
            "auto_masks Ground: nothing is tagged or named `ground`, so it gives no dirt"
                .to_string(),
        );
    }
    for (index, item) in input.resolved.items.iter().enumerate() {
        if !is_painted(item) {
            continue;
        }
        // (A rebake told to stop asks no more of a stage.)
        if input.stopped() {
            return;
        }
        let made = one(input, index as u32, item, &mut palettes, out, &mut report);
        if let Err(message) = made {
            out.problems.push(Problem {
                owner: item.owner.clone(),
                message: format!("{}: {message}", item.name),
            });
        }
    }
    if report.inputs > 0 {
        // What painting costs, as the budget prints it.
        let painted = (out.edits.len() - edits) as u32;
        (report.draws_before, report.draws_after) = (painted, painted);
        if painted > 0 {
            report.decisions.push(match input.req.target {
                Target::Pc | Target::Web => format!(
                    "{painted} painted instance(s), {} mask(s): each is a draw of its own, on the \
                     CPU T&L where the model has no palette",
                    out.blobs.len() - blobs
                ),
                _ => format!(
                    "{painted} painted instance(s), {} copie(s) of their models",
                    out.models.len() - models
                ),
            });
        }
        out.report.stages.push(report);
    }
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

fn unit(a: [f32; 3]) -> [f32; 3] {
    let len = dot(a, a).sqrt();
    if len < 1e-12 {
        return [0.0; 3];
    }
    a.map(|x| x / len)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::Path;

    use trino_scene::{Library, Scene, resolve_for};

    use super::super::{MapMeshes, Request, Stages, finish};
    use super::*;
    use crate::Manifest;
    use crate::model::{ModelOptions, bake_model};

    /// An item a stage before this one already draws its own copy of (a
    /// burned decal, #373) is painted over that copy: one edit, both colors.
    #[test]
    fn paint_goes_over_a_copy_the_item_already_has() {
        let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let dir = repo.join("target/test-projects/paint/over");
        std::fs::create_dir_all(&dir).unwrap();
        let prim = dir.join("box.prim.ron");
        let text = "(shape: Box(size: (2.0, 2.0, 2.0)), color: (200, 180, 160, 255))";
        std::fs::write(&prim, text).unwrap();
        let tmdl = bake_model(&prim, &ModelOptions::default()).unwrap();
        let plain = MeshData::from_tmdl(&tmdl).unwrap();
        let burned: Vec<[u8; 4]> = plain.colors.iter().map(|_| [90, 60, 40, 255]).collect();
        let copy = recolored(&tmdl, &burned).unwrap();
        let models = BTreeMap::from([("models/box".to_string(), tmdl)]);
        let scene = Scene::from_ron(
            r#"(version: 18, name: "s", entities: [(name: "wall", transform: (pos: (0.0, 0.0, 0.0), rot: (0.0, 0.0, 0.0), scale: (1.0, 1.0, 1.0)), model: Some((path: "models/box")), auto_masks: [Wet(below: 5.0)])])"#,
        )
        .unwrap();
        let lib = Library::default();
        let manifest = Manifest::load(&repo.join("assets/manifest.toml")).unwrap();
        let meshes = MapMeshes {
            models: &models,
            project: &dir,
        };
        for target in [Target::Pc, Target::N64] {
            let resolved = resolve_for(&scene, &lib, 0.0, target);
            let req = Request {
                scene: "s",
                target,
                lib: &lib,
                manifest: &manifest,
                meshes: &meshes,
                stages: Stages::ALL,
                cancel: None,
            };
            let world = World::new(&resolved, req.meshes);
            let input = Input {
                resolved: &resolved,
                req: &req,
                world: &world,
                proxies: Default::default(),
            };
            let mut out = Products::default();
            let name = "scenes/s/gen/paint-burned".to_string();
            out.models.push(GenModel {
                id: ModelId(asset_id(&name)),
                name,
                kind: Kind::Paint,
                hash: hash(&copy),
                tmdl: copy.clone(),
                groups: Vec::new(),
                tris: 12,
                from: 1,
            });
            let lod = resolved.items[0].lod.clone();
            out.edits.push((0, Edit::Model { model: 0, lod }));
            run(&input, &Burns::new(), &mut out);
            finish(&mut out, &resolved);
            assert_eq!(out.problems, [], "{target:?}");
            let [(0, Edit::Model { model, .. })] = &out.edits[..] else {
                panic!("{target:?}: {:?}", out.edits);
            };
            assert!(out.blobs.is_empty(), "{target:?}: no second overlay");
            let drawn = MeshData::from_tmdl(&out.models[*model].tmdl).unwrap();
            assert_ne!(drawn.colors, burned, "{target:?}: painted");
            for (&got, &was) in drawn.colors.iter().zip(&burned) {
                assert!(
                    got[0] <= was[0] && got[0] < 90 + 1,
                    "{target:?}: over the burn"
                );
            }
        }
    }
}
