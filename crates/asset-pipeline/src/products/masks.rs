//! Painted instances: per-instance vertex masks (issue #372, ADR 0128).
//!
//! Per vertex of a placed item: its automatic masks from the scene around it,
//! then its `.tpnt` paint over them. The PC and the Web get the result as a
//! `TPNM` blob over the shared model ([`Edit::Mask`]); a console gets a copy
//! of the model with the result in its vertex colors ([`Edit::Model`]).
//! Instances that end with the same mask share the blob or the copy.
//!
//! The merge stage runs after this one and takes a painted static instance
//! with its colors: on the PC and the Web the blob of its [`Edit::Mask`]
//! ([`trino_core::paint::MaskBlob`], then `painted_color` over the model's
//! own colors), on a console the model of its [`Edit::Model`].

use std::collections::BTreeMap;

use trino_core::paint::painted_color;
use trino_core::{ModelId, asset_id};
use trino_scene::art::{AutoMask, MaskChannel};
use trino_scene::{DrawItem, LodDraw, LodItem, Target};

use super::decals::Burns;
use super::key::Fnv;
use super::world::World;
use super::{Edit, GenBlob, GenModel, Input, Kind, Problem, Products, StageReport, gen_name};
use crate::ao::Bvh;
use crate::model::MeshData;
use crate::paint::{
    Channel, PLAIN, Paint, PaintMesh, add_mask, ground_amount, look, mask_blob, moss_amount,
    occlusion_amount, paint_over, push_mask, recolored, transfer, wet_amount,
};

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

/// The surfaces the automatic `masks` give `item`'s vertices, placed as
/// `mesh` ([`PaintMesh::placed`]). Only what stands around counts: the item
/// itself is no neighbour and no ground of its own.
pub fn auto_surfaces(
    world: &World<'_>,
    item: u32,
    mesh: &PaintMesh,
    masks: &[AutoMask],
) -> Vec<[u8; 4]> {
    let mut surfaces = vec![PLAIN; mesh.positions.len()];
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

/// The surfaces `item` is drawn with over `own`: its model's mesh, or (with
/// `level`) a lighter one of its levels of detail, which takes the paint by
/// place with nothing to say about it.
fn surfaces(
    input: &Input<'_, '_>,
    index: u32,
    item: &DrawItem,
    own: &PaintMesh,
    level: bool,
    decisions: &mut Vec<String>,
) -> Result<Vec<[u8; 4]>, String> {
    let Some(art) = &item.art else {
        return Ok(vec![PLAIN; own.positions.len()]);
    };
    let mut out = match art.auto_masks.is_empty() {
        true => vec![PLAIN; own.positions.len()],
        false => auto_surfaces(
            input.world,
            index,
            &own.placed(&item.matrix),
            &art.auto_masks,
        ),
    };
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
    surf: Vec<[u8; 4]>,
}

/// The meshes of `item`'s levels, each painted by place: an instance keeps
/// its paint as it moves away (an impostor is a picture of the bare model).
fn levels(
    input: &Input<'_, '_>,
    index: u32,
    item: &DrawItem,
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
        let surf = surfaces(input, index, item, &PaintMesh::of(&mesh), true, decisions)?;
        out.push(Level {
            id: *id,
            name: name.clone(),
            mesh,
            surf,
        });
    }
    Ok(out)
}

/// The copy of the model `name` a console draws with `surf` over `mesh`'s
/// colors: its place in the products' models, `None` when no color changes.
/// Equal copies are one.
fn copy(
    input: &Input<'_, '_>,
    name: &str,
    mesh: &MeshData,
    surf: &[[u8; 4]],
    groups: &[String],
    out: &mut Products,
    report: &mut StageReport,
) -> Result<Option<usize>, String> {
    let colors: Vec<[u8; 4]> = (mesh.colors.iter())
        .zip(surf)
        .map(|(&c, &s)| look(c, s))
        .collect();
    if colors == mesh.colors {
        return Ok(None);
    }
    let made = named(input, name, colors.as_flattened(), groups);
    if let Some(m) = out.models.iter().position(|m| m.name == made) {
        out.models[m].from += 1;
        return Ok(Some(m));
    }
    let tmdl = (input.req.meshes.tmdl(name))
        .and_then(|bytes| recolored(&bytes, &colors))
        .ok_or_else(|| format!("`{name}`: its baked mesh and its colors disagree"))?;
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
    for l in levels {
        let Some(m) = copy(input, &l.name, &l.mesh, &l.surf, groups, out, report)? else {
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

/// Paint `surf` over the copy the edit at `earlier` already draws.
fn over(
    input: &Input<'_, '_>,
    earlier: usize,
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
    let mesh = MeshData::from_tmdl(&there.tmdl)?;
    let colors: Vec<[u8; 4]> = (mesh.colors.iter())
        .zip(surf)
        .map(|(&c, &s)| look(c, s))
        .collect();
    if colors != mesh.colors {
        let tmdl = recolored(&there.tmdl, &colors)
            .ok_or_else(|| format!("`{}`: its mesh and its colors disagree", there.name))?;
        // One that stands for other items too stays theirs.
        if there.from > 1 {
            let name = named(input, &there.name, colors.as_flattened(), groups);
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
    let own = PaintMesh::of(mesh);
    report.inputs += 1;
    let surf = surfaces(input, index, item, &own, false, &mut report.decisions)?;
    let levels = levels(input, index, item, &mut report.decisions)?;
    let plain = |surf: &[[u8; 4]]| surf.iter().all(|s| *s == PLAIN);
    if plain(&surf) && levels.iter().all(|l| plain(&l.surf)) {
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
        return over(input, earlier, &surf, &levels, &groups, out, report);
    }
    if matches!(req.target, Target::Pc | Target::Web) {
        let recolors = |s: &[u8; 4]| painted_color([255; 4], *s) != [255; 4];
        if !surf.iter().any(recolors) {
            report.decisions.push(format!(
                "{}: paint of the palette entry alone does not show on the PC and the Web \
                 until the palette's shader",
                item.name
            ));
        }
        // (Its model is drawn as it was: a mask changes no triangle.)
        report.tris_out += tris;
        let mut bytes = mask_blob(ModelId(model.0), &surf);
        for l in levels.iter().filter(|l| !plain(&l.surf)) {
            push_mask(&mut bytes, l.id, &l.surf);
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
    let Some(base) = copy(input, name, mesh, &surf, &groups, out, report)? else {
        report.decisions.push(format!(
            "{}: its paint changes no color here (an entry needs a palette)",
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
        let painted = item
            .art
            .as_ref()
            .is_some_and(|a| a.paint.is_some() || !a.auto_masks.is_empty());
        if !painted {
            continue;
        }
        // (A rebake told to stop asks no more of a stage.)
        if input.stopped() {
            return;
        }
        if let Err(message) = one(input, index as u32, item, out, &mut report) {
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
                     CPU T&L",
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
