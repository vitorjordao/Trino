//! Where a picked part goes under the pointer (issue #370): the nearest free
//! socket it may join, else the kit's grid. The editor's Kit tab is its one
//! caller; it is here so that it is tested without a window.

use trino_core::Vec3;
use trino_core::math3d::sqrt;

use super::geom::PartGeom;
use super::place::{Placement, is_side, mate};
use super::{Kit, Part, TOL};

/// A part already in the level.
pub struct Standing<'k> {
    pub part: &'k Part,
    /// In the world.
    pub geom: PartGeom,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Snapped {
    pub at: Placement,
    /// The socket it joins, in the world; `None` on the grid.
    pub socket: Option<Vec3>,
}

/// Cosine and sine of `turns` quarter turns.
pub fn quarter(turns: u8) -> (f32, f32) {
    [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0)][(turns % 4) as usize]
}

fn size(v: Vec3) -> f32 {
    sqrt(v.dot(v))
}

/// How far `p` is from the box.
fn outside(p: Vec3, min: Vec3, max: Vec3) -> f32 {
    let d = |v: f32, lo: f32, hi: f32| (lo - v).max(v - hi).max(0.0);
    size(Vec3::new(
        d(p.x, min.x, max.x),
        d(p.y, min.y, max.y),
        d(p.z, min.z, max.z),
    ))
}

/// The box of `geom`'s box, placed (quarter turns and any other yaw alike).
fn boxed(geom: &PartGeom, p: &Placement) -> (Vec3, Vec3) {
    let (a, b) = (geom.min, geom.max);
    let mut min = Vec3::new(f32::MAX, f32::MAX, f32::MAX);
    let mut max = Vec3::new(f32::MIN, f32::MIN, f32::MIN);
    for x in [a.x, b.x] {
        for y in [a.y, b.y] {
            for z in [a.z, b.z] {
                let v = p.point(Vec3::new(x, y, z));
                min = Vec3::new(min.x.min(v.x), min.y.min(v.y), min.z.min(v.z));
                max = Vec3::new(max.x.max(v.x), max.y.max(v.y), max.z.max(v.z));
            }
        }
    }
    (min, max)
}

/// How many sockets of `part` placed `at` sit on one they may join, facing
/// it.
fn meets(kit: &Kit, standing: &[Standing], part: &Part, local: &PartGeom, at: &Placement) -> usize {
    local
        .sockets
        .iter()
        .filter(|b| {
            let placed = at.socket(b);
            standing.iter().any(|s| {
                s.geom.sockets.iter().any(|a| {
                    size(a.pos - placed.pos) < TOL
                        && a.facing.dot(placed.facing) < -0.99
                        && kit.may_join(s.part, &a.kind, part, &b.kind)
                })
            })
        })
        .count()
}

/// Where `part` (`local`, in its own space) goes with the pointer at
/// `pointer` in the world and `turns` quarter turns asked for. A socket the
/// kit joins wins over the grid when the part it would place reaches within a
/// grid step of the pointer and no part stands there already; of two ways that
/// fit as well, the one nearer the asked turn.
pub fn snap_to(
    kit: &Kit,
    standing: &[Standing],
    part: &Part,
    local: &PartGeom,
    pointer: Vec3,
    turns: u8,
) -> Snapped {
    let (cos, sin) = quarter(turns);
    let asked = Placement {
        cos,
        sin,
        at: Vec3::ZERO,
    };
    let taken = 0.25 * kit.footprint[0].min(kit.footprint[2]);
    // (score, how far from the asked turn, where)
    let mut best: Option<(f32, f32, Snapped)> = None;
    for other in standing {
        for a in &other.geom.sockets {
            for b in &local.sockets {
                if !kit.may_join(other.part, &a.kind, part, &b.kind) {
                    continue;
                }
                let at = if is_side(a) {
                    mate(a, b)
                } else {
                    // A top or bottom keeps the asked turn.
                    mate(a, &asked.socket(b)).map(|m| Placement { cos, sin, at: m.at })
                };
                let Some(at) = at else {
                    continue;
                };
                let (min, max) = boxed(local, &at);
                let center = (min + max) * 0.5;
                if standing
                    .iter()
                    .any(|s| size((s.geom.min + s.geom.max) * 0.5 - center) < taken)
                {
                    continue;
                }
                let out = outside(pointer, min, max);
                if out > kit.snap {
                    continue;
                }
                // (A way that closes onto a second socket wins over one that
                // sticks out the other way.)
                let closes = meets(kit, standing, part, local, &at).saturating_sub(1);
                let score = out + 0.1 * size(center - pointer) - 0.5 * closes as f32;
                let turn = (at.cos - cos).abs() + (at.sin - sin).abs();
                let better = best.as_ref().is_none_or(|(s, t, _)| {
                    score < s - 0.05 || (score < s + 0.05 && turn < t - 1e-3)
                });
                if better {
                    let snapped = Snapped {
                        at,
                        socket: Some(a.pos),
                    };
                    best = Some((score, turn, snapped));
                }
            }
        }
    }
    if let Some((_, _, snapped)) = best {
        return snapped;
    }
    let to = |v: f32, step: f32| (v / step).round() * step + 0.0;
    Snapped {
        at: Placement {
            cos,
            sin,
            at: Vec3::new(
                to(pointer.x, kit.snap),
                to(pointer.y, kit.socket_grid()),
                to(pointer.z, kit.snap),
            ),
        },
        socket: None,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::kit::geom::Socket;
    use crate::kit::place::placed;

    fn v(p: [f32; 3]) -> Vec3 {
        Vec3::new(p[0], p[1], p[2])
    }

    fn geom(min: [f32; 3], max: [f32; 3], sockets: &[([f32; 3], [f32; 3])]) -> PartGeom {
        PartGeom {
            faces: Vec::new(),
            tris: Vec::new(),
            sockets: sockets
                .iter()
                .map(|&(pos, facing)| Socket {
                    kind: "side".into(),
                    name: "snap.side".into(),
                    pos: v(pos),
                    facing: v(facing),
                })
                .collect(),
            min: v(min),
            max: v(max),
            draws: 1,
            materials: BTreeSet::new(),
            textures: BTreeSet::new(),
        }
    }

    #[test]
    fn a_room_of_eight_parts_closes_by_its_sockets() {
        let kit = Kit::from_ron(
            r#"(footprint: (3.0, 3.0, 3.0), snap: 1.5, foundation: 0.0,
                parts: [(name: "wall", kind: "wall", prefabs: ["w"]),
                        (name: "corner", kind: "corner", prefabs: ["c"])],
                joins: [("wall.side", "corner.side"), ("wall.side", "wall.side")])"#,
        )
        .unwrap();
        let wall = geom(
            [-1.5, 0.0, -0.25],
            [1.5, 3.0, 0.25],
            &[
                ([1.5, 0.0, 0.0], [1.0, 0.0, 0.0]),
                ([-1.5, 0.0, 0.0], [-1.0, 0.0, 0.0]),
            ],
        );
        let corner = geom(
            [-1.5, 0.0, -0.25],
            [0.25, 3.0, 1.5],
            &[
                ([-1.5, 0.0, 0.0], [-1.0, 0.0, 0.0]),
                ([0.0, 0.0, 1.5], [0.0, 0.0, 1.0]),
            ],
        );
        // Where the pointer goes, and where the part lands.
        let clicks = [
            (false, [0.2, 0.0, 0.1], [0.0, 0.0, 0.0]),
            (true, [3.0, 0.0, 0.4], [3.0, 0.0, 0.0]),
            (false, [3.1, 0.0, 3.2], [3.0, 0.0, 3.0]),
            (true, [2.8, 0.0, 6.0], [3.0, 0.0, 6.0]),
            (false, [0.1, 0.0, 6.2], [0.0, 0.0, 6.0]),
            (true, [-3.0, 0.0, 5.7], [-3.0, 0.0, 6.0]),
            (false, [-3.2, 0.0, 2.9], [-3.0, 0.0, 3.0]),
            (true, [-2.9, 0.0, 0.2], [-3.0, 0.0, 0.0]),
        ];
        let mut standing: Vec<Standing> = Vec::new();
        for (i, (is_corner, pointer, lands)) in clicks.into_iter().enumerate() {
            let (part, local) = if is_corner {
                (&kit.parts[1], &corner)
            } else {
                (&kit.parts[0], &wall)
            };
            let s = snap_to(&kit, &standing, part, local, v(pointer), 0);
            assert_eq!(s.at.at, v(lands), "part {i}: {s:?}");
            assert_eq!(s.socket.is_some(), i > 0, "part {i}");
            standing.push(Standing {
                part,
                geom: placed(local, &s.at),
            });
        }
        // Closed: every socket has one facing it in the same place.
        let sockets: Vec<&Socket> = standing.iter().flat_map(|s| &s.geom.sockets).collect();
        assert_eq!(sockets.len(), 16);
        for a in &sockets {
            let met = sockets
                .iter()
                .filter(|b| size(a.pos - b.pos) < 1e-3 && a.facing.dot(b.facing) < -0.99)
                .count();
            assert_eq!(met, 1, "{a:?}");
        }
    }

    #[test]
    fn away_from_every_socket_it_takes_the_grid_and_the_turn() {
        let kit = Kit::from_ron(
            r#"(footprint: (3.0, 3.0, 3.0), snap: 1.5, foundation: 0.0,
                parts: [(name: "wall", kind: "wall", prefabs: ["w"])])"#,
        )
        .unwrap();
        let wall = geom([-1.5, 0.0, -0.25], [1.5, 3.0, 0.25], &[]);
        let s = snap_to(&kit, &[], &kit.parts[0], &wall, v([10.9, 0.1, -4.4]), 1);
        assert_eq!(s.at.at, v([10.5, 0.0, -4.5]));
        assert_eq!((s.at.cos, s.at.sin), (0.0, 1.0));
        assert!(s.socket.is_none());
    }
}
