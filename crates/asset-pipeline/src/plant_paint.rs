//! A lawn's hand paint (issue #374, ADR 0130 §11): the density a person
//! painted over a foliage area and the plants they took out, as text beside
//! the scene (`paint/<scene>/<entity>.plants.ron`).
//!
//! ```ron
//! (
//!     version: 1,
//!     cell: 0.25,
//!     density: [(x: -8, z: 3, v: "0000ff80")],
//!     out: [(at: (1.2, 0.0, -3.4), r: 0.15)],
//! )
//! ```
//!
//! Both are kept by place, in the entity's own space, so a new scatter
//! (another seed, other rules, a wall moved) keeps them. `density` holds the
//! share of the rules' plants that grow in a cell of `cell` metres (`00`
//! none, `ff` all; a cell not written is all): a row is a run along +x from
//! cell `(x, z)`, two hex digits a cell. `out` is a cylinder of radius `r`,
//! [`REACH`] (or `r`) up and down, in which nothing grows.
//!
//! The brush's strokes are here too: the editor and `cargo xtask foliage
//! paint` make the same file from the same dabs.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use trino_core::{Mat34, Vec3};

use crate::paint::{Tool, falloff};

/// The suffix of a lawn's paint file.
pub const PLANTS_SUFFIX: &str = ".plants.ron";
pub const PLANTS_VERSION: u32 = 1;
/// The side of a painted cell a new file has, metres.
pub const DEFAULT_CELL: f32 = 0.25;
/// Most painted cells a file holds.
pub const MAX_CELLS: usize = 1 << 18;
/// Most plants a file takes out.
pub const MAX_OUT: usize = 4096;
/// How far up and down a hole reaches at least, metres: the ground may move
/// under it.
pub const REACH: f32 = 1.0;
/// The widest hole, metres.
const MAX_HOLE: f32 = 8.0;
/// The farthest painted cell from the entity, in cells.
const MAX_CELL_AT: i32 = 1 << 16;
/// The farthest hole from the entity, metres.
const MAX_AT: f32 = 100_000.0;
/// The widest dab, in the entity's units.
const MAX_DAB: f32 = 64.0;
/// The side of a bin of holes, metres.
const BIN: f32 = 1.0;

/// A plant taken out.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Hole {
    pub at: (f32, f32, f32),
    pub r: f32,
}

/// What a person painted on one lawn.
#[derive(Clone, Debug, PartialEq)]
pub struct PlantPaint {
    pub cell: f32,
    /// `(z, x)` of each cell that is not all, and its share of 255.
    cells: BTreeMap<(i32, i32), u8>,
    pub out: Vec<Hole>,
}

impl Default for PlantPaint {
    fn default() -> Self {
        PlantPaint {
            cell: DEFAULT_CELL,
            cells: BTreeMap::new(),
            out: Vec::new(),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Text {
    version: u32,
    #[serde(default = "default_cell")]
    cell: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    density: Vec<Row>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    out: Vec<Hole>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Row {
    x: i32,
    z: i32,
    v: String,
}

fn default_cell() -> f32 {
    DEFAULT_CELL
}

impl PlantPaint {
    /// A file's text, checked.
    pub fn parse(text: &str) -> Result<PlantPaint, String> {
        let read: Text =
            ron::from_str(text).map_err(|e| format!("line {}: {}", e.span.start.line, e.code))?;
        if read.version != PLANTS_VERSION {
            return Err(format!(
                "version {} is not one this engine reads ({PLANTS_VERSION})",
                read.version
            ));
        }
        if !(0.05..=4.0).contains(&read.cell) {
            return Err(format!("cell {} is outside 0.05..=4", read.cell));
        }
        if read.out.len() > MAX_OUT {
            return Err(format!(
                "{} plants out, the most is {MAX_OUT}",
                read.out.len()
            ));
        }
        for (i, hole) in read.out.iter().enumerate() {
            let (x, y, z) = hole.at;
            if ![x, y, z].iter().all(|v| v.abs() <= MAX_AT) {
                return Err(format!("out[{i}].at is not within {MAX_AT} m"));
            }
            if !(hole.r > 0.0 && hole.r <= MAX_HOLE) {
                return Err(format!(
                    "out[{i}].r {} must be above 0 and at most {MAX_HOLE}",
                    hole.r
                ));
            }
        }
        let mut seen = BTreeMap::new();
        let mut painted = 0usize;
        for (i, row) in read.density.iter().enumerate() {
            let at = |what: &str| format!("density[{i}]: {what}");
            let digits = row.v.as_bytes();
            if digits.is_empty() || !digits.len().is_multiple_of(2) {
                return Err(at("`v` is two hex digits a cell"));
            }
            let len = digits.len() / 2;
            painted += len;
            if painted > MAX_CELLS {
                return Err(at(&format!("more than {MAX_CELLS} painted cells")));
            }
            let within = |v: i64| v.unsigned_abs() <= MAX_CELL_AT as u64;
            if !within(row.x as i64) || !within(row.z as i64) || !within(row.x as i64 + len as i64)
            {
                return Err(at(&format!(
                    "further than {MAX_CELL_AT} cells from the entity"
                )));
            }
            for (k, pair) in digits.as_chunks::<2>().0.iter().enumerate() {
                let hex = |c: u8| (c as char).to_digit(16);
                let (Some(hi), Some(lo)) = (hex(pair[0]), hex(pair[1])) else {
                    return Err(at("`v` holds something that is not a hex digit"));
                };
                let cell = (row.z, row.x + k as i32);
                if seen.insert(cell, (hi * 16 + lo) as u8).is_some() {
                    return Err(at(&format!(
                        "cell ({}, {}) is painted twice",
                        cell.1, cell.0
                    )));
                }
            }
        }
        seen.retain(|_, v| *v != 255);
        Ok(PlantPaint {
            cell: read.cell,
            cells: seen,
            out: read.out,
        })
    }

    /// The file's text: the same paint, the same bytes.
    pub fn write(&self) -> String {
        let mut rows: Vec<Row> = Vec::new();
        for (&(z, x), &v) in &self.cells {
            match rows.last_mut() {
                Some(row) if row.z == z && row.x + (row.v.len() / 2) as i32 == x => {
                    row.v.push_str(&format!("{v:02x}"));
                }
                _ => rows.push(Row {
                    x,
                    z,
                    v: format!("{v:02x}"),
                }),
            }
        }
        let text = Text {
            version: PLANTS_VERSION,
            cell: self.cell,
            density: rows,
            out: self.out.clone(),
        };
        let config = trino_scene::pretty_config().struct_names(false);
        let mut out = ron::ser::to_string_pretty(&text, config).expect("serialization cannot fail");
        out.push('\n');
        out
    }

    /// Nothing painted and nothing taken out.
    pub fn is_empty(&self) -> bool {
        self.cells.is_empty() && self.out.is_empty()
    }

    /// The cells that are not all, `(x, z, share of 255)`, by row.
    pub fn cells(&self) -> impl Iterator<Item = (i32, i32, u8)> + '_ {
        self.cells.iter().map(|(&(z, x), &v)| (x, z, v))
    }

    pub fn get(&self, x: i32, z: i32) -> u8 {
        self.cells.get(&(z, x)).copied().unwrap_or(255)
    }

    /// The painted cells of a rectangle, `(x, z)`: what one dab reaches,
    /// without a walk of the whole lawn.
    pub fn cells_in(
        &self,
        x: std::ops::RangeInclusive<i32>,
        z: std::ops::RangeInclusive<i32>,
    ) -> impl Iterator<Item = (i32, i32)> + '_ {
        let (x0, x1) = (*x.start(), *x.end());
        z.flat_map(move |z| {
            let row = (x0 <= x1).then(|| self.cells.range((z, x0)..=(z, x1)));
            row.into_iter().flatten().map(|(&(z, x), _)| (x, z))
        })
    }

    /// No more plant can be taken out: the file holds [`MAX_OUT`].
    pub fn out_full(&self) -> bool {
        self.out.len() >= MAX_OUT
    }

    /// Set a cell; `false` when the file is full.
    fn set(&mut self, x: i32, z: i32, v: u8) -> bool {
        if v == 255 {
            self.cells.remove(&(z, x));
            return true;
        }
        if self.cells.len() >= MAX_CELLS && !self.cells.contains_key(&(z, x)) {
            return false;
        }
        self.cells.insert((z, x), v);
        true
    }

    /// The share, 0 to 1, of the painted density at `(x, z)`, bilinear
    /// between the cells' centres. The holes are not in it ([`Holes`]).
    pub fn share(&self, x: f32, z: f32) -> f32 {
        if self.cells.is_empty() {
            return 1.0;
        }
        let (gx, gz) = (x / self.cell - 0.5, z / self.cell - 0.5);
        let (x0, z0) = (gx.floor(), gz.floor());
        let (fx, fz) = (gx - x0, gz - z0);
        let (x0, z0) = (x0 as i32, z0 as i32);
        let at = |dx: i32, dz: i32| self.get(x0.saturating_add(dx), z0.saturating_add(dz)) as f32;
        let near = at(0, 0) + (at(1, 0) - at(0, 0)) * fx;
        let far = at(0, 1) + (at(1, 1) - at(0, 1)) * fx;
        ((near + (far - near) * fz) / 255.0).clamp(0.0, 1.0)
    }

    /// Take out the plants within `r` of `at`.
    pub fn take(&mut self, at: Vec3, r: f32) -> bool {
        let r = r.clamp(0.001, MAX_HOLE);
        let covered = self.out.iter().any(|h| {
            let (dx, dz) = (h.at.0 - at.x, h.at.2 - at.z);
            (dx * dx + dz * dz).sqrt() + r <= h.r && (h.at.1 - at.y).abs() < REACH * 0.5
        });
        if covered || self.out.len() >= MAX_OUT || !at.x.is_finite() || !at.z.is_finite() {
            return false;
        }
        self.out.push(Hole {
            at: (at.x, at.y, at.z),
            r,
        });
        true
    }
}

/// The holes of a paint, by where they are.
#[derive(Default)]
pub struct Holes {
    bins: BTreeMap<(i32, i32), Vec<Hole>>,
}

impl Holes {
    pub fn new(paint: &PlantPaint) -> Holes {
        let mut bins: BTreeMap<(i32, i32), Vec<Hole>> = BTreeMap::new();
        let bin = |v: f32| (v / BIN).floor() as i32;
        for &hole in &paint.out {
            let (x, _, z) = hole.at;
            for ix in bin(x - hole.r)..=bin(x + hole.r) {
                for iz in bin(z - hole.r)..=bin(z + hole.r) {
                    bins.entry((ix, iz)).or_default().push(hole);
                }
            }
        }
        Holes { bins }
    }

    /// Whether `p` is in one.
    pub fn takes(&self, p: Vec3) -> bool {
        let key = ((p.x / BIN).floor() as i32, (p.z / BIN).floor() as i32);
        self.bins.get(&key).is_some_and(|holes| {
            holes.iter().any(|h| {
                let (dx, dz) = (p.x - h.at.0, p.z - h.at.2);
                dx * dx + dz * dz <= h.r * h.r && (p.y - h.at.1).abs() <= h.r.max(REACH)
            })
        })
    }
}

/// The widest hole a taken out plant leaves, metres.
pub const TAKEN: f32 = 0.15;

/// The plant a click at `(x, z)` takes, among `plants` (world), and the radius
/// of its hole: the nearest within `within` metres, with a hole that takes no
/// other plant.
pub fn pick_plant(plants: &[Vec3], x: f32, z: f32, within: f32) -> Option<(Vec3, f32)> {
    let flat = |a: Vec3, b: Vec3| {
        let (dx, dz) = (a.x - b.x, a.z - b.z);
        (dx * dx + dz * dz).sqrt()
    };
    let at = Vec3::new(x, 0.0, z);
    let (i, _) = (plants.iter().enumerate())
        .map(|(i, &p)| (i, flat(p, at)))
        .filter(|&(_, d)| d <= within)
        .min_by(|a, b| a.1.total_cmp(&b.1))?;
    let plant = plants[i];
    let next = (plants.iter().enumerate())
        .filter(|&(j, _)| j != i)
        .map(|(_, &p)| flat(p, plant))
        .fold(f32::MAX, f32::min);
    Some((plant, (next * 0.6).clamp(0.02, TAKEN)))
}

/// A world point and a world length in the space a paint is kept in: that of
/// the entity placed by `matrix`.
pub struct Local {
    to: Mat34,
    from: Mat34,
    /// Units of the entity a metre, across its XZ.
    scale: f32,
}

impl Local {
    pub fn new(matrix: &Mat34) -> Local {
        let to = matrix.inverse();
        let length = |v: Vec3| v.dot(v).sqrt();
        let x =
            length(to.transform_point(Vec3::new(1.0, 0.0, 0.0)) - to.transform_point(Vec3::ZERO));
        let z =
            length(to.transform_point(Vec3::new(0.0, 0.0, 1.0)) - to.transform_point(Vec3::ZERO));
        let scale = (x + z) * 0.5;
        Local {
            to,
            from: *matrix,
            scale: if scale.is_finite() && scale > 0.0 {
                scale
            } else {
                1.0
            },
        }
    }

    pub fn point(&self, world: Vec3) -> Vec3 {
        self.to.transform_point(world)
    }

    pub fn world(&self, local: Vec3) -> Vec3 {
        self.from.transform_point(local)
    }

    pub fn length(&self, metres: f32) -> f32 {
        metres * self.scale
    }
}

/// One stroke of the brush over a lawn's density: a cell moves toward the
/// value by the most any dab of the stroke weighed on it, so going over a
/// place twice in one stroke paints it no more.
pub struct PlantStroke {
    tool: Tool,
    /// The share it paints, of 255.
    value: u8,
    before: BTreeMap<(i32, i32), u8>,
    reached: BTreeMap<(i32, i32), f32>,
    /// A cell was left as it was: the file holds [`MAX_CELLS`].
    pub full: bool,
}

impl PlantStroke {
    pub fn new(paint: &PlantPaint, tool: Tool, value: u8) -> PlantStroke {
        PlantStroke {
            tool,
            value,
            before: paint.cells.clone(),
            reached: BTreeMap::new(),
            full: false,
        }
    }

    fn was(&self, x: i32, z: i32) -> f32 {
        self.before.get(&(z, x)).copied().unwrap_or(255) as f32
    }

    /// A dab at `center` (`x`, `z`), all in the entity's units. Did it change
    /// anything? `Tool::Erase` takes the paint off again, the taken out
    /// plants within the dab too.
    pub fn dab(
        &mut self,
        paint: &mut PlantPaint,
        center: Vec3,
        radius: f32,
        soft: f32,
        strength: f32,
    ) -> bool {
        let radius = radius.clamp(0.0, MAX_DAB);
        if radius.is_nan() || !center.x.is_finite() || !center.z.is_finite() {
            return false;
        }
        let mut changed = false;
        if self.tool == Tool::Erase {
            let before = paint.out.len();
            // (By XZ alone: a hole is at its plant's height, the dab at
            // the brush's.)
            paint.out.retain(|h| {
                let (dx, dz) = (h.at.0 - center.x, h.at.2 - center.z);
                dx * dx + dz * dz > radius * radius
            });
            changed = paint.out.len() != before;
        }
        let cell = paint.cell;
        let at = |v: f32| (v / cell).floor() as i32;
        // (The last cell a file may hold ends at `MAX_CELL_AT`.)
        let bound = |v: i32| v.clamp(-MAX_CELL_AT, MAX_CELL_AT - 1);
        for z in bound(at(center.z - radius))..=bound(at(center.z + radius)) {
            for x in bound(at(center.x - radius))..=bound(at(center.x + radius)) {
                let (dx, dz) = (
                    (x as f32 + 0.5) * cell - center.x,
                    (z as f32 + 0.5) * cell - center.z,
                );
                let w =
                    falloff((dx * dx + dz * dz).sqrt(), radius, soft) * strength.clamp(0.0, 1.0);
                let reached = self.reached.get(&(z, x)).copied().unwrap_or(0.0);
                if w <= reached {
                    continue;
                }
                self.reached.insert((z, x), w);
                let old = self.was(x, z);
                let goal = match self.tool {
                    Tool::Paint => self.value as f32,
                    Tool::Erase => 255.0,
                    Tool::Smooth => {
                        let around = self.was(x - 1, z)
                            + self.was(x + 1, z)
                            + self.was(x, z - 1)
                            + self.was(x, z + 1);
                        (old + around) / 5.0
                    }
                };
                let new = (old + (goal - old) * w).round().clamp(0.0, 255.0) as u8;
                if paint.get(x, z) != new {
                    match paint.set(x, z, new) {
                        true => changed = true,
                        false => self.full = true,
                    }
                }
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_reads_back_as_written_and_says_what_is_wrong() {
        let mut p = PlantPaint::default();
        let mut stroke = PlantStroke::new(&p, Tool::Paint, 0);
        assert!(stroke.dab(&mut p, Vec3::new(1.0, 0.0, -2.0), 0.6, 0.5, 1.0));
        assert!(p.take(Vec3::new(3.0, 0.5, 3.0), 0.2));
        let text = p.write();
        assert_eq!(PlantPaint::parse(&text), Ok(p.clone()), "{text}");
        assert_eq!(PlantPaint::parse(&text).unwrap().write(), text);
        for (bad, says) in [
            ("(version: 2)", "version 2"),
            ("(version: 1, cell: 0.0)", "cell 0"),
            ("(version: 1, density: [(x: 0, z: 0, v: \"0\")])", "two hex"),
            (
                "(version: 1, density: [(x: 0, z: 0, v: \"zz\")])",
                "hex digit",
            ),
            (
                "(version: 1, density: [(x: 0, z: 0, v: \"0000\"), (x: 1, z: 0, v: \"00\")])",
                "twice",
            ),
            (
                "(version: 1, density: [(x: 2000000000, z: 0, v: \"00\")])",
                "further",
            ),
            (
                "(version: 1, out: [(at: (0.0, 0.0, 0.0), r: 0.0)])",
                "out[0].r",
            ),
            (
                "(version: 1, out: [(at: (inf, 0.0, 0.0), r: 1.0)])",
                "out[0].at",
            ),
            ("(version: 1, what: 3)", "line 1"),
        ] {
            let e = PlantPaint::parse(bad).unwrap_err();
            assert!(e.contains(says), "{bad}: {e}");
        }
    }

    #[test]
    fn a_stroke_paints_once_and_erase_takes_it_back() {
        let mut p = PlantPaint::default();
        let at = Vec3::new(0.0, 0.0, 0.0);
        let mut half = PlantStroke::new(&p, Tool::Paint, 0);
        half.dab(&mut p, at, 1.0, 0.0, 0.5);
        let once = p.clone();
        // Over the same place in the same stroke: no more.
        assert!(!half.dab(&mut p, at, 1.0, 0.0, 0.5));
        assert_eq!(p, once);
        assert_eq!(p.get(0, 0), 128);
        assert!((p.share(0.125, 0.125) - 128.0 / 255.0).abs() < 1e-6);
        // Far from it, all grows.
        assert_eq!(p.share(5.0, 5.0), 1.0);
        p.take(at, 0.2);
        let mut erase = PlantStroke::new(&p, Tool::Erase, 0);
        assert!(erase.dab(&mut p, at, 2.0, 0.0, 1.0));
        assert!(p.is_empty(), "{p:?}");
    }

    #[test]
    fn a_hole_takes_what_stands_in_it_a_meter_up_and_down() {
        let mut p = PlantPaint::default();
        p.take(Vec3::new(2.0, 1.0, 3.0), 0.15);
        let holes = Holes::new(&p);
        assert!(holes.takes(Vec3::new(2.1, 1.0, 3.0)));
        assert!(holes.takes(Vec3::new(2.0, 1.9, 3.0)));
        assert!(!holes.takes(Vec3::new(2.0, 2.2, 3.0)));
        assert!(!holes.takes(Vec3::new(2.2, 1.0, 3.0)));
    }

    #[test]
    fn a_click_takes_one_plant_and_no_neighbour() {
        let plants = [
            Vec3::new(0.0, 0.0, 0.0),
            Vec3::new(0.1, 0.0, 0.0),
            Vec3::new(2.0, 0.0, 0.0),
        ];
        let (at, r) = pick_plant(&plants, 0.01, 0.0, 0.5).unwrap();
        assert_eq!(at, plants[0]);
        let mut p = PlantPaint::default();
        p.take(at, r);
        let holes = Holes::new(&p);
        assert!(holes.takes(plants[0]) && !holes.takes(plants[1]));
        assert_eq!(pick_plant(&plants, 1.0, 0.0, 0.5), None);
    }

    #[test]
    fn a_stroke_at_the_farthest_cell_writes_a_file_that_reads() {
        for far in [16_384.1, -16_384.1] {
            let mut p = PlantPaint::default();
            let mut stroke = PlantStroke::new(&p, Tool::Paint, 0);
            assert!(stroke.dab(&mut p, Vec3::new(far, 0.0, 0.0), 0.3, 0.0, 1.0));
            assert!(stroke.dab(&mut p, Vec3::new(0.0, 0.0, far), 0.3, 0.0, 1.0));
            assert_eq!(PlantPaint::parse(&p.write()), Ok(p.clone()), "at {far}");
        }
    }

    #[test]
    fn a_full_file_says_so() {
        let mut p = PlantPaint::default();
        let mut stroke = PlantStroke::new(&p, Tool::Paint, 0);
        stroke.dab(&mut p, Vec3::ZERO, 64.0, 0.0, 1.0);
        assert!(!stroke.full);
        stroke.dab(&mut p, Vec3::new(200.0, 0.0, 0.0), 64.0, 0.0, 1.0);
        assert!(stroke.full);
        assert_eq!(p.cells().count(), MAX_CELLS);
        assert!(PlantPaint::parse(&p.write()).is_ok());
    }

    #[test]
    fn the_cells_of_a_rectangle_are_those_painted_in_it() {
        let mut p = PlantPaint::default();
        let mut stroke = PlantStroke::new(&p, Tool::Paint, 0);
        stroke.dab(&mut p, Vec3::ZERO, 1.0, 0.0, 1.0);
        let all: Vec<(i32, i32)> = (p.cells().map(|c| (c.0, c.1)))
            .filter(|&(x, z)| (-1..=2).contains(&x) && (0..=1).contains(&z))
            .collect();
        assert!(!all.is_empty());
        assert_eq!(p.cells_in(-1..=2, 0..=1).collect::<Vec<_>>(), all);
    }

    #[test]
    fn a_scaled_entity_keeps_its_paint_in_its_own_units() {
        let local = Local::new(&Mat34::from_trs(
            Vec3::new(4.0, 0.0, 0.0),
            trino_core::math3d::Quat::IDENTITY,
            Vec3::new(2.0, 1.0, 2.0),
        ));
        assert!((local.point(Vec3::new(6.0, 0.0, 2.0)).x - 1.0).abs() < 1e-5);
        assert!((local.length(1.0) - 0.5).abs() < 1e-5);
    }
}
