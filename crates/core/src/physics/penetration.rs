//! Penetration: how deep a shape overlaps a solid and which way is out
//! (Physics 2.2, issue #181, ADR 0035 §19). A separate query: [`ShapeHit`]
//! keeps its layout and its bits (`inside` is still "overlapping at the
//! start" with a hint of a normal).
//!
//! The answer is the **minimum translation**: the shortest move that takes
//! the shape out of one solid. Candidates are compared with `<` in a fixed
//! order (`+Y, -Y, -X, +X, -Z, +Z`, then the turned axes `-u, +u, -w, +w`),
//! so the first of equal depths wins and a sphere at a cube's exact centre
//! is pushed up. Several overlapping solids are not merged (the minimum
//! translation out of a union is not a convex problem): a game takes the
//! [`deepest`], moves, and asks again (the cookbook has the loop).

use super::controller::SurfaceKind;
use super::convex::Convex;
use super::world::clamp3;
use super::yaw::absf;
use super::{Aabb, CastShape, Solid, StaticWorld, World};
use crate::math::Vec3;
use crate::math3d::sqrt;

/// One contact of [`Solid::penetration`] and the world queries.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Penetration {
    /// Which solid (statics, then dynamics) or, from a mesh, which triangle.
    pub index: usize,
    /// Unit, out of the solid: the shape moved by `normal * depth` touches
    /// it.
    pub normal: Vec3,
    pub depth: f32,
}

const UP: Vec3 = Vec3::new(0.0, 1.0, 0.0);

/// The first of the candidates with the smallest depth.
#[inline]
fn first_min(cands: &[(Vec3, f32)]) -> (Vec3, f32) {
    let mut best = cands[0];
    for &c in &cands[1..] {
        if c.1 < best.1 {
            best = c;
        }
    }
    best
}

/// A sphere or Y-capsule (`r`, half segment `seg`) centred `p` against the
/// box `b`: the capsule is a sphere against `b` grown by `seg` along Y.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn round_vs_box(b: &Aabb, p: Vec3, r: f32, seg: f32) -> (Vec3, f32) {
    let mut g = *b;
    g.min.y -= seg;
    g.max.y += seg;
    let d = p - clamp3(p, &g);
    let d2 = d.dot(d);
    if d2 > 1e-12 {
        let l = sqrt(d2);
        return (d * (1.0 / l), r - l);
    }
    // The centre is inside: the nearest face.
    let (n, dist) = first_min(&[
        (UP, g.max.y - p.y),
        (Vec3::new(0.0, -1.0, 0.0), p.y - g.min.y),
        (Vec3::new(-1.0, 0.0, 0.0), p.x - g.min.x),
        (Vec3::new(1.0, 0.0, 0.0), g.max.x - p.x),
        (Vec3::new(0.0, 0.0, -1.0), p.z - g.min.z),
        (Vec3::new(0.0, 0.0, 1.0), g.max.z - p.z),
    ]);
    (n, dist + r)
}

/// A box of half extents `half` centred `c` against the (aligned or turned)
/// box solid `s`: the separating axes, both ways. `R` is the sum of both
/// boxes' radii along the axis and `d` the centres' difference: `+n`
/// costs `R - d·n`, `-n` costs `R + d·n`. X, Z and Y are the cast box's
/// faces (the solid's bounds' radii: exact for its two turned axes too),
/// `u` and `w` the turned box's.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub(crate) fn box_vs_box(s: &Solid, half: Vec3, c: Vec3) -> (Vec3, f32) {
    let (m, bh) = (s.aabb.center(), s.aabb.half());
    let d = c - m;
    let (rx, ry, rz) = (half.x + bh.x, half.y + bh.y, half.z + bh.z);
    let mut cands = [(Vec3::ZERO, 0.0f32); 10];
    cands[0] = (UP, ry - d.y);
    cands[1] = (Vec3::new(0.0, -1.0, 0.0), ry + d.y);
    cands[2] = (Vec3::new(-1.0, 0.0, 0.0), rx + d.x);
    cands[3] = (Vec3::new(1.0, 0.0, 0.0), rx - d.x);
    cands[4] = (Vec3::new(0.0, 0.0, -1.0), rz + d.z);
    cands[5] = (Vec3::new(0.0, 0.0, 1.0), rz - d.z);
    if !s.is_yawed() {
        return first_min(&cands[..6]);
    }
    let ((ax, az), (hx, hz)) = (s.yaw.axis(), s.yaw.half());
    let a = absf(az);
    let (u, w) = (Vec3::new(ax, 0.0, az), Vec3::new(-az, 0.0, ax));
    let (ru, rw) = (half.x * ax + half.z * a + hx, half.x * a + half.z * ax + hz);
    let (du, dw) = (d.dot(u), d.dot(w));
    cands[6] = (-u, ru + du);
    cands[7] = (u, ru - du);
    cands[8] = (-w, rw + dw);
    cands[9] = (w, rw - dw);
    first_min(&cands)
}

impl Solid {
    /// The minimum translation that takes `shape` centred `c` out of this
    /// solid: the unit direction (out of the solid) and the depth, `Some`
    /// exactly when [`overlaps_shape`](Self::overlaps_shape) is true, except
    /// one-way boxes, which never push (a body passing up through one
    /// overlaps it on purpose). Boxes (turned ones in their frame) by the
    /// rules of the module, ramps by their wedge's closest point (a round
    /// shape) or its separating axes (a box).
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn penetration(&self, shape: CastShape, c: Vec3) -> Option<(Vec3, f32)> {
        if matches!(self.kind, SurfaceKind::OneWay) || !self.overlaps_shape(shape, c) {
            return None;
        }
        let (n, depth) = match (self.kind, shape) {
            (SurfaceKind::Ramp(dir), CastShape::Box { half }) => {
                Convex::wedge(&self.aabb, dir, 0.0).push_box(c, half)
            }
            (SurfaceKind::Ramp(dir), _) => {
                let (r, seg) = shape.round();
                Convex::wedge(&self.aabb, dir, seg).push_round(c, r)
            }
            (_, CastShape::Box { half }) => box_vs_box(self, half, c),
            (_, _) => {
                let (r, seg) = shape.round();
                if self.is_yawed() {
                    let m = self.aabb.center();
                    let (n, d) = round_vs_box(
                        &self.yaw.local_box(&self.aabb),
                        self.yaw.to_local(m.x, m.z, c),
                        r,
                        seg,
                    );
                    (self.yaw.dir_to_world(n), d)
                } else {
                    round_vs_box(&self.aabb, c, r, seg)
                }
            }
        };
        Some((n, if depth > 0.0 { depth } else { 0.0 }))
    }
}

/// Reference scan: the contacts of `shape` centred `c` with the solids on
/// `mask`, ascending by index, the lowest `out.len()` kept; returns how many
/// there are in all.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn penetration_solids(
    shape: CastShape,
    c: Vec3,
    mask: u16,
    solids: &[Solid],
    out: &mut [Penetration],
) -> usize {
    let mut total = 0;
    for (i, s) in solids.iter().enumerate() {
        if !s.takes(mask) {
            continue;
        }
        if let Some((normal, depth)) = s.penetration(shape, c) {
            if total < out.len() {
                out[total] = Penetration {
                    index: i,
                    normal,
                    depth,
                };
            }
            total += 1;
        }
    }
    total
}

/// The deepest of `found`, the lowest index among equals.
pub fn deepest(found: &[Penetration]) -> Option<Penetration> {
    let mut best: Option<Penetration> = None;
    for &p in found {
        if best.is_none_or(|b| p.depth > b.depth || (p.depth == b.depth && p.index < b.index)) {
            best = Some(p);
        }
    }
    best
}

/// The most contacts [`push_out`] looks at.
const PUSH_MAX: usize = 8;

/// The shortest move that takes the shape out of **every** contact in
/// `found` and leaves `skin` between it and each: the corner or groove a
/// body is sunk into has a way out that pushing out of one face at a time
/// only crawls toward (two faces at an angle `θ` apart alternate and close in
/// by `cos θ` a round: 30 rounds for a 30° groove 10 cm deep).
///
/// Each contact is the half-space `move · normal >= depth + skin` (the
/// faces are taken as flat: a round or box contact against an edge changes
/// with the move, so a game asks again, as the cookbook's loop does). The
/// answer is the least-norm point of their intersection, found from the
/// candidates that touch one, two or three of the boundaries at once (a
/// closed form each, no iteration): the first feasible one of the shortest.
/// Contacts that face each other (two walls closer than the body is wide, a
/// floor under a ceiling) have no such point, and the move is the deepest
/// contact's single push, `normal * (depth + skin)`: the loop alternates and
/// the game sees the body is still inside. Only the first eight contacts are
/// read. No contacts: no move.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub fn push_out(found: &[Penetration], skin: f32) -> Vec3 {
    let c = &found[..found.len().min(PUSH_MAX)];
    let need = |i: usize| c[i].depth + skin;
    let feasible = |t: Vec3| (0..c.len()).all(|m| t.dot(c[m].normal) >= need(m) - 1e-6);
    let mut best: Option<(f32, Vec3)> = None;
    let mut offer = |t: Vec3| {
        let l2 = t.dot(t);
        if best.is_none_or(|(b, _)| l2 < b) && feasible(t) {
            best = Some((l2, t));
        }
    };
    for i in 0..c.len() {
        offer(c[i].normal * need(i));
        for j in i + 1..c.len() {
            // Two active faces: `move = a n_i + b n_j`, the Gram system.
            let g = c[i].normal.dot(c[j].normal);
            let det = 1.0 - g * g;
            if det > 1e-4 {
                let (bi, bj) = (need(i), need(j));
                let (a, b) = ((bi - g * bj) / det, (bj - g * bi) / det);
                offer(c[i].normal * a + c[j].normal * b);
            }
            for k in j + 1..c.len() {
                // Three: the move meets all three faces exactly.
                let (ni, nj, nk) = (c[i].normal, c[j].normal, c[k].normal);
                let det = ni.dot(nj.cross(nk));
                if det.abs() > 1e-3 {
                    let t =
                        nj.cross(nk) * need(i) + nk.cross(ni) * need(j) + ni.cross(nj) * need(k);
                    offer(t * (1.0 / det));
                }
            }
        }
    }
    if let Some((_, t)) = best {
        return t;
    }
    // Facing each other: the deepest contact's own push.
    match deepest(c) {
        Some(p) => p.normal * (p.depth + skin),
        None => Vec3::ZERO,
    }
}

/// Keep the `out.len()` lowest-index contacts seen so far in `out[..kept]`
/// (unordered): returns the new `kept`.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
fn insert_lowest(out: &mut [Penetration], kept: usize, p: Penetration) -> usize {
    if kept < out.len() {
        out[kept] = p;
        return kept + 1;
    }
    let mut at = None;
    for (k, o) in out.iter().enumerate() {
        if at.is_none_or(|a: usize| o.index > out[a].index) {
            at = Some(k);
        }
    }
    if let Some(a) = at
        && p.index < out[a].index
    {
        out[a] = p;
    }
    kept
}

/// Insertion sort by index (a short buffer; no `sort_unstable` on the N64).
fn sort_small(v: &mut [Penetration]) {
    for i in 1..v.len() {
        let x = v[i];
        let mut j = i;
        while j > 0 && v[j - 1].index > x.index {
            v[j] = v[j - 1];
            j -= 1;
        }
        v[j] = x;
    }
}

impl StaticWorld<'_> {
    /// The contacts of `shape` centred `c` with the solids on `mask`,
    /// ascending by index; the lowest `out.len()` are kept and the count of
    /// all returned, as [`overlap_shape`](Self::overlap_shape) does. Equal to
    /// [`penetration_solids`] over the same solids.
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn penetration(
        &self,
        shape: CastShape,
        c: Vec3,
        mask: u16,
        out: &mut [Penetration],
    ) -> usize {
        let (mut total, mut kept) = (0, 0);
        let solids = self.solids();
        self.candidates(&shape.bounds(c), |i| {
            let s = &solids[i];
            if s.takes(mask)
                && let Some((normal, depth)) = s.penetration(shape, c)
            {
                total += 1;
                let p = Penetration {
                    index: i,
                    normal,
                    depth,
                };
                kept = insert_lowest(out, kept, p);
            }
        });
        sort_small(&mut out[..kept]);
        total
    }
}

impl World<'_> {
    /// [`StaticWorld::penetration`], then the dynamic solids (indices after
    /// the static ones).
    #[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
    pub fn penetration(
        &self,
        shape: CastShape,
        c: Vec3,
        mask: u16,
        out: &mut [Penetration],
    ) -> usize {
        let total = self.statics.penetration(shape, c, mask, out);
        dynamics_penetration(
            total,
            self.statics.len(),
            self.dynamics,
            shape,
            c,
            mask,
            out,
        )
    }
}

/// Append the dynamic solids' contacts (indices from `base`) to a static
/// query's `total` results in `out`.
#[cfg_attr(any(target_os = "none", target_os = "horizon"), optimize(size))]
pub(crate) fn dynamics_penetration(
    mut total: usize,
    base: usize,
    dynamics: &[Solid],
    shape: CastShape,
    c: Vec3,
    mask: u16,
    out: &mut [Penetration],
) -> usize {
    let mut kept = total.min(out.len());
    for (k, s) in dynamics.iter().enumerate() {
        if !s.takes(mask) {
            continue;
        }
        if let Some((normal, depth)) = s.penetration(shape, c) {
            total += 1;
            if kept < out.len() {
                out[kept] = Penetration {
                    index: base + k,
                    normal,
                    depth,
                };
                kept += 1;
            }
        }
    }
    total
}
