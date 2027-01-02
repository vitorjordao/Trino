//! Proxies: a building seen from afar is one light mesh (issue #378,
//! ADR 0134).
//!
//! At one distance `D` what is static under a `proxy` entity leaves, and one
//! mesh takes its place: the pieces' lightest levels, less the faces nobody
//! can see from afar, simplified, colored by the means of their textures.
//! Glass is an opaque face in it. What it does not hold (what is not static,
//! water, additive parts) stays drawn.
//! Everything is measured from the entity's origin, so the clusters under it
//! (merge bakes them about that origin) and the proxy switch on one frame.

use std::borrow::Cow;
use std::collections::BTreeMap;

use trino_core::math3d::{cos, sin, sqrt};
use trino_core::shadow::ShadowCast;
use trino_core::{Blend, Color, Mat34, ModelId, ModelParams, Shading, Vec3, asset_id};
use trino_scene::art::ProxyDef;
use trino_scene::{DrawItem, LodDraw};

use super::merge::{
    MERGEABLE, Sources, baked, drawn_subs, farther, limits, merge_kb, origin, range, root_name,
    surface_of, texture_source, translation,
};
use super::{
    Edit, GenModel, GenNode, Input, Kind, Problem, Products, StageReport, cull_at, gen_name,
    groups_for, key,
};
use crate::ao::{Bvh, V3};
use crate::model::{MeshData, lost_section};
use crate::simplify::{LockMode, SimplifyOptions, simplify};

/// A triangle of the proxy before the faces are chosen.
struct Face {
    corners: [u32; 3],
    double: bool,
}

#[derive(Default)]
struct Soup {
    positions: Vec<[f32; 3]>,
    normals: Vec<[f32; 3]>,
    colors: Vec<[u8; 4]>,
    faces: Vec<Face>,
    double: bool,
    unlit: bool,
    lit: bool,
    casts: bool,
}

fn mul(a: u8, b: u8) -> u8 {
    ((a as u32 * b as u32 + 127) / 255) as u8
}

/// The color one vertex of a part shows on average: its own, its color
/// slot's, its draw's tint and glow, its texture's mean.
fn shown(c: [u8; 4], slot: u8, params: &ModelParams, mean: [u8; 3]) -> [u8; 4] {
    let mut out = [c[0], c[1], c[2], 255];
    if let Some(palette) = params.palette
        && let Some(entry) = (slot as usize).checked_sub(1).and_then(|s| palette.get(s))
    {
        out = [
            mul(out[0], entry.r),
            mul(out[1], entry.g),
            mul(out[2], entry.b),
            255,
        ];
    }
    let tint = [params.tint.r, params.tint.g, params.tint.b];
    let glow = [params.emissive.r, params.emissive.g, params.emissive.b];
    for k in 0..3 {
        out[k] = mul(mul(out[k], tint[k]), mean[k]).saturating_add(glow[k]);
    }
    out
}

/// A texture's pixels: width, height, RGBA. `None` when it can't be read.
type Picture = Option<(u32, u32, Vec<u8>)>;

fn picture<'a>(
    input: &Input<'_, '_>,
    id: u32,
    seen: &'a mut BTreeMap<u32, Picture>,
) -> &'a Picture {
    seen.entry(id).or_insert_with(|| {
        texture_source(input.req, id)
            .and_then(|b| crate::bake::decode_png_bytes(&b, "texture").ok())
    })
}

/// The color a face shows of `picture`, weighted by alpha: sampled over the
/// face's own coordinates, so a trim sheet's or an atlas's parts keep apart.
/// White where there is nothing to read.
fn face_color(picture: &(u32, u32, Vec<u8>), uv: [[f32; 2]; 3]) -> [u8; 3] {
    const STEPS: u32 = 8;
    let (w, h, rgba) = picture;
    let (mut sum, mut weight) = ([0u64; 3], 0u64);
    for i in 0..STEPS {
        for j in 0..STEPS - i {
            let a = (i as f32 + 1.0 / 3.0) / STEPS as f32;
            let b = (j as f32 + 1.0 / 3.0) / STEPS as f32;
            let at: [f32; 2] = std::array::from_fn(|k| {
                uv[0][k] + (uv[1][k] - uv[0][k]) * a + (uv[2][k] - uv[0][k]) * b
            });
            let texel = |v: f32, n: u32| (((v - v.floor()) * n as f32) as u32).min(n - 1);
            let o = (texel(at[1], *h) * w + texel(at[0], *w)) as usize * 4;
            let Some(p) = rgba.get(o..o + 4) else {
                continue;
            };
            for k in 0..3 {
                sum[k] += p[k] as u64 * p[3] as u64;
            }
            weight += p[3] as u64;
        }
    }
    match weight {
        0 => [255; 3],
        n => sum.map(|s| ((s + n / 2) / n) as u8),
    }
}

/// Per vertex, the mean of [`face_color`] over the faces that use it.
fn texture_colors(picture: &Picture, uvs: &[[f32; 2]], indices: &[u32], n: usize) -> Vec<[u8; 3]> {
    let Some(picture) = picture.as_ref().filter(|_| uvs.len() == n) else {
        return vec![[255; 3]; n];
    };
    let mut sums = vec![([0u32; 3], 0u32); n];
    for t in indices.as_chunks::<3>().0 {
        let color = face_color(picture, t.map(|i| uvs[i as usize]));
        for &i in t {
            let (sum, count) = &mut sums[i as usize];
            for k in 0..3 {
                sum[k] += color[k] as u32;
            }
            *count += 1;
        }
    }
    sums.into_iter()
        .map(|(sum, count)| match count {
            0 => [255; 3],
            n => sum.map(|s| ((s + n / 2) / n) as u8),
        })
        .collect()
}

/// The sections of a posed model: a proxy takes the bind pose.
const SKELETON: [&[u8]; 11] = [
    b"SKEL", b"ANIM", b"ANMC", b"SKW2", b"SKW4", b"IKCH", b"HLPR", b"SPRG", b"ROOT", b"AEVT",
    b"JBND",
];

/// Whether a proxy can show all that `item` draws, and so stand for it.
fn holds(
    input: &Input<'_, '_>,
    item: &DrawItem,
    sources: &mut Sources,
) -> Result<(), Cow<'static, str>> {
    // (A doorway's stand_in is the game's to draw, not the scene's; what is
    // not static moves, or may.)
    let fixed = item.art.as_ref().is_some_and(|a| a.fixed);
    let liquid = item.params.water.is_some() || item.liquid.is_some();
    let Some((_, model)) = item.model.as_ref() else {
        return Err("has no model".into());
    };
    // A cutout's holes are its texture's, which a proxy has not; what is
    // culled by hand is not there from afar.
    let culled = (item.lod.iter()).any(|l| matches!(l.draw, LodDraw::Cull) && l.reach <= 0.0);
    let why = [
        (!fixed, "is not static"),
        (liquid, "is water or a liquid"),
        (item.stand_in(), "is a doorway's stand_in"),
        (item.alpha_cutoff.is_some(), "is a cutout"),
        (culled, "is culled by hand"),
    ];
    if let Some((_, why)) = why.iter().find(|(is, _)| *is) {
        return Err((*why).into());
    }
    // (Nor would a proxy carry what a merged mesh would lose. A skeleton's
    // sections are no loss: from afar the model is its bind pose.)
    let levels = item.lod.iter().filter_map(|l| match &l.draw {
        LodDraw::Model(_, name) => Some(name),
        _ => None,
    });
    let kept: Vec<&[u8]> = MERGEABLE.into_iter().chain(SKELETON).collect();
    for name in levels.chain([model]) {
        sources.load(input.req, name);
        let lost = sources
            .get(name)
            .and_then(|s| lost_section(&s.bytes, &kept));
        if let Some(tag) = lost {
            let tag = String::from_utf8_lossy(&tag);
            return Err(format!("has a `{tag}` section a proxy would lose").into());
        }
    }
    let Some(source) = sources.get(model) else {
        return Err("has a model that does not bake".into());
    };
    let opaque = drawn_subs(item, &source.data)
        .iter()
        .all(|(_, params)| params.blend == Blend::Alpha);
    opaque.then_some(()).ok_or_else(|| "blends".into())
}

/// Add what a held item shows from afar to the soup.
fn gather(
    soup: &mut Soup,
    input: &Input<'_, '_>,
    item: &DrawItem,
    pivot: Vec3,
    sources: &mut Sources,
    pictures: &mut BTreeMap<u32, Picture>,
) {
    let Some((_, model)) = &item.model else {
        return;
    };
    // The lightest mesh the item has.
    let level = item.lod.iter().rev().find_map(|l| match &l.draw {
        LodDraw::Model(id, name) => Some((*id, name)),
        _ => None,
    });
    let (name, own) = match level {
        Some((id, name)) => (name, item.is_own(id)),
        None => (model, true),
    };
    sources.load(input.req, name);
    let Some(source) = sources.get(name) else {
        return;
    };
    for (sub, params) in drawn_subs(item, &source.data) {
        let sub = if own {
            sub
        } else {
            sub.filter(|&s| s < source.data.submeshes.len())
        };
        // (A lighter level may name a light shaft the first mesh does not.)
        if params.blend != Blend::Alpha {
            continue;
        }
        let (_, count) = range(&source.data, sub);
        if count == 0 {
            continue;
        }
        let texture = if source.data.uvs.is_empty() {
            None
        } else {
            let own = sub
                .and_then(|s| source.data.submeshes.get(s))
                .and_then(|s| s.texture);
            params.texture.map(|t| t.0).or(own).or(source.data.texture)
        };
        let part = baked(
            source,
            sub,
            &item.matrix,
            pivot,
            input.req.target,
            texture.is_some(),
            true,
        );
        let sampled = match texture {
            Some(t) => {
                let picture = picture(input, t, pictures);
                texture_colors(picture, &part.uvs, &part.indices, part.positions.len())
            }
            None => vec![[255; 3]; part.positions.len()],
        };
        // (Where layers take the vertex colors as weights, they are no color.)
        let weights = surface_of(item, sub)
            .and_then(|s| s.layers)
            .is_some_and(|l| l.vertex_weights);
        let first = soup.positions.len() as u32;
        for (i, &c) in part.colors.iter().enumerate() {
            let c = if weights { [255; 4] } else { c };
            let slot = part.slots.get(i).copied().unwrap_or(0);
            soup.colors.push(shown(c, slot, &params, sampled[i]));
        }
        soup.positions.extend(part.positions);
        soup.normals.extend(part.normals);
        for t in part.indices.as_chunks::<3>().0 {
            soup.faces.push(Face {
                corners: t.map(|i| i + first),
                double: params.double_sided,
            });
        }
        soup.double |= params.double_sided;
        match params.shading {
            Shading::Unlit => soup.unlit = true,
            _ => soup.lit = true,
        }
        soup.casts |= params.shadow != ShadowCast::None;
    }
}

/// Sixteen fixed directions to look from: around, a little above and well
/// above.
fn outside() -> [V3; 16] {
    let mut out = [[0.0; 3]; 16];
    for (i, d) in out.iter_mut().enumerate() {
        let turn = core::f32::consts::TAU;
        let (k, high) = (i / 2, i % 2 == 1);
        let around = turn * (k as f32 / 8.0 + if high { 1.0 / 16.0 } else { 0.0 });
        let up = turn * if high { 50.0 } else { 8.0 } / 360.0;
        *d = [cos(up) * cos(around), sin(up), cos(up) * sin(around)];
    }
    out
}

fn sub3(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

/// The inside of one cell, turned as the cell is.
struct Room {
    /// From metres about the proxy's pivot to the cell's own space.
    to_cell: Mat34,
    half: V3,
}

impl Room {
    fn of(item: &DrawItem, pivot: Vec3) -> Option<Room> {
        let size = item.art.as_ref()?.room?;
        let m = &item.matrix;
        // (The walls stand on the room's faces: only what is 5 cm clear of
        // them is indoors.)
        let half = std::array::from_fn(|k| {
            let axis = Vec3::new(m.m[0][k], m.m[1][k], m.m[2][k]);
            size[k] * 0.5 - 0.05 / sqrt(axis.dot(axis)).max(1e-6)
        });
        let mut from_pivot = *m;
        for (row, at) in from_pivot.m.iter_mut().zip([pivot.x, pivot.y, pivot.z]) {
            row[3] -= at;
        }
        Some(Room {
            to_cell: from_pivot.inverse(),
            half,
        })
    }

    fn holds(&self, p: V3) -> bool {
        let p = self.to_cell.transform_point(Vec3::new(p[0], p[1], p[2]));
        [p.x, p.y, p.z]
            .iter()
            .zip(self.half)
            .all(|(v, half)| v.abs() < half)
    }
}

/// Keep the faces that can be seen: above the ground, outside every room, and
/// reached from at least one outside direction.
fn visible(soup: &Soup, ground: Option<f32>, rooms: &[Room]) -> Vec<bool> {
    let corners: Vec<[V3; 3]> = soup
        .faces
        .iter()
        .map(|f| f.corners.map(|i| soup.positions[i as usize]))
        .collect();
    let buried = |t: &[V3; 3]| ground.is_some_and(|g| t.iter().all(|p| p[1] < g - 0.01));
    let indoors = |t: &[V3; 3]| rooms.iter().any(|r| t.iter().all(|p| r.holds(*p)));
    let mut keep: Vec<bool> = corners.iter().map(|t| !buried(t) && !indoors(t)).collect();
    // What is left is what hides what.
    let solid: Vec<[V3; 3]> = corners
        .iter()
        .zip(&keep)
        .filter_map(|(t, &k)| k.then_some(*t))
        .collect();
    let bvh = Bvh::new(&solid);
    let directions = outside();
    for (i, t) in corners.iter().enumerate() {
        if !keep[i] {
            continue;
        }
        let n = cross(sub3(t[1], t[0]), sub3(t[2], t[0]));
        let len = sqrt(dot(n, n));
        if len <= 1e-12 {
            keep[i] = false;
            continue;
        }
        let n = n.map(|v| v / len);
        let middle: V3 = std::array::from_fn(|k| (t[0][k] + t[1][k] + t[2][k]) / 3.0);
        let near = |p: V3| -> V3 { std::array::from_fn(|k| p[k] * 0.9 + middle[k] * 0.1) };
        let samples = [middle, near(t[0]), near(t[1]), near(t[2])];
        let double = soup.faces[i].double;
        keep[i] = directions.iter().any(|d| {
            let facing = dot(n, *d);
            if facing.abs() <= 0.02 || (facing < 0.0 && !double) {
                return false;
            }
            let side = if facing < 0.0 { -1e-3 } else { 1e-3 };
            samples.iter().any(|s| {
                let from: V3 = std::array::from_fn(|k| s[k] + n[k] * side);
                bvh.nearest(&solid, from, *d, 1e5).is_none()
            })
        });
    }
    keep
}

/// The soup's kept faces as a mesh, with only the vertices they use.
fn mesh_of(soup: &Soup, keep: &[bool]) -> MeshData {
    let mut out = MeshData::default();
    let mut of_old = vec![u32::MAX; soup.positions.len()];
    for (f, _) in soup.faces.iter().zip(keep).filter(|(_, k)| **k) {
        for v in f.corners {
            let v = v as usize;
            if of_old[v] == u32::MAX {
                of_old[v] = out.positions.len() as u32;
                out.positions.push(soup.positions[v]);
                out.normals.push(soup.normals[v]);
                out.colors.push(soup.colors[v]);
            }
            out.indices.push(of_old[v]);
        }
    }
    out
}

/// A level measured from the proxy's pivot: `(distance, reach)`.
type Switch = (f32, f32);

/// A generated proxy: its mesh, its node, where it takes over and what to say.
type OneProxy = (GenModel, GenNode, Switch, String);

/// The mesh of the proxy of `root`, of the items `held`, and the distance it
/// takes over. `Ok(Err(..))`: none fits, so the building keeps its pieces.
fn generate_one(
    input: &Input<'_, '_>,
    root: u32,
    held: &[u32],
    wanted: Option<f32>,
    sources: &mut Sources,
    pictures: &mut BTreeMap<u32, Picture>,
) -> Result<Result<OneProxy, String>, String> {
    let resolved = input.resolved;
    let req = input.req;
    let under = |i: &DrawItem| i.art.as_ref().and_then(|a| a.proxy_root) == Some(root);
    let item = &resolved.items[root as usize];
    let pivot = origin(&item.matrix);
    let mut soup = Soup::default();
    let members = held.len() as u32;
    for &i in held {
        let member = &resolved.items[i as usize];
        gather(&mut soup, input, member, pivot, sources, pictures);
    }
    let name = &root_name(&resolved.items, root);
    if soup.faces.is_empty() {
        return Err(format!(
            "{name}: `proxy` with nothing static and opaque under it"
        ));
    }
    // The ground under the entity: the highest thing under it that is not
    // its own. (From a little above it: an entity sits on its ground, or a
    // foundation sinks into it.)
    let from = Vec3::new(pivot.x, pivot.y + 0.5, pivot.z);
    let ground = input
        .world
        .ray(from, Vec3::new(0.0, -1.0, 0.0), 1_000.0, &|i| {
            resolved.items.get(i as usize).is_some_and(|i| !under(i))
        })
        .map(|(t, _, _)| from.y - t - pivot.y);
    let rooms: Vec<Room> = resolved
        .items
        .iter()
        .filter(|i| under(i))
        .filter_map(|i| Room::of(i, pivot))
        .collect();
    let keep = visible(&soup, ground, &rooms);
    let mesh = mesh_of(&soup, &keep);
    if mesh.indices.is_empty() {
        return Err(format!(
            "{name}: `proxy` with no face to be seen from outside"
        ));
    }
    let radius = mesh
        .positions
        .iter()
        .fold(0.0f32, |r, p| r.max(sqrt(dot(*p, *p))));
    // One pixel of the nominal picture, at one metre of error.
    let at = translation(pivot);
    let unit = ([0.0; 3], [0.0; 3]);
    let per_metre = trino_scene::auto_level(&at, &unit, 1.0, 1.0).0;
    let mut error = match wanted {
        Some(d) => (d / per_metre).clamp(0.02, 1.0),
        None => (radius / 50.0).clamp(0.05, 0.5),
    };
    // Coarser until one mesh of the target holds it.
    let most = limits(req.target).vertices;
    let first_error = error;
    let made = loop {
        let made = simplify(
            &mesh,
            &SimplifyOptions {
                max_error: error,
                lock: LockMode::None,
                ..SimplifyOptions::default()
            },
        );
        if made.mesh.positions.len() <= most {
            break made;
        }
        // (A distance placed by hand does not move with the error, so what a
        // coarser mesh drops would be seen to go.)
        if let Some(d) = wanted {
            return Ok(Err(format!(
                "proxy {name}: {} vertices at {error:.2} m of error, past the {most} one mesh holds: \
                 coarser would drop what can be seen from {d:.1} m, so the building keeps its pieces \
                 (`proxy: Auto` or a farther `At` takes over where it can't be seen)",
                made.mesh.positions.len()
            )));
        }
        // (An error that is no number must end the loop too.)
        if error.is_nan() || error >= 16.0 {
            return Ok(Err(format!(
                "proxy {name}: {} vertices at {error:.1} m of error, past the {most} one mesh holds, so the building keeps its pieces",
                made.mesh.positions.len()
            )));
        }
        error *= 2.0;
    };
    let (distance, reach) = match wanted {
        Some(d) => (d, 0.0),
        None => (error * per_metre, radius.max(1e-3)),
    };
    let data = made.mesh;
    let tmdl = data.encode().map_err(|e| format!("{name}: proxy: {e}"))?;
    let logical = gen_name(req.scene, Kind::Proxy, name);
    let mut h = key::Fnv::new();
    h.bytes(&tmdl);
    let mut said = format!(
        "proxy {name}: {members} entities, {} tris, {} seen, {} simplified ({:.2} m of error), {:.1} KB, from {:.1} m",
        soup.faces.len(),
        mesh.indices.len() / 3,
        made.output_tris,
        error,
        tmdl.len() as f64 / 1024.0,
        distance + reach
    );
    if error > first_error {
        said += &format!(", coarser than {first_error:.2} m to fit {most} vertices");
    }
    let scene = format!("scenes/{}", req.scene);
    let model = GenModel {
        id: ModelId(asset_id(&logical)),
        name: logical,
        kind: Kind::Proxy,
        hash: h.0,
        tris: (data.indices.len() / 3) as u32,
        from: members,
        tmdl,
        groups: groups_for(req.manifest, &scene, &resolved.cell_groups, Some(item.cell)),
    };
    let mut params = ModelParams::DEFAULT;
    params.double_sided = soup.double;
    if soup.unlit && !soup.lit {
        params.shading = Shading::Unlit;
    }
    if soup.casts {
        // (A blob as wide as the building stands, not as its farthest corner.)
        let span = |k: usize| {
            let v = data.positions.iter().map(|p| p[k]);
            v.clone().fold(f32::MIN, f32::max) - v.fold(f32::MAX, f32::min)
        };
        params.shadow = ShadowCast::Auto {
            blob_radius: (span(0) + span(2)) * 0.25,
        };
    }
    params.tint = Color::WHITE;
    let node = GenNode {
        name: format!("gen/proxy-{:08x}", asset_id(name)),
        matrix: at,
        model: None,
        cell: item.cell,
        material: None,
        params,
        lod: Vec::new(),
        blob: None,
        alpha_cutoff: None,
        surface: None,
        root: None,
        authored: None,
    };
    Ok(Ok((model, node, (distance, reach), said)))
}

/// Make what the proxy of one root holds leave at `switch`: the clusters
/// under it, and every held item merge left as it was.
fn leave_at(
    input: &Input<'_, '_>,
    out: &mut Products,
    root: u32,
    held: &[u32],
    (distance, reach): Switch,
) {
    let pivot = origin(&input.resolved.items[root as usize].matrix);
    // Measured from its own origin: never gone before the proxy is there. (A
    // cluster's is the pivot; a decal's mark has its own.)
    let leaves = |matrix: &Mat34| {
        let away = origin(matrix) - pivot;
        farther(distance, reach, sqrt(away.dot(away)), input.req.target)
    };
    for node in out.nodes.iter_mut().filter(|n| n.root == Some(root)) {
        let (distance, reach) = leaves(&node.matrix);
        node.lod.retain(|&(d, r, _)| d + r < distance + reach);
        node.lod.push((distance, reach, None));
    }
    for &i in held {
        let item = &input.resolved.items[i as usize];
        let gone = out
            .edits
            .iter()
            .any(|(e, edit)| *e == i && matches!(edit, Edit::Drop | Edit::NoModel));
        if gone {
            continue;
        }
        let (distance, reach) = leaves(&item.matrix);
        // A copy an earlier stage made (a burned or painted one, a
        // console's) takes the cull in its own chain; a mask stays beside it.
        let copy = (out.edits.iter_mut()).find_map(|(e, edit)| match edit {
            Edit::Model { lod, .. } if *e == i => Some(lod),
            _ => None,
        });
        match copy {
            Some(lod) => cull_at(lod, distance, reach),
            None => out.edits.push((i, Edit::Cull { distance, reach })),
        }
    }
}

/// The items a proxy that was made stands for, each with its root: what lies
/// on one (a decal's mark) leaves with it.
pub(super) fn stood_for(prepared: &[Prepared]) -> BTreeMap<u32, u32> {
    (prepared.iter().filter(|p| p.made.is_some()))
        .flat_map(|p| p.held.iter().map(|&i| (i, p.root)))
        .collect()
}

/// The proxy of one root, made before merge so that it is counted first.
pub(super) struct Prepared {
    root: u32,
    /// The items it stands for.
    held: Vec<u32>,
    /// The others under the root that draw.
    kept: u32,
    /// Why, and how many of each.
    why_kept: BTreeMap<Cow<'static, str>, u32>,
    said: String,
    /// The node that draws it, its mesh (none: an authored model) and where
    /// it takes over. `None`: the building keeps its pieces.
    made: Option<(GenNode, Option<GenModel>, Switch)>,
    problem: Option<Problem>,
}

/// The bytes the meshes of `prepared` take.
pub(super) fn bytes(prepared: &[Prepared]) -> u64 {
    let meshes = prepared.iter().filter_map(|p| p.made.as_ref()?.1.as_ref());
    meshes.map(|m| m.tmdl.len() as u64).sum()
}

/// Every proxy of the scene, in the order of its roots, as far as the
/// target's budget goes.
pub(super) fn prepare(input: &Input<'_, '_>) -> Vec<Prepared> {
    let resolved = input.resolved;
    let roots: Vec<(u32, &ProxyDef)> = resolved
        .items
        .iter()
        .enumerate()
        .filter_map(|(i, item)| {
            let art = item.art.as_ref()?;
            let proxy = art.proxy.as_ref()?;
            (art.proxy_root == Some(i as u32)).then_some((i as u32, proxy))
        })
        .collect();
    // (A bad budget is merge's to report.)
    let budget = merge_kb(input.req.meshes, input.req.target).unwrap_or(u64::MAX / 1024);
    let mut used = 0u64;
    let mut sources = Sources::default();
    let mut pictures = BTreeMap::new();
    let mut out = Vec::new();
    for (root, proxy) in roots {
        let item = &resolved.items[root as usize];
        let problem = |message| Problem {
            owner: item.owner.clone(),
            message,
        };
        let mut drawing = 0u32;
        let mut held = Vec::new();
        let mut why_kept: BTreeMap<Cow<'static, str>, u32> = BTreeMap::new();
        for (i, member) in resolved.items.iter().enumerate() {
            let under = member.art.as_ref().and_then(|a| a.proxy_root) == Some(root);
            if under && member.model.is_some() {
                drawing += 1;
                match holds(input, member, &mut sources) {
                    Ok(()) => held.push(i as u32),
                    Err(why) => *why_kept.entry(why).or_default() += 1,
                }
            }
        }
        let kept = drawing - held.len() as u32;
        let mut prepared = Prepared {
            root,
            held,
            kept,
            why_kept,
            said: String::new(),
            made: None,
            problem: None,
        };
        if let ProxyDef::At(d) | ProxyDef::Model(_, d) = proxy
            && !d.is_finite()
        {
            let message = format!("{}: `proxy` distance {d} is not a number", item.name);
            prepared.problem = Some(problem(message));
            out.push(prepared);
            continue;
        }
        if let ProxyDef::Model(path, distance) = proxy {
            if input.req.meshes.tmdl(path).is_none() {
                let message = format!("{}: `proxy` names no model `{path}`", item.name);
                prepared.problem = Some(problem(message));
            } else {
                prepared.said = format!("proxy {}: `{path}` from {distance:.1} m", item.name);
                let node = GenNode {
                    name: format!(
                        "gen/proxy-{:08x}",
                        asset_id(&root_name(&resolved.items, root))
                    ),
                    matrix: item.matrix,
                    model: None,
                    cell: item.cell,
                    material: None,
                    params: ModelParams::DEFAULT,
                    lod: Vec::new(),
                    blob: None,
                    alpha_cutoff: None,
                    surface: None,
                    root: None,
                    authored: Some((*distance, path.clone())),
                };
                prepared.made = Some((node, None, (*distance, 0.0)));
            }
            out.push(prepared);
            continue;
        }
        let wanted = match proxy {
            ProxyDef::At(d) => Some(*d),
            _ => None,
        };
        match generate_one(
            input,
            root,
            &prepared.held,
            wanted,
            &mut sources,
            &mut pictures,
        ) {
            Ok(Ok((model, node, switch, said))) => {
                let bytes = model.tmdl.len() as u64;
                if used + bytes > budget.saturating_mul(1024) {
                    prepared.said = format!(
                        "proxy {}: {:.1} KB is over the {budget} KB merge budget, so the building keeps its pieces",
                        item.name,
                        bytes as f64 / 1024.0
                    );
                } else {
                    used += bytes;
                    prepared.said = said;
                    prepared.made = Some((node, Some(model), switch));
                }
            }
            Ok(Err(said)) => prepared.said = said,
            Err(message) => prepared.problem = Some(problem(message)),
        }
        out.push(prepared);
    }
    out
}

pub(crate) fn run(input: &Input<'_, '_>, out: &mut Products) {
    let prepared = input.proxies();
    if prepared.is_empty() {
        return;
    }
    let mut report = StageReport {
        stage: "proxies".into(),
        inputs: prepared.len() as u32,
        ..StageReport::default()
    };
    let mut nodes = Vec::new();
    for p in prepared {
        report.draws_before += p.held.len() as u32 + p.kept;
        report.draws_after += p.kept;
        if let Some(problem) = &p.problem {
            out.problems.push(problem.clone());
        }
        let mut said = p.said.clone();
        match &p.made {
            None => report.draws_after += p.held.len() as u32,
            Some((node, model, switch)) => {
                let mut node = node.clone();
                if let Some(model) = model {
                    report.tris_out += model.tris as u64;
                    report.bytes += model.tmdl.len() as u64;
                    node.lod.push((switch.0, switch.1, Some(out.models.len())));
                    out.models.push(model.clone());
                }
                report.draws_after += 1;
                nodes.push(node);
                leave_at(input, out, p.root, &p.held, *switch);
                if p.kept > 0 {
                    let why = p.why_kept.iter().map(|(why, n)| format!("{n} {why}"));
                    said += &format!(
                        "; {} under it stay drawn past it ({})",
                        p.kept,
                        why.collect::<Vec<_>>().join(", ")
                    );
                }
            }
        }
        if !said.is_empty() {
            report.decisions.push(said);
        }
    }
    out.nodes.extend(nodes);
    out.report.stages.push(report);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_face_takes_the_colors_its_coordinates_show() {
        // A trim sheet: red on the left, blue on the right.
        let sheet = (2, 1, vec![200, 0, 0, 255, 0, 0, 200, 255]);
        let left = [[0.0, 0.0], [0.49, 0.0], [0.0, 1.0]];
        let right = left.map(|[u, v]| [u + 0.5, v]);
        assert_eq!(face_color(&sheet, left), [200, 0, 0]);
        assert_eq!(face_color(&sheet, right), [0, 0, 200]);
        let uvs: Vec<[f32; 2]> = [left, right].concat();
        let colors = texture_colors(&Some(sheet), &uvs, &[0, 1, 2, 3, 4, 5], 6);
        assert_eq!((colors[0], colors[5]), ([200, 0, 0], [0, 0, 200]));
    }
}
