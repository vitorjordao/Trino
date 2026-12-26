//! Draws with a texture that blends (`PcGpuReject::TextureAlpha`, ADR 0016
//! §15) on the GPU path. The CPU path sorts such a draw's triangles one by
//! one among the batch's other translucent work; the GPU path sorts whole
//! copies. The two pictures are the same where no order is lost:
//!
//! - **inside the draw**, when at most one of its triangles covers any pixel
//!   ([`Shape::of`]: a flat mesh, or a convex one seen from one side), or when
//!   it adds (a multiplying one gets no such pass);
//! - **around it**, when nothing else in the batch that blends has a place
//!   among its triangles' ([`Reach`]): not in their span of the painter's
//!   order, or not on the same part of the picture.
//!
//! The second is known when the batch is whole, so the draw is recorded on
//! both paths, and one of them is dropped at the flush ([`settle`]).

use std::collections::HashMap;
use std::sync::Arc;

use trino_core::render3d::{DEPTH_SPLIT, Mesh, ScreenTri, TnlContext};
use trino_core::{Mat34, Vec3};

/// Triangles past which a mesh is not looked at.
const MOST: usize = 4096;
/// Up to these, the shape holds its triangles: their own places in the
/// painter's order, not only their box's.
pub const FEW: usize = 64;
/// How far, for a mesh one unit long, a vertex may be off a plane or two
/// triangles over each other.
const SLACK: f32 = 1e-5;
/// Pairs of draws compared at a flush; past them a draw keeps the CPU path.
const PAIRS: usize = 1 << 16;

/// A mesh with no two triangles over the same pixel, seen from anywhere.
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    lo: Vec3,
    hi: Vec3,
    /// So also with both sides drawn: it is all in one plane.
    pub flat: bool,
    /// The triangles, when they are [`FEW`].
    tris: Vec<[Vec3; 3]>,
}

/// The shapes of the meshes drawn with a texture that blends, by their
/// stream's key and the writing they are of.
#[derive(Default)]
pub struct Shapes(HashMap<u64, (u64, Option<Arc<Shape>>)>);

impl Shapes {
    pub fn of(&mut self, key: u64, rev: u64, mesh: &Mesh) -> Option<Arc<Shape>> {
        if let Some((r, shape)) = self.0.get(&key)
            && *r == rev
        {
            return shape.clone();
        }
        let at = |i: usize| mesh.position(mesh.index(i) as usize);
        let tris = (0..mesh.index_count / 3).map(|t| [0, 1, 2].map(|k| at(3 * t + k)));
        let shape = Shape::of(tris).map(Arc::new);
        self.0.insert(key, (rev, shape.clone()));
        shape
    }

    /// The mesh is gone.
    pub fn forget(&mut self, key: u64) {
        self.0.remove(&key);
    }
}

fn len(v: Vec3) -> f32 {
    v.dot(v).sqrt()
}

fn min(a: Vec3, b: Vec3) -> Vec3 {
    Vec3::new(a.x.min(b.x), a.y.min(b.y), a.z.min(b.z))
}

fn max(a: Vec3, b: Vec3) -> Vec3 {
    Vec3::new(a.x.max(b.x), a.y.max(b.y), a.z.max(b.z))
}

impl Shape {
    /// `tris` as such a mesh; `None` when it isn't one, or is too big to tell.
    pub fn of(tris: impl ExactSizeIterator<Item = [Vec3; 3]>) -> Option<Shape> {
        if tris.len() == 0 || tris.len() > MOST {
            return None;
        }
        let tris: Vec<[Vec3; 3]> = tris.collect();
        let first = tris[0][0];
        let all = || tris.iter().flatten();
        let lo = all().fold(first, |a, &p| min(a, p));
        let hi = all().fold(first, |a, &p| max(a, p));
        let size = len(hi - lo);
        if !size.is_finite() {
            return None;
        }
        let slack = size * SLACK;
        // The planes, by twice the triangle's area; one with none draws none.
        let normal = |t: &[Vec3; 3]| (t[1] - t[0]).cross(t[2] - t[0]);
        let solid: Vec<([Vec3; 3], Vec3)> = (tris.iter())
            .map(|t| (*t, normal(t)))
            .filter(|(_, n)| len(*n) > slack * slack)
            .map(|(t, n)| (t, n * (1.0 / len(n))))
            .collect();
        let widest = (tris.iter().map(normal))
            .max_by(|a, b| len(*a).total_cmp(&len(*b)))
            .filter(|n| len(*n) > slack * slack)?;
        let widest = widest * (1.0 / len(widest));
        let flat = all().all(|&p| (p - first).dot(widest).abs() <= slack);
        if !flat && !convex(&solid, &tris, slack) {
            return None;
        }
        // Triangles in one plane may still lie over each other, or back to
        // back: that shows only with both sides drawn.
        let flat = flat && apart(&solid, true, slack);
        if !flat && !apart(&solid, false, slack) {
            return None;
        }
        let few = tris.len() <= FEW;
        Some(Shape {
            lo,
            hi,
            flat,
            tris: if few { tris } else { Vec::new() },
        })
    }
}

/// Every vertex on one side of every triangle's plane, the same for all.
fn convex(solid: &[([Vec3; 3], Vec3)], tris: &[[Vec3; 3]], slack: f32) -> bool {
    // (A mesh this big and convex is a dense ball: not worth the walk.)
    if solid.len() * tris.len() > 1 << 18 {
        return false;
    }
    let mut side = 0.0f32;
    for (t, n) in solid {
        for &p in tris.iter().flatten() {
            let d = (p - t[0]).dot(*n);
            if d.abs() <= slack {
                continue;
            }
            if side == 0.0 {
                side = d;
            } else if side * d < 0.0 {
                return false;
            }
        }
    }
    true
}

/// No two triangles of one plane, facing one way (any, in a flat mesh), over
/// each other.
fn apart(solid: &[([Vec3; 3], Vec3)], flat: bool, slack: f32) -> bool {
    let mut order: Vec<usize> = (0..solid.len()).collect();
    let span = |i: usize, f: fn(&Vec3) -> f32| {
        let v = solid[i].0.map(|p| f(&p));
        (v[0].min(v[1]).min(v[2]), v[0].max(v[1]).max(v[2]))
    };
    // Along the axis the mesh is longest on, few are open at once.
    let axes: [fn(&Vec3) -> f32; 3] = [|p| p.x, |p| p.y, |p| p.z];
    let length = |f: fn(&Vec3) -> f32| {
        let all = (0..solid.len()).map(|i| span(i, f));
        let (lo, hi) = all.fold((f32::MAX, f32::MIN), |a, b| (a.0.min(b.0), a.1.max(b.1)));
        hi - lo
    };
    let along = axes
        .into_iter()
        .max_by(|&a, &b| length(a).total_cmp(&length(b)))
        .unwrap_or(axes[0]);
    order.sort_by(|&a, &b| span(a, along).0.total_cmp(&span(b, along).0));
    let mut left = 64 * solid.len() + 4096;
    for (k, &a) in order.iter().enumerate() {
        let (ta, na) = &solid[a];
        let end = span(a, along).1;
        for &b in &order[k + 1..] {
            if span(b, along).0 >= end - slack {
                break;
            }
            if left == 0 {
                return false;
            }
            left -= 1;
            let (tb, nb) = &solid[b];
            let one_plane =
                na.dot(*nb) > 1.0 - 1e-6 && tb.iter().all(|p| (*p - ta[0]).dot(*na).abs() <= slack);
            if (flat || one_plane) && over(ta, tb, *na, slack) {
                return false;
            }
        }
    }
    true
}

/// Whether two triangles of the plane square to `n` share more than an edge:
/// no edge of either has all of one on one side and all of the other beyond.
fn over(a: &[Vec3; 3], b: &[Vec3; 3], n: Vec3, slack: f32) -> bool {
    let parted = |t: &[Vec3; 3]| {
        (0..3).any(|i| {
            let e = t[(i + 1) % 3] - t[i];
            let axis = e.cross(n);
            let reach = |t: &[Vec3; 3]| {
                let d = t.map(|p| (p - a[0]).dot(axis));
                (d[0].min(d[1]).min(d[2]), d[0].max(d[1]).max(d[2]))
            };
            let ((a0, a1), (b0, b1)) = (reach(a), reach(b));
            a1.min(b1) - a0.max(b0) <= slack * len(axis)
        })
    };
    !parted(a) && !parted(b)
}

/// Where a draw is: its span in the painter's order and the part of the
/// picture it covers, both no smaller than they are.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reach {
    /// `ModelParams::order`, before the depth (`gpu_tnl::order_rank`).
    pub order: u8,
    /// The view depths its triangles sort by.
    pub near: f32,
    pub far: f32,
    /// In guard bands: the picture is ±1/1.5.
    lo: [f32; 2],
    hi: [f32; 2],
}

impl Reach {
    /// All of the picture, from `near` to `far`.
    fn everywhere(order: u8, near: f32, far: f32) -> Reach {
        Reach {
            order,
            near,
            far,
            lo: [f32::NEG_INFINITY; 2],
            hi: [f32::INFINITY; 2],
        }
    }

    fn of_points(ctx: &TnlContext, order: u8, points: impl Iterator<Item = Vec3>) -> Reach {
        let mut r = Reach {
            order,
            near: f32::INFINITY,
            far: f32::NEG_INFINITY,
            lo: [f32::INFINITY; 2],
            hi: [f32::NEG_INFINITY; 2],
        };
        let guard = ctx.guard();
        for p in points {
            r.near = r.near.min(p.z);
            r.far = r.far.max(p.z);
            let at = [p.x / (p.z * guard.0), p.y / (p.z * guard.1)];
            for (k, at) in at.into_iter().enumerate() {
                r.lo[k] = r.lo[k].min(at);
                r.hi[k] = r.hi[k].max(at);
            }
        }
        // (Written so that a NaN is everywhere too.)
        if !(r.near > ctx.near() && r.far.is_finite()) {
            return Reach::everywhere(order, 0.0, f32::INFINITY);
        }
        r
    }

    /// A shape's, placed by `matrix`.
    pub fn of_shape(ctx: &TnlContext, order: u8, s: &Shape, matrix: &Mat34) -> Reach {
        let to_view = |p: Vec3| ctx.view_point(matrix.transform_point(p));
        if s.tris.is_empty() {
            let corner = |k: usize| {
                let pick = |bit: usize, lo, hi| if k >> bit & 1 == 0 { lo } else { hi };
                Vec3::new(
                    pick(0, s.lo.x, s.hi.x),
                    pick(1, s.lo.y, s.hi.y),
                    pick(2, s.lo.z, s.hi.z),
                )
            };
            let corners = (0..8).map(|k| to_view(corner(k)));
            return Reach::of_points(ctx, order, corners);
        }
        let points = s.tris.iter().flatten();
        let mut r = Reach::of_points(ctx, order, points.map(|p| to_view(*p)));
        // A triangle sorts by its farthest corner. One the T&L cuts (at the
        // guard band, or for its depth) has pieces that sort nearer.
        let whole = (0..2).all(|k| r.lo[k] >= -1.0 && r.hi[k] <= 1.0);
        if whole && r.far - r.near <= DEPTH_SPLIT {
            let far = |t: &[Vec3; 3]| {
                let z = t.map(|p| to_view(p).z);
                z[0].max(z[1]).max(z[2])
            };
            r.near = s.tris.iter().map(far).fold(r.far, f32::min);
        }
        r
    }

    /// What is inside a sphere of the view.
    pub fn of_sphere(ctx: &TnlContext, order: u8, center: Vec3, radius: f32) -> Reach {
        let corner = |k: usize| {
            let by = |bit: usize| if k >> bit & 1 == 0 { -radius } else { radius };
            center + Vec3::new(by(0), by(1), by(2))
        };
        Reach::of_points(ctx, order, (0..8).map(corner))
    }

    /// Triangles on a picture of `screen` pixels.
    pub fn of_tris(order: u8, tris: &[ScreenTri], screen: (f32, f32)) -> Reach {
        let depth = |f: fn(f32, f32) -> f32| tris.iter().map(|t| t.depth).reduce(f);
        let mut r = Reach {
            order,
            near: depth(f32::min).unwrap_or(0.0),
            far: depth(f32::max).unwrap_or(0.0),
            lo: [f32::INFINITY; 2],
            hi: [f32::NEG_INFINITY; 2],
        };
        for p in tris.iter().flat_map(|t| t.pts) {
            let at = [
                (2.0 * p.x / screen.0 - 1.0) / 1.5,
                (1.0 - 2.0 * p.y / screen.1) / 1.5,
            ];
            for (k, at) in at.into_iter().enumerate() {
                r.lo[k] = r.lo[k].min(at);
                r.hi[k] = r.hi[k].max(at);
            }
        }
        r
    }

    /// Whether the order between the two shows: their spans meet, and so do
    /// their parts of the picture (by more than an edge they share).
    pub fn meets(&self, o: &Reach) -> bool {
        // (A depth's own rounding, when two draws share a plane.)
        let slack = 1e-5 * self.far.min(o.far).max(1.0);
        self.order == o.order
            && self.near <= o.far + slack
            && o.near <= self.far + slack
            && (0..2).all(|k| self.lo[k] < o.hi[k] - 1e-6 && o.lo[k] < self.hi[k] - 1e-6)
    }
}

/// A draw recorded on both paths.
#[derive(Clone, Copy, Debug)]
pub struct Both {
    pub reach: Reach,
    /// It adds: any order among those that do is the same light.
    pub adds: bool,
    /// Its job on the CPU path, and its draw on the GPU's.
    pub job: usize,
    pub draw: usize,
    pub model: u32,
    pub tris: u32,
}

/// Something else of the batch that blends.
#[derive(Clone, Copy, Debug)]
pub struct Other {
    pub reach: Reach,
    /// As in [`Both`].
    pub adds: bool,
}

/// Which of `both` go to the GPU: those that meet none of `others`, nor each
/// other. The answer for one never hangs on another's.
pub fn settle(both: &[Both], others: &[Other]) -> Vec<bool> {
    let mut left = PAIRS;
    let each = both.len() + others.len();
    (both.iter().enumerate())
        .map(|(i, b)| {
            if left < each {
                return false;
            }
            left -= each;
            let shows = |adds: bool, r: &Reach| !(b.adds && adds) && b.reach.meets(r);
            !others.iter().any(|o| shows(o.adds, &o.reach))
                && !(both.iter().enumerate()).any(|(k, o)| k != i && shows(o.adds, &o.reach))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use trino_core::render3d::{Camera3, DEFAULT_LIGHT};
    use trino_core::{Vec2, Vec3};

    use super::*;

    fn v(x: f32, y: f32, z: f32) -> Vec3 {
        Vec3::new(x, y, z)
    }

    fn of(tris: &[[Vec3; 3]]) -> Option<bool> {
        Shape::of(tris.iter().copied()).map(|s| s.flat)
    }

    /// The rectangle `(x, y)` to `(x + w, y + h)` at depth `z`.
    fn quad(x: f32, y: f32, w: f32, h: f32, z: f32) -> [[Vec3; 3]; 2] {
        let c = [
            v(x, y, z),
            v(x, y + h, z),
            v(x + w, y + h, z),
            v(x + w, y, z),
        ];
        [[c[0], c[1], c[2]], [c[0], c[2], c[3]]]
    }

    fn turned(t: [Vec3; 3]) -> [Vec3; 3] {
        [t[0], t[2], t[1]]
    }

    fn cube() -> Vec<[Vec3; 3]> {
        let face = |f: fn(f32, f32) -> Vec3| {
            let c = [f(0.0, 0.0), f(1.0, 0.0), f(1.0, 1.0), f(0.0, 1.0)];
            [[c[0], c[1], c[2]], [c[0], c[2], c[3]]]
        };
        [
            face(|a, b| v(a, b, 1.0)),
            face(|a, b| v(b, a, 0.0)),
            face(|a, b| v(1.0, a, b)),
            face(|a, b| v(0.0, b, a)),
            face(|a, b| v(b, 1.0, a)),
            face(|a, b| v(a, 0.0, b)),
        ]
        .concat()
    }

    #[test]
    fn a_flat_mesh_has_one_layer_unless_it_folds_over_itself() {
        let grid: Vec<_> = (0..400)
            .flat_map(|k| quad((k % 20) as f32 * 0.1, (k / 20) as f32 * 0.1, 0.1, 0.1, 2.0))
            .collect();
        assert_eq!(of(&grid), Some(true));
        // Two apart, two over each other, by a hair, back to back.
        let pair = |x, z| [quad(0.0, 0.0, 1.0, 1.0, 0.0), quad(x, 0.3, 1.0, 1.0, z)].concat();
        assert_eq!(of(&pair(1.5, 0.0)), Some(true));
        assert_eq!(of(&pair(1.0, 0.0)), Some(true));
        assert_eq!(of(&pair(0.99, 0.0)), None);
        let front = quad(0.0, 0.0, 1.0, 1.0, 0.0);
        let back_to_back = [front, front.map(turned)].concat();
        assert_eq!(of(&back_to_back), Some(false), "one side of it at a time");
        // Two sheets, one before the other.
        assert_eq!(of(&pair(0.5, 0.4)), None);
        assert_eq!(of(&[]), None);
        assert_eq!(of(&[[v(1.0, 1.0, 1.0); 3]]), None);
        assert_eq!(
            of(&[[v(f32::NAN, 0.0, 0.0), v(1.0, 0.0, 0.0), v(0.0, 1.0, 0.0)]]),
            None
        );
    }

    #[test]
    fn a_convex_mesh_has_one_layer_from_one_side() {
        let cube = cube();
        assert_eq!(of(&cube), Some(false));
        let inside_out: Vec<_> = cube.iter().map(|t| turned(*t)).collect();
        assert_eq!(of(&inside_out), Some(false));
        // A step: two boxes in a corner of each other.
        let step: Vec<_> = (cube.iter())
            .chain(
                &cube
                    .iter()
                    .map(|t| t.map(|p| p + v(0.9, 0.5, 0.0)))
                    .collect::<Vec<_>>(),
            )
            .copied()
            .collect();
        assert_eq!(of(&step), None);
        // Crossed cards.
        let card = quad(-0.5, 0.0, 1.0, 1.0, 0.0);
        let crossed = [card, card.map(|t| t.map(|p| v(p.z, p.y, p.x)))].concat();
        assert_eq!(of(&crossed), None);
    }

    fn reach(tris: &[[Vec3; 3]]) -> Reach {
        let camera = Camera3 {
            eye: v(0.0, 0.0, -5.0),
            target: Vec3::ZERO,
            ..Camera3::DEFAULT
        };
        let ctx = TnlContext::new(&camera, &DEFAULT_LIGHT, Vec2::new(320.0, 240.0));
        let shape = Shape::of(tris.iter().copied()).unwrap();
        Reach::of_shape(&ctx, 8, &shape, &Mat34::IDENTITY)
    }

    #[test]
    fn two_draws_meet_where_their_order_shows() {
        let at = |x, z| reach(&quad(x, -0.5, 1.0, 1.0, z));
        let here = at(0.0, 0.0);
        assert!(here.meets(&at(0.5, 0.0)), "the same depth");
        assert!(!here.meets(&at(0.5, 0.1)), "one before the other");
        assert!(!here.meets(&at(1.0, 0.0)), "side by side");
        assert!(
            !here.meets(&Reach {
                order: 9,
                ..at(0.5, 0.0)
            }),
            "in an order"
        );
        // A leaning one, 5 to 6 away, sorts by its triangles' far corners:
        // what stands before those does not come between.
        let lean = |t: [Vec3; 3]| t.map(|p| v(p.x, p.y, p.x));
        let leaning = reach(&quad(0.0, -0.5, 1.0, 1.0, 0.0).map(lean));
        for z in [leaning.near, leaning.far] {
            assert!((z - 6.0).abs() < 1e-3, "{z}");
        }
        assert!(!leaning.meets(&at(0.2, 0.5)));
        // One around the eye is everywhere.
        assert!(reach(&quad(-9.0, -9.0, 9.0, 9.0, -5.5)).meets(&at(3.0, 0.0)));
    }

    #[test]
    fn a_draw_is_settled_by_whom_it_meets() {
        let both = |x, z, adds| Both {
            reach: reach(&quad(x, 0.0, 1.0, 1.0, z)),
            adds,
            job: 0,
            draw: 0,
            model: 0,
            tris: 2,
        };
        let row = [
            both(0.0, 0.0, false),
            both(0.5, 0.0, false),
            both(3.0, 0.0, false),
        ];
        assert_eq!(settle(&row, &[]), [false, false, true]);
        let glows = [both(0.0, 0.0, true), both(0.5, 0.0, true)];
        assert_eq!(settle(&glows, &[]), [true, true]);
        let pane = Other {
            reach: row[1].reach,
            adds: false,
        };
        assert_eq!(settle(&glows, &[pane]), [false, false]);
        assert_eq!(
            settle(&glows, &[Other { adds: true, ..pane }]),
            [true, true]
        );
        // Past the budget they stay.
        let many = vec![both(9.0, 0.0, false); PAIRS + 1];
        assert_eq!(settle(&many[..1], &vec![pane; PAIRS]), [false]);
    }
}
