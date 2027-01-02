//! Foliage rules and the scatter that places plants (issue #374, ADR 0130).
//!
//! ```ron
//! // assets/foliage/lawn.foliage.ron
//! (
//!     version: 1,
//!     species: [
//!         (model: "models/grass_a", per_m2: 6.0, scale: (0.7, 1.2), slope: (0.0, 35.0), align: 0.3, wind: 1.0),
//!         (model: "models/fern",    per_m2: 0.4, scale: (0.8, 1.3), slope: (0.0, 25.0), wind: 0.6),
//!     ],
//!     keep_off: ["wall", "road"],
//!     margin: 0.15,
//!     seed: 7,
//! )
//! ```
//!
//! [`scatter`] is a pure function of the rules, the area and what the world
//! answers ([`ScatterWorld`]). Candidates sit on a world grid hashed by the
//! seed, the species and the cell (never a running generator), so a change in
//! one place moves no plant anywhere else. It uses only IEEE arithmetic and
//! the core's own trigonometry, so every host places the same plants.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use trino_core::foliage::{self, PATCH_SIZE};
use trino_core::{Mat34, Vec3, math3d};

/// Where the rules files live.
pub const FOLIAGE_DIR: &str = "assets/foliage";
/// The suffix of a rules file.
pub const FOLIAGE_SUFFIX: &str = ".foliage.ron";
pub const FOLIAGE_VERSION: u32 = 1;

/// Most species in one rules file.
pub const MAX_SPECIES: usize = 16;
/// Most plants per square metre a species may ask for.
pub const MAX_PER_M2: f32 = 64.0;
/// Most the density of an area (entity × platform × painted map) multiplies
/// a species' `per_m2`.
pub const MAX_DENSITY: f32 = 8.0;
/// Most candidates one scatter tries: past it the area or the density is a
/// mistake, not a garden.
pub const MAX_CANDIDATES: u64 = 2_000_000;
/// How far above and below its entity a density-map area casts its ground
/// rays, metres.
pub const MAP_REACH: f32 = 32.0;
/// A floor this near over a [`Area::Mesh`]'s surface would have the plants
/// come through it: nothing grows there, metres.
pub const COVER_REACH: f32 = 1.0;

/// `rules: "foliage/lawn"` → `assets/foliage/lawn.foliage.ron`.
pub fn rules_path(logical: &str) -> Option<String> {
    let name = logical.strip_prefix("foliage/")?;
    (!name.is_empty()).then(|| format!("{FOLIAGE_DIR}/{name}{FOLIAGE_SUFFIX}"))
}

/// A `assets/foliage/<name>.foliage.ron`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct FoliageRules {
    #[serde(default = "version")]
    pub version: u32,
    pub species: Vec<Species>,
    /// Tags or collision-layer names plants keep away from.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keep_off: Vec<String>,
    /// How far from a `keep_off` surface a plant stands, metres.
    #[serde(default = "margin")]
    pub margin: f32,
    #[serde(default)]
    pub seed: u32,
}

/// One kind of plant in a rules file.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Species {
    pub model: String,
    /// Plants per square metre, at density 1.
    pub per_m2: f32,
    /// Smallest and largest uniform scale.
    #[serde(default = "unit_range")]
    pub scale: (f32, f32),
    /// The slopes it grows on, degrees from flat (0 = floor, 90 = wall).
    #[serde(default = "slope")]
    pub slope: (f32, f32),
    /// 0 stands straight up, 1 stands out of the surface.
    #[serde(default)]
    pub align: f32,
    /// How much the wind moves it, 0..=1.
    #[serde(default = "one")]
    pub wind: f32,
    /// Its plants cast shadows: on the PC and the Web, into the shadow map
    /// (or flat on the game's receivers on the planar tier, one draw a
    /// plant). The consoles' merged patches cast none.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub shadow: bool,
    /// Two colors; each plant's tint is a mix of them (white changes nothing).
    #[serde(default = "white", skip_serializing_if = "is_white")]
    pub tint: ((u8, u8, u8), (u8, u8, u8)),
}

fn version() -> u32 {
    FOLIAGE_VERSION
}
fn margin() -> f32 {
    0.1
}
fn one() -> f32 {
    1.0
}
fn unit_range() -> (f32, f32) {
    (1.0, 1.0)
}
fn slope() -> (f32, f32) {
    (0.0, 45.0)
}
fn white() -> ((u8, u8, u8), (u8, u8, u8)) {
    ((255, 255, 255), (255, 255, 255))
}
fn is_white(t: &((u8, u8, u8), (u8, u8, u8))) -> bool {
    *t == white()
}

/// Something wrong with a rules file: where (`species[1].scale`) and what.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Problem {
    pub at: String,
    pub message: String,
}

impl Problem {
    fn new(at: impl Into<String>, message: impl Into<String>) -> Problem {
        Problem {
            at: at.into(),
            message: message.into(),
        }
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.at.is_empty() {
            f.write_str(&self.message)
        } else {
            write!(f, "{}: {}", self.at, self.message)
        }
    }
}

impl FoliageRules {
    /// Parse and check: every problem at once.
    pub fn from_ron(text: &str) -> Result<FoliageRules, Vec<Problem>> {
        let rules: FoliageRules = ron::from_str(text).map_err(|e| {
            vec![Problem::new(
                format!("line {}", e.span.start.line),
                format!("parse error: {}", e.code),
            )]
        })?;
        let problems = rules.problems();
        if problems.is_empty() {
            Ok(rules)
        } else {
            Err(problems)
        }
    }

    pub fn to_ron(&self) -> String {
        let mut text = crate::to_ron_pretty(self);
        text.push('\n');
        text
    }

    /// What is wrong with it (empty when nothing).
    pub fn problems(&self) -> Vec<Problem> {
        let mut out = Vec::new();
        if self.version != FOLIAGE_VERSION {
            out.push(Problem::new(
                "version",
                format!(
                    "{} is not a version this engine reads ({FOLIAGE_VERSION})",
                    self.version
                ),
            ));
        }
        if self.species.is_empty() {
            out.push(Problem::new("species", "name at least one plant"));
        }
        if self.species.len() > MAX_SPECIES {
            out.push(Problem::new(
                "species",
                format!("{} species: at most {MAX_SPECIES}", self.species.len()),
            ));
        }
        for (i, s) in self.species.iter().enumerate() {
            s.problems(i, &mut out);
        }
        if !(0.0..=8.0).contains(&self.margin) {
            out.push(Problem::new(
                "margin",
                format!("{} m is outside 0..=8", self.margin),
            ));
        }
        for (i, k) in self.keep_off.iter().enumerate() {
            if k.is_empty() {
                out.push(Problem::new(format!("keep_off[{i}]"), "an empty name"));
            }
            if self.keep_off[..i].contains(k) {
                out.push(Problem::new(
                    format!("keep_off[{i}]"),
                    format!("`{k}` is listed twice"),
                ));
            }
        }
        out
    }

    /// Species whose `model` the project does not have.
    pub fn missing_models(&self, has: impl Fn(&str) -> bool) -> Vec<Problem> {
        self.species
            .iter()
            .enumerate()
            .filter(|(_, s)| !has(&s.model))
            .map(|(i, s)| {
                Problem::new(
                    format!("species[{i}].model"),
                    format!("no model `{}` in the manifest", s.model),
                )
            })
            .collect()
    }

    /// The species table of the scatter's blob, in this order.
    pub fn blob_species(&self) -> Vec<(u32, f32)> {
        self.species
            .iter()
            .map(|s| (trino_core::asset_id(&s.model), s.wind))
            .collect()
    }
}

impl Species {
    fn problems(&self, i: usize, out: &mut Vec<Problem>) {
        let at = |field: &str| format!("species[{i}].{field}");
        if !self.model.starts_with("models/") {
            out.push(Problem::new(
                at("model"),
                format!("`{}` is not a `models/<name>` path", self.model),
            ));
        }
        if !(self.per_m2 > 0.0 && self.per_m2 <= MAX_PER_M2) {
            out.push(Problem::new(
                at("per_m2"),
                format!("{} must be above 0 and at most {MAX_PER_M2}", self.per_m2),
            ));
        }
        let (lo, hi) = self.scale;
        if !(lo >= 0.05 && hi <= 8.0 && lo <= hi) {
            out.push(Problem::new(
                at("scale"),
                format!("({lo}, {hi}) must be low to high within 0.05..=8"),
            ));
        }
        let (lo, hi) = self.slope;
        if !(lo >= 0.0 && hi <= 180.0 && lo <= hi) {
            out.push(Problem::new(
                at("slope"),
                format!("({lo}, {hi}) must be low to high within 0..=180 degrees"),
            ));
        }
        for (field, v) in [("align", self.align), ("wind", self.wind)] {
            if !(0.0..=1.0).contains(&v) {
                out.push(Problem::new(at(field), format!("{v} is outside 0..=1")));
            }
        }
    }
}

/// What a ground ray found.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    /// The height of the surface, world.
    pub y: f32,
    /// Its normal, world (any length).
    pub normal: Vec3,
}

/// What the scatter asks of a scene.
pub trait ScatterWorld {
    /// The first surface under `(x, z)` going down from `top` to `bottom`.
    fn ground(&self, x: f32, z: f32, top: f32, bottom: f32) -> Option<Hit>;
    /// Whether something tagged or layered one of `names` is within `margin`
    /// metres of `p`.
    fn keep_off(&self, p: Vec3, names: &[String], margin: f32) -> bool;
    /// Whether `p` is inside an interior cell: nothing grows there.
    fn indoors(&self, p: Vec3) -> bool;
    /// The share of the rules' density a person left at `p`, 0 to 1: the
    /// hand paint of the area, 0 where a plant was taken out. Lowering it
    /// only takes plants away; it moves none.
    fn painted(&self, _p: Vec3) -> f32 {
        1.0
    }
}

/// A painted density, 0 (none) to 255 (the rules' `per_m2`).
#[derive(Clone, Debug, PartialEq)]
pub struct DensityMap {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

impl DensityMap {
    /// The density at `(u, v)` in 0..=1, bilinear between pixel centres
    /// (the edge pixels hold past the outer centres).
    pub fn sample(&self, u: f32, v: f32) -> f32 {
        let (w, h) = (self.width as usize, self.height as usize);
        if w == 0 || h == 0 || self.data.len() < w * h {
            return 0.0;
        }
        let x = (u * w as f32 - 0.5).clamp(0.0, (w - 1) as f32);
        let y = (v * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let at = |x: usize, y: usize| self.data[y * w + x] as f32;
        let top = at(x0, y0) + (at(x1, y0) - at(x0, y0)) * fx;
        let low = at(x0, y1) + (at(x1, y1) - at(x0, y1)) * fx;
        (top + (low - top) * fy) / 255.0
    }
}

/// Where the plants grow.
pub enum Area<'a> {
    /// A box of full size `size` centred on `place`; plants stand on what the
    /// ground rays find inside it.
    Box { place: Mat34, size: [f32; 3] },
    /// A painted density over `size` (x, z) metres centred on `place`; rays
    /// go [`MAP_REACH`] above and below it.
    Map {
        place: Mat34,
        size: [f32; 2],
        map: &'a DensityMap,
    },
    /// A surface mesh in world space (a lawn's shape, an ivy wall): plants
    /// stand on its own triangles.
    Mesh { triangles: &'a [[Vec3; 3]] },
}

/// One placed plant.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plant {
    /// Index into the rules' species.
    pub species: u16,
    pub pos: Vec3,
    /// Its up axis, unit.
    pub up: Vec3,
    /// Turn about its up axis, 1/65536 of a turn.
    pub yaw: u16,
    pub scale: f32,
    pub tint: [u8; 3],
    /// A hash of its grid cell: drawing keeps the low ranks at a distance.
    pub rank: u32,
}

impl Plant {
    /// Its patch, `(x, z)`.
    pub fn patch(&self) -> (i32, i32) {
        (
            (self.pos.x / PATCH_SIZE).floor() as i32,
            (self.pos.z / PATCH_SIZE).floor() as i32,
        )
    }
}

/// What a scatter placed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scatter {
    /// By species, patch and rank.
    pub plants: Vec<Plant>,
    /// Left out by the `cap`, the highest ranks first.
    pub capped: usize,
}

/// `seed`, `stream` and a grid cell to one well mixed word.
fn cell_hash(seed: u32, stream: u32, a: i32, b: i32, salt: u32) -> u32 {
    let mut h = mix(seed ^ 0x9E37_79B9);
    h = mix(h ^ stream);
    h = mix(h ^ a as u32);
    h = mix(h ^ (b as u32).wrapping_mul(0x27D4_EB2F));
    mix(h ^ salt)
}

fn mix(mut h: u32) -> u32 {
    h ^= h >> 16;
    h = h.wrapping_mul(0x85EB_CA6B);
    h ^= h >> 13;
    h = h.wrapping_mul(0xC2B2_AE35);
    h ^ (h >> 16)
}

/// 0..1 from a hash.
fn unit(h: u32) -> f32 {
    (h >> 8) as f32 / 16_777_216.0
}

/// A candidate's randoms.
struct Dice {
    base: u32,
}

impl Dice {
    fn get(&self, n: u32) -> f32 {
        unit(mix(self.base ^ n.wrapping_mul(0x9E37_79B9)))
    }
}

/// The grid of one species: a world square of side `cell` per candidate.
struct Grid {
    cell: f32,
    /// The species' hash stream: its model and which of that model it is, so
    /// adding or moving a species does not move the others.
    stream: u32,
    seed: u32,
}

impl Grid {
    fn new(species: &[Species], i: usize, seed: u32) -> Grid {
        let model = trino_core::asset_id(&species[i].model);
        let nth = species[..i]
            .iter()
            .filter(|s| s.model == species[i].model)
            .count() as u32;
        Grid {
            cell: 1.0 / math3d::sqrt(species[i].per_m2),
            stream: model ^ nth.wrapping_mul(0x7F4A_7C15),
            seed,
        }
    }

    /// The cells covering `min..=max`, and their count.
    fn range(&self, min: f32, max: f32) -> (i32, i32) {
        (
            (min / self.cell).floor() as i32,
            (max / self.cell).floor() as i32,
        )
    }

    /// Candidate of layer `layer` in cell `(ia, ib)`: its position on the
    /// grid's two axes and its dice. `plane` tells apart the faces of a mesh.
    fn candidate(&self, plane: u32, ia: i32, ib: i32, layer: u32) -> (f32, f32, Dice) {
        let dice = Dice {
            base: cell_hash(
                self.seed,
                self.stream ^ plane.wrapping_mul(0x6C8E_9CF5),
                ia,
                ib,
                layer,
            ),
        };
        let a = (ia as f32 + dice.get(1)) * self.cell;
        let b = (ib as f32 + dice.get(2)) * self.cell;
        (a, b, dice)
    }
}

/// The plant a candidate becomes on a surface with `normal` at `pos`, or
/// `None` when its slope, the things to keep off or a room refuse it.
#[allow(clippy::too_many_arguments)]
fn place(
    rules: &FoliageRules,
    i: usize,
    pos: Vec3,
    normal: Vec3,
    dice: &Dice,
    world: &dyn ScatterWorld,
) -> Option<Plant> {
    let s = &rules.species[i];
    let n = normal.normalized();
    // Degrees from flat as a cosine (with room for the core's approximation).
    let cos = |d: f32| math3d::cos(d * core::f32::consts::PI / 180.0);
    if n.y > cos(s.slope.0) + 1e-3 || n.y < cos(s.slope.1) - 1e-3 {
        return None;
    }
    if world.indoors(pos) {
        return None;
    }
    if !rules.keep_off.is_empty() && world.keep_off(pos, &rules.keep_off, rules.margin) {
        return None;
    }
    let up = Vec3::new(n.x * s.align, 1.0 + (n.y - 1.0) * s.align, n.z * s.align);
    let up = if up.dot(up) > 1e-6 {
        up.normalized()
    } else {
        Vec3::new(0.0, 1.0, 0.0)
    };
    let k = dice.get(5);
    let (a, b) = s.tint;
    let lerp = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * k + 0.5) as u8;
    Some(Plant {
        species: i as u16,
        pos,
        up,
        yaw: (dice.get(3) * 65536.0) as u16,
        scale: s.scale.0 + (s.scale.1 - s.scale.0) * dice.get(4),
        tint: [lerp(a.0, b.0), lerp(a.1, b.1), lerp(a.2, b.2)],
        rank: mix(dice.base ^ 0x5851_F42D),
    })
}

/// Whether the hand paint leaves a candidate of layer `k` at `pos`: the
/// same dice as the density, so a painted share only takes away.
fn left(world: &dyn ScatterWorld, pos: Vec3, density: f32, k: u32, dice: &Dice) -> bool {
    let share = world.painted(pos);
    share >= 1.0 || dice.get(0) < (density * share - k as f32).clamp(0.0, 1.0)
}

/// The density layers a candidate grid needs, and the chance of each: layer
/// `k` is kept with `clamp(density - k, 0, 1)`, so raising the density only
/// adds plants.
fn layers(density: f32) -> u32 {
    density.clamp(0.0, MAX_DENSITY * 2.0).ceil() as u32
}

fn box_bounds(place: &Mat34, half: Vec3) -> (Vec3, Vec3) {
    let mut min = Vec3::new(f32::MAX, f32::MAX, f32::MAX);
    let mut max = Vec3::new(f32::MIN, f32::MIN, f32::MIN);
    for c in 0..8 {
        let s = |bit: u32, v: f32| if c & bit != 0 { v } else { -v };
        let p = place.transform_point(Vec3::new(s(1, half.x), s(2, half.y), s(4, half.z)));
        min = Vec3::new(min.x.min(p.x), min.y.min(p.y), min.z.min(p.z));
        max = Vec3::new(max.x.max(p.x), max.y.max(p.y), max.z.max(p.z));
    }
    (min, max)
}

/// Place the plants of `rules` over `area`. `density` multiplies every
/// species' `per_m2` (the entity's and the platform's), `seed` replaces the
/// rules' seed, and `cap` keeps at most that many (the lowest ranks).
pub fn scatter(
    rules: &FoliageRules,
    area: &Area<'_>,
    density: f32,
    seed: Option<u32>,
    world: &dyn ScatterWorld,
    cap: usize,
) -> Result<Scatter, String> {
    let seed = seed.unwrap_or(rules.seed);
    let density = density.clamp(0.0, MAX_DENSITY);
    let species = &rules.species[..rules.species.len().min(MAX_SPECIES)];
    let mut plants = Vec::new();
    let mut tried = 0u64;
    for i in 0..species.len() {
        let grid = Grid::new(species, i, seed);
        match area {
            Area::Box { place: m, size } => {
                let half = Vec3::new(size[0] * 0.5, size[1] * 0.5, size[2] * 0.5);
                let inside = to_local(m);
                let (min, max) = box_bounds(m, half);
                scan(
                    &grid,
                    min,
                    max,
                    layers(density),
                    &mut tried,
                    |x, z, k, dice| {
                        if dice.get(0) >= (density - k as f32).clamp(0.0, 1.0) {
                            return;
                        }
                        let Some(hit) = world.ground(x, z, max.y, min.y) else {
                            return;
                        };
                        let pos = Vec3::new(x, hit.y, z);
                        let l = inside.transform_point(pos);
                        if l.x.abs() > half.x || l.y.abs() > half.y + 1e-3 || l.z.abs() > half.z {
                            return;
                        }
                        if !left(world, pos, density, k, &dice) {
                            return;
                        }
                        plants.extend(place(rules, i, pos, hit.normal, &dice, world));
                    },
                )?;
            }
            Area::Map {
                place: m,
                size,
                map,
            } => {
                let half = Vec3::new(size[0] * 0.5, 0.0, size[1] * 0.5);
                let inside = to_local(m);
                let (min, max) = box_bounds(m, half);
                let (top, bottom) = (max.y + MAP_REACH, min.y - MAP_REACH);
                scan(
                    &grid,
                    min,
                    max,
                    layers(density),
                    &mut tried,
                    |x, z, k, dice| {
                        let l = inside.transform_point(Vec3::new(x, max.y, z));
                        if l.x.abs() > half.x || l.z.abs() > half.z {
                            return;
                        }
                        let (u, v) = (l.x / size[0] + 0.5, l.z / size[1] + 0.5);
                        let d = density * map.sample(u, v);
                        if dice.get(0) >= (d - k as f32).clamp(0.0, 1.0) {
                            return;
                        }
                        let Some(hit) = world.ground(x, z, top, bottom) else {
                            return;
                        };
                        let pos = Vec3::new(x, hit.y, z);
                        if !left(world, pos, d, k, &dice) {
                            return;
                        }
                        plants.extend(place(rules, i, pos, hit.normal, &dice, world));
                    },
                )?;
            }
            Area::Mesh { triangles } => {
                for tri in triangles.iter() {
                    on_triangle(
                        &grid,
                        tri,
                        density,
                        &mut tried,
                        |pos, normal, w, k, dice| {
                            if !left(world, pos, w, k, &dice) {
                                return;
                            }
                            // Another surface just over this one (a house's
                            // floor over the lawn it stands on).
                            let covered = normal.normalized().y >= 0.5
                                && world
                                    .ground(pos.x, pos.z, pos.y + COVER_REACH, pos.y + 0.02)
                                    .is_some();
                            if !covered {
                                plants.extend(place(rules, i, pos, normal, &dice, world));
                            }
                        },
                    )?;
                }
            }
        }
    }
    // The cap takes the highest ranks away, evenly over every species.
    let mut capped = 0;
    if plants.len() > cap {
        capped = plants.len() - cap;
        plants.sort_by_key(|p| (p.rank, p.species, p.pos.x.to_bits(), p.pos.z.to_bits()));
        plants.truncate(cap);
    }
    plants.sort_by_key(|p| {
        let (px, pz) = p.patch();
        (
            p.species,
            pz,
            px,
            p.rank,
            p.pos.x.to_bits(),
            p.pos.y.to_bits(),
            p.pos.z.to_bits(),
        )
    });
    Ok(Scatter { plants, capped })
}

/// The inverse of an area's placement.
fn to_local(m: &Mat34) -> Mat34 {
    m.inverse()
}

/// Every candidate of `grid` over the XZ of `min..max`.
fn scan(
    grid: &Grid,
    min: Vec3,
    max: Vec3,
    layers: u32,
    tried: &mut u64,
    mut visit: impl FnMut(f32, f32, u32, Dice),
) -> Result<(), String> {
    let (x0, x1) = grid.range(min.x, max.x);
    let (z0, z1) = grid.range(min.z, max.z);
    count(tried, x0, x1, z0, z1, layers)?;
    for iz in z0..=z1 {
        for ix in x0..=x1 {
            for k in 0..layers {
                let (x, z, dice) = grid.candidate(0, ix, iz, k);
                visit(x, z, k, dice);
            }
        }
    }
    Ok(())
}

fn count(tried: &mut u64, a0: i32, a1: i32, b0: i32, b1: i32, layers: u32) -> Result<(), String> {
    let side = |lo: i32, hi: i32| (hi as i64 - lo as i64 + 1).max(0) as u64;
    *tried = tried.saturating_add(
        side(a0, a1)
            .saturating_mul(side(b0, b1))
            .saturating_mul(layers as u64),
    );
    if *tried > MAX_CANDIDATES {
        return Err(format!(
            "more than {MAX_CANDIDATES} candidate plants: make the area smaller or `per_m2` lower"
        ));
    }
    Ok(())
}

/// The candidates on one triangle: a grid in the plane across its dominant
/// axis (y first, so a floor uses x and z), thinned by how much the triangle
/// is tilted out of it so the density holds per square metre of surface.
fn on_triangle(
    grid: &Grid,
    tri: &[Vec3; 3],
    density: f32,
    tried: &mut u64,
    mut visit: impl FnMut(Vec3, Vec3, f32, u32, Dice),
) -> Result<(), String> {
    let n = (tri[1] - tri[0]).cross(tri[2] - tri[0]);
    let len2 = n.dot(n);
    if len2.is_nan() || len2 <= 1e-12 {
        return Ok(());
    }
    let n = n.normalized();
    let (ax, ay, az) = (n.x.abs(), n.y.abs(), n.z.abs());
    let axis = if ay >= ax && ay >= az {
        1
    } else if ax >= az {
        0
    } else {
        2
    };
    let pick = |v: Vec3| match axis {
        0 => (v.z, v.y, v.x),
        1 => (v.x, v.z, v.y),
        _ => (v.x, v.y, v.z),
    };
    let pts = tri.map(pick);
    let facing = pick(n).2;
    let weight = density / facing.abs().max(0.5);
    let plane = 1 + axis as u32 * 2 + (facing < 0.0) as u32;
    let min = |f: fn(&(f32, f32, f32)) -> f32| pts.iter().map(f).fold(f32::MAX, f32::min);
    let max = |f: fn(&(f32, f32, f32)) -> f32| pts.iter().map(f).fold(f32::MIN, f32::max);
    let (a0, a1) = grid.range(min(|p| p.0), max(|p| p.0));
    let (b0, b1) = grid.range(min(|p| p.1), max(|p| p.1));
    let layers = layers(weight);
    count(tried, a0, a1, b0, b1, layers)?;
    // Twice the projected area, signed: which side of an edge is inside.
    let edge = |p: (f32, f32, f32), q: (f32, f32, f32), a: f32, b: f32| {
        (q.0 - p.0) * (b - p.1) - (q.1 - p.1) * (a - p.0)
    };
    let area = edge(pts[0], pts[1], pts[2].0, pts[2].1);
    if area == 0.0 {
        return Ok(());
    }
    for ib in b0..=b1 {
        for ia in a0..=a1 {
            for k in 0..layers {
                let (a, b, dice) = grid.candidate(plane, ia, ib, k);
                if dice.get(0) >= (weight - k as f32).clamp(0.0, 1.0) {
                    continue;
                }
                let mut w = [0.0f32; 3];
                let mut inside = true;
                for e in 0..3 {
                    let (p, q) = (pts[(e + 1) % 3], pts[(e + 2) % 3]);
                    let v = edge(p, q, a, b) / area;
                    // A point on a shared edge belongs to the one triangle
                    // whose edge runs "up or right".
                    let owns = {
                        let (dx, dy) = if area > 0.0 {
                            (q.0 - p.0, q.1 - p.1)
                        } else {
                            (p.0 - q.0, p.1 - q.1)
                        };
                        dy > 0.0 || (dy == 0.0 && dx > 0.0)
                    };
                    inside &= v > 0.0 || (v == 0.0 && owns);
                    w[e] = v;
                }
                if !inside {
                    continue;
                }
                let pos = tri[0] * w[0] + tri[1] * w[1] + tri[2] * w[2];
                visit(pos, n, weight, k, dice);
            }
        }
    }
    Ok(())
}

/// The scatter as a `TFOL` blob ([`trino_core::foliage`]): the rules'
/// species, and per 8 m patch its bounds and one run of plants per species,
/// lowest rank first. `radius` is, species by species, the farthest vertex of
/// its model from the pivot: what the patches are culled with (a species
/// without one counts as a point).
pub fn encode(rules: &FoliageRules, plants: &[Plant], radius: &[f32]) -> Vec<u8> {
    let mut patches: BTreeMap<(i32, i32), Vec<&Plant>> = BTreeMap::new();
    for p in plants {
        let (px, pz) = p.patch();
        patches.entry((pz, px)).or_default().push(p);
    }
    let mut species = Vec::new();
    for (i, (id, wind)) in rules.blob_species().into_iter().enumerate() {
        let largest = rules.species[i].scale.1;
        let reach = radius.get(i).copied().unwrap_or(0.0) * largest * foliage::MAX_WIDEN;
        let casts = rules.species[i].shadow;
        species.extend_from_slice(&foliage::pack_species(id, wind, reach, casts));
    }
    let (mut table, mut runs, mut data) = (Vec::new(), Vec::new(), Vec::new());
    let (mut run_count, mut plant_count) = (0u32, 0u32);
    let patch_count = patches.len() as u32;
    for ((pz, px), mut list) in patches {
        list.sort_by_key(|p| (p.species, p.rank, p.pos.x.to_bits(), p.pos.z.to_bits()));
        let mut min = list[0].pos;
        let mut max = list[0].pos;
        for p in &list {
            min = Vec3::new(min.x.min(p.pos.x), min.y.min(p.pos.y), min.z.min(p.pos.z));
            max = Vec3::new(max.x.max(p.pos.x), max.y.max(p.pos.y), max.z.max(p.pos.z));
        }
        let first_run = run_count;
        for run in list.chunk_by(|a, b| a.species == b.species) {
            runs.extend_from_slice(&run[0].species.to_le_bytes());
            runs.extend_from_slice(&[0, 0]);
            runs.extend_from_slice(&plant_count.to_le_bytes());
            runs.extend_from_slice(&(run.len() as u32).to_le_bytes());
            for p in run {
                data.extend_from_slice(&foliage::pack_plant(
                    (min, max),
                    p.pos,
                    p.up,
                    p.yaw,
                    p.scale,
                    p.tint,
                    (p.rank >> 24) as u8,
                ));
            }
            run_count += 1;
            plant_count += run.len() as u32;
        }
        for v in [px, pz] {
            table.extend_from_slice(&v.to_le_bytes());
        }
        for v in [min.x, min.y, min.z, max.x, max.y, max.z] {
            table.extend_from_slice(&v.to_le_bytes());
        }
        table.extend_from_slice(&first_run.to_le_bytes());
        table.extend_from_slice(&(run_count - first_run).to_le_bytes());
    }
    let mut out = Vec::with_capacity(
        foliage::HEADER_BYTES + species.len() + table.len() + runs.len() + data.len(),
    );
    out.extend_from_slice(foliage::TFOL_MAGIC);
    out.extend_from_slice(&foliage::TFOL_VERSION.to_le_bytes());
    out.extend_from_slice(&((species.len() / foliage::SPECIES_BYTES) as u16).to_le_bytes());
    for v in [patch_count, run_count, plant_count] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&PATCH_SIZE.to_le_bytes());
    for part in [species, table, runs, data] {
        out.extend(part);
    }
    out
}

/// The payload of the TSCN chunk [`foliage::FOLI_TAG`]: the blobs a scene's
/// plants are in, read back by [`foliage::foli_ids`] (TSCN v26).
pub fn foli_chunk(blobs: &[u32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + blobs.len() * 4);
    out.extend_from_slice(&(blobs.len() as u32).to_le_bytes());
    for id in blobs {
        out.extend_from_slice(&id.to_le_bytes());
    }
    out
}
