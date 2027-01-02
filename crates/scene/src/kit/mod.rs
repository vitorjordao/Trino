//! Modular kits (issue #370, ADR 0126): `kits/<name>.kit.ron` names parts
//! (prefabs) with a footprint in cells, how their `snap.<type>` sockets join,
//! and runs (segments repeated along a path).
//!
//! ```ron
//! (
//!     footprint: (3.0, 3.0, 3.0), snap: 1.5, foundation: 4.0,
//!     parts: [
//!         (name: "wall", kind: "wall", prefabs: ["prefabs/kit/wall_a"], cells: (1, 1, 1)),
//!     ],
//!     joins: [("wall.side", "wall.side")],
//! )
//! ```
//!
//! **Sockets** are glTF empties `snap.<type>` (`snap.<type>.<anything>` to name
//! several of one type), baked as markers (`MRKR`). A socket's facing is its
//! local +Z in glTF: in Blender, the empty's -Y.
//!
//! **A part's origin** is the middle of its footprint's floor: its box is
//! `x`, `z` within half of `footprint * cells` and `y` from 0 up (a part of
//! kind `foundation` goes down instead), each side plus `overhang`.
//!
//! The checks ([`check`]), the socket math ([`place`], [`snap`]), the stress
//! scene ([`stress`]), [`loosen`], the floating foundations ([`ground`]) and
//! the runs ([`crate::run`]) are pure functions: no file access.

pub mod check;
pub mod geom;
pub mod ground;
pub mod loosen;
pub mod place;
pub mod scene;
pub mod snap;
pub mod stress;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::Target;
use crate::anim::{bare, bare_ser};

/// Where a project's kits are.
pub const KITS_DIR: &str = "kits";
/// A kit file is `<name>.kit.ron`.
pub const KIT_EXT: &str = ".kit.ron";

/// The tolerance of sizes and positions, meters.
pub const TOL: f32 = 0.01;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Kit {
    /// The size of one cell, meters: x (width), y (height), z (depth).
    pub footprint: [f32; 3],
    /// The step a level is built on, usually half the footprint.
    pub snap: f32,
    /// How far down a `foundation` part must reach, meters.
    pub foundation: f32,
    /// The grid sockets must sit on (default `snap / 2`).
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub socket_grid: Option<f32>,
    /// How far two parts hide a move apart, meters (what Loosen respects;
    /// default 0.05).
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub hide: Option<f32>,
    /// The kit's surface palette (#367, `surfaces/<name>`): `kit check` holds
    /// the parts' palette models to it.
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub palette: Option<String>,
    /// The kit's trim sheet (#369): the name of a layout under
    /// `assets/trims/`. `kit check` holds the faces that draw its sheets to
    /// one strip each.
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub trims: Option<String>,
    /// Pixels per meter the parts are made for (#363): `kit check` holds
    /// each textured submesh to it, within `[art] tolerance`, on the PC's
    /// pictures.
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub texel_density: Option<f32>,
    /// The builds the parts are for (`pc`, `n64`, `3ds`, `web`; none written:
    /// every one). `kit check` leaves the others out: a kit a console draws a
    /// light copy of has no mesh there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub platforms: Vec<String>,
    pub parts: Vec<Part>,
    /// Which sockets may meet: `("wall.side", "corner.side")`, each side a
    /// part's kind or name, a dot and a socket type. Both ways round.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub joins: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub runs: Vec<Run>,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub name: String,
    /// What it is (`wall`, `corner`, `foundation`, `roof`, `stair`, ...):
    /// parts of one kind can replace each other.
    pub kind: String,
    /// Its variants, as prefabs (`prefabs/kit/wall_a`).
    pub prefabs: Vec<String>,
    /// Its size in cells.
    #[serde(default = "one_cell")]
    pub cells: [u32; 3],
    /// How far it may reach past its box, meters (a roof's eave).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub overhang: f32,
    /// It closes a row (a roof's verge): in a lateral join of two socket types
    /// it has one of the two only. Any other part is told when one is missing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub end_piece: bool,
}

fn one_cell() -> [u32; 3] {
    [1; 3]
}

fn is_zero(v: &f32) -> bool {
    *v == 0.0
}

/// A segment and a cap repeated along a path.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Run {
    pub name: String,
    /// The variants of the piece that is repeated: modeled along +X, its
    /// origin in the middle of its floor.
    pub segments: Vec<String>,
    /// Put on every segment, at the segment's own place.
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub cap: Option<String>,
    /// Put at both ends of an open path, modeled reaching out along +X from
    /// its origin.
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub ends: Option<String>,
    /// The sharpest turn between two segments, degrees; a sharper one needs
    /// a corner part and `scene check` says where.
    #[serde(default = "max_turn")]
    pub max_turn: f32,
    /// A segment's length along +X (default: the footprint's width).
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub length: Option<f32>,
    /// A segment's thickness along Z, meters, for the joints at a turn
    /// (default: its model's). Say it when a platform bakes no model of the
    /// first segment, so every platform turns its corners alike.
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub depth: Option<f32>,
    /// The widest gap at a joint, meters.
    #[serde(default = "max_gap")]
    pub max_gap: f32,
    /// How far a segment may be stretched, as a share of its length.
    #[serde(default = "stretch")]
    pub stretch: f32,
}

fn max_turn() -> f32 {
    12.0
}

fn max_gap() -> f32 {
    0.03
}

fn stretch() -> f32 {
    0.1
}

impl Kit {
    pub fn from_ron(text: &str) -> Result<Kit, String> {
        let kit: Kit = ron::from_str(text).map_err(|e| e.to_string())?;
        let problems = kit.problems();
        if problems.is_empty() {
            Ok(kit)
        } else {
            Err(problems.join("; "))
        }
    }

    pub fn load(path: &Path) -> Result<Kit, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        Kit::from_ron(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, crate::pretty_config()).expect("a kit serializes")
    }

    pub fn socket_grid(&self) -> f32 {
        self.socket_grid.unwrap_or(self.snap / 2.0)
    }

    /// Those of `asked` that the kit's parts are for.
    pub fn targets(&self, asked: &[Target]) -> Vec<Target> {
        let mine =
            |t: &Target| self.platforms.is_empty() || self.platforms.iter().any(|p| p == t.key());
        asked.iter().copied().filter(mine).collect()
    }

    pub fn hide(&self) -> f32 {
        self.hide.unwrap_or(0.05)
    }

    pub fn part(&self, name: &str) -> Option<&Part> {
        self.parts.iter().find(|p| p.name == name)
    }

    pub fn run(&self, name: &str) -> Option<&Run> {
        self.runs.iter().find(|r| r.name == name)
    }

    /// The part a prefab is a variant of.
    pub fn part_of(&self, prefab: &str) -> Option<&Part> {
        self.parts
            .iter()
            .find(|p| p.prefabs.iter().any(|x| x == prefab))
    }

    /// Every prefab of a part or run.
    pub fn prefabs(&self) -> BTreeSet<&str> {
        let parts = self.parts.iter().flat_map(|p| &p.prefabs);
        let runs = self
            .runs
            .iter()
            .flat_map(|r| r.segments.iter().chain(&r.cap).chain(&r.ends));
        parts.chain(runs).map(String::as_str).collect()
    }

    /// The parts a join side (`wall.side`) means: every part of that name or
    /// of that kind, and the socket type.
    pub fn join_side<'a>(&'a self, side: &'a str) -> Option<(Vec<&'a Part>, &'a str)> {
        let (who, socket) = side.rsplit_once('.')?;
        let parts: Vec<&Part> = self
            .parts
            .iter()
            .filter(|p| p.name == who || p.kind == who)
            .collect();
        if parts.is_empty() || socket.is_empty() {
            return None;
        }
        Some((parts, socket))
    }

    /// May a socket of type `a` on `pa` meet one of type `b` on `pb`?
    pub fn may_join(&self, pa: &Part, a: &str, pb: &Part, b: &str) -> bool {
        let fits = |side: &str, p: &Part, socket: &str| {
            self.join_side(side)
                .is_some_and(|(parts, s)| s == socket && parts.iter().any(|x| x.name == p.name))
        };
        self.joins
            .iter()
            .any(|(x, y)| (fits(x, pa, a) && fits(y, pb, b)) || (fits(x, pb, b) && fits(y, pa, a)))
    }

    /// What is wrong in the file itself, each message naming what it is about.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        let positive = |v: f32| v.is_finite() && v > 0.0;
        if !self.footprint.iter().all(|v| positive(*v)) {
            out.push("footprint: every side must be a positive number".into());
        }
        if !positive(self.snap) {
            out.push("snap: must be a positive number".into());
        }
        if !(self.foundation.is_finite() && self.foundation >= 0.0) {
            out.push("foundation: must be 0 or more".into());
        }
        if self.socket_grid.is_some_and(|v| !positive(v)) {
            out.push("socket_grid: must be a positive number".into());
        }
        if self.hide.is_some_and(|v| !(v.is_finite() && v >= 0.0)) {
            out.push("hide: must be 0 or more".into());
        }
        for name in &self.platforms {
            if !Target::ALL.iter().any(|t| t.key() == name) {
                out.push(format!("platforms: `{name}` is not pc, n64, 3ds or web"));
            }
        }
        if self.parts.is_empty() {
            out.push("parts: a kit needs at least one part".into());
        }
        let mut names = BTreeSet::new();
        for p in &self.parts {
            let at = format!("part `{}`", p.name);
            if p.name.is_empty() || p.name.contains('.') {
                out.push(format!("{at}: a name has no dot and is not empty"));
            }
            if !names.insert(p.name.as_str()) {
                out.push(format!("{at}: two parts have this name"));
            }
            if p.prefabs.is_empty() {
                out.push(format!("{at}: `prefabs` is empty"));
            }
            if p.cells.contains(&0) {
                out.push(format!("{at}: `cells` are 1 or more"));
            }
            if !(p.overhang.is_finite() && p.overhang >= 0.0) {
                out.push(format!("{at}: `overhang` is 0 or more"));
            }
        }
        for (a, b) in &self.joins {
            for side in [a, b] {
                if self.join_side(side).is_none() {
                    out.push(format!(
                        "join ({a}, {b}): `{side}` is not `<part or kind>.<socket type>`"
                    ));
                }
            }
        }
        let mut runs = BTreeSet::new();
        for r in &self.runs {
            let at = format!("run `{}`", r.name);
            if !runs.insert(r.name.as_str()) {
                out.push(format!("{at}: two runs have this name"));
            }
            if r.segments.is_empty() {
                out.push(format!("{at}: `segments` is empty"));
            }
            if !(r.max_turn.is_finite() && r.max_turn > 0.0 && r.max_turn < 180.0) {
                out.push(format!("{at}: `max_turn` is between 0 and 180 degrees"));
            }
            if r.length.is_some_and(|v| !positive(v)) {
                out.push(format!("{at}: `length` is a positive number"));
            }
            if r.depth.is_some_and(|v| !positive(v)) {
                out.push(format!("{at}: `depth` is a positive number"));
            }
            if !(r.max_gap.is_finite() && r.max_gap >= 0.0) {
                out.push(format!("{at}: `max_gap` is 0 or more"));
            }
            if !(r.stretch.is_finite() && r.stretch >= 0.0 && r.stretch < 1.0) {
                out.push(format!("{at}: `stretch` is a share from 0 up to 1"));
            }
        }
        out
    }
}

/// `kits/<name>.kit.ron` of a project, by name.
pub fn kit_files(root: &Path) -> Vec<(String, PathBuf)> {
    let top = root.join(KITS_DIR);
    let mut out = Vec::new();
    let mut folders = vec![top.clone()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
                continue;
            }
            let name = path.strip_prefix(&top).ok().and_then(|r| r.to_str());
            if let Some(name) = name.and_then(|r| r.strip_suffix(KIT_EXT)) {
                out.push((name.replace('\\', "/"), path.clone()));
            }
        }
    }
    out.sort();
    out
}

/// A project's kits; a file that does not load is an error message.
pub fn load_all(root: &Path) -> (Vec<(String, Kit)>, Vec<String>) {
    let (mut kits, mut errors) = (Vec::new(), Vec::new());
    for (name, path) in kit_files(root) {
        match Kit::load(&path) {
            Ok(k) => kits.push((name, k)),
            Err(e) => errors.push(e),
        }
    }
    (kits, errors)
}

/// The socket type of a marker name: `snap.side` and `snap.side.001` are
/// `side`; anything else is no socket.
pub fn socket_type(marker: &str) -> Option<&str> {
    let rest = marker.strip_prefix("snap.")?;
    let kind = rest.split('.').next().unwrap_or(rest);
    (!kind.is_empty()).then_some(kind)
}

#[cfg(test)]
mod tests {
    use super::*;

    const KIT: &str = r#"(
        footprint: (3.0, 3.0, 3.0), snap: 1.5, foundation: 4.0,
        palette: "surfaces/old_town", trims: "trims/house",
        parts: [
            (name: "wall", kind: "wall", prefabs: ["prefabs/kit/wall_a", "prefabs/kit/wall_b"], cells: (1, 1, 1)),
            (name: "wall_door", kind: "wall", prefabs: ["prefabs/kit/wall_door"]),
            (name: "corner_out", kind: "corner", prefabs: ["prefabs/kit/corner_a"]),
        ],
        joins: [("wall.side", "wall.side"), ("wall.side", "corner.side")],
        runs: [(name: "retaining_wall", segments: ["prefabs/kit/rw_a"], cap: "prefabs/kit/rw_cap", ends: "prefabs/kit/rw_end", max_turn: 12)],
    )"#;

    #[test]
    fn the_issue_example_loads_and_round_trips() {
        let kit = Kit::from_ron(KIT).unwrap();
        assert_eq!(kit.parts[1].cells, [1, 1, 1]);
        assert_eq!(kit.runs[0].cap.as_deref(), Some("prefabs/kit/rw_cap"));
        assert_eq!(kit.socket_grid(), 0.75);
        assert_eq!(Kit::from_ron(&kit.to_ron()).unwrap(), kit);
    }

    #[test]
    fn join_sides_mean_a_name_or_a_kind() {
        let kit = Kit::from_ron(KIT).unwrap();
        let (walls, socket) = kit.join_side("wall.side").unwrap();
        // `wall` is a part's name and a kind: every wall, the door's too.
        assert_eq!(walls.len(), 2);
        assert_eq!(socket, "side");
        let door = kit.part("wall_door").unwrap();
        let corner = kit.part("corner_out").unwrap();
        assert!(kit.may_join(corner, "side", &kit.parts[0], "side"));
        assert!(kit.may_join(door, "side", corner, "side"));
        assert!(!kit.may_join(corner, "side", corner, "side"));
    }

    #[test]
    fn a_bad_file_names_what_is_wrong() {
        let err = |from: &str, to: &str| Kit::from_ron(&KIT.replacen(from, to, 1)).unwrap_err();
        assert!(err("snap: 1.5", "snap: 0").contains("snap"));
        assert!(
            err(
                "\"wall.side\", \"wall.side\"",
                "\"gate.side\", \"wall.side\""
            )
            .contains("gate.side")
        );
        assert!(err("cells: (1, 1, 1)", "cells: (0, 1, 1)").contains("part `wall`"));
        assert!(err("name: \"wall_door\"", "name: \"wall\"").contains("two parts"));
        assert!(err("max_turn: 12", "max_turn: 200").contains("retaining_wall"));
        assert!(err("footprint:", "footprnt:").contains("footprnt"));
    }

    #[test]
    fn a_kit_says_which_builds_its_parts_are_for() {
        let all = Kit::from_ron(KIT).unwrap();
        assert_eq!(all.targets(&Target::ALL), Target::ALL.to_vec());
        let text = KIT.replacen("parts:", "platforms: [\"pc\", \"web\"], parts:", 1);
        let two = Kit::from_ron(&text).unwrap();
        assert_eq!(two.targets(&Target::ALL), vec![Target::Pc, Target::Web]);
        assert_eq!(two.targets(&[Target::N64]), Vec::new());
        assert_eq!(Kit::from_ron(&two.to_ron()).unwrap(), two);
        let bad = KIT.replacen("parts:", "platforms: [\"n64_expanded\"], parts:", 1);
        assert!(Kit::from_ron(&bad).unwrap_err().contains("n64_expanded"));
    }

    #[test]
    fn a_socket_is_a_snap_marker() {
        assert_eq!(socket_type("snap.side"), Some("side"));
        assert_eq!(socket_type("snap.side.001"), Some("side"));
        assert_eq!(socket_type("snap."), None);
        assert_eq!(socket_type("hand.l"), None);
    }
}
