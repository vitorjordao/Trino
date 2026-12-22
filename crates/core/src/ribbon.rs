//! Ribbons: lines, trails and ropes as [`DynamicMesh`]es.
//!
//! A *strand* is an ordered list of points in space. [`RibbonWriter`] turns
//! one into a strip of quads with a width and a color that change along its
//! length, facing the camera (or lying in a plane), with joins at the corners
//! and round or flat ends, written into vertex and index slices the game owns:
//! nothing here allocates, so a line rewritten every frame costs no memory
//! after the buffers exist. The result is a [`DynamicMesh`] for
//! [`Renderer::draw_mesh`](crate::Renderer::draw_mesh).
//!
//! Three things produce strands:
//!
//! - **A line**: the points the game gives (a `LineRenderer`).
//! - **A trail** ([`Trail`]): the places a moving point has been, kept for a
//!   lifetime and spaced by a minimum distance (a `TrailRenderer`).
//! - **A rope** ([`Rope`]): a chain of points of fixed segment length pinned
//!   at one or both ends, stepped every frame.
//!
//! Anything else implements [`Strand`].
//!
//! # Space
//!
//! Positions are in the space the mesh is drawn in: build in world space and
//! draw with [`Mat34::IDENTITY`](crate::Mat34::IDENTITY), and a view-facing
//! ribbon's `eye` is the camera's world position. A mesh drawn with another
//! matrix needs the eye (or direction, or normal) in that model's space.
//!
//! # Along the strand
//!
//! The width curve and the color gradient are read at a parameter `t` from 0
//! at the first point to 1 at the last: the fraction of the strand's length by
//! default, or whatever [`Strand::param`] says (a trail can give the fraction
//! of its lifetime a point has lived).
//!
//! # Sizes and targets
//!
//! A ribbon of `n` points takes at most [`RibbonStyle::max_counts`] vertices
//! and indices: two per point, `2 * (corner_vertices + 1)` more for each
//! interior point and `2 * cap_vertices` for each end. The writer checks that
//! worst case against its slices and the target's limit before it writes a
//! byte, so whether a strand fits never depends on how it bends, and a strand
//! that doesn't fit leaves the writer as it was.
//!
//! The geometry is plain `f32` arithmetic and compiles everywhere, with the
//! same bits on every target. Drawing it is
//! [`Caps::max_dynamic_vertices`](crate::Caps::max_dynamic_vertices): the PC
//! and the Web take up to 65 536 vertices, the consoles none (their
//! `draw_mesh` draws nothing), and a writer limited to a console's caps
//! refuses every strand with [`RibbonError::TooManyVertices`].

use crate::curve::{Curve, CurveKey, Wrap};
use crate::dynamic_mesh::{DynVertex, DynamicMesh, MAX_DYNAMIC_VERTICES};
use crate::gradient::{AlphaKey, ColorKey, Gradient, GradientMode};
use crate::math::{Color, Vec2, Vec3};
use crate::math3d::Quat;
use crate::render3d::Camera3;
use crate::trig;

mod rope;
mod trail;

pub use rope::{Rope, RopeConfig};
pub use trail::{Along, Trail, TrailConfig};

/// Which way the flat side of a ribbon faces.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Alignment {
    /// Toward a camera at `eye`: each segment turns to face it, so a line
    /// seen from the side still shows its width (Unity's `View`).
    View { eye: Vec3 },
    /// Toward the opposite of `forward`, the same for every segment: for an
    /// orthographic camera, or a 2.5D game whose camera only looks along one
    /// axis.
    ViewDirection { forward: Vec3 },
    /// Facing `normal`: the ribbon lies in the plane across it, whatever
    /// the camera does (Unity's `TransformZ`). Draw it double sided if it
    /// can be seen from behind.
    Local { normal: Vec3 },
}

impl Alignment {
    /// Facing `camera`'s eye.
    pub fn view(camera: &Camera3) -> Alignment {
        Alignment::View { eye: camera.eye }
    }
}

/// How a ribbon's U texture coordinate runs along it (V runs across: 0 on
/// the side `face x direction` points to, 1 on the other: facing -Z along +X,
/// the lower edge is 0 and the upper 1).
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum UvMode {
    /// 0 at the first point, 1 at the last.
    Stretch,
    /// One repeat of the texture per this many units of length (non-positive:
    /// like [`Stretch`](UvMode::Stretch)).
    Tile(f32),
}

/// How a ribbon looks. `Copy`, `const`-friendly: curve and gradient borrow
/// their keys.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct RibbonStyle<'a> {
    /// The width along the strand (`t` from 0 to 1), times
    /// [`width_scale`](Self::width_scale).
    pub width: Curve<'a>,
    /// Multiplies the width curve (Unity's `widthMultiplier`).
    pub width_scale: f32,
    /// The vertex color along the strand, alpha included.
    pub color: Gradient<'a>,
    pub alignment: Alignment,
    /// Extra vertex pairs that round each corner (Unity's `numCornerVertices`);
    /// 0 joins the two segments with one mitered pair.
    pub corner_vertices: u8,
    /// Vertex pairs that round each end (Unity's `numCapVertices`); 0 ends
    /// the ribbon flat. The last pair of a cap is its tip, a single point.
    pub cap_vertices: u8,
    /// Longest a miter may grow, as a multiple of half the width (at least 1):
    /// a sharper corner is cut thinner instead of spiking.
    pub miter_limit: f32,
    pub uv: UvMode,
}

const ONE_WIDTH: [CurveKey; 1] = [CurveKey::flat(0.0, 1.0)];
const WHITE: [ColorKey; 1] = [ColorKey::new(0.0, Color::WHITE)];
const OPAQUE: [AlphaKey; 1] = [AlphaKey::new(0.0, 255)];

impl RibbonStyle<'static> {
    /// One unit wide, opaque white, flat corners and ends, `Stretch` UVs.
    pub const fn new(alignment: Alignment) -> RibbonStyle<'static> {
        RibbonStyle {
            width: Curve::new(&ONE_WIDTH, Wrap::Clamp, Wrap::Clamp),
            width_scale: 1.0,
            color: Gradient::new(&WHITE, &OPAQUE, GradientMode::Blend),
            alignment,
            corner_vertices: 0,
            cap_vertices: 0,
            miter_limit: 4.0,
            uv: UvMode::Stretch,
        }
    }
}

impl RibbonStyle<'_> {
    /// The most vertices and indices a strand of `points` points writes (see
    /// the module's "Sizes and targets"). Fewer than two points write none.
    pub fn max_counts(&self, points: usize) -> (usize, usize) {
        if points < 2 {
            return (0, 0);
        }
        let corner = self.corner_vertices as usize;
        let cap = self.cap_vertices as usize;
        let pairs = points + (points - 2) * if corner > 0 { corner + 1 } else { 0 } + 2 * cap;
        (2 * pairs, 6 * (pairs - 1))
    }
}

/// Why a strand wasn't written. The writer is unchanged.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RibbonError {
    /// The worst case needs more vertices than the slices and the target
    /// take (`max` is the smaller of the two; 0 where the target draws no
    /// dynamic meshes).
    TooManyVertices { need: usize, max: usize },
    /// The worst case needs more indices than the index slice holds.
    TooManyIndices { need: usize, max: usize },
    /// Point `point` has a NaN or infinite coordinate.
    NonFinite { point: usize },
}

/// A list of points a ribbon follows, first to last.
pub trait Strand {
    /// How many points.
    fn len(&self) -> usize;

    /// Point `i` (`i < len()`).
    fn point(&self, i: usize) -> Vec3;

    /// Where point `i` sits along the strand for the width curve and the
    /// gradient, from 0 to 1; `None` (the default) means the fraction of the
    /// length up to it.
    fn param(&self, _i: usize) -> Option<f32> {
        None
    }

    /// No points.
    fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Strand for &[Vec3] {
    fn len(&self) -> usize {
        <[Vec3]>::len(self)
    }

    fn point(&self, i: usize) -> Vec3 {
        self[i]
    }
}

/// Writes ribbons into the game's buffers.
///
/// ```ignore
/// let mut vertices = [DynVertex::new(Vec3::ZERO, Vec3::ZERO, Color::WHITE); 256];
/// let mut indices = [0u16; 768];
/// let mut w = RibbonWriter::new(&mut vertices, &mut indices)
///     .with_max_vertices(caps.max_dynamic_vertices as usize);
/// w.line(&points, &style)?;
/// renderer.draw_mesh(&w.mesh(), &Mat34::IDENTITY, &params);
/// ```
///
/// Several strands append to one writer (they share one draw call); call
/// [`clear`](Self::clear) at the start of the frame.
pub struct RibbonWriter<'a> {
    vertices: &'a mut [DynVertex],
    indices: &'a mut [u16],
    nv: usize,
    ni: usize,
    max_vertices: usize,
}

/// The frame of one segment: unit direction, unit side (`face x direction`;
/// the "left" vertex of a pair is `point + side * half_width`, the "right"
/// one `point - side * half_width`) and the unit face normal (`direction x
/// side`).
#[derive(Clone, Copy)]
struct Frame {
    d: Vec3,
    s: Vec3,
    f: Vec3,
}

/// What every vertex of one point shares.
#[derive(Clone, Copy)]
struct Point {
    p: Vec3,
    hw: f32,
    color: Color,
    u: f32,
}

impl<'a> RibbonWriter<'a> {
    /// A writer over `vertices` and `indices` (both empty, nothing written).
    /// Its limit is `vertices.len()`, at most [`MAX_DYNAMIC_VERTICES`].
    pub fn new(vertices: &'a mut [DynVertex], indices: &'a mut [u16]) -> RibbonWriter<'a> {
        RibbonWriter {
            vertices,
            indices,
            nv: 0,
            ni: 0,
            max_vertices: MAX_DYNAMIC_VERTICES,
        }
    }

    /// Also stop at `max` vertices: the target's
    /// [`Caps::max_dynamic_vertices`](crate::Caps::max_dynamic_vertices).
    pub fn with_max_vertices(mut self, max: usize) -> RibbonWriter<'a> {
        self.max_vertices = max.min(MAX_DYNAMIC_VERTICES);
        self
    }

    /// Forget everything written.
    pub fn clear(&mut self) {
        self.nv = 0;
        self.ni = 0;
    }

    /// Vertices and indices written so far.
    pub fn counts(&self) -> (usize, usize) {
        (self.nv, self.ni)
    }

    /// What was written, as the mesh to draw (no UVs: call
    /// [`DynamicMesh::textured`] to use them).
    pub fn mesh(&self) -> DynamicMesh<'_> {
        DynamicMesh::new(&self.vertices[..self.nv], &self.indices[..self.ni])
    }

    /// Append a ribbon through `points`.
    pub fn line(&mut self, points: &[Vec3], style: &RibbonStyle) -> Result<(), RibbonError> {
        self.strand(&points, style)
    }

    /// Append a ribbon through `strand`. Fewer than two distinct points write
    /// nothing and succeed.
    pub fn strand(&mut self, strand: &dyn Strand, style: &RibbonStyle) -> Result<(), RibbonError> {
        let n = strand.len();
        if n < 2 {
            return Ok(());
        }
        let mut total = 0.0;
        for i in 0..n {
            let p = strand.point(i);
            if !(p.x.is_finite() && p.y.is_finite() && p.z.is_finite()) {
                return Err(RibbonError::NonFinite { point: i });
            }
            if i > 0 {
                total += length(p - strand.point(i - 1));
            }
        }
        let (need_v, need_i) = style.max_counts(n);
        let cap_v = self.vertices.len().min(self.max_vertices);
        if self.nv + need_v > cap_v {
            return Err(RibbonError::TooManyVertices {
                need: self.nv + need_v,
                max: cap_v,
            });
        }
        if self.ni + need_i > self.indices.len() {
            return Err(RibbonError::TooManyIndices {
                need: self.ni + need_i,
                max: self.indices.len(),
            });
        }
        // The first segment that has a direction stands in for the ones
        // before it (a strand that starts with repeated points).
        let Some(mut cur) = (0..n - 1).find_map(|i| segment(strand, style, i, None)) else {
            return Ok(());
        };
        let limit = if style.miter_limit >= 1.0 {
            style.miter_limit
        } else {
            1.0
        };
        let mut pairs = 0;
        let mut prev: Option<Frame> = None;
        let mut dist = 0.0;
        for i in 0..n {
            let p = strand.point(i);
            let next = (i + 1 < n).then(|| segment(strand, style, i, Some(cur)).unwrap_or(cur));
            if i > 0 {
                dist += length(p - strand.point(i - 1));
            }
            let t = match strand.param(i) {
                Some(t) => clamp01(t),
                None if total > 0.0 => clamp01(dist / total),
                None => 0.0,
            };
            let width = style.width.evaluate(t) * style.width_scale;
            let u = match style.uv {
                UvMode::Tile(per) if per > 0.0 => dist / per,
                _ if total > 0.0 => dist / total,
                _ => 0.0,
            };
            let pt = Point {
                p,
                hw: if width > 0.0 { 0.5 * width } else { 0.0 },
                color: style.color.evaluate(t),
                u,
            };
            match (prev, next) {
                (None, Some(f)) => {
                    self.cap(&mut pairs, &pt, &f, -1.0, style.cap_vertices);
                    self.straight(&mut pairs, &pt, &f);
                }
                (Some(f), None) => {
                    self.straight(&mut pairs, &pt, &f);
                    self.cap(&mut pairs, &pt, &f, 1.0, style.cap_vertices);
                }
                (Some(a), Some(b)) => {
                    self.join(&mut pairs, &pt, &a, &b, style.corner_vertices, limit);
                }
                (None, None) => {}
            }
            if let Some(f) = next {
                prev = Some(f);
                cur = f;
            }
        }
        Ok(())
    }

    /// A pair across the full width at `pt`, square to `f`.
    fn straight(&mut self, pairs: &mut usize, pt: &Point, f: &Frame) {
        let off = f.s * pt.hw;
        self.pair(pairs, pt, pt.p + off, pt.p - off, f.f, [0.0, 1.0]);
    }

    /// One pair of vertices, joined to the pair before it in this strip
    /// (`pairs` counts the strip's).
    fn pair(
        &mut self,
        pairs: &mut usize,
        pt: &Point,
        left: Vec3,
        right: Vec3,
        normal: Vec3,
        v: [f32; 2],
    ) {
        let at = self.nv;
        for (k, position) in [left, right].into_iter().enumerate() {
            self.vertices[at + k] = DynVertex {
                uv: Vec2::new(pt.u, v[k]),
                ..DynVertex::new(position, normal, pt.color)
            };
        }
        if *pairs > 0 {
            // Counter-clockwise from the front, which faces `normal`.
            let (l0, r0, l1, r1) = ((at - 2) as u16, (at - 1) as u16, at as u16, (at + 1) as u16);
            self.indices[self.ni..self.ni + 6].copy_from_slice(&[l0, r0, l1, r0, r1, l1]);
            self.ni += 6;
        }
        self.nv += 2;
        *pairs += 1;
    }

    /// The round end of a ribbon at `pt`: a quarter turn in `count` pairs
    /// from the full width to a point `half width` beyond (`dir` is `+1`
    /// for the end of the strand and `-1` for its start, whose pairs come
    /// tip first).
    fn cap(&mut self, pairs: &mut usize, pt: &Point, f: &Frame, dir: f32, count: u8) {
        let k = count as usize;
        for step in 0..k {
            let j = if dir > 0.0 { step + 1 } else { k - step };
            let (sn, cs) = if j == k {
                (1.0, 0.0)
            } else {
                trig::sin_cos(j as f32 / k as f32 * core::f32::consts::FRAC_PI_2)
            };
            let center = pt.p + f.d * (dir * pt.hw * sn);
            let w = f.s * (pt.hw * cs);
            self.pair(
                pairs,
                pt,
                center + w,
                center - w,
                f.f,
                [0.5 - 0.5 * cs, 0.5 + 0.5 * cs],
            );
        }
    }

    /// The pair or pairs at an interior point where segment `a` turns into
    /// segment `b`.
    fn join(
        &mut self,
        pairs: &mut usize,
        pt: &Point,
        a: &Frame,
        b: &Frame,
        corner: u8,
        limit: f32,
    ) {
        let normal = unit(a.f + b.f).unwrap_or(b.f);
        // The miter: along the sum of the two sides, as long as it takes to
        // keep the full width across each segment, cut at `limit`.
        let (m, scale) = match unit(a.s + b.s) {
            Some(m) => {
                let c = m.dot(a.s);
                (m, if c * limit > 1.0 { 1.0 / c } else { limit })
            }
            None => (a.s, 1.0),
        };
        let miter = m * (pt.hw * scale);
        let axis = a.d.cross(a.s);
        let turn = if corner > 0 {
            a.d.signed_angle(b.d, axis)
        } else {
            0.0
        };
        if !(turn > ARC_MIN || turn < -ARC_MIN) {
            self.pair(pairs, pt, pt.p + miter, pt.p - miter, normal, [0.0, 1.0]);
            return;
        }
        // A round corner: the outer side sweeps an arc from one segment's
        // side to the next's, the inner side stays on the miter point. A
        // positive turn is toward `side`, so the outer side is the right one.
        let steps = corner as usize + 1;
        for j in 0..=steps {
            let s = if j == 0 {
                a.s
            } else if j == steps {
                b.s
            } else {
                Quat::angle_axis(turn * (j as f32 / steps as f32), axis).rotate(a.s)
            };
            let arc = s * pt.hw;
            if turn > 0.0 {
                self.pair(pairs, pt, pt.p + miter, pt.p - arc, normal, [0.0, 1.0]);
            } else {
                self.pair(pairs, pt, pt.p + arc, pt.p - miter, normal, [0.0, 1.0]);
            }
        }
    }
}

/// Smallest turn, in radians, that gets a round corner (smaller ones are a
/// straight join).
const ARC_MIN: f32 = 1e-3;

fn clamp01(t: f32) -> f32 {
    if t >= 1.0 {
        1.0
    } else if t > 0.0 {
        t
    } else {
        0.0
    }
}

fn length(v: Vec3) -> f32 {
    trig::sqrt(v.dot(v))
}

/// `v` scaled to length 1, or `None` when it is too short (or not finite).
fn unit(v: Vec3) -> Option<Vec3> {
    let l2 = v.dot(v);
    (l2 > 1e-20 && l2.is_finite()).then(|| v * (1.0 / trig::sqrt(l2)))
}

/// Some unit vector across `d`.
fn any_across(d: Vec3) -> Vec3 {
    let (ax, ay, az) = (d.x.abs(), d.y.abs(), d.z.abs());
    let axis = if ax <= ay && ax <= az {
        Vec3::new(1.0, 0.0, 0.0)
    } else if ay <= az {
        Vec3::new(0.0, 1.0, 0.0)
    } else {
        Vec3::new(0.0, 0.0, 1.0)
    };
    unit(d.cross(axis)).unwrap_or(Vec3::new(0.0, 1.0, 0.0))
}

/// The frame of the segment from point `i` to `i + 1`; a segment with no
/// length gets `fallback` (`None` if there is none).
fn segment(
    strand: &dyn Strand,
    style: &RibbonStyle,
    i: usize,
    fallback: Option<Frame>,
) -> Option<Frame> {
    let (p0, p1) = (strand.point(i), strand.point(i + 1));
    let Some(d) = unit(p1 - p0) else {
        return fallback;
    };
    let face = match style.alignment {
        Alignment::View { eye } => unit(eye - (p0 + p1) * 0.5),
        Alignment::ViewDirection { forward } => unit(-forward),
        Alignment::Local { normal } => unit(normal),
    };
    // Looking straight down the segment gives no side: keep the last one.
    let s = face
        .and_then(|f| unit(f.cross(d)))
        .or_else(|| fallback.and_then(|f| unit(f.s - d * d.dot(f.s))))
        .unwrap_or_else(|| any_across(d));
    Some(Frame {
        d,
        s,
        f: d.cross(s),
    })
}
