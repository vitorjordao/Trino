//! Levels of detail made by the bake (issue #376, ADR 0132): a quadric
//! edge-collapse simplifier whose error is **measured**, in metres.
//!
//! It is our own and not `meshopt`, for the bytes: a collapse order flips on
//! one unit in the last place, and a C++ library is compiled by three
//! compilers in CI, one of which fuses multiply-adds by default. Rust never
//! contracts, and this file uses only `+ - * /` and `sqrt` in `f64` (exact
//! by IEEE 754), no trigonometry, no hash map and no thread, so a mesh
//! gives the same level on every host.
//!
//! How it works:
//! - Vertices at one place are **welded** into a point; what differs there
//!   (a hard normal, a UV seam, a color border) is a *wedge* of that point.
//! - A collapse moves a point onto a **neighbor** and never makes a new
//!   place: every vertex of a level is a vertex of the full mesh, with its
//!   skin weights and its baked occlusion. Two kit parts therefore still
//!   meet where they met.
//! - Quadrics give the order only. Whether a collapse is allowed is decided
//!   by **samples** of the full mesh (every corner and every face's middle),
//!   which are handed from the triangles that go to the ones that stay: each
//!   must find the new surface within the level's error. The worst sample is
//!   the error the level reports.
//! - What a sample measures is the distance, and the shading beside it, in
//!   metres too: how far the texture slides, and the color's and the
//!   normal's change by a weight ([`SimplifyOptions`]), never more than the
//!   width of the patch that has them (a 1 cm chamfer lost is a 1 cm error,
//!   however far it is turned).

use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

use serde::Deserialize;

use crate::model::{MeshData, SubmeshData};

/// Maximum number of generated levels per model (`[models.*] lods`).
pub const MAX_GENERATED_LODS: usize = 6;

/// The levels' errors (metres) when `lods = { levels = N }` gives none.
const DEFAULT_ERRORS: [f32; MAX_GENERATED_LODS] = [0.004, 0.012, 0.04, 0.12, 0.36, 1.08];

/// Which points stay where they are.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LockMode {
    /// Open edges and the points around the model's markers (default): two
    /// parts of a kit drawn at different levels keep their common border.
    #[default]
    Borders,
    /// `borders`, and every point where normals, colors or UVs break.
    All,
    /// The points around markers alone: open edges may be simplified, along
    /// themselves.
    Sockets,
    /// Nothing but what an artist locked (`_LOD`).
    None,
}

impl LockMode {
    pub const ALL: [LockMode; 4] = [
        LockMode::Borders,
        LockMode::All,
        LockMode::Sockets,
        LockMode::None,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            LockMode::Borders => "borders",
            LockMode::All => "all",
            LockMode::Sockets => "sockets",
            LockMode::None => "none",
        }
    }
}

/// `[models.<name>] lods = { levels = 3, error = [0.004, 0.012, 0.04], lock =
/// "borders" }` in `assets/manifest.toml`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LodGenDecl {
    /// How many levels (1 to [`MAX_GENERATED_LODS`]); `error`'s length when
    /// left out.
    #[serde(default)]
    pub levels: Option<usize>,
    /// The most each level may differ from the full mesh, in metres,
    /// ascending. Left out: 4 mm, and three times more per level.
    #[serde(default)]
    pub error: Vec<f32>,
    /// Which points stay fixed.
    #[serde(default)]
    pub lock: LockMode,
}

impl Default for LodGenDecl {
    /// Three levels from 4 mm up, their borders kept: what the editor offers.
    fn default() -> Self {
        LodGenDecl {
            levels: None,
            error: DEFAULT_ERRORS[..3].to_vec(),
            lock: LockMode::default(),
        }
    }
}

impl LodGenDecl {
    /// The manifest's inline-table form (what the editor writes).
    pub fn to_toml(&self) -> String {
        let mut parts = Vec::new();
        if let Some(n) = self.levels {
            parts.push(format!("levels = {n}"));
        }
        if !self.error.is_empty() {
            let error: Vec<String> = self.error.iter().map(|e| crate::ao::num(*e)).collect();
            parts.push(format!("error = [{}]", error.join(", ")));
        }
        if self.lock != LockMode::default() {
            parts.push(format!("lock = \"{}\"", self.lock.as_str()));
        }
        format!("{{ {} }}", parts.join(", "))
    }

    /// Each level's error in metres, or what is wrong with the declaration.
    pub fn errors(&self) -> Result<Vec<f32>, String> {
        let count = match (self.levels, self.error.len()) {
            (None, 0) => return Err("lods: give `levels`, or `error` in metres".into()),
            (Some(n), 0) => n,
            (None, n) => n,
            (Some(n), e) if n == e => n,
            (Some(n), e) => {
                return Err(format!(
                    "lods: levels = {n}, but `error` has {e} (one per level)"
                ));
            }
        };
        if !(1..=MAX_GENERATED_LODS).contains(&count) {
            return Err(format!(
                "lods: {count} levels (1 to {MAX_GENERATED_LODS}; the full mesh is not one)"
            ));
        }
        if self.error.is_empty() {
            return Ok(DEFAULT_ERRORS[..count].to_vec());
        }
        let mut before = 0.0f32;
        for (i, &e) in self.error.iter().enumerate() {
            if !(e.is_finite() && e > before) {
                return Err(format!(
                    "lods: error {e} of level {} (metres, more than the level before: {before})",
                    i + 1
                ));
            }
            before = e;
        }
        Ok(self.error.clone())
    }
}

/// A level of a model the manifest asks the bake for: `models/<of>.lod<level>`,
/// an ordinary entry of the loaded [`Manifest`](crate::Manifest)
/// (`ModelDecl::generated`), so every bake, group and report sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct GeneratedLod {
    /// The model it is a level of, without `models/`.
    pub of: String,
    /// 1 is the nearest.
    pub level: usize,
    /// The most it may differ from the full mesh, metres.
    pub error: f32,
    pub lock: LockMode,
}

impl GeneratedLod {
    /// The entry's name without `models/`.
    pub fn name(of: &str, level: usize) -> String {
        format!("{of}.lod{level}")
    }

    pub fn options(&self) -> SimplifyOptions {
        SimplifyOptions {
            lock: self.lock,
            ..SimplifyOptions::with_error(self.error)
        }
    }
}

/// Put the levels `lods` asks for in the manifest, as models of their own.
pub fn expand(manifest: &mut crate::Manifest) -> Result<(), String> {
    let mut made = Vec::new();
    for (name, decl) in &manifest.models {
        let Some(lods) = &decl.lods else { continue };
        let errors = lods.errors().map_err(|e| format!("model `{name}`: {e}"))?;
        for (i, error) in errors.into_iter().enumerate() {
            let level = i + 1;
            let own = GeneratedLod::name(name, level);
            if manifest.models.contains_key(&own) {
                return Err(format!(
                    "model `{own}`: `lods` of `{name}` makes a model of this name (rename it, \
                     or ask `{name}` for fewer levels)"
                ));
            }
            let mut of_level = decl.clone();
            of_level.lods = None;
            of_level.generated = Some(GeneratedLod {
                of: name.clone(),
                level,
                error,
                lock: lods.lock,
            });
            // What belongs to the model and not to its mesh.
            of_level.collision = None;
            of_level.bend = Default::default();
            of_level.origin = Default::default();
            // (Its `topology` allowances stay: a level keeps the open borders and
            // the pieces of the mesh it was cut from.)
            made.push((own, of_level));
        }
    }
    manifest.models.extend(made);
    Ok(())
}

/// What [`simplify`] may do.
#[derive(Clone, Debug, PartialEq)]
pub struct SimplifyOptions {
    /// The most the surface may move, in metres, its shading included.
    pub max_error: f32,
    /// Stop at this many triangles (0: the error alone decides).
    pub target_tris: usize,
    /// Which points stay fixed.
    pub lock: LockMode,
    /// Metres a normal turned by one radian counts as.
    pub normal: f32,
    /// Metres a color channel's full range counts as: with 0.25, 4 mm is
    /// 4/255 and 4 cm is 41/255.
    pub color: f32,
    /// Metres a texture moved by one metre counts as.
    pub uv: f32,
}

impl Default for SimplifyOptions {
    fn default() -> Self {
        SimplifyOptions {
            max_error: 0.01,
            target_tris: 0,
            lock: LockMode::Borders,
            normal: 0.05,
            color: 0.25,
            uv: 1.0,
        }
    }
}

impl SimplifyOptions {
    pub fn with_error(max_error: f32) -> Self {
        SimplifyOptions {
            max_error,
            ..Self::default()
        }
    }
}

/// What [`simplify`] made.
#[derive(Clone, Debug)]
pub struct Simplified {
    /// The level, its vertices in cache order.
    pub mesh: MeshData,
    /// The worst sample of the full mesh, in metres ([`SimplifyOptions`]):
    /// at most `max_error`.
    pub error: f32,
    pub input_tris: usize,
    pub output_tris: usize,
}

// ---------------------------------------------------------------- math ----

type V3 = [f64; 3];

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn dot(a: V3, b: V3) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross(a: V3, b: V3) -> V3 {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn len(a: V3) -> f64 {
    dot(a, a).sqrt()
}

/// The unit vector and the length it had; `None` for (nearly) nothing.
fn unit(a: V3) -> Option<(V3, f64)> {
    let l = len(a);
    (l > 1e-12).then(|| ([a[0] / l, a[1] / l, a[2] / l], l))
}

fn wide(a: [f32; 3]) -> V3 {
    a.map(f64::from)
}

fn edge(a: u32, b: u32) -> (u32, u32) {
    if a < b { (a, b) } else { (b, a) }
}

/// The point of a triangle nearest to `p`, as the weights of its corners
/// (Ericson, Real-Time Collision Detection, 5.1.5).
fn nearest(p: V3, [a, b, c]: [V3; 3]) -> V3 {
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
    if va <= 0.0 && d4 - d3 >= 0.0 && d5 - d6 >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return [0.0, 1.0 - w, w];
    }
    let all = va + vb + vc;
    if all <= 0.0 {
        return [1.0, 0.0, 0.0];
    }
    let (v, w) = (vb / all, vc / all);
    [1.0 - v - w, v, w]
}

/// The sum of squared distances to planes, by area.
#[derive(Clone, Copy, Default)]
struct Quadric {
    /// aa ab ac ad bb bc bd cc cd dd
    m: [f64; 10],
    area: f64,
}

impl Quadric {
    fn plane(n: V3, at: V3, area: f64) -> Quadric {
        let d = -dot(n, at);
        let [a, b, c] = n;
        let m = [
            a * a,
            a * b,
            a * c,
            a * d,
            b * b,
            b * c,
            b * d,
            c * c,
            c * d,
            d * d,
        ];
        Quadric {
            m: m.map(|v| v * area),
            area,
        }
    }

    fn add(&mut self, o: &Quadric) {
        for (a, b) in self.m.iter_mut().zip(&o.m) {
            *a += b;
        }
        self.area += o.area;
    }

    fn at(&self, [x, y, z]: V3) -> f64 {
        let m = &self.m;
        let v = m[0] * x * x
            + 2.0 * m[1] * x * y
            + 2.0 * m[2] * x * z
            + 2.0 * m[3] * x
            + m[4] * y * y
            + 2.0 * m[5] * y * z
            + 2.0 * m[6] * y
            + m[7] * z * z
            + 2.0 * m[8] * z
            + m[9];
        v.max(0.0)
    }
}

// ---------------------------------------------------------- the working mesh

/// A corner's vertex: the shading of `src`, standing where `at` stands, with
/// the skin of `at` (all three are vertices of the full mesh).
#[derive(Clone, Copy, PartialEq)]
struct Wedge {
    src: u32,
    at: u32,
}

struct Tri {
    w: [u32; 3],
    /// Its corners' points.
    p: [u32; 3],
    sub: u16,
    alive: bool,
    /// The samples this triangle answers for.
    samples: Vec<u32>,
}

/// A place of the full mesh's surface and how it looked there.
struct Sample {
    p: V3,
    n: V3,
    /// Color, opacity and the toon ramp and line (`_RAMP`, `_LINE`).
    c: [f64; 6],
    uv: [f64; 2],
    /// Texture coordinates per metre of surface.
    per_m: f64,
    slot: u8,
    /// The width of the patch it is on, metres.
    width: f64,
    /// What it measures now.
    err: f64,
}

/// A texture spread over more than this many metres counts as this many: a
/// palette texture, whose faces are each one texel, has no spread at all.
const WIDEST_TEXTURE: f64 = 4.0;

/// The most surface whole parts may take from a place four errors wide, in
/// squares of the error: about one ball as wide as the error, a pixel in
/// sixteen.
const PARTS_CROWD: f64 = 4.0;

/// The most of a submesh's surface that may go with whole parts.
const PARTS_SHARE: f64 = 0.25;

/// The markers that say where two parts of a kit meet (ADR 0126).
pub(crate) const SOCKET: &str = "snap.";

/// How far off a socket's plane a point still lies on it, metres.
const SOCKET_PLANE: f64 = 1e-3;

/// Which corners of a triangle the socket at `at`, facing `n`, holds: the ones
/// in its plane, of a triangle that is not all in it (the cap of an end keeps
/// its outline and may lose what is inside).
pub(crate) fn held_by_socket(corners: [V3; 3], at: V3, n: V3) -> [bool; 3] {
    let on = corners.map(|p| dot(sub(p, at), n).abs() < SOCKET_PLANE);
    match on {
        [true, true, true] => [false; 3],
        on => on,
    }
}

/// The sockets of `mesh` that hold no end of it in place, and how far off
/// their plane the nearest one is, metres (infinity: they have no facing).
/// Levels of detail keep what [`held_by_socket`] says, so a kit's part whose
/// socket stands beside its end opens against the next one. An end is an edge
/// along the plane: a corner that only touches it is held, and ends nothing.
/// A flat part that lies in the plane whole is not loose: it ends there.
pub fn loose_sockets(mesh: &MeshData) -> Vec<(String, f32)> {
    let sockets = mesh.markers.iter().filter(|m| m.name.starts_with(SOCKET));
    let off = sockets.filter_map(|m| {
        let (at, n) = (marker_place(mesh, m), marker_facing(mesh, m));
        let (Some(at), Some(n)) = (at, n) else {
            return Some((m.name.clone(), f32::INFINITY));
        };
        let mut nearest = f64::INFINITY;
        for t in mesh.indices.as_chunks::<3>().0 {
            let p = t.map(|i| wide(mesh.positions[i as usize]));
            if held_by_socket(p, at, n).iter().filter(|on| **on).count() == 2 {
                return None;
            }
            // (The farther end of the triangle's nearest edge.)
            let mut off = p.map(|p| dot(sub(p, at), n).abs());
            off.sort_by(f64::total_cmp);
            if off[2] >= SOCKET_PLANE {
                nearest = nearest.min(off[1]);
            }
        }
        nearest
            .is_finite()
            .then(|| (m.name.clone(), nearest as f32))
    });
    off.collect()
}

struct Work<'a> {
    mesh: &'a MeshData,
    o: &'a SimplifyOptions,
    has_uv: bool,
    /// Each point's place, and the vertex whose bits it is.
    pos: Vec<V3>,
    rep: Vec<u32>,
    wedges: Vec<Wedge>,
    /// The wedges each point has.
    of_point: Vec<Vec<u32>>,
    tris: Vec<Tri>,
    /// The live triangles around each point.
    around: Vec<Vec<u32>>,
    alive_sub: Vec<usize>,
    samples: Vec<Sample>,
    locked: Vec<bool>,
    /// On an open edge, and may slide along it.
    border: Vec<bool>,
    /// How far the skin of what ended at each point has slid, metres, summed
    /// over the collapses that brought it there.
    slid: Vec<f64>,
    /// 0 to 1: how much of the error an artist takes away (`_LOD`).
    guard: Vec<f64>,
    /// Goes first among equals: a chamfer, or `_LOD` under 0.
    first: Vec<bool>,
    quadric: Vec<Quadric>,
}

/// What a collapse the samples allow changes.
struct Collapse {
    /// The triangles that stay, with their new corner.
    stay: Vec<(u32, Wedge)>,
    /// Each sample, the triangle that answers for it now and what it measures.
    moved: Vec<(u32, u32, f64)>,
    /// How far the skin has slid at the point that stays.
    slid: f64,
}

/// The queue's order: what a collapse costs, then the points' numbers, so
/// that two equal costs never depend on how the heap is built.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Entry {
    cost: u64,
    from: u32,
    to: u32,
    stamp: (u32, u32),
}

/// Simplify `mesh` within `o`. The result has the same submeshes, skeleton,
/// clips and markers.
pub fn simplify(mesh: &MeshData, o: &SimplifyOptions) -> Simplified {
    let input_tris = mesh.indices.len() / 3;
    let mut w = Work::new(mesh, o);
    let mut error = w.drop_small_parts();
    error = error.max(w.collapse());
    let mut out = w.finish();
    out.optimize_vertex_order();
    Simplified {
        output_tris: out.indices.len() / 3,
        mesh: out,
        error: error as f32,
        input_tris,
    }
}

impl<'a> Work<'a> {
    fn new(mesh: &'a MeshData, o: &'a SimplifyOptions) -> Work<'a> {
        let count = mesh.positions.len();
        // Weld at 0.01 mm.
        let key = |p: [f32; 3]| p.map(|v| (f64::from(v) * 100_000.0).round() as i64);
        let mut places: BTreeMap<[i64; 3], u32> = BTreeMap::new();
        let (mut pos, mut rep, mut of_point) = (Vec::new(), Vec::new(), Vec::<Vec<u32>>::new());
        let mut wedges = Vec::with_capacity(count);
        let mut point_of = Vec::with_capacity(count);
        for (i, &p) in mesh.positions.iter().enumerate() {
            let point = *places.entry(key(p)).or_insert_with(|| {
                pos.push(wide(p));
                rep.push(i as u32);
                of_point.push(Vec::new());
                pos.len() as u32 - 1
            });
            of_point[point as usize].push(i as u32);
            point_of.push(point);
            wedges.push(Wedge {
                src: i as u32,
                at: i as u32,
            });
        }
        let mut sub_of = vec![0u16; mesh.indices.len() / 3];
        for (i, r) in mesh.submeshes.iter().enumerate() {
            let a = r.first_index as usize / 3;
            sub_of[a..a + r.index_count as usize / 3].fill(i as u16);
        }
        let mut w = Work {
            mesh,
            o,
            has_uv: mesh.uvs.len() == count,
            around: vec![Vec::new(); pos.len()],
            locked: vec![false; pos.len()],
            border: vec![false; pos.len()],
            slid: vec![0.0; pos.len()],
            guard: vec![0.0; pos.len()],
            first: vec![false; pos.len()],
            quadric: vec![Quadric::default(); pos.len()],
            pos,
            rep,
            wedges,
            of_point,
            tris: Vec::new(),
            alive_sub: vec![0; mesh.submeshes.len().max(1)],
            samples: Vec::new(),
        };
        for (t, &v) in mesh.indices.as_chunks::<3>().0.iter().enumerate() {
            let p = v.map(|i| point_of[i as usize]);
            if p[0] == p[1] || p[1] == p[2] || p[2] == p[0] {
                continue; // nothing of it can be seen
            }
            let id = w.tris.len() as u32;
            for i in p {
                w.around[i as usize].push(id);
            }
            w.alive_sub[sub_of[t] as usize] += 1;
            w.tris.push(Tri {
                w: v,
                p,
                sub: sub_of[t],
                alive: true,
                samples: Vec::new(),
            });
        }
        w.take_samples();
        w.mark_points();
        w
    }

    fn corners(&self, t: &Tri) -> [V3; 3] {
        t.p.map(|i| self.pos[i as usize])
    }

    fn normal(&self, src: u32) -> V3 {
        self.mesh
            .normals
            .get(src as usize)
            .map_or([0.0, 1.0, 0.0], |n| wide(*n))
    }

    fn color(&self, src: u32) -> [f64; 6] {
        let src = src as usize;
        let c = self.mesh.colors.get(src).copied().unwrap_or([255; 4]);
        let t = self.mesh.toon_attrs.get(src).copied().unwrap_or([128, 255]);
        [c[0], c[1], c[2], c[3], t[0], t[1]].map(|v| f64::from(v) / 255.0)
    }

    fn uv(&self, src: u32) -> [f64; 2] {
        if self.has_uv {
            self.mesh.uvs[src as usize].map(f64::from)
        } else {
            [0.0; 2]
        }
    }

    /// A painted color slot, or a palette model's entry (never both): the
    /// simplifier moves no border between two.
    fn slot(&self, src: u32) -> u8 {
        let entry = self.mesh.surf.get(src as usize).map(|s| s[0]);
        let slot = self.mesh.slots.get(src as usize).copied();
        slot.or(entry).unwrap_or(0)
    }

    /// Every vertex once and every triangle's middle, each given to a
    /// triangle it is on.
    fn take_samples(&mut self) {
        let widths = self.patch_widths();
        let mut seen = vec![false; self.wedges.len()];
        for t in 0..self.tris.len() {
            let w = self.tris[t].w;
            let p = self.corners(&self.tris[t]);
            let n = w.map(|v| self.normal(v));
            let c = w.map(|v| self.color(v));
            let uv = w.map(|v| self.uv(v));
            let area = 0.5 * len(cross(sub3(p, 1), sub3(p, 2)));
            let flat = 0.5
                * ((uv[1][0] - uv[0][0]) * (uv[2][1] - uv[0][1])
                    - (uv[2][0] - uv[0][0]) * (uv[1][1] - uv[0][1]))
                    .abs();
            let per_m = if area > 1e-12 {
                (flat / area).sqrt().max(1.0 / WIDEST_TEXTURE)
            } else {
                1.0 / WIDEST_TEXTURE
            };
            let of = |weights: V3| {
                let mix = |v: [f64; 3]| dot(weights, v);
                let n = [0, 1, 2].map(|k| mix([n[0][k], n[1][k], n[2][k]]));
                Sample {
                    p: [0, 1, 2].map(|k| mix([p[0][k], p[1][k], p[2][k]])),
                    n: unit(n).map_or([0.0; 3], |(n, _)| n),
                    c: [0, 1, 2, 3, 4, 5].map(|k| mix([c[0][k], c[1][k], c[2][k]])),
                    uv: [0, 1].map(|k| mix([uv[0][k], uv[1][k], uv[2][k]])),
                    per_m,
                    slot: self.slot(w[0]),
                    width: widths[w[0] as usize],
                    err: 0.0,
                }
            };
            let third = 1.0 / 3.0;
            let mut made = vec![of([third; 3])];
            for k in 0..3 {
                if !std::mem::replace(&mut seen[w[k] as usize], true) {
                    let mut at = [0.0; 3];
                    at[k] = 1.0;
                    made.push(of(at));
                }
            }
            for s in made {
                self.tris[t].samples.push(self.samples.len() as u32);
                self.samples.push(s);
            }
        }
    }

    /// For each vertex, how wide the patch it is on is: the triangles that
    /// share vertices, so a hard edge or a color border ends one. Twice the
    /// area over the outline is the width of a strip, and of no surface
    /// that closes on itself.
    fn patch_widths(&self) -> Vec<f64> {
        let mut root: Vec<u32> = (0..self.wedges.len() as u32).collect();
        for t in &self.tris {
            let a = find(&mut root, t.w[0]);
            for &v in &t.w[1..] {
                let b = find(&mut root, v);
                let (low, high) = edge(find(&mut root, a), b);
                root[high as usize] = low;
            }
        }
        let mut area = vec![0.0; root.len()];
        let mut edges: BTreeMap<(u32, u32), (u32, f64)> = BTreeMap::new();
        for t in &self.tris {
            let p = self.corners(t);
            area[find(&mut root, t.w[0]) as usize] += 0.5 * len(cross(sub3(p, 1), sub3(p, 2)));
            for k in 0..3 {
                let j = (k + 1) % 3;
                let e = edges
                    .entry(edge(t.w[k], t.w[j]))
                    .or_insert((0, len(sub(p[j], p[k]))));
                e.0 += 1;
            }
        }
        let mut outline = vec![0.0; root.len()];
        for (&(a, _), &(count, l)) in &edges {
            if count == 1 {
                outline[find(&mut root, a) as usize] += l;
            }
        }
        (0..root.len() as u32)
            .map(|v| {
                let r = find(&mut root, v) as usize;
                if outline[r] > 0.0 {
                    2.0 * area[r] / outline[r]
                } else {
                    f64::INFINITY
                }
            })
            .collect()
    }

    /// Quadrics, and which points are fixed, on an open edge, or first.
    fn mark_points(&mut self) {
        let mut edges: BTreeMap<(u32, u32), Vec<u32>> = BTreeMap::new();
        let mut normals = Vec::with_capacity(self.tris.len());
        for (i, t) in self.tris.iter().enumerate() {
            let p = self.corners(t);
            let n = unit(cross(sub3(p, 1), sub3(p, 2)));
            if let Some((n, twice)) = n {
                let q = Quadric::plane(n, p[0], twice * 0.5);
                for p in t.p {
                    self.quadric[p as usize].add(&q);
                }
            }
            normals.push(n.map_or(([0.0; 3], 0.0), |(n, twice)| (n, twice * 0.5)));
            for k in 0..3 {
                edges
                    .entry(edge(t.p[k], t.p[(k + 1) % 3]))
                    .or_default()
                    .push(i as u32);
            }
        }
        let keep_borders = matches!(self.o.lock, LockMode::Borders | LockMode::All);
        for (&(a, b), tris) in &edges {
            let (ai, bi) = (a as usize, b as usize);
            match tris.as_slice() {
                [only] => {
                    self.border[ai] = true;
                    self.border[bi] = true;
                    if keep_borders {
                        self.locked[ai] = true;
                        self.locked[bi] = true;
                    } else if let Some((n, l)) = unit(cross(
                        sub(self.pos[bi], self.pos[ai]),
                        normals[*only as usize].0,
                    )) {
                        // A wall on the edge keeps the outline in its order.
                        let q = Quadric::plane(n, self.pos[ai], l * l);
                        self.quadric[ai].add(&q);
                        self.quadric[bi].add(&q);
                    }
                }
                [one, two] => {
                    let ((n1, a1), (n2, a2)) = (normals[*one as usize], normals[*two as usize]);
                    let turn = dot(n1, n2);
                    // A narrow strip that turns a corner.
                    if a1.min(a2) < 0.25 * a1.max(a2) && turn > 0.15 && turn < 0.98 {
                        self.first[ai] = true;
                        self.first[bi] = true;
                    }
                }
                // More than two faces on an edge: no surface to follow.
                _ => {
                    self.locked[ai] = true;
                    self.locked[bi] = true;
                }
            }
        }
        // Around each marker: the nearest point, and what is within 3 % of
        // the model's size (2 to 15 cm).
        let size = {
            let (mut lo, mut hi) = ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]);
            for p in &self.pos {
                for k in 0..3 {
                    lo[k] = lo[k].min(p[k]);
                    hi[k] = hi[k].max(p[k]);
                }
            }
            if self.pos.is_empty() {
                0.0
            } else {
                len(sub(hi, lo))
            }
        };
        if self.o.lock != LockMode::None {
            let near = (size * 0.03).clamp(0.02, 0.15);
            for m in &self.mesh.markers {
                let Some(at) = marker_place(self.mesh, m) else {
                    continue;
                };
                let mut best: Option<(f64, usize)> = None;
                for (i, p) in self.pos.iter().enumerate() {
                    let d = len(sub(*p, at));
                    self.locked[i] |= d <= near;
                    if best.is_none_or(|(b, _)| d < b) {
                        best = Some((d, i));
                    }
                }
                if let Some((d, i)) = best {
                    self.locked[i] |= d <= 2.0 * near;
                }
                // A kit's part of some thickness has no open edge where the
                // next one starts: the outline in its socket's plane stays.
                let facing = m
                    .name
                    .starts_with(SOCKET)
                    .then(|| marker_facing(self.mesh, m));
                if let Some(Some(n)) = facing {
                    for t in &self.tris {
                        let held = held_by_socket(t.p.map(|p| self.pos[p as usize]), at, n);
                        for (p, held) in t.p.into_iter().zip(held) {
                            self.locked[p as usize] |= held;
                        }
                    }
                }
            }
        }
        for (i, of) in self.of_point.iter().enumerate() {
            if self.o.lock == LockMode::All && of.len() > 1 {
                self.locked[i] = true;
            }
            if let Some(first) = of.first()
                && self.mesh.lod_priority.len() == self.wedges.len()
            {
                let p = |v: &u32| f64::from(self.mesh.lod_priority[*v as usize]);
                let most = of.iter().map(p).fold(p(first), f64::max);
                self.locked[i] |= most >= 1.0;
                self.guard[i] = most.clamp(0.0, 1.0);
                self.first[i] |= most < 0.0;
            }
        }
    }

    /// Take away whole pieces smaller than the error (a nail, a knob): no
    /// collapse can, a closed piece ends at four triangles. The largest of
    /// them is the error it makes, as long as they are few: a heap of
    /// pebbles is more than one pebble, so only [`PARTS_CROWD`] of them go
    /// from one place and [`PARTS_SHARE`] from a submesh.
    fn drop_small_parts(&mut self) -> f64 {
        let mut root: Vec<u32> = (0..self.pos.len() as u32).collect();
        for t in &self.tris {
            for &p in &t.p[1..] {
                let (a, b) = (find(&mut root, t.p[0]), find(&mut root, p));
                let (low, high) = edge(a, b);
                root[high as usize] = low;
            }
        }
        struct Part {
            lo: V3,
            hi: V3,
            area: f64,
            keep: bool,
            tris: Vec<u32>,
        }
        let areas: Vec<f64> = self
            .tris
            .iter()
            .map(|t| {
                let p = self.corners(t);
                0.5 * len(cross(sub3(p, 1), sub3(p, 2)))
            })
            .collect();
        // What each submesh may still lose.
        let mut left = vec![0.0f64; self.alive_sub.len()];
        for (t, area) in self.tris.iter().zip(&areas) {
            left[t.sub as usize] += area * PARTS_SHARE;
        }
        let mut parts: BTreeMap<u32, Part> = BTreeMap::new();
        for i in 0..self.tris.len() {
            if !self.tris[i].alive {
                continue;
            }
            let r = find(&mut root, self.tris[i].p[0]);
            let part = parts.entry(r).or_insert(Part {
                lo: [f64::INFINITY; 3],
                hi: [f64::NEG_INFINITY; 3],
                area: 0.0,
                keep: false,
                tris: Vec::new(),
            });
            part.tris.push(i as u32);
            part.area += areas[i];
            for p in self.tris[i].p {
                let at = self.pos[p as usize];
                for k in 0..3 {
                    part.lo[k] = part.lo[k].min(at[k]);
                    part.hi[k] = part.hi[k].max(at[k]);
                }
                // (An open edge of a part this small is no kit seam.)
                part.keep |= self.guard[p as usize] > 0.0
                    || (self.locked[p as usize] && !self.border[p as usize]);
            }
        }
        // The smallest first; equal ones in the mesh's order.
        let mut parts: Vec<Part> = parts.into_values().collect();
        parts.sort_by(|a, b| a.area.total_cmp(&b.area));
        let most = f64::from(self.o.max_error);
        let mut crowd: BTreeMap<[i64; 3], f64> = BTreeMap::new();
        let mut worst = 0.0f64;
        for part in &parts {
            let size = len(sub(part.hi, part.lo));
            if part.keep || size > most {
                continue;
            }
            let cell =
                [0, 1, 2].map(|k| ((part.lo[k] + part.hi[k]) * 0.5 / (most * 4.0)).floor() as i64);
            let here = crowd.entry(cell).or_default();
            if *here > 0.0 && *here + part.area > PARTS_CROWD * most * most {
                continue;
            }
            let mut area = vec![0.0; left.len()];
            for &t in &part.tris {
                area[self.tris[t as usize].sub as usize] += areas[t as usize];
            }
            if area.iter().zip(&left).any(|(a, l)| a > l) {
                continue;
            }
            // Each submesh keeps a triangle.
            let mut gone = vec![0usize; self.alive_sub.len()];
            for &t in &part.tris {
                gone[self.tris[t as usize].sub as usize] += 1;
            }
            if gone
                .iter()
                .zip(&self.alive_sub)
                .any(|(g, all)| *g > 0 && g >= all)
            {
                continue;
            }
            *here += part.area;
            for (l, a) in left.iter_mut().zip(&area) {
                *l -= a;
            }
            worst = worst.max(size);
            for &t in &part.tris {
                let tri = &mut self.tris[t as usize];
                tri.alive = false;
                tri.samples.clear();
                self.alive_sub[tri.sub as usize] -= 1;
                for p in self.tris[t as usize].p {
                    self.around[p as usize].retain(|x| *x != t);
                }
            }
        }
        worst
    }

    fn alive(&self) -> usize {
        self.alive_sub.iter().sum()
    }

    /// What moving `from` onto `to` costs in the queue, `None` when the
    /// points are not joined or one may not move. Only the order: the
    /// samples decide.
    fn cost(&self, from: u32, to: u32) -> Option<u64> {
        let (f, t) = (from as usize, to as usize);
        if self.locked[f] {
            return None;
        }
        let mut q = self.quadric[f];
        q.add(&self.quadric[t]);
        let at = self.pos[t];
        let mut cost = if q.area > 0.0 { q.at(at) / q.area } else { 0.0 };
        // What its shading changes by, along the edge that goes.
        let mut shade = 0.0f64;
        let mut joined = false;
        for &i in &self.around[f] {
            let tri = &self.tris[i as usize];
            let Some(k) = tri.p.iter().position(|p| *p == to) else {
                continue;
            };
            joined = true;
            let j = tri.p.iter().position(|p| *p == from).unwrap_or(0);
            let (a, b) = (
                self.wedges[tri.w[j] as usize].src,
                self.wedges[tri.w[k] as usize].src,
            );
            let turned = len(sub(self.normal(a), self.normal(b))) * f64::from(self.o.normal);
            let (ca, cb) = (self.color(a), self.color(b));
            let tinted = (0..6).fold(0.0, |m: f64, k| m.max((ca[k] - cb[k]).abs()))
                * f64::from(self.o.color);
            shade = shade.max(turned).max(tinted);
        }
        if !joined {
            return None;
        }
        let along = sub(at, self.pos[f]);
        cost += 0.25 * shade * shade + 1e-8 * dot(along, along);
        if self.first[f] {
            cost *= 0.25;
        }
        Some(cost.to_bits())
    }

    /// Can `from` move onto `to`, and what the samples around it then
    /// measure.
    fn try_collapse(&self, from: u32, to: u32) -> Option<Collapse> {
        let (f, t) = (from as usize, to as usize);
        let limit = f64::from(self.o.max_error) * (1.0 - self.guard[f].max(self.guard[t]));
        let star = &self.around[f];
        let gone: Vec<u32> = star
            .iter()
            .copied()
            .filter(|i| self.tris[*i as usize].p.contains(&to))
            .collect();
        if gone.is_empty() || gone.len() > 2 {
            return None;
        }
        // An open edge slides along itself, and so does a submesh's.
        if self.border[f] && !(gone.len() == 1 && self.border[t]) {
            return None;
        }
        let subs: BTreeSet<u16> = star.iter().map(|i| self.tris[*i as usize].sub).collect();
        if subs.len() > 1 {
            let of: BTreeSet<u16> = gone.iter().map(|i| self.tris[*i as usize].sub).collect();
            if of != subs {
                return None;
            }
        }
        for s in &subs {
            let lost = gone
                .iter()
                .filter(|i| self.tris[**i as usize].sub == *s)
                .count();
            if self.alive_sub[*s as usize] <= lost {
                return None;
            }
        }
        // The points next to both are those of the triangles that go: one
        // more, and two sheets would be glued together.
        let ring = |at: u32| -> BTreeSet<u32> {
            self.around[at as usize]
                .iter()
                .flat_map(|i| self.tris[*i as usize].p)
                .filter(|p| *p != from && *p != to)
                .collect()
        };
        if ring(from).intersection(&ring(to)).count() != gone.len() {
            return None;
        }
        // Corner by corner: where an arm meets a torso, a place has a vertex
        // of each, and each keeps to its own.
        let along = len(sub(self.pos[t], self.pos[f]));
        let slide = |a: u32, b: u32| {
            self.skin_step(self.wedges[a as usize].at, self.wedges[b as usize].at) * along
        };
        let mut slid = 0.0f64;
        for i in &gone {
            let tri = &self.tris[*i as usize];
            let k = tri.p.iter().position(|p| *p == from)?;
            let j = tri.p.iter().position(|p| *p == to)?;
            slid = slid.max(slide(tri.w[k], tri.w[j]));
        }
        if self.slid[f] + slid > limit {
            return None;
        }
        // The vertex each corner at `from` becomes: the one across the edge
        // that goes, when they are of one patch; else its own shading, moved.
        let across = |w: u32| -> Wedge {
            let own = self.wedges[w as usize];
            for i in &gone {
                let tri = &self.tris[*i as usize];
                let Some(k) = tri.w.iter().position(|x| *x == w) else {
                    continue;
                };
                debug_assert_eq!(tri.p[k], from);
                if let Some(j) = tri.p.iter().position(|p| *p == to) {
                    let other = self.wedges[tri.w[j] as usize];
                    if self.slot(own.src) == self.slot(other.src) {
                        return other;
                    }
                }
            }
            // (The first of the nearest skin.)
            let closest = |alike: bool| -> Option<Wedge> {
                let mut best: Option<(f64, Wedge)> = None;
                for x in &self.of_point[t] {
                    let other = self.wedges[*x as usize];
                    if alike && !self.same_shading(own.src, other.src) {
                        continue;
                    }
                    let step = self.skin_step(own.at, other.at);
                    if best.is_none_or(|(b, _)| step < b) {
                        best = Some((step, other));
                    }
                }
                best.map(|(_, w)| w)
            };
            match closest(true) {
                Some(other) if self.skin_step(own.at, other.at) * along <= limit => other,
                _ => Wedge {
                    src: own.src,
                    at: closest(false).map_or(self.rep[t], |w| w.at),
                },
            }
        };
        let mut stay: Vec<(u32, Wedge)> = Vec::new();
        let mut faces: Vec<(u32, [V3; 3], [u32; 3])> = Vec::new();
        for &i in star {
            let tri = &self.tris[i as usize];
            if gone.contains(&i) {
                continue;
            }
            let k = tri.p.iter().position(|p| *p == from)?;
            let wedge = across(tri.w[k]);
            let own = self.wedges[tri.w[k] as usize].at;
            slid = slid.max(self.skin_step(own, wedge.at) * along);
            if self.slid[f] + slid > limit {
                return None;
            }
            let old = self.corners(tri);
            let mut new = old;
            new[k] = self.pos[t];
            // A face that turns over, or to nothing.
            let (n, _) = unit(cross(sub3(new, 1), sub3(new, 2)))?;
            if let Some((o, _)) = unit(cross(sub3(old, 1), sub3(old, 2)))
                && dot(o, n) < 0.2
            {
                return None;
            }
            let mut src = tri.w.map(|w| self.wedges[w as usize].src);
            src[k] = wedge.src;
            stay.push((i, wedge));
            faces.push((i, new, src));
        }
        for &i in &self.around[t] {
            if !gone.contains(&i) {
                let tri = &self.tris[i as usize];
                let src = tri.w.map(|w| self.wedges[w as usize].src);
                faces.push((i, self.corners(tri), src));
            }
        }
        let mut moved = Vec::new();
        for &i in star {
            let tri = &self.tris[i as usize];
            for &s in &tri.samples {
                let mut best: Option<(f64, u32)> = None;
                for (face, p, src) in &faces {
                    if self.tris[*face as usize].sub != tri.sub {
                        continue;
                    }
                    let under = best.map_or(f64::INFINITY, |(b, _)| b);
                    let e = self.measure(&self.samples[s as usize], p, src, under);
                    if e < under {
                        best = Some((e, *face));
                    }
                }
                let (e, face) = best?;
                if e > limit {
                    return None;
                }
                moved.push((s, face, e));
            }
        }
        Some(Collapse {
            stay,
            moved,
            slid: self.slid[t].max(self.slid[f] + slid),
        })
    }

    /// The part of vertex `a`'s weights that `b` has on other joints, 0 to 1.
    /// A rigid vertex never changes joint.
    fn skin_step(&self, a: u32, b: u32) -> f64 {
        let Some(skel) = &self.mesh.skeleton else {
            return 0.0;
        };
        if a == b {
            return 0.0;
        }
        let weights = |v: u32| -> Vec<(u8, f64)> {
            let v = v as usize;
            let first = skel.joint_of_vertex.get(v).copied().unwrap_or(0);
            let mut more: Vec<(u8, u8)> = Vec::new();
            if let Some(w) = self.mesh.wide.get(v) {
                more.extend([(w[0], w[3]), (w[1], w[4]), (w[2], w[5])]);
            } else if let Some(b) = self.mesh.blend.get(v) {
                more.push((b[0], b[1]));
            }
            let rest: u32 = more.iter().map(|m| u32::from(m.1)).sum();
            let mut all = vec![(first, f64::from(255 - rest.min(255)) / 255.0)];
            all.extend(more.iter().map(|m| (m.0, f64::from(m.1) / 255.0)));
            all
        };
        let (a, b) = (weights(a), weights(b));
        let sum =
            |l: &[(u8, f64)], j: u8| -> f64 { l.iter().filter(|w| w.0 == j).map(|w| w.1).sum() };
        let joints: BTreeSet<u8> = a.iter().chain(&b).map(|w| w.0).collect();
        let changed: f64 = joints
            .iter()
            .map(|j| (sum(&a, *j) - sum(&b, *j)).abs())
            .sum::<f64>()
            * 0.5;
        let smooth = !self.mesh.blend.is_empty() || !self.mesh.wide.is_empty();
        if changed > 0.0 && !smooth {
            return f64::INFINITY;
        }
        changed
    }

    fn same_shading(&self, a: u32, b: u32) -> bool {
        let (ua, ub) = (self.uv(a), self.uv(b));
        let (ca, cb) = (self.color(a), self.color(b));
        self.slot(a) == self.slot(b)
            && dot(self.normal(a), self.normal(b)) > 0.999
            && (0..2).all(|k| (ua[k] - ub[k]).abs() < 1e-4)
            && (0..6).all(|k| (ca[k] - cb[k]).abs() < 1.5 / 255.0)
    }

    /// How far sample `s` is from a face, in metres, its shading included
    /// (given up past `under`).
    fn measure(&self, s: &Sample, p: &[V3; 3], src: &[u32; 3], under: f64) -> f64 {
        let w = nearest(s.p, *p);
        let on = [0, 1, 2].map(|k| dot(w, [p[0][k], p[1][k], p[2][k]]));
        let away = len(sub(s.p, on));
        if away >= under {
            return away;
        }
        let n = src.map(|v| self.normal(v));
        let n = [0, 1, 2].map(|k| dot(w, [n[0][k], n[1][k], n[2][k]]));
        let mut shade = match unit(n) {
            Some((n, _)) if s.n != [0.0; 3] => len(sub(n, s.n)) * f64::from(self.o.normal),
            _ => 0.0,
        };
        let c = src.map(|v| self.color(v));
        for k in 0..6 {
            let d = (dot(w, [c[0][k], c[1][k], c[2][k]]) - s.c[k]).abs();
            shade = shade.max(d * f64::from(self.o.color));
        }
        if self.has_uv {
            let uv = src.map(|v| self.uv(v));
            let d = [0, 1].map(|k| dot(w, [uv[0][k], uv[1][k], uv[2][k]]) - s.uv[k]);
            let slid = (d[0] * d[0] + d[1] * d[1]).sqrt() / s.per_m;
            shade = shade.max(slid * f64::from(self.o.uv));
        }
        if self.slot(src[0]) != s.slot {
            shade = f64::INFINITY;
        }
        away.max(shade.min(s.width))
    }

    /// Collapse the cheapest edge the samples allow until none is left;
    /// returns the worst sample, or how far the skin slid if that is more.
    fn collapse(&mut self) -> f64 {
        let mut stamp = vec![0u32; self.pos.len()];
        let mut heap: BinaryHeap<Reverse<Entry>> = BinaryHeap::new();
        // Collapses the samples refused, tried again when a neighbor moved.
        let mut refused: BTreeMap<u32, BTreeSet<u32>> = BTreeMap::new();
        let entry = |w: &Work, stamp: &[u32], from: u32, to: u32| {
            w.cost(from, to).map(|cost| {
                Reverse(Entry {
                    cost,
                    from,
                    to,
                    stamp: (stamp[from as usize], stamp[to as usize]),
                })
            })
        };
        let pairs: BTreeSet<(u32, u32)> = self
            .tris
            .iter()
            .filter(|t| t.alive)
            .flat_map(|t| [(0, 1), (1, 2), (2, 0)].map(|(i, j)| edge(t.p[i], t.p[j])))
            .collect();
        for (a, b) in pairs {
            heap.extend(entry(self, &stamp, a, b));
            heap.extend(entry(self, &stamp, b, a));
        }
        while self.alive() > self.o.target_tris.max(1) {
            let Some(Reverse(e)) = heap.pop() else { break };
            if e.stamp != (stamp[e.from as usize], stamp[e.to as usize]) {
                continue;
            }
            let Some(made) = self.try_collapse(e.from, e.to) else {
                refused.entry(e.from).or_default().insert(e.to);
                continue;
            };
            self.apply(e.from, e.to, &made);
            refused.remove(&e.from);
            stamp[e.from as usize] = u32::MAX;
            stamp[e.to as usize] += 1;
            let ring: BTreeSet<u32> = self.around[e.to as usize]
                .iter()
                .flat_map(|t| self.tris[*t as usize].p)
                .filter(|p| *p != e.to)
                .collect();
            refused.remove(&e.to);
            for &n in &ring {
                heap.extend(entry(self, &stamp, e.to, n));
                heap.extend(entry(self, &stamp, n, e.to));
                for m in refused.remove(&n).unwrap_or_default() {
                    if m != e.to {
                        heap.extend(entry(self, &stamp, n, m));
                    }
                }
            }
        }
        let live = self.tris.iter().filter(|t| t.alive);
        let worst = live
            .flat_map(|t| &t.samples)
            .fold(0.0, |m: f64, s| m.max(self.samples[*s as usize].err));
        let drawn = (0..self.pos.len()).filter(|p| !self.around[*p].is_empty());
        drawn.fold(worst, |m, p| m.max(self.slid[p]))
    }

    fn apply(&mut self, from: u32, to: u32, made: &Collapse) {
        let (f, t) = (from as usize, to as usize);
        let star = std::mem::take(&mut self.around[f]);
        for &i in &star {
            self.tris[i as usize].samples.clear();
        }
        for &i in &star {
            if let Some((_, wedge)) = made.stay.iter().find(|(s, _)| *s == i) {
                let known = self.of_point[t]
                    .iter()
                    .copied()
                    .find(|x| self.wedges[*x as usize] == *wedge);
                let id = known.unwrap_or_else(|| {
                    self.wedges.push(*wedge);
                    let id = self.wedges.len() as u32 - 1;
                    self.of_point[t].push(id);
                    id
                });
                let tri = &mut self.tris[i as usize];
                for k in 0..3 {
                    if tri.p[k] == from {
                        tri.p[k] = to;
                        tri.w[k] = id;
                    }
                }
                self.around[t].push(i);
            } else {
                let tri = &mut self.tris[i as usize];
                tri.alive = false;
                self.alive_sub[tri.sub as usize] -= 1;
                for p in self.tris[i as usize].p {
                    self.around[p as usize].retain(|x| *x != i);
                }
            }
        }
        self.slid[t] = made.slid;
        for &(s, face, err) in &made.moved {
            self.samples[s as usize].err = err;
            self.tris[face as usize].samples.push(s);
        }
        let q = self.quadric[f];
        self.quadric[t].add(&q);
        self.first[t] |= self.first[f];
    }

    /// The triangles that are left as a mesh: each vertex with its source's
    /// shading, standing where its point stands.
    fn finish(self) -> MeshData {
        let src = self.mesh;
        let count = src.positions.len();
        let mut ids: BTreeMap<(u32, u32), u32> = BTreeMap::new();
        let mut order: Vec<Wedge> = Vec::new();
        let mut indices = Vec::new();
        let mut submeshes = Vec::new();
        for sub in 0..self.alive_sub.len() {
            let first_index = indices.len() as u32;
            for t in self
                .tris
                .iter()
                .filter(|t| t.alive && t.sub as usize == sub)
            {
                for w in t.w {
                    let w = self.wedges[w as usize];
                    indices.push(*ids.entry((w.src, w.at)).or_insert_with(|| {
                        order.push(w);
                        order.len() as u32 - 1
                    }));
                }
            }
            if let Some(s) = src.submeshes.get(sub) {
                submeshes.push(SubmeshData {
                    first_index,
                    index_count: indices.len() as u32 - first_index,
                    ..s.clone()
                });
            }
        }
        fn take<T: Copy>(from: &[T], count: usize, of: impl Iterator<Item = u32>) -> Vec<T> {
            if from.len() == count {
                of.map(|i| from[i as usize]).collect()
            } else {
                Vec::new()
            }
        }
        let shade = || order.iter().map(|w| w.src);
        let place = || order.iter().map(|w| w.at);
        let mut skeleton = src.skeleton.clone();
        if let Some(s) = &mut skeleton {
            s.joint_of_vertex = take(&s.joint_of_vertex, count, place());
        }
        MeshData {
            positions: take(&src.positions, count, place()),
            normals: take(&src.normals, count, shade()),
            colors: take(&src.colors, count, shade()),
            uvs: take(&src.uvs, count, shade()),
            slots: take(&src.slots, count, shade()),
            surf: take(&src.surf, count, shade()),
            surf_facts: src.surf_facts,
            surf_palette: src.surf_palette,
            flutter: take(&src.flutter, count, shade()),
            toon_attrs: take(&src.toon_attrs, count, shade()),
            toon_normals: take(&src.toon_normals, count, shade()),
            blend: take(&src.blend, count, place()),
            wide: take(&src.wide, count, place()),
            lod_priority: take(&src.lod_priority, count, shade()),
            relief: take(&src.relief, count, shade()),
            uv2: take(&src.uv2, count, shade()),
            indices,
            submeshes,
            skeleton,
            anim_compression: src.anim_compression,
            joint_names: src.joint_names.clone(),
            joint_nodes: src.joint_nodes.clone(),
            ik: src.ik.clone(),
            helpers: src.helpers.clone(),
            springs: src.springs.clone(),
            texture: src.texture,
            budget: src.budget.clone(),
            markers: src.markers.clone(),
            keep_uvs: src.keep_uvs,
            joint_bounds: src.joint_bounds,
        }
    }
}

/// Corner `k` from corner 0.
fn sub3(p: [V3; 3], k: usize) -> V3 {
    sub(p[k], p[0])
}

/// The root of `i`, shortening the way there.
fn find(root: &mut [u32], i: u32) -> u32 {
    let mut i = i as usize;
    while root[i] as usize != i {
        root[i] = root[root[i] as usize];
        i = root[i] as usize;
    }
    i as u32
}

/// Where a marker stands in the model's space at the bind pose.
pub(crate) fn marker_place(mesh: &MeshData, m: &crate::model::MarkerData) -> Option<V3> {
    to_model(mesh, m.joint, m.local.map(|r| f64::from(r[3])), 1.0)
}

/// Where its +Z points there: a socket's facing.
pub(crate) fn marker_facing(mesh: &MeshData, m: &crate::model::MarkerData) -> Option<V3> {
    let z = to_model(mesh, m.joint, m.local.map(|r| f64::from(r[2])), 0.0)?;
    unit(z).map(|(z, _)| z)
}

/// A place (`w` 1) or a direction (0) of a joint's space in the model's.
fn to_model(mesh: &MeshData, joint: Option<u8>, p: V3, w: f64) -> Option<V3> {
    let Some(joint) = joint else { return Some(p) };
    let b = &mesh
        .skeleton
        .as_ref()?
        .joints
        .get(joint as usize)?
        .inverse_bind;
    // `inverse_bind · place = p`, by Cramer's rule.
    let row = |i: usize| [0, 1, 2].map(|k| f64::from(b[i][k]));
    let (r0, r1, r2) = (row(0), row(1), row(2));
    let q = [0, 1, 2].map(|i| p[i] - w * f64::from(b[i][3]));
    let det = dot(r0, cross(r1, r2));
    if det.abs() < 1e-12 {
        return None;
    }
    let (a, b, c) = (cross(r1, r2), cross(r2, r0), cross(r0, r1));
    Some([0, 1, 2].map(|k| (a[k] * q[0] + b[k] * q[1] + c[k] * q[2]) / det))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::MarkerData;
    use trino_core::math3d::{cos, sin};

    /// A wall of `nx` x `ny` quads in the XY plane, `w` x `h` metres from
    /// `x0`, bumped by `z(u, v)` and painted by `color(u, v)`.
    fn wall(
        [nx, ny]: [usize; 2],
        x0: f32,
        [w, h]: [f32; 2],
        z: impl Fn(f32, f32) -> f32,
        color: impl Fn(f32, f32) -> [u8; 4],
    ) -> MeshData {
        let mut m = MeshData::default();
        for iy in 0..=ny {
            for ix in 0..=nx {
                let (u, v) = (ix as f32 / nx as f32, iy as f32 / ny as f32);
                m.positions.push([x0 + u * w, v * h, z(u, v)]);
                m.normals.push([0.0, 0.0, 1.0]);
                m.colors.push(color(u, v));
                m.uvs.push([u * w, v * h]);
            }
        }
        let row = nx as u32 + 1;
        for iy in 0..ny as u32 {
            for ix in 0..nx as u32 {
                let a = iy * row + ix;
                m.indices
                    .extend([a, a + 1, a + row + 1, a, a + row + 1, a + row]);
            }
        }
        m
    }

    fn plain(size: [usize; 2], x0: f32) -> MeshData {
        wall(
            size,
            x0,
            [4.0, 3.0],
            |_, _| 0.0,
            |_, _| [200, 180, 160, 255],
        )
    }

    /// A ball (the core's own sines: the same bits on every host).
    fn ball(r: f32, stacks: usize, slices: usize) -> MeshData {
        let mut m = MeshData::default();
        for i in 0..=stacks {
            let a = std::f32::consts::PI * i as f32 / stacks as f32;
            for j in 0..slices {
                let b = std::f32::consts::TAU * j as f32 / slices as f32;
                let n = if i == 0 {
                    [0.0, 1.0, 0.0]
                } else if i == stacks {
                    [0.0, -1.0, 0.0]
                } else {
                    [sin(a) * cos(b), cos(a), sin(a) * sin(b)]
                };
                m.positions.push(n.map(|v| v * r));
                m.normals.push(n);
                m.colors.push([180, 190, 210, 255]);
            }
        }
        for i in 0..stacks {
            for j in 0..slices {
                let k = (j + 1) % slices;
                let [a, b, c, d] =
                    [[i, j], [i, k], [i + 1, j], [i + 1, k]].map(|[i, j]| (i * slices + j) as u32);
                if i > 0 {
                    m.indices.extend([a, b, c]);
                }
                if i + 1 < stacks {
                    m.indices.extend([b, d, c]);
                }
            }
        }
        m
    }

    /// A box of `size` with its edges cut `cut` wide, each face flat.
    fn chamfered(size: f32, cut: f32) -> MeshData {
        let mut m = MeshData::default();
        let h = size * 0.5;
        let i = h - cut;
        let mut face = |p: &[[f32; 3]]| {
            let at = m.positions.len() as u32;
            let p: Vec<V3> = p.iter().map(|p| wide(*p)).collect();
            let (mut n, _) = unit(cross(sub(p[1], p[0]), sub(p[2], p[0]))).unwrap();
            let mut order: Vec<u32> = (0..p.len() as u32).collect();
            if dot(n, p[0]) < 0.0 {
                n = n.map(|v| -v);
                order.reverse();
            }
            for q in &p {
                m.positions.push(q.map(|v| v as f32));
                m.normals.push(n.map(|v| v as f32));
                m.colors.push([200, 200, 200, 255]);
            }
            for k in 1..order.len() - 1 {
                m.indices
                    .extend([at + order[0], at + order[k], at + order[k + 1]]);
            }
        };
        let on = |axis: usize, side: f32, a: f32, b: f32| {
            let mut p = [0.0; 3];
            p[axis] = side * h;
            p[(axis + 1) % 3] = a * i;
            p[(axis + 2) % 3] = b * i;
            p
        };
        for axis in 0..3 {
            for side in [-1.0, 1.0] {
                face(&[
                    on(axis, side, -1.0, -1.0),
                    on(axis, side, 1.0, -1.0),
                    on(axis, side, 1.0, 1.0),
                    on(axis, side, -1.0, 1.0),
                ]);
                for other in [-1.0, 1.0] {
                    // The edge between `axis` and the next one.
                    let next = (axis + 1) % 3;
                    face(&[
                        on(axis, side, other, -1.0),
                        on(axis, side, other, 1.0),
                        on(next, other, 1.0, side),
                        on(next, other, -1.0, side),
                    ]);
                }
            }
        }
        for x in [-1.0, 1.0] {
            for y in [-1.0, 1.0] {
                for z in [-1.0, 1.0] {
                    face(&[on(0, x, y, z), on(1, y, z, x), on(2, z, x, y)]);
                }
            }
        }
        m
    }

    fn corners(m: &MeshData) -> Vec<[V3; 3]> {
        m.indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| t.map(|i| wide(m.positions[i as usize])))
            .collect()
    }

    /// How far the surface of `a` gets from `b`'s: every triangle of `a` at
    /// `steps` x `steps` places, against every triangle of `b`. Nothing of
    /// the simplifier's own samples.
    fn farthest(a: &MeshData, b: &MeshData, steps: usize) -> f64 {
        let b = corners(b);
        let mut worst = 0.0f64;
        for t in corners(a) {
            for i in 0..=steps {
                for j in 0..=steps - i {
                    let (u, v) = (i as f64 / steps as f64, j as f64 / steps as f64);
                    let w = [1.0 - u - v, u, v];
                    let p = [0, 1, 2].map(|k| dot(w, [t[0][k], t[1][k], t[2][k]]));
                    let d = b.iter().fold(f64::INFINITY, |d, t| {
                        let w = nearest(p, *t);
                        let on = [0, 1, 2].map(|k| dot(w, [t[0][k], t[1][k], t[2][k]]));
                        d.min(len(sub(p, on)))
                    });
                    worst = worst.max(d);
                }
            }
        }
        worst
    }

    fn places(m: &MeshData, keep: impl Fn(&[f32; 3]) -> bool) -> BTreeSet<[u32; 3]> {
        m.positions
            .iter()
            .filter(|p| keep(p))
            .map(|p| p.map(f32::to_bits))
            .collect()
    }

    fn fnv(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
            (h ^ u64::from(*b)).wrapping_mul(0x100_0000_01b3)
        })
    }

    #[test]
    fn a_flat_wall_loses_its_inside_and_keeps_its_border() {
        let m = plain([8, 8], 0.0);
        let r = simplify(&m, &SimplifyOptions::with_error(0.005));
        // 32 border points: 30 triangles are the fewest that join them.
        assert_eq!((r.input_tris, r.output_tris), (128, 30));
        assert!(r.error < 1e-5, "{}", r.error);
        let border = |p: &[f32; 3]| p[0] == 0.0 || p[0] == 4.0 || p[1] == 0.0 || p[1] == 3.0;
        assert_eq!(places(&r.mesh, border), places(&m, border));
    }

    #[test]
    fn without_a_lock_a_flat_wall_is_two_triangles() {
        let m = plain([8, 8], 0.0);
        let o = SimplifyOptions {
            lock: LockMode::None,
            ..SimplifyOptions::with_error(0.005)
        };
        let r = simplify(&m, &o);
        assert_eq!(r.output_tris, 2);
        assert!(farthest(&m, &r.mesh, 4) < 1e-6);
    }

    /// A wall cut for the occlusion in its vertex colors is flat: by the
    /// distance alone every level of it is free, and it goes out like a lamp.
    #[test]
    fn a_flat_wall_keeps_the_points_its_shading_needs() {
        // Soot around the middle: the border alone can't tell it.
        let shade = |u: f32, v: f32| {
            let d = (u - 0.5).abs().max((v - 0.5).abs());
            let c = 90 + (d.min(0.4) * 300.0) as u8;
            [c, c, c, 255]
        };
        let m = wall([10, 10], 0.0, [4.0, 3.0], |_, _| 0.0, shade);
        let tight = simplify(&m, &SimplifyOptions::with_error(0.004));
        let loose = simplify(&m, &SimplifyOptions::with_error(0.2));
        assert!(tight.output_tris > loose.output_tris + 20);
        assert!(farthest(&m, &loose.mesh, 2) < 1e-6);
        // 4 mm is 4/255: every corner of the full wall keeps its color.
        for (p, c) in m.positions.iter().zip(&m.colors) {
            let near = corners(&tight.mesh)
                .iter()
                .zip(tight.mesh.indices.as_chunks::<3>().0)
                .map(|(t, i)| {
                    let w = nearest(wide(*p), *t);
                    let on = [0, 1, 2].map(|k| dot(w, [t[0][k], t[1][k], t[2][k]]));
                    let red = i.map(|i| f64::from(tight.mesh.colors[i as usize][0]));
                    (len(sub(wide(*p), on)), dot(w, red))
                })
                .fold((f64::INFINITY, 0.0), |a, b| if b.0 < a.0 { b } else { a });
            assert!((near.1 - f64::from(c[0])).abs() < 4.2, "{p:?}: {near:?}");
        }
    }

    #[test]
    fn a_level_stays_within_its_error_measured_from_outside() {
        for (name, m) in [
            ("ball", ball(1.0, 16, 32)),
            (
                "bumps",
                wall(
                    [24, 24],
                    0.0,
                    [4.0, 4.0],
                    |u, v| 0.06 * sin(u * 9.0) * sin(v * 7.0),
                    |_, _| [200, 180, 160, 255],
                ),
            ),
            ("box", chamfered(1.0, 0.04)),
        ] {
            let mut before = m.indices.len() / 3;
            for error in [0.01, 0.03, 0.09] {
                let r = simplify(&m, &SimplifyOptions::with_error(error));
                assert!(r.error <= error, "{name}: {} of {error}", r.error);
                assert!(r.output_tris <= before, "{name} at {error}");
                before = r.output_tris;
                let there = farthest(&m, &r.mesh, 6);
                let back = farthest(&r.mesh, &m, 6);
                println!(
                    "{name} {error}: {} -> {} tris, says {:.4}, measured {there:.4} / {back:.4}",
                    r.input_tris, r.output_tris, r.error
                );
                let limit = f64::from(error) * 1.25;
                assert!(there <= limit, "{name} {error}: {there}");
                assert!(back <= limit, "{name} {error}: {back}");
            }
            assert!(before < m.indices.len() / 6, "{name}: {before}");
        }
    }

    /// The order of sacrifice: the chamfers of a box go while its flat faces
    /// and its outline stay.
    #[test]
    fn a_chamfer_goes_before_the_outline() {
        let m = chamfered(1.0, 0.02);
        assert_eq!(m.indices.len() / 3, 44);
        let r = simplify(&m, &SimplifyOptions::with_error(0.04));
        assert_eq!(r.output_tris, 12, "a plain box is left");
        // Its corners are corners of the chamfered one.
        let all = places(&m, |_| true);
        assert!(places(&r.mesh, |_| true).is_subset(&all));
        assert!(farthest(&m, &r.mesh, 4) < 0.04);
    }

    #[test]
    fn two_kit_parts_at_different_levels_share_their_border() {
        // Bumps that reach the seam: an unlocked border would move there.
        let bump = |x0: f32| move |u: f32, v: f32| 0.05 * sin((x0 + u * 4.0) * 2.3) * sin(v * 8.0);
        let paint = |_: f32, _: f32| [200, 180, 160, 255];
        let a = wall([12, 12], 0.0, [4.0, 3.0], bump(0.0), paint);
        let b = wall([12, 12], 4.0, [4.0, 3.0], bump(4.0), paint);
        let seam = |p: &[f32; 3]| p[0] == 4.0;
        assert_eq!(places(&a, seam).len(), 13);
        let near = simplify(&a, &SimplifyOptions::with_error(0.004));
        let far = simplify(&b, &SimplifyOptions::with_error(0.08));
        assert!(far.output_tris * 2 < near.output_tris);
        assert_eq!(places(&near.mesh, seam), places(&a, seam));
        assert_eq!(places(&far.mesh, seam), places(&a, seam));
        // And the test sees a border that is not locked.
        let open = SimplifyOptions {
            lock: LockMode::Sockets,
            ..SimplifyOptions::with_error(0.08)
        };
        assert_ne!(places(&simplify(&b, &open).mesh, seam), places(&a, seam));
    }

    #[test]
    fn a_marker_holds_the_points_around_it() {
        let middle = |p: &[f32; 3]| p[0] == 2.0 && p[1] == 1.5;
        let mut m = plain([8, 8], 0.0);
        let free = simplify(&m, &SimplifyOptions::with_error(0.05));
        assert!(places(&free.mesh, middle).is_empty());
        m.markers.push(MarkerData {
            name: "lamp".into(),
            joint: None,
            local: [
                [1.0, 0.0, 0.0, 2.0],
                [0.0, 1.0, 0.0, 1.5],
                [0.0, 0.0, 1.0, 0.0],
            ],
        });
        let held = simplify(&m, &SimplifyOptions::with_error(0.05));
        assert_eq!(places(&held.mesh, middle).len(), 1);
        assert_eq!(held.mesh.markers, m.markers);
    }

    /// `_LOD`: 1 locks, a fraction takes that much of the error away, and
    /// less than 0 goes first.
    #[test]
    fn an_artists_mask_decides_what_stays() {
        let bumps = |u: f32, v: f32| 0.03 * sin(u * 20.0) * sin(v * 15.0);
        let mut m = wall([20, 20], 0.0, [4.0, 4.0], bumps, |_, _| [200; 4]);
        let left = |p: &[f32; 3]| p[0] > 0.5 && p[0] < 1.9 && p[1] > 0.1 && p[1] < 3.9;
        let count = |m: &MeshData| {
            let r = simplify(m, &SimplifyOptions::with_error(0.05));
            places(&r.mesh, left).len()
        };
        let whole = places(&m, left).len();
        let free = count(&m);
        let paint = |m: &mut MeshData, v: f32| {
            m.lod_priority = m
                .positions
                .iter()
                .map(|p| if left(p) { v } else { 0.0 })
                .collect();
        };
        paint(&mut m, 0.8);
        let guarded = count(&m);
        paint(&mut m, 1.0);
        let locked = count(&m);
        assert_eq!(locked, whole);
        assert!(
            free < guarded && guarded < whole,
            "{free} {guarded} {whole}"
        );
    }

    #[test]
    fn each_submesh_keeps_its_triangles_and_its_border() {
        let mut m = plain([8, 8], 0.0);
        let half = m.indices.len() as u32 / 2;
        let part = |first_index: u32, name: &str| SubmeshData {
            first_index,
            index_count: half,
            texture: None,
            material: first_index / half,
            name: Some(name.into()),
        };
        m.submeshes = vec![part(0, "low"), part(half, "high")];
        let r = simplify(&m, &SimplifyOptions::with_error(0.02));
        assert!(r.output_tris < r.input_tris / 2);
        let blob = r.mesh.encode().unwrap();
        assert_eq!(
            trino_core::Mesh::from_tmdl(&blob).unwrap().submesh_count(),
            2
        );
        for (i, s) in r.mesh.submeshes.iter().enumerate() {
            let a = s.first_index as usize;
            let of = &r.mesh.indices[a..a + s.index_count as usize];
            assert!(!of.is_empty());
            for v in of {
                let y = r.mesh.positions[*v as usize][1];
                assert!(if i == 0 { y <= 1.5 } else { y >= 1.5 }, "{i}: {y}");
            }
        }
    }

    /// A knob is smaller than the error and closed: no collapse takes it
    /// away. A bigger one stays.
    #[test]
    fn a_part_smaller_than_the_error_goes_whole() {
        let mut m = plain([2, 2], 0.0);
        m.uvs.clear();
        let knob = ball(0.01, 6, 8);
        let at = m.positions.len() as u32;
        m.positions.extend(
            knob.positions
                .iter()
                .map(|p| [p[0] + 1.3, p[1] + 1.0, p[2]]),
        );
        m.normals.extend(&knob.normals);
        m.colors.extend(&knob.colors);
        m.indices.extend(knob.indices.iter().map(|i| i + at));
        let on_wall = |r: &Simplified| r.mesh.positions.iter().all(|p| p[2] == 0.0);
        let far = simplify(&m, &SimplifyOptions::with_error(0.04));
        assert!(on_wall(&far));
        assert!(far.error > 0.019 && far.error < 0.036, "{}", far.error);
        assert!(!on_wall(&simplify(&m, &SimplifyOptions::with_error(0.015))));
    }

    #[test]
    fn a_rigid_joint_keeps_its_vertices() {
        let mut m = ball(0.5, 8, 12);
        let joint = |parent: i32| crate::model::JointData {
            parent,
            inverse_bind: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
            ],
            rest: crate::model::Trs::IDENTITY,
        };
        let upper: Vec<u8> = m.positions.iter().map(|p| u8::from(p[1] > 0.01)).collect();
        m.skeleton = Some(crate::model::SkeletonData {
            joints: vec![joint(-1), joint(0)],
            joint_of_vertex: upper,
            clips: Vec::new(),
        });
        let r = simplify(&m, &SimplifyOptions::with_error(0.1));
        assert!(r.output_tris < r.input_tris);
        let s = r.mesh.skeleton.as_ref().unwrap();
        for (p, j) in r.mesh.positions.iter().zip(&s.joint_of_vertex) {
            assert_eq!(*j, u8::from(p[1] > 0.01), "{p:?}");
        }
    }

    fn two_joints(of: Vec<u8>) -> Option<crate::model::SkeletonData> {
        let joint = |parent: i32| crate::model::JointData {
            parent,
            inverse_bind: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, 1.0, 0.0],
            ],
            rest: crate::model::Trs::IDENTITY,
        };
        Some(crate::model::SkeletonData {
            joints: vec![joint(-1), joint(0)],
            joint_of_vertex: of,
            clips: Vec::new(),
        })
    }

    /// An arm and a torso that meet in one line of places, each with its own
    /// vertices there: no triangle of a level has corners of both.
    #[test]
    fn a_rigid_seam_never_mixes_its_joints() {
        for torso_first in [false, true] {
            // Two roofs in one line. The point where their ridges meet may
            // only go along the ridge, to a point that is one roof's own.
            let roof = |x0| {
                let ridge = |_: f32, v: f32| if v == 0.5 { 0.2 } else { 0.0 };
                wall([2, 2], x0, [4.0, 3.0], ridge, |_, _| [200; 4])
            };
            let mut m = roof(if torso_first { 0.0 } else { 4.0 });
            let arm = roof(if torso_first { 4.0 } else { 0.0 });
            let at = m.positions.len() as u32;
            m.positions.extend(&arm.positions);
            m.normals.extend(&arm.normals);
            m.colors.extend(&arm.colors);
            m.indices.extend(arm.indices.iter().map(|i| i + at));
            // (One color and no texture: nothing but the joints parts them.)
            m.uvs.clear();
            let whole = simplify(&m, &SimplifyOptions::with_error(0.04));
            let middle = |p: &[f32; 3]| p[0] == 4.0 && p[1] == 1.5;
            assert!(
                places(&whole.mesh, middle).is_empty(),
                "without joints it goes"
            );
            m.skeleton = two_joints((0..2 * at).map(|v| u8::from(v >= at)).collect());
            let r = simplify(&m, &SimplifyOptions::with_error(0.04));
            assert_eq!(places(&r.mesh, middle).len(), 1);
            let of = &r.mesh.skeleton.as_ref().unwrap().joint_of_vertex;
            for t in r.mesh.indices.as_chunks::<3>().0 {
                let j = t.map(|v| of[v as usize]);
                assert!(j[0] == j[1] && j[1] == j[2], "{j:?}");
                // And it is the part's own joint.
                let x = t.map(|v| r.mesh.positions[v as usize][0]);
                let left = x.iter().sum::<f32>() / 3.0 < 4.0;
                assert_eq!(j[0] == 1, left != torso_first, "{x:?}");
            }
        }
    }

    /// Weights that change along a strip: each collapse slides them a
    /// little, and the sum stays under the error, which says it.
    #[test]
    fn a_skin_slides_no_further_than_the_error_says() {
        let n = 40usize;
        let mut m = wall([n, 2], 0.0, [2.0, 0.2], |_, _| 0.0, |_, _| [200; 4]);
        m.uvs.clear();
        let joint = vec![0; m.positions.len()];
        let weight = |x: f32| (x / 2.0 * 255.0).round() as u8;
        m.blend = m.positions.iter().map(|p| [1, weight(p[0])]).collect();
        m.skeleton = two_joints(joint);
        let error = 0.02;
        let r = simplify(&m, &SimplifyOptions::with_error(error));
        assert!(r.output_tris < r.input_tris);
        // From outside: at each vertex of the full mesh, the level's own
        // weight there against the one it had, over the way to the vertex it
        // was taken from. What a chain of collapses leaves is the longest
        // stretch without a vertex.
        let mut at: Vec<f32> = r.mesh.positions.iter().map(|p| p[0]).collect();
        at.sort_by(f32::total_cmp);
        let gap = at.windows(2).map(|w| w[1] - w[0]).fold(0.0, f32::max);
        // A weight that runs 0.5 per metre, half a stretch to either side.
        let slid = gap * 0.5 * 0.5 * gap * 0.5;
        assert!(
            slid <= r.error * 1.01,
            "{gap} m apart: {slid} > {}",
            r.error
        );
        assert!(r.error <= error * 1.001 && r.error > 0.0);
    }

    /// One pebble smaller than the error is no loss. A heap of them is.
    #[test]
    fn a_heap_of_small_parts_does_not_vanish() {
        let error = 0.05f32;
        let pebbles = |places: &[[f32; 3]]| {
            let mut m = plain([2, 2], 0.0);
            m.uvs.clear();
            for p in places {
                let one = ball(0.014, 4, 6);
                let at = m.positions.len() as u32;
                let moved = one.positions.iter();
                m.positions
                    .extend(moved.map(|q| [q[0] + p[0], q[1] + p[1], q[2] + p[2]]));
                m.normals.extend(&one.normals);
                m.colors.extend(&one.colors);
                m.indices.extend(one.indices.iter().map(|i| i + at));
            }
            m
        };
        let left = |places: &[[f32; 3]]| {
            let r = simplify(&pebbles(places), &SimplifyOptions::with_error(error));
            assert!(r.error <= error);
            let near = |p: &[f32; 3]| {
                let d = |q: &[f32; 3]| (0..3).map(|k| (p[k] - q[k]).powi(2)).sum::<f32>();
                r.mesh.positions.iter().any(|q| d(q).sqrt() < 0.0145)
            };
            places.iter().filter(|p| near(p)).count()
        };
        // A heap 30 cm wide, a stone every 3 cm.
        let mut heap = Vec::new();
        for i in 0..400usize {
            let (x, y, z) = (i % 10, i / 10 % 10, i / 100);
            let at = |k: usize| k as f32 * 0.03;
            heap.push([1.0 + at(x), 1.0 + at(y), 0.03 + at(z)]);
        }
        let stays = left(&heap);
        assert!(stays * 5 >= heap.len() * 4, "{stays} of {}", heap.len());
        // Nails a metre apart go.
        let nails = [[0.5, 0.5, 0.03], [1.5, 0.5, 0.03], [2.5, 0.5, 0.03]];
        assert_eq!(left(&nails), 0);
        // Scattered far apart, but the whole of what its material has.
        let mut m = pebbles(&nails);
        let wall = 8 * 3;
        let all = m.indices.len() as u32;
        m.submeshes = [(0, wall), (wall, all - wall)]
            .map(|(first_index, index_count)| SubmeshData {
                first_index,
                index_count,
                texture: None,
                material: first_index.min(1),
                name: None,
            })
            .to_vec();
        let r = simplify(&m, &SimplifyOptions::with_error(error));
        let off = r.mesh.positions.iter().filter(|p| p[2] > 0.0);
        let seen: BTreeSet<u32> = off.map(|p| p[0].round().to_bits()).collect();
        assert!(seen.len() >= 2, "{seen:?}");
    }

    /// A wall with two sides, a top and ends: no edge of it is open, and its
    /// outline where the next part starts is held by its socket's plane.
    #[test]
    fn a_thick_kit_part_keeps_its_outline_at_a_socket() {
        let thick = |x0: f32, sockets: bool| {
            let wave = |x: f32, y: f32| 0.05 * sin(x * 2.3) * sin(y * 8.0);
            let (nx, ny) = (12usize, 12usize);
            let mut m = MeshData::default();
            let mut quads = |at: &dyn Fn(f32, f32) -> [f32; 3], n: [f32; 3], sx: usize| {
                let base = m.positions.len() as u32;
                for iy in 0..=ny {
                    for ix in 0..=sx {
                        m.positions
                            .push(at(ix as f32 / sx as f32, iy as f32 / ny as f32));
                        m.normals.push(n);
                        m.colors.push([200, 180, 160, 255]);
                    }
                }
                let row = sx as u32 + 1;
                for iy in 0..ny as u32 {
                    for ix in 0..sx as u32 {
                        let a = base + iy * row + ix;
                        m.indices
                            .extend([a, a + 1, a + row + 1, a, a + row + 1, a + row]);
                    }
                }
            };
            let front = |x: f32, y: f32| 0.15 + wave(x, y);
            quads(
                &|u, v| [x0 + u * 4.0, v * 3.0, front(x0 + u * 4.0, v * 3.0)],
                [0.0, 0.0, 1.0],
                nx,
            );
            quads(
                &|u, v| [x0 + 4.0 - u * 4.0, v * 3.0, -0.15],
                [0.0, 0.0, -1.0],
                nx,
            );
            for (x, n) in [(x0, -1.0f32), (x0 + 4.0, 1.0)] {
                quads(
                    &|u, v| {
                        let u = if n < 0.0 { u } else { 1.0 - u };
                        [x, v * 3.0, if u > 0.5 { front(x, v * 3.0) } else { -0.15 }]
                    },
                    [n, 0.0, 0.0],
                    1,
                );
            }
            if sockets {
                for (x, n) in [(x0, -1.0f32), (x0 + 4.0, 1.0)] {
                    m.markers.push(MarkerData {
                        name: if n < 0.0 {
                            "snap.side"
                        } else {
                            "snap.side.001"
                        }
                        .into(),
                        joint: None,
                        // (Its +Z is the way it faces, along X.)
                        local: [[0.0, 0.0, n, x], [0.0, 1.0, 0.0, 1.5], [-n, 0.0, 0.0, 0.0]],
                    });
                }
            }
            m
        };
        let seam = |p: &[f32; 3]| p[0] == 4.0 && p[2] > 0.0;
        let all = places(&thick(0.0, true), seam);
        assert_eq!(all.len(), 13);
        let far = SimplifyOptions::with_error(0.08);
        let (left, right) = (thick(0.0, true), thick(4.0, true));
        let near = simplify(&left, &SimplifyOptions::with_error(0.004));
        let light = simplify(&right, &far);
        assert!(light.output_tris * 2 < near.output_tris);
        assert_eq!(places(&near.mesh, seam), all);
        assert_eq!(places(&light.mesh, seam), all);
        // One beside the end of its part holds nothing, and is told.
        assert!(loose_sockets(&left).is_empty());
        let mut beside = thick(0.0, true);
        beside.markers[1].local[0][3] += 0.004;
        beside.markers.push(MarkerData {
            name: "hinge".into(),
            joint: None,
            local: [
                [1.0, 0.0, 0.0, 9.0],
                [0.0, 1.0, 0.0, 9.0],
                [0.0, 0.0, 1.0, 9.0],
            ],
        });
        let loose = loose_sockets(&beside);
        assert_eq!(loose.len(), 1, "{loose:?}");
        assert!(loose[0].0 == "snap.side.001" && (loose[0].1 - 0.004).abs() < 1e-5);
        // A nail whose tip alone is in its plane ends nothing there.
        let first = beside.positions.len() as u32;
        for p in [[4.004, 9.0, 0.0], [3.9, 9.0, 0.0], [3.9, 9.1, 0.0]] {
            beside.positions.push(p);
            beside.normals.push([0.0, 0.0, 1.0]);
            beside.colors.push([200, 180, 160, 255]);
        }
        beside.indices.extend([first, first + 1, first + 2]);
        assert_eq!(loose_sockets(&beside), loose);
        // A floor tile that lies in its socket's plane; and a socket that faces
        // nowhere, which is another thing to say.
        let mut tile = wall(
            [2, 2],
            0.0,
            [1.0, 1.0],
            |_, _| 0.0,
            |_, _| [200, 180, 160, 255],
        );
        let snap = |z: f32| MarkerData {
            name: "snap.up".into(),
            joint: None,
            local: [
                [1.0, 0.0, 0.0, 0.0],
                [0.0, 1.0, 0.0, 0.0],
                [0.0, 0.0, z, 0.0],
            ],
        };
        tile.markers = vec![snap(1.0)];
        assert_eq!(loose_sockets(&tile), []);
        tile.markers = vec![snap(0.0)];
        assert_eq!(loose_sockets(&tile), [("snap.up".into(), f32::INFINITY)]);
        // Without a socket nothing says that another part starts there.
        assert_ne!(places(&simplify(&thick(4.0, false), &far).mesh, seam), all);
    }

    /// The bytes themselves, so that a compiler or a host that computes
    /// another level is seen: twice the same run on one machine shows
    /// nothing.
    #[test]
    fn a_level_is_the_same_bytes_on_every_host() {
        let bumps = |u: f32, v: f32| 0.05 * sin(u * 9.0) * sin(v * 7.0);
        let paint = |u: f32, v: f32| [(u * 200.0) as u8, 120, (v * 200.0) as u8, 255];
        let made = [
            ball(1.0, 16, 32),
            wall([20, 16], 0.0, [4.0, 3.0], bumps, paint),
            chamfered(1.0, 0.03),
        ]
        .map(|m| {
            [0.01, 0.04].map(|e| {
                let bytes = || simplify(&m, &SimplifyOptions::with_error(e)).mesh.encode();
                let one = bytes().unwrap();
                assert_eq!(one, bytes().unwrap());
                fnv(&one)
            })
        });
        assert_eq!(
            made,
            [
                [0x27e3_4c0e_fd64_cc6e, 0x87c4_080e_cc35_517e],
                [0x99d5_87fd_3aa9_6f05, 0x82ae_976b_9569_645e],
                [0xb03e_54d2_af7f_2d30, 0xb7ed_ca39_fa15_8e08],
            ],
            "{made:#018x?}"
        );
    }

    #[test]
    fn a_declaration_says_what_is_wrong() {
        let decl = |levels, error: &[f32]| LodGenDecl {
            levels,
            error: error.to_vec(),
            lock: LockMode::Borders,
        };
        assert_eq!(
            decl(Some(3), &[0.004, 0.012, 0.04]).errors().unwrap(),
            [0.004, 0.012, 0.04]
        );
        assert_eq!(decl(Some(2), &[]).errors().unwrap(), [0.004, 0.012]);
        assert_eq!(decl(None, &[0.1]).errors().unwrap(), [0.1]);
        for (bad, says) in [
            (decl(None, &[]), "give `levels`"),
            (decl(Some(2), &[0.1]), "`error` has 1"),
            (decl(Some(0), &[]), "0 levels"),
            (decl(Some(7), &[]), "7 levels"),
            (decl(None, &[0.02, 0.01]), "error 0.01 of level 2"),
            (decl(None, &[f32::NAN]), "level 1"),
            (decl(None, &[-0.1]), "level 1"),
        ] {
            let e = bad.errors().unwrap_err();
            assert!(e.contains(says), "{e}");
        }
    }
}
