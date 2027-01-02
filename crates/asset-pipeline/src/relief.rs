//! Relief that breaks the outline (issue #368, ADR 0124): a strip along the
//! sharp edges of a model, cut into small triangles and pushed in by the
//! height of the model's material. Mesh data, made by the bake: shadows,
//! ambient occlusion, picking and everything after it see it with no code of
//! their own.
//!
//! ```toml
//! [models.wall_corner]
//! file = "models/wall_corner.glb"
//! relief_edges = { material = "materials/stone", width = 0.25, divisions = 6, angle = 40 }
//! ```
//!
//! - **The height** is the material's `maps.height`, over the span the surface
//!   uses (`layers.relief_mm`, else `maps.relief_mm`), read by the model's
//!   own UVs: 1 is on the face, 0.5 half the span under it
//!   ([`trino_core::surface_set::below_face`]). The middle of a face is not
//!   moved (parallax draws it); the move fades in over the outer half of the
//!   strip.
//! - **Sharp** is a convex edge whose faces turn more than `angle` degrees,
//!   and under `lock = "sockets"` an open edge too. Under the default
//!   `lock = "borders"` open edges are a kit's joints and stay as they are,
//!   like the outline in the plane of a `snap.*` socket (`lods`'s rule).
//! - **No folds**: where an edge moves across a face, the face's vertices
//!   near it go with it, fading out, and an edge's own go back along it from
//!   the corners. A face never sinks more than 0.4 of the way to the model's
//!   other side. Where noisy heights would still turn a triangle's back, its
//!   points move less.
//! - **Welded**: one move per position, however many normals and UV seams
//!   meet there, so no face comes apart.
//! - **Levels of detail** are cut from the model without the strip.
//!
//! Everything is `f64` arithmetic and square roots in sorted order, so two
//! bakes give the same bytes on every machine.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::path::{Path, PathBuf};

use serde::Deserialize;
use trino_core::surface_set::below_face;

use crate::manifest::{PerPlatform, Platform, SpriteDecl};
use crate::model::MeshData;
use crate::simplify::{SOCKET, held_by_socket, marker_facing, marker_place};

type V3 = [f64; 3];

/// How near a sharp edge a point is on it, metres (the welding's step).
const ON: f64 = 1e-4;
/// The most times [`Strip::unfold`] goes over the triangles.
const ROUNDS: usize = 256;
type Edge = (u32, u32);

/// The most `divisions` may ask for.
pub const DIVISIONS_MAX: u8 = 16;
/// The widest strip, in metres.
pub const WIDTH_MAX: f32 = 5.0;
/// Past this many triangles the strip is a mistake, not a model.
const TRIANGLES_MAX: usize = 200_000;
/// What holds the solve of a corner still where its faces nearly agree.
const HOLD: f64 = 1e-4;
/// The most of the way to the model's other side a face sinks.
const THICK: f64 = 0.4;
/// A triangle that keeps less than this of its area, seen from its face, is
/// closing on a fold.
const FOLD: f64 = 0.05;

/// What stays where it is.
#[derive(Deserialize, Clone, Copy, Debug, Default, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum ReliefLock {
    /// Open edges and the outline in a socket's plane: a kit's joints.
    #[default]
    Borders,
    /// The sockets' alone: other open edges move (a broken wall, a card).
    Sockets,
}

impl ReliefLock {
    pub fn name(self) -> &'static str {
        match self {
            ReliefLock::Borders => "borders",
            ReliefLock::Sockets => "sockets",
        }
    }
}

fn width_default() -> f32 {
    0.2
}

fn divisions_default() -> PerPlatform<u8> {
    PerPlatform::All(4)
}

fn angle_default() -> f32 {
    40.0
}

/// `relief_edges` of a `[models.x]`.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ReliefEdgesDecl {
    /// The material whose height moves the strip (`materials/stone`).
    pub material: String,
    /// The strip's width, in metres.
    #[serde(default = "width_default")]
    pub width: f32,
    /// Cuts across the strip: a number (none on a console), or one per platform.
    /// 0 makes no strip.
    #[serde(default = "divisions_default")]
    pub divisions: PerPlatform<u8>,
    /// Edges whose faces turn more than this, in degrees, are sharp.
    #[serde(default = "angle_default")]
    pub angle: f32,
    #[serde(default)]
    pub lock: ReliefLock,
}

impl ReliefEdgesDecl {
    /// The strip's cuts on `platform`: none on a console (N64, 3DS) unless it
    /// is named, else the PC's where a platform is not.
    pub fn divisions_on(&self, platform: Platform) -> u8 {
        match (&self.divisions, platform) {
            (PerPlatform::All(_), Platform::N64 | Platform::N3ds) => 0,
            (PerPlatform::Each(_), Platform::N64 | Platform::N3ds) => {
                self.divisions.get(platform).unwrap_or_default()
            }
            _ => self
                .divisions
                .get(platform)
                .or_else(|| self.divisions.get(Platform::Pc))
                .unwrap_or_default(),
        }
    }

    /// What is out of range, if anything.
    pub fn errors(&self) -> Vec<String> {
        let mut out = Vec::new();
        if !self.material.starts_with("materials/") {
            out.push(format!(
                "relief_edges.material is `{}`: name a material file, such as `materials/stone`",
                self.material
            ));
        }
        if !(self.width > 0.0 && self.width <= WIDTH_MAX) {
            out.push(format!(
                "relief_edges.width is {}: give the strip's width in metres, above 0 and up to \
                 {WIDTH_MAX}",
                self.width
            ));
        }
        if !(1.0..=179.0).contains(&self.angle) {
            out.push(format!(
                "relief_edges.angle is {}: degrees between 1 and 179 (40 takes a box's corners)",
                self.angle
            ));
        }
        for key in self.divisions.unknown_keys() {
            out.push(format!(
                "relief_edges.divisions names `{key}`: pc, n64, 3ds or web"
            ));
        }
        for platform in Platform::ALL {
            let n = self.divisions_on(platform);
            if n > DIVISIONS_MAX {
                out.push(format!(
                    "relief_edges.divisions is {n} on {}: at most {DIVISIONS_MAX}",
                    platform.key()
                ));
            }
        }
        out
    }

    /// The value of the manifest's `relief_edges` key.
    pub fn to_toml(&self) -> String {
        let divisions = match &self.divisions {
            PerPlatform::All(n) => n.to_string(),
            PerPlatform::Each(map) => {
                let list = map.iter().map(|(k, v)| format!("{k} = {v}"));
                format!("{{ {} }}", list.collect::<Vec<_>>().join(", "))
            }
        };
        let mut out = format!(
            "{{ material = \"{}\", width = {}, divisions = {divisions}, angle = {}",
            self.material,
            crate::ao::num(self.width),
            crate::ao::num(self.angle),
        );
        if self.lock != ReliefLock::default() {
            out.push_str(&format!(", lock = \"{}\"", self.lock.name()));
        }
        out.push_str(" }");
        out
    }
}

/// What the material of a model's `relief_edges` gives the bake, read when
/// the manifest is.
#[derive(Clone, PartialEq)]
pub struct ReliefSource {
    assets: PathBuf,
    material: Result<MaterialHeight, String>,
}

/// (Without the folder: the same project baked from two places is the same
/// bake.)
impl std::fmt::Debug for ReliefSource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}", self.material)
    }
}

#[derive(Clone, Debug, PartialEq)]
struct MaterialHeight {
    /// The height sprite's master.
    file: String,
    /// White over black, in metres.
    span: f32,
    clamp: bool,
}

impl ReliefSource {
    /// Read `material` (`materials/stone`) under `assets`. What is wrong with
    /// it is said by the bake of the model, not of the whole manifest.
    pub fn read(assets: &Path, sprites: &BTreeMap<String, SpriteDecl>, material: &str) -> Self {
        ReliefSource {
            assets: assets.to_path_buf(),
            material: read_material(assets, sprites, material),
        }
    }

    /// The material file, relative to `assets/`.
    pub(crate) fn material_file(logical: &str) -> String {
        format!("{logical}.material.ron")
    }

    /// The files a bake on `platform` reads besides the model's, relative to
    /// `assets/`. `None`: they can't be told.
    pub(crate) fn inputs(&self, platform: Platform, logical: &str) -> Option<Vec<String>> {
        let mut out = vec![Self::material_file(logical)];
        if let Ok(m) = &self.material {
            out.extend(crate::record::chain(&self.assets, platform, &m.file)?);
        }
        Some(out)
    }

    fn height(&self, platform: Platform) -> Result<(PathBuf, f32, bool), String> {
        let m = self.material.clone()?;
        let path = crate::resolve_source(&self.assets, platform, &m.file)?;
        Ok((path, m.span, m.clamp))
    }
}

fn read_material(
    assets: &Path,
    sprites: &BTreeMap<String, SpriteDecl>,
    logical: &str,
) -> Result<MaterialHeight, String> {
    let file = assets.join(ReliefSource::material_file(logical));
    if !file.is_file() {
        return Err(format!(
            "relief_edges: there is no {} (`{logical}`)",
            file.display()
        ));
    }
    let def = trino_scene::MaterialDef::load(&file)?;
    let needs = |what: &str| {
        Err(format!(
            "relief_edges: {logical} {what}; give it a height, such as `maps: (height: \
             \"sprites/stone_h\", relief_mm: 40)`"
        ))
    };
    let Some(maps) = def.maps.as_ref().filter(|m| !m.height.is_empty()) else {
        return needs("has no maps.height");
    };
    let Some(surface) = def.surface() else {
        return needs("is a water, a liquid or a toon surface, which has no relief");
    };
    let span = surface.height_span();
    if span <= 0.0 {
        return needs("has no relief_mm, so its height stands out by nothing");
    }
    let name = maps.height.strip_prefix("sprites/").unwrap_or(&maps.height);
    let Some(sprite) = sprites.get(name) else {
        return Err(format!(
            "relief_edges: {logical} names the height `{}`, which is not in the manifest",
            maps.height
        ));
    };
    Ok(MaterialHeight {
        file: sprite.file.clone(),
        span,
        clamp: def.wrap == trino_scene::WrapDef::Clamp,
    })
}

impl crate::Manifest {
    /// Check every `relief_edges` and read its material, for a manifest that
    /// lies in `assets`.
    pub(crate) fn read_reliefs(&mut self, assets: &Path) -> Result<(), String> {
        for (name, decl) in &mut self.models {
            let Some(edges) = &decl.relief_edges else {
                continue;
            };
            if let Some(e) = edges.errors().first() {
                return Err(format!("model `{name}`: {e}"));
            }
            let source = ReliefSource::read(assets, &self.sprites, &edges.material);
            decl.relief_source = Some(source);
        }
        Ok(())
    }

    /// A model has a strip: its material is a bake input of the project.
    pub(crate) fn has_relief_edges(&self) -> bool {
        self.models.values().any(|d| d.relief_edges.is_some())
    }
}

/// The strip of one bake: a platform's cuts and its height.
#[derive(Clone, Debug, PartialEq)]
pub struct ReliefBake {
    pub width: f32,
    pub divisions: u8,
    pub angle: f32,
    pub lock: ReliefLock,
    /// Keep the faces' normals: where the surface is shaded per pixel (PC and
    /// Web), its maps tilt the light by this slope already.
    pub keep_normals: bool,
    /// The height's master, its span in metres and whether it clamps; or why
    /// there is none.
    pub height: Result<(PathBuf, f32, bool), String>,
}

impl ReliefBake {
    /// The strip of `decl` on `platform`; `None` where it asks for none.
    pub fn new(
        decl: &ReliefEdgesDecl,
        source: Option<&ReliefSource>,
        platform: Platform,
    ) -> Option<ReliefBake> {
        let divisions = decl.divisions_on(platform);
        if divisions == 0 {
            return None;
        }
        let height = match source {
            Some(s) => s.height(platform),
            None => Err("relief_edges: the manifest was not read from a project's folder".into()),
        };
        Some(ReliefBake {
            width: decl.width,
            divisions,
            angle: decl.angle,
            lock: decl.lock,
            keep_normals: matches!(platform, Platform::Pc | Platform::Web),
            height,
        })
    }

    /// How far the strip can be from the model without it, in metres.
    pub fn depth(&self) -> f32 {
        self.height.as_ref().map_or(0.0, |(_, span, _)| *span)
    }
}

/// A picture's red, read as the renderer reads a height: between texels,
/// tiling or held at its edges.
pub struct Heights {
    width: usize,
    height: usize,
    texels: Vec<u8>,
    clamp: bool,
}

impl Heights {
    pub fn new(width: usize, height: usize, texels: Vec<u8>, clamp: bool) -> Heights {
        assert!(width > 0 && height > 0 && texels.len() == width * height);
        Heights {
            width,
            height,
            texels,
            clamp,
        }
    }

    pub fn load(path: &Path, clamp: bool) -> Result<Heights, String> {
        let (w, h, rgba) = crate::bake::decode_png(path)?;
        if w == 0 || h == 0 {
            return Err(format!("{}: an empty picture", path.display()));
        }
        let red = rgba.as_chunks::<4>().0.iter().map(|p| p[0]).collect();
        Ok(Heights::new(w as usize, h as usize, red, clamp))
    }

    fn texel(&self, x: i64, y: i64) -> f64 {
        let wrap = |v: i64, n: usize| {
            if self.clamp {
                v.clamp(0, n as i64 - 1) as usize
            } else {
                v.rem_euclid(n as i64) as usize
            }
        };
        f64::from(self.texels[wrap(y, self.height) * self.width + wrap(x, self.width)]) / 255.0
    }

    /// The height at `uv`, 0..=1.
    pub fn at(&self, uv: [f32; 2]) -> f64 {
        let x = f64::from(uv[0]) * self.width as f64 - 0.5;
        let y = f64::from(uv[1]) * self.height as f64 - 0.5;
        // (A UV no picture is read at.)
        if !(x.abs() < 1e9 && y.abs() < 1e9) {
            return 1.0;
        }
        let (x0, y0) = (x.floor(), y.floor());
        let (fx, fy) = (x - x0, y - y0);
        let (x0, y0) = (x0 as i64, y0 as i64);
        let mix = |a: f64, b: f64, t: f64| a + (b - a) * t;
        mix(
            mix(self.texel(x0, y0), self.texel(x0 + 1, y0), fx),
            mix(self.texel(x0, y0 + 1), self.texel(x0 + 1, y0 + 1), fx),
            fy,
        )
    }
}

/// What is wrong with `bake`'s strip on a piece of a kit: a closed model
/// with no socket, whose ends move in.
pub fn grooves(mesh: &MeshData, bake: &ReliefBake) -> Option<&'static str> {
    let socket = mesh.markers.iter().any(|m| m.name.starts_with(SOCKET));
    if bake.lock != ReliefLock::Borders || socket {
        return None;
    }
    // Joined as the bake joins it: a corner on another face's side does not
    // leave the model open.
    let mut mesh = mesh.clone();
    let strip = Strip::joined(&mut mesh, bake);
    strip
        .edges
        .values()
        .all(|users| users.len() != 1)
        .then_some(
            "relief_edges: closed and with no `snap.*` socket, so its ends move in and two pieces \
         side by side leave a groove; put sockets on the ends that join",
        )
}

/// What the strip added.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ReliefStats {
    pub added_triangles: usize,
    pub moved_points: usize,
    /// The furthest a point moved, in metres.
    pub largest: f32,
}

/// Cut and move the strip of `bake` into `mesh`.
pub fn apply(mesh: &mut MeshData, bake: &ReliefBake) -> Result<ReliefStats, String> {
    let (path, span, clamp) = bake.height.clone()?;
    let heights = Heights::load(&path, clamp)?;
    relieve(mesh, bake, &heights, span)
}

/// [`apply`] with the height in hand.
pub fn relieve(
    mesh: &mut MeshData,
    bake: &ReliefBake,
    heights: &Heights,
    span: f32,
) -> Result<ReliefStats, String> {
    if mesh.uvs.len() != mesh.positions.len() {
        return Err(
            "relief_edges: the model has no UVs, which its height is read by: unwrap it".into(),
        );
    }
    let mut strip = Strip::new(mesh, bake)?;
    strip.cut()?;
    let stats = strip.push(heights, f64::from(span))?;
    strip.write();
    Ok(stats)
}

fn sub(a: V3, b: V3) -> V3 {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn scale(a: V3, s: f64) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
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

fn unit(a: V3) -> Option<V3> {
    let l = dot(a, a).sqrt();
    (l > 1e-12).then(|| scale(a, 1.0 / l))
}

fn edge(a: u32, b: u32) -> Edge {
    (a.min(b), a.max(b))
}

/// Where along `a b`, 0..=1, the point nearest `p` is.
fn along_segment(p: V3, a: V3, b: V3) -> f64 {
    let ab = sub(b, a);
    let len = dot(ab, ab);
    if len > 0.0 {
        (dot(sub(p, a), ab) / len).clamp(0.0, 1.0)
    } else {
        0.0
    }
}

/// The move at `u` of an edge, from its points in order.
fn moved_at(along: &[(f64, V3)], u: f64) -> Option<V3> {
    let i = along.partition_point(|x| x.0 < u);
    let (first, last) = (along.first()?, along.last()?);
    if i == 0 {
        return Some(first.1);
    }
    let Some(&(v, b)) = along.get(i) else {
        return Some(last.1);
    };
    let (w, a) = along[i - 1];
    let t = if v > w { (u - w) / (v - w) } else { 0.0 };
    Some(add(a, scale(sub(b, a), t)))
}

/// The distance squared from `p` to the segment `a b`.
fn to_segment(p: V3, a: V3, b: V3) -> f64 {
    let d = sub(sub(p, a), scale(sub(b, a), along_segment(p, a, b)));
    dot(d, d)
}

/// The distance squared between the segments `p q` and `a b`.
fn between_segments(p: V3, q: V3, a: V3, b: V3) -> f64 {
    let (d1, d2, r) = (sub(q, p), sub(b, a), sub(p, a));
    let (l1, l2, f) = (dot(d1, d1), dot(d2, d2), dot(d2, r));
    if l1 <= 0.0 {
        return to_segment(p, a, b);
    }
    if l2 <= 0.0 {
        return to_segment(a, p, q);
    }
    let (c, m) = (dot(d1, r), dot(d1, d2));
    let den = l1 * l2 - m * m;
    let mut s = if den > 0.0 {
        ((m * f - c * l2) / den).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let mut t = (m * s + f) / l2;
    if !(0.0..=1.0).contains(&t) {
        t = t.clamp(0.0, 1.0);
        s = ((m * t - c) / l1).clamp(0.0, 1.0);
    }
    let d = sub(add(p, scale(d1, s)), add(a, scale(d2, t)));
    dot(d, d)
}

/// The distance squared from `p` to the triangle `a b c`.
fn to_triangle(p: V3, a: V3, b: V3, c: V3) -> f64 {
    let sides = to_segment(p, a, b)
        .min(to_segment(p, b, c))
        .min(to_segment(p, c, a));
    let Some(n) = unit(cross(sub(b, a), sub(c, a))) else {
        return sides;
    };
    let h = dot(sub(p, a), n);
    let on = sub(p, scale(n, h));
    let inside = [(a, b), (b, c), (c, a)]
        .iter()
        .all(|&(x, y)| dot(cross(sub(y, x), sub(on, x)), n) >= 0.0);
    if inside { h * h } else { sides }
}

/// A sharp edge as it was, and the box around the strip along it.
struct Sharp {
    a: V3,
    b: V3,
    min: V3,
    max: V3,
    /// The faces it sharpens (an open edge's one face, twice).
    faces: [V3; 2],
}

#[derive(Clone, Copy)]
struct Tri {
    /// Its vertices (wedges).
    w: [u32; 3],
    /// Its submesh.
    sub: u32,
    /// Its face before anything moved.
    normal: V3,
    alive: bool,
}

struct Strip<'a> {
    mesh: &'a mut MeshData,
    /// Welded positions.
    points: Vec<V3>,
    /// Each vertex's point.
    of: Vec<u32>,
    tris: Vec<Tri>,
    /// The triangles of each edge, by points. (A triangle without area has
    /// none.)
    edges: BTreeMap<Edge, Vec<u32>>,
    locked_edges: BTreeSet<Edge>,
    locked: Vec<bool>,
    sharp: Vec<Sharp>,
    /// The model before it is cut, each triangle and the way it looks: what
    /// a face may sink towards.
    shell: Vec<([V3; 3], V3)>,
    /// How far each point moved.
    moved: Vec<V3>,
    /// What of its way each point took: 1 on the strip's outer half, fading
    /// to 0 where it ends, and 0 where it is locked.
    share: Vec<f64>,
    before: usize,
    width: f64,
    cell: f64,
    /// The cosine of `angle`.
    turn: f64,
    keep_normals: bool,
}

impl<'a> Strip<'a> {
    fn new(mesh: &'a mut MeshData, bake: &ReliefBake) -> Result<Strip<'a>, String> {
        let mut strip = Strip::joined(mesh, bake);
        strip.lock(bake.lock);
        strip.find_sharp(bake.lock)?;
        Ok(strip)
    }

    /// `mesh` welded by distance (corners within [`ON`] of each other are one
    /// point), its faces sharing their edges.
    fn joined(mesh: &'a mut MeshData, bake: &ReliefBake) -> Strip<'a> {
        // The points by the cell of `ON` they are in: a corner within `ON` of
        // one is in its cell or a neighbor's.
        let mut cells: BTreeMap<[i64; 3], Vec<u32>> = BTreeMap::new();
        let mut points: Vec<V3> = Vec::new();
        let mut of = Vec::with_capacity(mesh.positions.len());
        for p in &mesh.positions {
            let p = p.map(f64::from);
            let key = p.map(|c| (c / ON).round() as i64);
            let near = (0..27).find_map(|k| {
                let by = [k % 3 - 1, k / 3 % 3 - 1, k / 9 - 1];
                let users = cells.get(&[key[0] + by[0], key[1] + by[1], key[2] + by[2]])?;
                users.iter().copied().find(|&q| {
                    let d = sub(points[q as usize], p);
                    dot(d, d) < ON * ON
                })
            });
            of.push(near.unwrap_or_else(|| {
                points.push(p);
                let point = points.len() as u32 - 1;
                cells.entry(key).or_default().push(point);
                point
            }));
        }
        let ranges: Vec<(usize, usize)> = if mesh.submeshes.is_empty() {
            vec![(0, mesh.indices.len())]
        } else {
            mesh.submeshes
                .iter()
                .map(|r| (r.first_index as usize, r.index_count as usize))
                .collect()
        };
        let mut tris = Vec::with_capacity(mesh.indices.len() / 3);
        let mut edges: BTreeMap<Edge, Vec<u32>> = BTreeMap::new();
        for (sub_index, (first, count)) in ranges.into_iter().enumerate() {
            for t in mesh.indices[first..first + count].as_chunks::<3>().0 {
                let p = t.map(|i| of[i as usize]);
                let [a, b, c] = p.map(|i| points[i as usize]);
                let normal = unit(cross(sub(b, a), sub(c, a)));
                if normal.is_some() && p[0] != p[1] && p[1] != p[2] && p[2] != p[0] {
                    for k in 0..3 {
                        edges
                            .entry(edge(p[k], p[(k + 1) % 3]))
                            .or_default()
                            .push(tris.len() as u32);
                    }
                }
                tris.push(Tri {
                    w: *t,
                    sub: sub_index as u32,
                    normal: normal.unwrap_or_default(),
                    alive: true,
                });
            }
        }
        let n = points.len();
        let shell = tris
            .iter()
            .filter(|t| t.normal != [0.0; 3])
            .map(|t| (t.w.map(|w| points[of[w as usize] as usize]), t.normal))
            .collect();
        let mut strip = Strip {
            shell,
            before: tris.len(),
            points,
            of,
            tris,
            edges,
            locked_edges: BTreeSet::new(),
            locked: vec![false; n],
            sharp: Vec::new(),
            moved: Vec::new(),
            share: Vec::new(),
            width: f64::from(bake.width),
            cell: f64::from(bake.width) / f64::from(bake.divisions.max(1)),
            turn: f64::from(trino_core::math3d::cos(bake.angle.to_radians())),
            keep_normals: bake.keep_normals,
            mesh,
        };
        strip.join();
        strip
    }

    /// A corner on another face's side (kit art has them): cut that side
    /// there, so the two faces share their edges and neither is read as a
    /// border.
    fn join(&mut self) {
        let open: Vec<Edge> = self
            .edges
            .iter()
            .filter(|(_, users)| users.len() == 1)
            .map(|(&e, _)| e)
            .collect();
        let ends: BTreeSet<u32> = open.iter().flat_map(|&(a, b)| [a, b]).collect();
        let mut queue = VecDeque::new();
        for (a, b) in open {
            let (from, to) = (self.points[a as usize], self.points[b as usize]);
            let mut on: Vec<(f64, u32)> = ends
                .iter()
                .filter(|&&p| p != a && p != b)
                .filter(|&&p| to_segment(self.points[p as usize], from, to) < ON * ON)
                .map(|&p| (along_segment(self.points[p as usize], from, to), p))
                .filter(|&(t, _)| t > 0.0 && t < 1.0)
                .collect();
            on.sort_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
            let (mut start, mut done) = (a, 0.0);
            for (t, p) in on {
                // The share of what is left of the side.
                let t_left = (t - done) / (1.0 - done);
                self.split(edge(start, b), (p, start, t_left), &mut queue);
                (start, done) = (p, t);
            }
        }
    }

    /// The joints of a kit: what is in the outline of a socket's plane, and
    /// under [`ReliefLock::Borders`] every open edge.
    fn lock(&mut self, lock: ReliefLock) {
        let mut locked = BTreeSet::new();
        for m in &self.mesh.markers {
            if !m.name.starts_with(SOCKET) {
                continue;
            }
            let (Some(at), Some(n)) = (marker_place(self.mesh, m), marker_facing(self.mesh, m))
            else {
                continue;
            };
            // What the levels of detail hold there, the strip holds too.
            for t in &self.tris {
                let p = t.w.map(|w| self.of[w as usize]);
                let held = held_by_socket(p.map(|p| self.points[p as usize]), at, n);
                for k in 0..3 {
                    let next = (k + 1) % 3;
                    if held[k] {
                        self.locked[p[k] as usize] = true;
                    }
                    if held[k] && held[next] {
                        locked.insert(edge(p[k], p[next]));
                    }
                }
            }
        }
        for (&e, users) in &self.edges {
            let open = users.len() == 1 && lock == ReliefLock::Borders;
            // (Three faces on an edge: no surface to follow.)
            if open || users.len() > 2 {
                locked.insert(e);
            }
        }
        for &(a, b) in &locked {
            self.locked[a as usize] = true;
            self.locked[b as usize] = true;
        }
        self.locked_edges = locked;
    }

    fn find_sharp(&mut self, lock: ReliefLock) -> Result<(), String> {
        for (&(a, b), users) in &self.edges {
            if self.locked_edges.contains(&(a, b)) {
                continue;
            }
            let sharp = match users.as_slice() {
                [_] => lock == ReliefLock::Sockets,
                [one, two] => {
                    let (t1, t2) = (self.tris[*one as usize], self.tris[*two as usize]);
                    let far =
                        t2.w.iter()
                            .map(|&w| self.of[w as usize])
                            .find(|&p| p != a && p != b);
                    // Convex: the other face falls away behind this one.
                    let convex = far.is_some_and(|p| {
                        let d = sub(self.points[p as usize], self.points[a as usize]);
                        dot(d, t1.normal) < -1e-6
                    });
                    convex && dot(t1.normal, t2.normal) < self.turn
                }
                _ => false,
            };
            if let (true, Some(&first), Some(&last)) = (sharp, users.first(), users.last()) {
                let faces = [first, last].map(|t| self.tris[t as usize].normal);
                let (a, b) = (self.points[a as usize], self.points[b as usize]);
                let w = self.width;
                self.sharp.push(Sharp {
                    faces,
                    a,
                    b,
                    min: [0, 1, 2].map(|k| a[k].min(b[k]) - w),
                    max: [0, 1, 2].map(|k| a[k].max(b[k]) + w),
                });
            }
        }
        if self.sharp.is_empty() {
            let why = match lock {
                ReliefLock::Borders => {
                    "open edges and sockets stay (lock = \"sockets\" lets open edges move)"
                }
                ReliefLock::Sockets => "sockets stay",
            };
            return Err(format!(
                "relief_edges: no edge to break: no convex edge turns more than `angle`, and \
                 {why}; lower the angle or take relief_edges out"
            ));
        }
        Ok(())
    }

    fn corners(&self, t: u32) -> [u32; 3] {
        self.tris[t as usize].w.map(|w| self.of[w as usize])
    }

    /// A triangle's longest edge, ties broken by name, and its length
    /// squared; `None` without area.
    fn longest(&self, t: u32) -> Option<(f64, Edge)> {
        let p = self.corners(t);
        if p[0] == p[1] || p[1] == p[2] || p[2] == p[0] || self.tris[t as usize].normal == [0.0; 3]
        {
            return None;
        }
        let of = |k: usize| {
            let (a, b) = (p[k], p[(k + 1) % 3]);
            let d = sub(self.points[a as usize], self.points[b as usize]);
            (dot(d, d), edge(a, b))
        };
        let longer = |x: (f64, Edge), y: (f64, Edge)| {
            if y.0.total_cmp(&x.0).then(y.1.cmp(&x.1)).is_gt() {
                y
            } else {
                x
            }
        };
        Some(longer(longer(of(0), of(1)), of(2)))
    }

    /// Too long an edge, within the strip: longer than the diagonal of a cell,
    /// so a face cuts to right triangles a cell on their short sides.
    fn needs(&self, t: u32) -> bool {
        let Some((len, _)) = self.longest(t) else {
            return false;
        };
        if len <= 2.0 * self.cell * self.cell * 1.002 {
            return false;
        }
        let [a, b, c] = self.corners(t).map(|p| self.points[p as usize]);
        let min = [0, 1, 2].map(|k| a[k].min(b[k]).min(c[k]));
        let max = [0, 1, 2].map(|k| a[k].max(b[k]).max(c[k]));
        // (Short of the width: what is a strip's width away is not in it.)
        let reach = self.width * self.width * 0.998;
        self.sharp.iter().any(|s| {
            (0..3).all(|k| min[k] <= s.max[k] && max[k] >= s.min[k])
                && (between_segments(s.a, s.b, a, b) < reach
                    || between_segments(s.a, s.b, b, c) < reach
                    || between_segments(s.a, s.b, c, a) < reach
                    || to_triangle(s.a, a, b, c) < reach
                    || to_triangle(s.b, a, b, c) < reach)
        })
    }

    /// Bisect the triangles of the strip by their longest edges, the
    /// neighbor's first when it is longer, so no point is left on an edge.
    fn cut(&mut self) -> Result<(), String> {
        let mut queue: VecDeque<u32> = (0..self.tris.len() as u32).collect();
        while let Some(t) = queue.pop_front() {
            while self.tris[t as usize].alive && self.needs(t) {
                let mut at = t;
                let e = loop {
                    let Some((_, e)) = self.longest(at) else {
                        return Err("relief_edges: a triangle without area in the strip".into());
                    };
                    let next = self.edges.get(&e).and_then(|users| {
                        users
                            .iter()
                            .copied()
                            .find(|&o| o != at && self.longest(o).is_some_and(|l| l.1 != e))
                    });
                    match next {
                        Some(o) => at = o,
                        None => break e,
                    }
                };
                let m = self.halve(e);
                self.split(e, (m, e.0, 0.5), &mut queue);
                if self.tris.len() > TRIANGLES_MAX * 2 {
                    return Err(format!(
                        "relief_edges: over {TRIANGLES_MAX} triangles: lower divisions or width"
                    ));
                }
            }
        }
        Ok(())
    }

    /// The point halfway along `a b`, made.
    fn halve(&mut self, (a, b): Edge) -> u32 {
        let mid = scale(add(self.points[a as usize], self.points[b as usize]), 0.5);
        self.points.push(mid);
        self.points.len() as u32 - 1
    }

    /// Cut the triangles of `a b` at point `m`, `along` of the way from
    /// `start`, one of its ends.
    fn split(
        &mut self,
        (a, b): Edge,
        (m, start, along): (u32, u32, f64),
        queue: &mut VecDeque<u32>,
    ) {
        let users = self.edges.remove(&(a, b)).unwrap_or_default();
        let locked = self.locked_edges.remove(&(a, b));
        if locked {
            self.locked_edges.insert(edge(a, m));
            self.locked_edges.insert(edge(m, b));
        }
        if m as usize == self.locked.len() {
            self.locked.push(locked);
        }
        // One new vertex for each pair of vertices the edge had: a seam keeps
        // two.
        let mut mids: BTreeMap<Edge, u32> = BTreeMap::new();
        for t in users {
            let tri = self.tris[t as usize];
            let p = self.corners(t);
            for k in 0..3 {
                let e = edge(p[k], p[(k + 1) % 3]);
                if let Some(list) = self.edges.get_mut(&e) {
                    list.retain(|&o| o != t);
                }
            }
            self.tris[t as usize].alive = false;
            let Some(k) = (0..3).find(|&k| edge(p[k], p[(k + 1) % 3]) == (a, b)) else {
                continue;
            };
            let (x, y, z) = (tri.w[k], tri.w[(k + 1) % 3], tri.w[(k + 2) % 3]);
            let mw = *mids.entry(edge(x, y)).or_insert_with(|| {
                let w = self.of.len() as u32;
                self.of.push(m);
                let from_x = if self.of[x as usize] == start {
                    along
                } else {
                    1.0 - along
                };
                between(self.mesh, x as usize, y as usize, from_x as f32);
                w
            });
            for w in [[x, mw, z], [mw, y, z]] {
                let new = self.tris.len() as u32;
                self.tris.push(Tri { w, ..tri });
                let p = self.corners(new);
                for k in 0..3 {
                    let e = edge(p[k], p[(k + 1) % 3]);
                    self.edges.entry(e).or_default().push(new);
                }
                queue.push_back(new);
            }
        }
    }

    /// Move every point of the strip in by the height under it.
    fn push(&mut self, heights: &Heights, span: f64) -> Result<ReliefStats, String> {
        let mut around: Vec<Vec<u32>> = vec![Vec::new(); self.points.len()];
        for (t, tri) in self.tris.iter().enumerate() {
            if tri.alive && tri.normal != [0.0; 3] {
                for w in tri.w {
                    around[self.of[w as usize] as usize].push(t as u32);
                }
            }
        }
        let mut moved = vec![[0.0; 3]; self.points.len()];
        self.share = vec![0.0; self.points.len()];
        let mut stats = ReliefStats {
            added_triangles: self.tris.iter().filter(|t| t.alive).count() - self.before,
            moved_points: 0,
            largest: 0.0,
        };
        for (p, tris) in around.iter().enumerate() {
            if self.locked[p] || tris.is_empty() {
                continue;
            }
            let near = self
                .sharp
                .iter()
                .map(|s| to_segment(self.points[p], s.a, s.b))
                .fold(f64::INFINITY, f64::min)
                .sqrt();
            // All of it on the outer half of the strip, fading to none at its
            // inner edge.
            let x = ((near / self.width - 0.5) * 2.0).clamp(0.0, 1.0);
            let share = 1.0 - x * x * (3.0 - 2.0 * x);
            if share <= 0.0 {
                continue;
            }
            // The faces here, by the way they look: each asks to sink by the
            // height under it.
            let mut faces: Vec<Face> = Vec::new();
            for &t in tris {
                let tri = &self.tris[t as usize];
                let face = self.face_of(&mut faces, tri.normal);
                for w in tri.w {
                    if self.of[w as usize] as usize != p {
                        continue;
                    }
                    let h = heights.at(self.mesh.uvs[w as usize]);
                    let down = below_face(h as f32, span as f32);
                    let f = &mut faces[face];
                    f.down += f64::from(down);
                    f.count += 1.0;
                }
            }
            // One move for them all: as close as it gets to each face sunk by
            // its own.
            let mut m = [[HOLD, 0.0, 0.0], [0.0, HOLD, 0.0], [0.0, 0.0, HOLD]];
            let mut want = [0.0; 3];
            // What the heights ask here, and what the model's depth lets it.
            let (mut asked, mut held) = (0.0, 0.0);
            for f in &faces {
                // Never most of the way to the face behind it.
                let full = f.down / f.count;
                let sink = full.min(THICK * self.behind(p, f.look));
                asked += full;
                held += sink;
                let sink = sink * share;
                for r in 0..3 {
                    for c in 0..3 {
                        m[r][c] += f.look[r] * f.look[c];
                    }
                    want[r] -= f.look[r] * sink;
                }
            }
            let det = dot(m[0], cross(m[1], m[2]));
            if det.abs() < 1e-12 {
                continue;
            }
            let (x, y, z) = (cross(m[1], m[2]), cross(m[2], m[0]), cross(m[0], m[1]));
            let mut v = [0, 1, 2].map(|k| (x[k] * want[0] + y[k] * want[1] + z[k] * want[2]) / det);
            // (A blade's two faces would meet far inside it.)
            let len = dot(v, v).sqrt();
            let mut took = if asked > 0.0 { held / asked } else { 1.0 };
            if len > 2.0 * span {
                v = scale(v, 2.0 * span / len);
                took *= 2.0 * span / len;
            }
            if dot(v, v) > 1e-14 {
                moved[p] = v;
            } else if asked > 0.0 {
                took = 0.0;
            }
            // The march is left what this point does not move by.
            self.share[p] = share * took;
        }
        self.squeeze(&mut moved, &around, span);
        let mut share = std::mem::take(&mut self.share);
        self.unfold(&mut moved, &mut share)?;
        self.share = share;
        stats.moved_points = moved.iter().filter(|m| **m != [0.0; 3]).count();
        stats.largest = moved.iter().map(|&m| dot(m, m)).fold(0.0, f64::max).sqrt() as f32;
        self.moved = moved;
        Ok(stats)
    }

    /// How far behind point `p` the model's other side is, looking against
    /// `look`; infinite where there is none.
    fn behind(&self, p: usize, look: V3) -> f64 {
        let from = self.points[p];
        let into = scale(look, -1.0);
        let mut near = f64::INFINITY;
        for &([a, b, c], normal) in &self.shell {
            if dot(normal, look) > -0.5 {
                continue;
            }
            let (e1, e2) = (sub(b, a), sub(c, a));
            let side = cross(into, e2);
            let det = dot(e1, side);
            if det.abs() < 1e-12 {
                continue;
            }
            let t = sub(from, a);
            let u = dot(t, side) / det;
            let q = cross(t, e1);
            let v = dot(into, q) / det;
            let far = dot(e2, q) / det;
            if u >= -1e-6 && v >= -1e-6 && u + v <= 1.0 + 2e-6 && far > ON && far < near {
                near = far;
            }
        }
        near
    }

    /// How the points on each sharp edge moved, in order along it.
    fn edge_moves(&self, moved: &[V3]) -> Vec<Vec<(f64, V3)>> {
        self.sharp
            .iter()
            .map(|s| {
                let mut list: Vec<(f64, V3)> = (0..self.points.len())
                    .filter(|&p| to_segment(self.points[p], s.a, s.b) < ON * ON)
                    .map(|p| (along_segment(self.points[p], s.a, s.b), moved[p]))
                    .collect();
                list.sort_by(|x, y| x.0.total_cmp(&y.0));
                list
            })
            .collect()
    }

    /// Pull the vertices near a sharp edge back as far as it moved along the
    /// surface they are on, fading out, so no triangle passes another: first
    /// those of an edge, back along it from its corners, then those of a
    /// face, back across it from its edges.
    fn squeeze(&self, moved: &mut [V3], around: &[Vec<u32>], span: f64) {
        // (Over three spans a vertex never passes the one before it.)
        let reach = (self.width * 0.5).max(3.0 * span);
        // The ways each point looks.
        let looks: Vec<Vec<V3>> = around
            .iter()
            .map(|tris| {
                let mut faces = Vec::new();
                for &t in tris {
                    self.face_of(&mut faces, self.tris[t as usize].normal);
                }
                faces.iter().map(|f| f.look).collect()
            })
            .collect();
        for ways in [2, 1] {
            let along = self.edge_moves(moved);
            for p in 0..self.points.len() {
                if self.locked[p] || looks[p].len() != ways {
                    continue;
                }
                // Along an edge a point can go only along it.
                let line = match looks[p].as_slice() {
                    [one, two] => match unit(cross(*one, *two)) {
                        Some(l) => Some(l),
                        None => continue,
                    },
                    _ => None,
                };
                let at = self.points[p];
                // What each edge near asks for, how far it is and which way.
                let mut near: Vec<(V3, f64, V3)> = Vec::new();
                for (s, along) in self.sharp.iter().zip(&along) {
                    let u = along_segment(at, s.a, s.b);
                    let to = sub(add(s.a, scale(sub(s.b, s.a), u)), at);
                    let far = dot(to, to).sqrt();
                    if far < ON || far >= reach {
                        continue;
                    }
                    // An edge of a face the point is on, and in its plane.
                    let Some(&n) = looks[p].iter().find(|&&n| {
                        s.faces.iter().any(|&f| dot(f, n) >= self.turn)
                            && dot(to, n).abs() < 0.5 * far
                    }) else {
                        continue;
                    };
                    let (Some(m), Some(run)) = (moved_at(along, u), unit(sub(s.b, s.a))) else {
                        continue;
                    };
                    // How the edge moved across itself. Along itself its
                    // points gave way to the edges that meet it, which ask
                    // here themselves.
                    let m = sub(m, scale(run, dot(m, run)));
                    let flat = match line {
                        Some(l) => scale(l, dot(m, l)),
                        None => sub(m, scale(n, dot(m, n))),
                    };
                    near.push((flat, far, scale(to, 1.0 / far)));
                }
                // Fading out over the reach, or up to an edge across from it.
                let mut pulls: Vec<V3> = near
                    .iter()
                    .map(|&(flat, far, to)| {
                        let gap = near
                            .iter()
                            .filter(|o| dot(o.2, to) < -0.5)
                            .map(|o| far + o.1)
                            .fold(reach, f64::min);
                        scale(flat, (1.0 - far / gap).max(0.0))
                    })
                    .collect();
                // The largest, and of the others what it doesn't already say:
                // the pieces of one edge pull once, two edges of a corner or
                // of the two sides of a face both.
                pulls.sort_by(|a, b| dot(*b, *b).total_cmp(&dot(*a, *a)));
                let mut taken: Vec<V3> = Vec::new();
                for pull in pulls {
                    let rest = taken
                        .iter()
                        .fold(pull, |v, &d| sub(v, scale(d, dot(v, d).max(0.0))));
                    if let Some(d) = unit(rest).filter(|_| dot(rest, rest) > ON * ON) {
                        moved[p] = add(moved[p], rest);
                        taken.push(d);
                    }
                }
            }
        }
    }

    /// What two noisy edges of a corner can still fold: move the points of a
    /// triangle that turned its back, or nearly closed, half as far, then not
    /// at all, until none is left. A sliver that faced backwards before
    /// anything moved is left as it is. A move taken back takes its `share`
    /// of the relief with it: the march draws it.
    fn unfold(&self, moved: &mut [V3], share: &mut [f64]) -> Result<(), String> {
        let mut bad = vec![false; moved.len()];
        for round in 0..ROUNDS {
            for t in self.tris.iter().filter(|t| t.alive && t.normal != [0.0; 3]) {
                let p = t.w.map(|w| self.of[w as usize] as usize);
                let [a, b, c] = p.map(|p| self.points[p]);
                let [x, y, z] = p.map(|p| add(self.points[p], moved[p]));
                let was = dot(cross(sub(b, a), sub(c, a)), t.normal);
                if was > 0.0 && dot(cross(sub(y, x), sub(z, x)), t.normal) < FOLD * was {
                    p.iter().for_each(|&p| bad[p] = true);
                }
            }
            if !bad.contains(&true) {
                return Ok(());
            }
            let keep = if round < 4 { 0.5 } else { 0.0 };
            for ((m, s), bad) in moved.iter_mut().zip(share.iter_mut()).zip(&mut bad) {
                if std::mem::take(bad) {
                    *m = scale(*m, keep);
                    *s *= keep;
                }
            }
        }
        Err(
            "relief_edges: its triangles still fold after the moves were taken back: weld the \
             model's corners, or lower width or relief_mm"
                .into(),
        )
    }

    /// The face of `faces` that looks as `normal` does, made if none.
    fn face_of(&self, faces: &mut Vec<Face>, normal: V3) -> usize {
        match faces.iter().position(|f| dot(f.look, normal) >= self.turn) {
            Some(i) => i,
            None => {
                faces.push(Face {
                    look: normal,
                    down: 0.0,
                    count: 0.0,
                });
                faces.len() - 1
            }
        }
    }

    /// The positions, normals and indices back into the mesh.
    fn write(&mut self) {
        let at = |strip: &Self, w: u32| {
            let p = strip.of[w as usize] as usize;
            add(strip.points[p], strip.moved[p])
        };
        if !self.keep_normals {
            self.bend_normals();
        }
        let original = self.mesh.positions.len();
        for w in 0..self.of.len() as u32 {
            let p = self.of[w as usize] as usize;
            let new = w as usize >= original;
            if new || self.moved[p] != [0.0; 3] {
                let v = at(self, w);
                let v = v.map(|c| c as f32);
                if new {
                    self.mesh.positions.push(v);
                } else {
                    self.mesh.positions[w as usize] = v;
                }
            }
        }
        let subs = self.mesh.submeshes.len().max(1);
        let mut indices = Vec::new();
        for s in 0..subs {
            let first = indices.len();
            for t in self.tris.iter().filter(|t| t.alive && t.sub as usize == s) {
                indices.extend_from_slice(&t.w);
            }
            if let Some(r) = self.mesh.submeshes.get_mut(s) {
                r.first_index = first as u32;
                r.index_count = (indices.len() - first) as u32;
            }
        }
        self.mesh.indices = indices;
        self.weigh();
    }

    /// What of a parallax's depth is left to the march at each vertex: the
    /// rest the vertex has moved by (issue #368). Where the surface is shaded
    /// per pixel, which is where anything marches; a skinned model's are not
    /// written, and it marches whole.
    fn weigh(&mut self) {
        if !self.keep_normals || self.mesh.skeleton.is_some() {
            return;
        }
        self.mesh.relief = self
            .of
            .iter()
            .map(|&p| (255.0 * (1.0 - self.share[p as usize]) + 0.5) as u8)
            .collect();
    }

    /// Turn each vertex's normal as its faces turned, what the author gave it
    /// kept.
    fn bend_normals(&mut self) {
        let n = self.of.len();
        // (Per vertex: how its faces looked and look, by area.)
        let mut before: Vec<V3> = vec![[0.0; 3]; n];
        let mut after: Vec<V3> = vec![[0.0; 3]; n];
        // One sum per point and way of looking, so a seam's two vertices
        // agree and a hard edge stays hard.
        let mut sums: Vec<Vec<(V3, V3, V3)>> = vec![Vec::new(); self.points.len()];
        for tri in self.tris.iter().filter(|t| t.alive) {
            let p = tri.w.map(|w| self.of[w as usize] as usize);
            let [a, b, c] = p.map(|p| self.points[p]);
            let [x, y, z] = p.map(|p| add(self.points[p], self.moved[p]));
            let old = cross(sub(b, a), sub(c, a));
            let new = cross(sub(y, x), sub(z, x));
            for p in p {
                match sums[p]
                    .iter_mut()
                    .find(|s| dot(s.0, tri.normal) >= self.turn)
                {
                    Some(s) => {
                        s.1 = add(s.1, old);
                        s.2 = add(s.2, new);
                    }
                    None => sums[p].push((tri.normal, old, new)),
                }
            }
        }
        for tri in self.tris.iter().filter(|t| t.alive) {
            for w in tri.w {
                let p = self.of[w as usize] as usize;
                if let Some(s) = sums[p].iter().find(|s| dot(s.0, tri.normal) >= self.turn) {
                    before[w as usize] = s.1;
                    after[w as usize] = s.2;
                }
            }
        }
        for w in 0..n {
            let (Some(a), Some(b)) = (unit(before[w]), unit(after[w])) else {
                continue;
            };
            let turn = sub(b, a);
            if dot(turn, turn) < 1e-12 {
                continue;
            }
            let own = self.mesh.normals[w].map(f64::from);
            if let Some(v) = unit(add(own, turn)) {
                self.mesh.normals[w] = v.map(|c| c as f32);
            }
        }
    }
}

/// The faces of a point that look one way.
struct Face {
    look: V3,
    /// The sum of how far under the face each height says.
    down: f64,
    count: f64,
}

/// A vertex `t` of the way from `a` to `b`, appended to everything the mesh
/// keeps per vertex but its position (written at the end).
fn between(mesh: &mut MeshData, a: usize, b: usize, t: f32) {
    let s = 1.0 - t;
    let mix = |x: f32, y: f32| x * s + y * t;
    // (Halves up, as the halfway of two bytes does.)
    let byte = |x: u8, y: u8| (mix(f32::from(x), f32::from(y)) + 0.5) as u8;
    let signed = |x: i8, y: i8| mix(f32::from(x), f32::from(y)) as i8;
    let n = mesh.normals.len();
    let normal = {
        let (x, y) = (mesh.normals[a], mesh.normals[b]);
        let (s, t) = (f64::from(s) * 2.0, f64::from(t) * 2.0);
        let sum = [0, 1, 2].map(|k| f64::from(x[k]) * s + f64::from(y[k]) * t);
        unit(sum).map_or(x, |v| v.map(|c| c as f32))
    };
    mesh.normals.push(normal);
    if mesh.colors.len() == n {
        let (x, y) = (mesh.colors[a], mesh.colors[b]);
        mesh.colors.push([0, 1, 2, 3].map(|k| byte(x[k], y[k])));
    }
    if mesh.uvs.len() == n {
        let (x, y) = (mesh.uvs[a], mesh.uvs[b]);
        mesh.uvs.push([0, 1].map(|k| mix(x[k], y[k])));
    }
    // (A slot names a color: there is none halfway.)
    if mesh.slots.len() == n {
        mesh.slots.push(mesh.slots[a.min(b)]);
    }
    // (An entry names a surface, and there is none halfway either; its dirt,
    // occlusion and wet are amounts.)
    if mesh.surf.len() == n {
        let (x, y) = (mesh.surf[a], mesh.surf[b]);
        let entry = mesh.surf[a.min(b)][0];
        mesh.surf
            .push([entry, byte(x[1], y[1]), byte(x[2], y[2]), byte(x[3], y[3])]);
    }
    if mesh.toon_attrs.len() == n {
        let (x, y) = (mesh.toon_attrs[a], mesh.toon_attrs[b]);
        mesh.toon_attrs.push([byte(x[0], y[0]), byte(x[1], y[1])]);
    }
    if mesh.toon_normals.len() == n {
        let (x, y) = (mesh.toon_normals[a], mesh.toon_normals[b]);
        mesh.toon_normals
            .push([0, 1, 2].map(|k| signed(x[k], y[k])));
    }
    if mesh.lod_priority.len() == n {
        let p = mix(mesh.lod_priority[a], mesh.lod_priority[b]);
        mesh.lod_priority.push(p);
    }
    halfway_joints(mesh, a, b, n);
}

/// The joints of the vertex halfway: both ends', as many as the model blends.
fn halfway_joints(mesh: &mut MeshData, a: usize, b: usize, n: usize) {
    let MeshData {
        skeleton,
        blend,
        wide,
        ..
    } = mesh;
    let Some(skeleton) = skeleton else { return };
    let (has_blend, has_wide) = (blend.len() == n, wide.len() == n);
    let mut sum: BTreeMap<u8, u16> = BTreeMap::new();
    for v in [a, b] {
        let mut rest = 255u16;
        let mut others: [(u8, u8); 3] = [(0, 0); 3];
        if has_wide {
            let w = wide[v];
            others = [(w[0], w[3]), (w[1], w[4]), (w[2], w[5])];
        } else if has_blend {
            others[0] = (blend[v][0], blend[v][1]);
        }
        for (joint, weight) in others {
            if weight > 0 {
                *sum.entry(joint).or_default() += u16::from(weight);
                rest = rest.saturating_sub(u16::from(weight));
            }
        }
        *sum.entry(skeleton.joint_of_vertex[v]).or_default() += rest;
    }
    let mut most: Vec<(u8, u16)> = sum.into_iter().collect();
    most.sort_by(|x, y| y.1.cmp(&x.1).then(x.0.cmp(&y.0)));
    most.truncate(if has_wide {
        4
    } else if has_blend {
        2
    } else {
        1
    });
    let total: u32 = most.iter().map(|m| u32::from(m.1)).sum::<u32>().max(1);
    let byte = |w: u16| ((u32::from(w) * 255 + total / 2) / total) as u8;
    let first = most.first().map_or(skeleton.joint_of_vertex[a], |m| m.0);
    skeleton.joint_of_vertex.push(first);
    let other = |i: usize| most.get(i).map_or((0, 0), |m| (m.0, byte(m.1)));
    if has_wide {
        let (x, y, z) = (other(1), other(2), other(3));
        wide.push([x.0, y.0, z.0, x.1, y.1, z.1]);
    } else if has_blend {
        let x = other(1);
        blend.push([x.0, x.1]);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{MarkerData, SkeletonData};

    /// A wall's front and top from `x0` to `x0 + 1`, open at both ends, its
    /// UVs in meters. Normals flat.
    fn wall(x0: f32) -> MeshData {
        let mut m = MeshData::default();
        let x1 = x0 + 1.0;
        let quad = |m: &mut MeshData, p: [[f32; 3]; 4], n: [f32; 3], uv: [[f32; 2]; 4]| {
            let first = m.positions.len() as u32;
            m.positions.extend(p);
            m.normals.extend([n; 4]);
            m.colors.extend([[255; 4]; 4]);
            m.uvs.extend(uv);
            m.indices.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
        };
        quad(
            &mut m,
            [
                [x0, 0.0, 0.0],
                [x1, 0.0, 0.0],
                [x1, 1.0, 0.0],
                [x0, 1.0, 0.0],
            ],
            [0.0, 0.0, 1.0],
            [[x0, 1.0], [x1, 1.0], [x1, 0.0], [x0, 0.0]],
        );
        quad(
            &mut m,
            [
                [x0, 1.0, 0.0],
                [x1, 1.0, 0.0],
                [x1, 1.0, -0.5],
                [x0, 1.0, -0.5],
            ],
            [0.0, 1.0, 0.0],
            [[x0, 0.0], [x1, 0.0], [x1, -0.5], [x0, -0.5]],
        );
        m
    }

    fn strip(lock: ReliefLock) -> ReliefBake {
        ReliefBake {
            width: 0.2,
            divisions: 4,
            angle: 40.0,
            lock,
            keep_normals: false,
            height: Ok((PathBuf::new(), 0.04, false)),
        }
    }

    /// Black everywhere: everything sinks by the whole span.
    fn black() -> Heights {
        Heights::new(1, 1, vec![0], false)
    }

    fn at_x(m: &MeshData, x: f32) -> Vec<[f32; 3]> {
        let mut out: Vec<[f32; 3]> = m
            .positions
            .iter()
            .copied()
            .filter(|p| (p[0] - x).abs() < 1e-6)
            .collect();
        out.sort_by(|a, b| a.partial_cmp(b).unwrap());
        out.dedup();
        out
    }

    #[test]
    fn two_pieces_side_by_side_meet_without_a_gap() {
        let (mut left, mut right) = (wall(0.0), wall(1.0));
        for m in [&mut left, &mut right] {
            let stats = relieve(m, &strip(ReliefLock::Borders), &black(), 0.04).unwrap();
            assert!(stats.added_triangles > 10, "{stats:?}");
            assert!(stats.moved_points > 0);
        }
        // The joint: every point of it is where it was, on the wall's profile.
        let (a, b) = (at_x(&left, 1.0), at_x(&right, 1.0));
        for p in a.iter().chain(&b) {
            let on_profile = (p[2].abs() < 1e-6 && (0.0..=1.0).contains(&p[1]))
                || ((p[1] - 1.0).abs() < 1e-6 && (-0.5..=0.0).contains(&p[2]));
            assert!(on_profile, "the joint moved: {p:?}");
        }
        // The two pieces cut the joint alike, so nothing shows between them.
        assert_eq!(a, b);
        // Between the joints the corner sank, both ways.
        let corner = left
            .positions
            .iter()
            .any(|p| (0.3..0.7).contains(&p[0]) && p[1] < 0.97 && p[1] > 0.9 && p[2] < -0.02);
        assert!(corner, "the corner did not move");
    }

    #[test]
    fn a_corner_a_hair_from_another_ends_the_bake() {
        // A face, and another's open corner 0.09 mm off one of its own, just
        // past its diagonal: a cut there faced backwards, and the moves were
        // taken back forever.
        let mut m = MeshData::default();
        for p in [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.00006, 0.00007, 0.0],
            [-1.0, 1.0, 0.0],
            [-1.0, 0.0, 0.0],
        ] {
            m.positions.push(p);
            m.normals.push([0.0, 0.0, 1.0]);
            m.colors.push([255; 4]);
            m.uvs.push([p[0], p[1]]);
        }
        m.indices = (0..6).collect();
        relieve(&mut m, &strip(ReliefLock::Sockets), &black(), 0.04).unwrap();
        for t in m.indices.as_chunks::<3>().0 {
            let [a, b, c] = t.map(|i| m.positions[i as usize].map(f64::from));
            let up = cross(sub(b, a), sub(c, a))[2];
            assert!(up > 0.0, "{a:?} {b:?} {c:?} faces backwards");
        }
    }

    #[test]
    fn corners_one_float_step_apart_weld_across_a_cell_border() {
        // The corners at +x are 12345.4999 tenths of a millimetre out; the
        // front face's two are one f32 step further, past the rounding of a
        // grid, and the strip must still read all twelve edges of the box.
        let mut m = closed(2.4691, 1.0, 0.4);
        let far = 2.4691f32 / 2.0;
        let mut nudged = 0;
        for (p, n) in m.positions.iter_mut().zip(&m.normals) {
            if n[2] > 0.5 && p[0] == far {
                p[0] = f32::from_bits(far.to_bits() + 1);
                nudged += 1;
            }
        }
        assert_eq!(nudged, 2);
        let strip = Strip::new(&mut m, &strip(ReliefLock::Borders)).unwrap();
        assert_eq!(strip.sharp.len(), 12);
    }

    #[test]
    fn a_socket_keeps_its_outline_and_lets_open_edges_move() {
        let mut m = wall(0.0);
        // A socket on the end at x = 1, facing +X.
        let mut local = [[0.0; 4]; 3];
        (local[0][2], local[1][1], local[2][0]) = (1.0, 1.0, -1.0);
        local[0][3] = 1.0;
        m.markers.push(MarkerData {
            name: "snap.wall".into(),
            joint: None,
            local,
        });
        relieve(&mut m, &strip(ReliefLock::Sockets), &black(), 0.04).unwrap();
        for p in at_x(&m, 1.0) {
            let on_profile = p[2].abs() < 1e-6 || (p[1] - 1.0).abs() < 1e-6;
            assert!(on_profile, "the socket's outline moved: {p:?}");
        }
        // The other end is open, and no socket holds it: it moves.
        let moved = m
            .positions
            .iter()
            .any(|p| p[0].abs() < 1e-6 && p[2] < -0.01 && p[1] < 0.99);
        assert!(moved, "the open end stayed");
    }

    #[test]
    fn a_face_that_is_not_in_the_strip_is_left_alone() {
        let mut m = wall(0.0);
        relieve(&mut m, &strip(ReliefLock::Borders), &black(), 0.04).unwrap();
        // The wall's foot is further than the width from the sharp edge.
        assert!(m.positions.contains(&[0.0, 0.0, 0.0]));
        let foot = m.positions.iter().filter(|p| p[1] < 0.5);
        assert!(foot.into_iter().all(|p| p[2] == 0.0));
    }

    /// A closed prism about +Y with its foot at the origin, each face flat
    /// with its own vertices, its UVs in meters. `ring` turns from +X to -Z.
    fn prism(ring: &[[f32; 2]], high: f32) -> MeshData {
        let mut m = MeshData::default();
        let face = |m: &mut MeshData, p: &[[f32; 3]], uv: &[[f32; 2]]| {
            let v = |i: usize| p[i].map(f64::from);
            let n = unit(cross(sub(v(1), v(0)), sub(v(2), v(0)))).unwrap();
            let first = m.positions.len() as u32;
            m.positions.extend(p);
            m.normals
                .extend(std::iter::repeat_n(n.map(|c| c as f32), p.len()));
            m.colors.extend(std::iter::repeat_n([255; 4], p.len()));
            m.uvs.extend(uv);
            for i in 1..p.len() as u32 - 1 {
                m.indices.extend([first, first + i, first + i + 1]);
            }
        };
        let mut run = 0.0;
        for (i, &[x0, z0]) in ring.iter().enumerate() {
            let [x1, z1] = ring[(i + 1) % ring.len()];
            let end = run + (x1 - x0).hypot(z1 - z0);
            face(
                &mut m,
                &[[x0, 0.0, z0], [x1, 0.0, z1], [x1, high, z1], [x0, high, z0]],
                &[[run, high], [end, high], [end, 0.0], [run, 0.0]],
            );
            run = end;
        }
        for (y, back) in [(high, false), (0.0, true)] {
            let mut p: Vec<[f32; 3]> = ring.iter().map(|&[x, z]| [x, y, z]).collect();
            if back {
                p.reverse();
            }
            let uv: Vec<[f32; 2]> = p.iter().map(|q| [q[0], q[2]]).collect();
            face(&mut m, &p, &uv);
        }
        m
    }

    /// A closed box `wide` by `high` by `deep` on the floor.
    fn closed(wide: f32, high: f32, deep: f32) -> MeshData {
        let (x, z) = (wide / 2.0, deep / 2.0);
        prism(&[[-x, z], [x, z], [x, -z], [-x, -z]], high)
    }

    /// Stones in running bond with black joints, no two alike.
    fn bond() -> Heights {
        let texels = (0..64u32 * 64)
            .map(|i| {
                let (x, y) = (i % 64, i / 64);
                let course = y / 16;
                let x = (x + course % 2 * 16) % 64;
                if y % 16 < 2 || x % 32 < 2 {
                    0
                } else {
                    (150 + (course * 37 + x / 32 * 61) % 100) as u8
                }
            })
            .collect();
        Heights::new(64, 64, texels, false)
    }

    /// The triangles of `m` that no longer look the way their face did.
    fn folded(m: &MeshData) -> usize {
        m.indices
            .as_chunks::<3>()
            .0
            .iter()
            .filter(|t| {
                let [a, b, c] = t.map(|i| m.positions[i as usize].map(f64::from));
                let looks = m.normals[t[0] as usize].map(f64::from);
                dot(cross(sub(b, a), sub(c, a)), looks) <= 0.0
            })
            .count()
    }

    #[test]
    fn no_triangle_of_a_closed_model_folds_over() {
        let column: Vec<[f32; 2]> = (0..8)
            .map(|i| {
                let a = i as f32 * std::f32::consts::FRAC_PI_4;
                [0.2 * a.cos(), -0.2 * a.sin()]
            })
            .collect();
        // Each with its span and its cuts.
        let models = [
            ("block", closed(1.4, 1.4, 1.4), 0.06, 6),
            ("wall", closed(3.0, 1.2, 0.4), 0.06, 6),
            ("thin wall", closed(1.5, 1.0, 0.2), 0.06, 6),
            ("thinner wall", closed(1.5, 1.0, 0.15), 0.04, 4),
            ("board", closed(1.0, 0.6, 0.05), 0.04, 4),
            ("column", prism(&column, 1.5), 0.06, 6),
        ];
        for (name, model, span, divisions) in models {
            for (height, heights) in [("black", black()), ("bond", bond())] {
                let mut m = model.clone();
                let mut bake = strip(ReliefLock::Borders);
                (bake.divisions, bake.keep_normals) = (divisions, true);
                let stats = relieve(&mut m, &bake, &heights, span).unwrap();
                assert!(stats.moved_points > 0, "{name}, {height}");
                assert_eq!(folded(&m), 0, "{name}, {height}");
            }
        }
    }

    #[test]
    fn a_face_never_sinks_through_the_one_behind_it() {
        // A board thinner than its height is deep: each side keeps its half.
        let mut m = closed(1.0, 0.6, 0.05);
        let mut bake = strip(ReliefLock::Borders);
        bake.keep_normals = true;
        relieve(&mut m, &bake, &black(), 0.06).unwrap();
        for (p, n) in m.positions.iter().zip(&m.normals) {
            if n[2] != 0.0 {
                assert!(p[2] * n[2] > 0.0, "{p:?} passed the middle");
            }
        }
    }

    #[test]
    fn a_corner_on_anothers_side_neither_locks_nor_opens_the_edge() {
        // One quad in front, two on top: the corner between them lies on the
        // front's upper side.
        let mut m = wall(0.0);
        m.positions.truncate(4);
        m.normals.truncate(4);
        m.colors.truncate(4);
        m.uvs.truncate(4);
        m.indices.truncate(6);
        for (x0, x1) in [(0.0, 0.4), (0.4, 1.0)] {
            let first = m.positions.len() as u32;
            m.positions.extend([
                [x0, 1.0, 0.0],
                [x1, 1.0, 0.0],
                [x1, 1.0, -0.5],
                [x0, 1.0, -0.5],
            ]);
            m.normals.extend([[0.0, 1.0, 0.0]; 4]);
            m.colors.extend([[255; 4]; 4]);
            m.uvs.extend([[x0, 0.0], [x1, 0.0], [x1, -0.5], [x0, -0.5]]);
            m.indices.extend([0, 1, 2, 0, 2, 3].map(|i| first + i));
        }
        let mut bake = strip(ReliefLock::Borders);
        bake.keep_normals = true;
        relieve(&mut m, &bake, &black(), 0.04).unwrap();
        assert!(
            m.positions
                .iter()
                .any(|p| (p[1] - 0.96).abs() < 1e-3 && (p[2] + 0.04).abs() < 1e-3),
            "the edge stayed"
        );
        // Every edge left with one triangle is on the wall's own border.
        let key = |i: u32| m.positions[i as usize].map(|c| (c * 10_000.0).round() as i32);
        let mut edges: BTreeMap<[[i32; 3]; 2], u32> = BTreeMap::new();
        for t in m.indices.as_chunks::<3>().0 {
            for k in 0..3 {
                let mut e = [key(t[k]), key(t[(k + 1) % 3])];
                e.sort_unstable();
                *edges.entry(e).or_default() += 1;
            }
        }
        for (e, _) in edges.iter().filter(|(_, users)| **users == 1) {
            let on = |f: &dyn Fn([i32; 3]) -> bool| e.iter().all(|&p| f(p));
            assert!(
                on(&|p| p[0] == 0)
                    || on(&|p| p[0] == 10_000)
                    || on(&|p| p[1] == 0)
                    || on(&|p| p[2] == -5_000),
                "a gap at {e:?}"
            );
        }
    }

    #[test]
    fn a_closed_piece_keeps_its_ends_only_with_sockets() {
        let ends = |m: &MeshData| m.positions.iter().map(|p| p[0]).fold(f32::MIN, f32::max);
        let socketed = |x: f32| {
            let mut local = [[0.0; 4]; 3];
            (local[0][2], local[1][1], local[2][0]) = (x.signum(), 1.0, -x.signum());
            local[0][3] = x;
            MarkerData {
                name: "snap.wall".into(),
                joint: None,
                local,
            }
        };
        let open = closed(2.0, 1.0, 0.4);
        let warns = |m: &MeshData| grooves(m, &strip(ReliefLock::Borders)).is_some();
        assert!(warns(&open));
        assert!(!warns(&wall(0.0)));
        // A kit's piece is still closed when its top is two faces, whose
        // corners lie on the front's and the back's sides.
        let mut halves = open.clone();
        let normals = halves.normals.clone();
        let top = |t: &&[u32; 3]| normals[t[0] as usize][1] > 0.5;
        let indices = halves.indices.as_chunks::<3>().0.iter();
        halves.indices = indices.filter(|t| !top(t)).flatten().copied().collect();
        for (x0, x1) in [(-1.0, 0.0), (0.0, 1.0)] {
            let first = halves.positions.len() as u32;
            for p in [[x0, 0.2], [x1, 0.2], [x1, -0.2], [x0, -0.2]] {
                halves.positions.push([p[0], 1.0, p[1]]);
                halves.normals.push([0.0, 1.0, 0.0]);
                halves.colors.push([255; 4]);
                halves.uvs.push(p);
            }
            let quad = [0, 1, 2, 0, 2, 3].map(|k| first + k);
            halves.indices.extend(quad);
        }
        assert!(warns(&halves));
        let mut piece = open.clone();
        piece.markers.extend([socketed(1.0), socketed(-1.0)]);
        assert!(!warns(&piece));
        relieve(&mut piece, &strip(ReliefLock::Borders), &black(), 0.04).unwrap();
        // Its ends still meet the next piece's, corner and all.
        for corner in [[1.0, 1.0, 0.2], [-1.0, 1.0, -0.2], [1.0, 0.0, 0.2]] {
            assert!(piece.positions.contains(&corner), "{corner:?} moved");
        }
        assert_eq!(ends(&piece), 1.0);
        let mut bare = open;
        relieve(&mut bare, &strip(ReliefLock::Borders), &black(), 0.04).unwrap();
        assert!(!bare.positions.contains(&[1.0, 1.0, 0.2]));
    }

    #[test]
    fn the_furthest_move_is_measured() {
        // A corner of three faces goes in along all three.
        let mut m = closed(1.4, 1.4, 1.4);
        let stats = relieve(&mut m, &strip(ReliefLock::Borders), &black(), 0.04).unwrap();
        let want = 0.04 * 3.0f32.sqrt();
        assert!((stats.largest - want).abs() < 1e-3, "{stats:?}");
    }

    #[test]
    fn a_face_that_has_no_other_edge_still_sinks_by_the_span() {
        // No thickness holds an open wall: its corner goes the whole way.
        let mut m = wall(0.0);
        relieve(&mut m, &strip(ReliefLock::Borders), &black(), 0.04).unwrap();
        let sunk = m
            .positions
            .iter()
            .any(|p| (p[1] - 0.96).abs() < 1e-3 && (p[2] + 0.04).abs() < 1e-3);
        assert!(sunk, "the corner did not sink by the span");
    }

    #[test]
    fn a_new_vertex_carries_everything_its_edge_ends_did() {
        let mut m = wall(0.0);
        let n = m.positions.len();
        m.slots = vec![2; n];
        m.surf = vec![[3, 40, 80, 120]; n];
        m.toon_attrs = vec![[40, 80]; n];
        m.toon_normals = vec![[0, 0, 127]; n];
        m.lod_priority = vec![0.5; n];
        m.skeleton = Some(SkeletonData {
            joint_of_vertex: vec![3; n],
            joints: Vec::new(),
            clips: Vec::new(),
        });
        m.blend = vec![[5, 100]; n];
        relieve(&mut m, &strip(ReliefLock::Borders), &black(), 0.04).unwrap();
        let n = m.positions.len();
        assert!(n > 8, "nothing was cut");
        let skeleton = m.skeleton.unwrap();
        for len in [
            m.normals.len(),
            m.colors.len(),
            m.uvs.len(),
            m.slots.len(),
            m.surf.len(),
            m.toon_attrs.len(),
            m.toon_normals.len(),
            m.lod_priority.len(),
            m.blend.len(),
            skeleton.joint_of_vertex.len(),
        ] {
            assert_eq!(len, n);
        }
        assert!(m.slots.iter().all(|&s| s == 2));
        assert!(m.surf.iter().all(|&s| s == [3, 40, 80, 120]));
        assert!(m.toon_attrs.iter().all(|&a| a == [40, 80]));
        assert!(skeleton.joint_of_vertex.iter().all(|&j| j == 3));
        assert!(m.blend.iter().all(|&b| b == [5, 100]), "{:?}", m.blend);
    }

    #[test]
    fn a_black_height_sinks_by_the_span_and_a_white_one_by_nothing() {
        let mut white = wall(0.0);
        let before = white.positions.clone();
        let stats = relieve(
            &mut white,
            &strip(ReliefLock::Borders),
            &Heights::new(1, 1, vec![255], false),
            0.04,
        )
        .unwrap();
        assert_eq!(stats.moved_points, 0);
        assert_eq!(white.positions[..before.len()], before[..]);
        let mut sunk = wall(0.0);
        relieve(&mut sunk, &strip(ReliefLock::Borders), &black(), 0.04).unwrap();
        // The front's strip, away from the corner and the joints: 40 mm back.
        let deepest = sunk
            .positions
            .iter()
            .filter(|p| (0.3..0.7).contains(&p[0]) && (0.85..0.95).contains(&p[1]))
            .map(|p| -p[2])
            .fold(0.0, f32::max);
        assert!((0.035..=0.041).contains(&deepest), "{deepest}");
    }

    #[test]
    fn normals_turn_with_the_faces_only_where_nothing_else_tilts_them() {
        let mut kept = wall(0.0);
        let mut pc = strip(ReliefLock::Borders);
        pc.keep_normals = true;
        relieve(&mut kept, &pc, &black(), 0.04).unwrap();
        assert!(
            kept.normals
                .iter()
                .all(|n| *n == [0.0, 0.0, 1.0] || *n == [0.0, 1.0, 0.0])
        );
        let mut bent = wall(0.0);
        relieve(&mut bent, &strip(ReliefLock::Borders), &black(), 0.04).unwrap();
        assert!(
            bent.normals
                .iter()
                .any(|n| *n != [0.0, 0.0, 1.0] && *n != [0.0, 1.0, 0.0])
        );
    }

    #[test]
    fn a_mesh_with_nothing_to_break_says_so() {
        let mut m = wall(0.0);
        let mut no_corner = strip(ReliefLock::Borders);
        no_corner.angle = 120.0;
        let e = relieve(&mut m, &no_corner, &black(), 0.04).unwrap_err();
        assert!(e.contains("no edge to break"), "{e}");
        m.uvs.clear();
        let e = relieve(&mut m, &strip(ReliefLock::Borders), &black(), 0.04).unwrap_err();
        assert!(e.contains("no UVs"), "{e}");
    }

    #[test]
    fn a_height_is_read_between_texels_and_tiles() {
        let h = Heights::new(2, 1, vec![0, 255], false);
        assert_eq!(h.at([0.25, 0.5]), 0.0);
        assert_eq!(h.at([0.75, 0.5]), 1.0);
        assert!((h.at([0.5, 0.5]) - 0.5).abs() < 1e-9);
        assert_eq!(h.at([1.25, 0.5]), 0.0);
        let held = Heights::new(2, 1, vec![0, 255], true);
        assert_eq!(held.at([1.25, 0.5]), 1.0);
    }

    #[test]
    fn a_console_has_no_strip_unless_it_is_named() {
        let decl: ReliefEdgesDecl = toml::from_str("material = \"materials/a\"").unwrap();
        assert_eq!(decl.divisions_on(Platform::Pc), 4);
        assert_eq!(decl.divisions_on(Platform::N3ds), 0);
        assert_eq!(decl.divisions_on(Platform::Web), 4);
        assert_eq!(decl.divisions_on(Platform::N64), 0);
        let each: ReliefEdgesDecl =
            toml::from_str("material = \"materials/a\"\ndivisions = { pc = 8, n64 = 1 }").unwrap();
        assert_eq!(each.divisions_on(Platform::Web), 8);
        assert_eq!(each.divisions_on(Platform::N3ds), 0);
        assert_eq!(each.divisions_on(Platform::N64), 1);
    }

    #[test]
    fn the_manifest_line_reads_back() {
        for text in [
            "{ material = \"materials/a\", width = 0.25, divisions = 6, angle = 40 }",
            "{ material = \"materials/a\", width = 0.2, divisions = { n64 = 1, pc = 4 }, \
             angle = 30, lock = \"sockets\" }",
        ] {
            let read = |t: &str| {
                #[derive(Deserialize)]
                struct Line {
                    k: ReliefEdgesDecl,
                }
                toml::from_str::<Line>(&format!("k = {t}")).unwrap().k
            };
            let decl = read(text);
            assert_eq!(read(&decl.to_toml()), decl, "{}", decl.to_toml());
        }
    }
}
