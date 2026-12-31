//! Shared rigid-part and solid fit geometry (issue #393): inside/outside
//! testing against convex frustum solids, attachment, hidden-end plugs,
//! open-face holes, interpenetration sinking, surface clearance, and ground
//! contact.
//!
//! Extracted from Solid Eleven's `render/fit.rs` so both `trino-asset-pipeline`'s
//! bend/deformation checks and game fit tests share the same geometric rules
//! without duplicating them.

use std::collections::BTreeMap;

use trino_core::{Mat34, Vec3};

/// A half-space plane with outward normal `n`: a point `p` is inside when
/// `n · p <= d`, with signed inward depth `d - n · p`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Plane {
    pub n: Vec3,
    pub d: f32,
}

/// One convex tapered box (frustum) in its owning joint's local frame: a
/// rectangle `w0 × d0` at `y0` tapering to `w1 × d1` at `y1`, centered on
/// `(cx, cz)`. `skip` is a bitmask of faces left open (`-x, +x, -y, +y,
/// -z, +z` = bits `0..6`) because another part covers them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrustumSolid {
    pub y0: f32,
    pub y1: f32,
    pub w0: f32,
    pub d0: f32,
    pub w1: f32,
    pub d1: f32,
    pub cx: f32,
    pub cz: f32,
    pub skip: u8,
}

/// The six bounding planes of `s` (outward normals: inside when `n · p <= d`).
pub fn frustum_planes(s: &FrustumSolid) -> [Plane; 6] {
    let h = s.y1 - s.y0;
    let side = |dw: f32, sign: f32, axis_x: bool, at: f32| {
        let (a, b) = (sign * h, -dw * 0.5);
        let l = (a * a + b * b).sqrt();
        let n = if axis_x {
            Vec3::new(a / l, b / l, 0.0)
        } else {
            Vec3::new(0.0, b / l, a / l)
        };
        let p = if axis_x {
            Vec3::new(at, s.y0, 0.0)
        } else {
            Vec3::new(0.0, s.y0, at)
        };
        Plane { n, d: n.dot(p) }
    };
    [
        side(s.w1 - s.w0, -1.0, true, s.cx - s.w0 * 0.5),
        side(s.w1 - s.w0, 1.0, true, s.cx + s.w0 * 0.5),
        Plane {
            n: Vec3::new(0.0, -1.0, 0.0),
            d: -s.y0,
        },
        Plane {
            n: Vec3::new(0.0, 1.0, 0.0),
            d: s.y1,
        },
        side(s.d1 - s.d0, -1.0, false, s.cz - s.d0 * 0.5),
        side(s.d1 - s.d0, 1.0, false, s.cz + s.d0 * 0.5),
    ]
}

/// The four corners of face `f` (`0..6`, matching [`frustum_planes`] order),
/// used for surface sampling.
pub fn frustum_face(s: &FrustumSolid, f: usize) -> [Vec3; 4] {
    let b = |sx: f32, sz: f32| Vec3::new(s.cx + sx * s.w0 * 0.5, s.y0, s.cz + sz * s.d0 * 0.5);
    let t = |sx: f32, sz: f32| Vec3::new(s.cx + sx * s.w1 * 0.5, s.y1, s.cz + sz * s.d1 * 0.5);
    match f {
        0 => [b(-1.0, -1.0), b(-1.0, 1.0), t(-1.0, 1.0), t(-1.0, -1.0)],
        1 => [b(1.0, -1.0), b(1.0, 1.0), t(1.0, 1.0), t(1.0, -1.0)],
        2 => [b(-1.0, -1.0), b(1.0, -1.0), b(1.0, 1.0), b(-1.0, 1.0)],
        3 => [t(-1.0, -1.0), t(1.0, -1.0), t(1.0, 1.0), t(-1.0, 1.0)],
        4 => [b(-1.0, -1.0), b(1.0, -1.0), t(1.0, -1.0), t(-1.0, -1.0)],
        _ => [b(-1.0, 1.0), b(1.0, 1.0), t(1.0, 1.0), t(-1.0, 1.0)],
    }
}

/// Signed depth of `p` (in the solid's local frame) inside `pl`: `> 0` inside,
/// `< 0` outside.
pub fn depth_in_planes(pl: &[Plane; 6], p: Vec3) -> f32 {
    let mut m = f32::MAX;
    for q in pl {
        m = m.min(q.d - q.n.dot(p));
    }
    m
}

/// Transform a world-space point `p` back into an orthonormal rigid joint
/// frame `m`.
pub fn to_local(m: &Mat34, p: Vec3) -> Vec3 {
    let d = Vec3::new(p.x - m.m[0][3], p.y - m.m[1][3], p.z - m.m[2][3]);
    Vec3::new(
        m.m[0][0] * d.x + m.m[1][0] * d.y + m.m[2][0] * d.z,
        m.m[0][1] * d.x + m.m[1][1] * d.y + m.m[2][1] * d.z,
        m.m[0][2] * d.x + m.m[1][2] * d.y + m.m[2][2] * d.z,
    )
}

fn vec_len(v: Vec3) -> f32 {
    v.dot(v).sqrt()
}

/// Closest clearance of `outer`'s non-skipped faces in `faces` to `inner`
/// (in meters; `> 0` clear, `< 0` penetrating) and the local point where it
/// occurs.
pub fn surface_clearance(
    outer: &[FrustumSolid],
    inner: &[FrustumSolid],
    faces: &[usize],
    grid: usize,
) -> (f32, Vec3) {
    let inner_planes: Vec<[Plane; 6]> = inner.iter().map(frustum_planes).collect();
    let mut worst = (f32::MAX, Vec3::ZERO);
    let steps = grid.max(1);
    for s in outer {
        for &f in faces {
            if s.skip & (1 << f) != 0 {
                continue;
            }
            let c = frustum_face(s, f);
            for u in 0..=steps {
                for v in 0..=steps {
                    let (u, v) = (u as f32 / steps as f32, v as f32 / steps as f32);
                    let a = c[0] + (c[1] - c[0]) * u;
                    let b = c[3] + (c[2] - c[3]) * u;
                    let p = a + (b - a) * v;
                    let inside = inner_planes
                        .iter()
                        .map(|pl| depth_in_planes(pl, p))
                        .fold(f32::MIN, f32::max);
                    if -inside < worst.0 {
                        worst = (-inside, p);
                    }
                }
            }
        }
    }
    worst
}

/// Worst margin (meters; `> 0` is a breach) for a `(rule, key)` bucket.
#[derive(Clone, Debug)]
pub struct FitWorst {
    pub amount: f32,
    pub detail: String,
}

/// Closest call (or worst breach) per rule number and clip/category key.
pub type FitReport = BTreeMap<(u8, String), FitWorst>;

/// Record `amount` against `(rule, key)`, keeping the largest (worst) value.
pub fn note_breach(
    rep: &mut FitReport,
    rule: u8,
    key: &str,
    amount: f32,
    detail: impl FnOnce() -> String,
) {
    let e = rep.entry((rule, key.to_string())).or_insert(FitWorst {
        amount: f32::MIN,
        detail: String::new(),
    });
    if amount > e.amount {
        e.amount = amount;
        e.detail = detail();
    }
}

/// One rigid body part attached to a joint, composed of one or more frustum
/// solids. `group` identifies its material/layer class (e.g. skin vs cloth);
/// parts in `isolated_group` are judged against the body but never judge
/// other parts or each other.
#[derive(Clone, Debug)]
pub struct RigidPartDef {
    pub name: String,
    pub joint: usize,
    pub group: u8,
    pub solids: Vec<FrustumSolid>,
}

/// A sampled point on a solid face of a [`RigidBody`].
#[derive(Clone, Copy, Debug)]
pub struct RigidSample {
    pub part: usize,
    pub solid: usize,
    pub local: Vec3,
    /// On a face the mesh leaves out (`skip` bit set).
    pub skipped: bool,
    /// Past the joint, inside the parent (a neck, a tuck, a sleeve's cap).
    pub plug: bool,
}

/// Tolerances for rigid-part fit checks (rules 1–5).
#[derive(Clone, Debug)]
pub struct RigidFitRules {
    /// How far a different-group plug (e.g. skin in cloth) may poke out (m).
    pub tol_diff_group: f32,
    /// How far a same-group plug (e.g. cloth in cloth) may poke out (m).
    pub tol_same_group: f32,
    /// Band along a parent's surface where a child exits and may show (m).
    pub seam: f32,
    /// Maximum depth a visible surface may sink into another part (m).
    pub sink: f32,
    /// Depth inside a third part beyond which a point is buried out of sight (m).
    pub buried: f32,
    /// Maximum distance an open (`skip`) face may sit outside covering parts (m).
    pub hole_tol: f32,
    /// Minimum depth inside another solid at rest to mark a sample hidden (m).
    pub rest_cover: f32,
    /// Allowed rest-pose overlap between non-adjacent parts (m).
    pub rest_overlap: f32,
    /// Minimum pivot depth inside parent at rest (m).
    pub attach_parent: f32,
    /// Minimum pivot depth inside own part at rest (m, may be slightly negative).
    pub attach_own: f32,
    /// Maximum depth below ground (`y = 0`) allowed (m).
    pub ground_below: f32,
    /// Maximum lowest-point height above ground in grounded poses (m).
    pub ground_above: f32,
    /// Root joint index (excluded from plug detection).
    pub root_joint: usize,
    /// Optional group that never covers, hides, or judges other parts.
    pub isolated_group: Option<u8>,
    /// Per-joint bend-zone radius where adjacent parts may press into each other (m).
    pub joint_zones: Vec<f32>,
}

/// Precomputed solid planes, bounding spheres and face samples for a rigid
/// articulated body.
pub struct RigidBody {
    parts: Vec<RigidPartDef>,
    planes: Vec<Vec<[Plane; 6]>>,
    spheres: Vec<(Vec3, f32)>,
    samples: Vec<RigidSample>,
    parents: Vec<Option<usize>>,
    isolated_group: Option<u8>,
}

impl RigidBody {
    pub fn new(
        parents: Vec<Option<usize>>,
        parts: Vec<RigidPartDef>,
        root_joint: usize,
        isolated_group: Option<u8>,
    ) -> RigidBody {
        let mut planes_v = Vec::with_capacity(parts.len());
        let mut spheres = Vec::with_capacity(parts.len());
        let mut samples = Vec::new();
        for (pi, p) in parts.iter().enumerate() {
            let bulk: f32 = p.solids.iter().map(|s| (s.y0 + s.y1) * (s.y1 - s.y0)).sum();
            planes_v.push(p.solids.iter().map(frustum_planes).collect::<Vec<_>>());
            let mut lo = Vec3::new(f32::MAX, f32::MAX, f32::MAX);
            let mut hi = Vec3::new(f32::MIN, f32::MIN, f32::MIN);
            for (si, s) in p.solids.iter().enumerate() {
                for f in 0..6 {
                    let c = frustum_face(s, f);
                    for v in c {
                        lo = Vec3::new(lo.x.min(v.x), lo.y.min(v.y), lo.z.min(v.z));
                        hi = Vec3::new(hi.x.max(v.x), hi.y.max(v.y), hi.z.max(v.z));
                    }
                    let skipped = s.skip & (1 << f) != 0;
                    for u in 0..3 {
                        for v in 0..3 {
                            let (u, v) = (u as f32 * 0.5, v as f32 * 0.5);
                            let a = c[0] + (c[1] - c[0]) * u;
                            let b = c[3] + (c[2] - c[3]) * u;
                            let local = a + (b - a) * v;
                            samples.push(RigidSample {
                                part: pi,
                                solid: si,
                                local,
                                skipped,
                                plug: p.joint != root_joint
                                    && (bulk > 0.0 || local.y * bulk < -0.005 * bulk.abs()),
                            });
                        }
                    }
                }
            }
            let ctr = (lo + hi) * 0.5;
            spheres.push((ctr, vec_len(hi - ctr)));
        }
        RigidBody {
            parts,
            planes: planes_v,
            spheres,
            samples,
            parents,
            isolated_group,
        }
    }

    pub fn parts(&self) -> &[RigidPartDef] {
        &self.parts
    }

    pub fn samples(&self) -> &[RigidSample] {
        &self.samples
    }

    /// Signed depth of world point `w` in part `q` (returns `-1.0` when outside
    /// its padded bounding sphere).
    pub fn depth(&self, m: &[Mat34], q: usize, w: Vec3) -> f32 {
        let pq = &self.parts[q];
        let l = to_local(&m[pq.joint], w);
        let (c, r) = self.spheres[q];
        let d = l - c;
        if d.dot(d) > (r + 0.05) * (r + 0.05) {
            return -1.0;
        }
        self.planes[q]
            .iter()
            .map(|pl| depth_in_planes(pl, l))
            .fold(f32::MIN, f32::max)
    }

    /// Union depth of world point `w` across all parts attached to joint `j`.
    pub fn depth_joint(&self, m: &[Mat34], j: usize, w: Vec3) -> f32 {
        (0..self.parts.len())
            .filter(|&q| self.parts[q].joint == j)
            .map(|q| self.depth(m, q, w))
            .fold(-1.0, f32::max)
    }

    /// Whether part `q` judges/covers a point of part `p`.
    pub fn judges(&self, p: usize, q: usize) -> bool {
        match self.isolated_group {
            Some(iso) => self.parts[q].group != iso || (self.parts[p].group == iso && p == q),
            None => true,
        }
    }

    fn parent(&self, j: usize) -> Option<usize> {
        self.parents.get(j).copied().flatten()
    }

    fn adjacent(&self, a: usize, b: usize) -> bool {
        self.parent(a) == Some(b) || self.parent(b) == Some(a)
    }

    fn child_joint(&self, a: usize, b: usize) -> usize {
        if self.parent(a) == Some(b) { a } else { b }
    }
}

/// Evaluates rules 1–5 (attachment, hidden ends, open-face holes, sinking,
/// ground contact) on a [`RigidBody`].
pub struct RigidFitChecker {
    body: RigidBody,
    rules: RigidFitRules,
    hidden: Vec<bool>,
    plug: Vec<bool>,
}

impl RigidFitChecker {
    /// Build a checker from the rest pose, recording static checks (rule 1
    /// attachment and rest-pose overlaps) into `rep`.
    pub fn new(
        parents: Vec<Option<usize>>,
        parts: Vec<RigidPartDef>,
        rest: &[Mat34],
        active_joints: &[bool],
        rules: RigidFitRules,
        rep: &mut FitReport,
    ) -> RigidFitChecker {
        let body = RigidBody::new(parents, parts, rules.root_joint, rules.isolated_group);
        let n = body.parts.len();

        // 1. Attached: each active joint's pivot inside its parent's parts and its own.
        for (j, &active) in active_joints.iter().enumerate() {
            if !active {
                continue;
            }
            let Some(up_j) = body.parent(j) else {
                continue;
            };
            if !body.parts.iter().any(|p| p.joint == j) {
                continue;
            }
            let pivot = rest[j].transform_point(Vec3::ZERO);
            let up = body.depth_joint(rest, up_j, pivot);
            let own = body.depth_joint(rest, j, pivot);
            note_breach(
                rep,
                1,
                "rest",
                (rules.attach_parent - up).max(rules.attach_own - own),
                || {
                    format!(
                        "joint {j} pivot depth {up:.3} in its parent, {own:.3} in its own parts"
                    )
                },
            );
        }

        // Rest-covered samples (own other solids, same joint, or near-bend adjacent).
        let mut hidden = vec![false; body.samples.len()];
        for (si, s) in body.samples.iter().enumerate() {
            let p = &body.parts[s.part];
            let w = rest[p.joint].transform_point(s.local);
            let own = body.planes[s.part]
                .iter()
                .enumerate()
                .filter(|&(k, _)| k != s.solid)
                .map(|(_, pl)| depth_in_planes(pl, s.local))
                .fold(-1.0, f32::max);
            hidden[si] = own >= rules.rest_cover;
            for q in 0..n {
                if q == s.part || !body.judges(s.part, q) {
                    continue;
                }
                let pq = &body.parts[q];
                let d = body.depth(rest, q, w);
                if d < rules.rest_cover {
                    continue;
                }
                let near_bend = body.adjacent(p.joint, pq.joint) && {
                    let cj = body.child_joint(p.joint, pq.joint);
                    let pivot = rest[cj].transform_point(Vec3::ZERO);
                    let z = rules.joint_zones.get(cj).copied().unwrap_or(0.09);
                    vec_len(w - pivot) <= z
                };
                if pq.joint == p.joint || near_bend {
                    hidden[si] = true;
                }
            }
        }

        // Plug samples: past the pivot and deep inside parent at rest.
        let plug: Vec<bool> = body
            .samples
            .iter()
            .map(|s| {
                let p = &body.parts[s.part];
                s.plug
                    && body.parent(p.joint).is_some_and(|up| {
                        let w = rest[p.joint].transform_point(s.local);
                        body.depth_joint(rest, up, w) >= rules.seam
                    })
            })
            .collect();
        for (h, &p) in hidden.iter_mut().zip(&plug) {
            *h |= p;
        }

        // Rest overlaps between visible samples.
        for (si, s) in body.samples.iter().enumerate() {
            if hidden[si] || s.skipped {
                continue;
            }
            let p = &body.parts[s.part];
            let w = rest[p.joint].transform_point(s.local);
            for q in 0..n {
                let pq = &body.parts[q];
                if !body.judges(s.part, q) {
                    continue;
                }
                let d = body.depth(rest, q, w);
                if q != s.part
                    && d > rules.rest_overlap
                    && !(body.adjacent(p.joint, pq.joint) && pq.group == p.group)
                {
                    note_breach(rep, 4, "rest", d - rules.rest_overlap, || {
                        format!("{} overlaps {} by {:.3} m at rest", p.name, pq.name, d)
                    });
                }
            }
        }

        RigidFitChecker {
            body,
            rules,
            hidden,
            plug,
        }
    }

    pub fn body(&self) -> &RigidBody {
        &self.body
    }

    /// Evaluate rules 2–5 on a posed set of joint matrices `m`.
    pub fn check_pose(
        &self,
        rep: &mut FitReport,
        key: &str,
        label: &str,
        m: &[Mat34],
        grounded: bool,
    ) {
        let body = &self.body;
        let rules = &self.rules;
        let n = body.parts.len();
        let mut low = f32::MAX;
        for (si, s) in body.samples.iter().enumerate() {
            let p = &body.parts[s.part];
            let w = m[p.joint].transform_point(s.local);
            low = low.min(w.y);

            // 2. Hidden plug stays inside its parent.
            if self.plug[si]
                && let Some(up) = body.parent(p.joint)
            {
                let d = body.depth_joint(m, up, w);
                let same = body
                    .parts
                    .iter()
                    .any(|q| q.joint == up && q.group == p.group);
                let tol = if same {
                    rules.tol_same_group
                } else {
                    rules.tol_diff_group
                };
                note_breach(rep, 2, key, -d - tol, || {
                    format!("{label}: {} pokes {:.3} m out of its parent", p.name, -d)
                });
                continue;
            }

            // 3. Skipped (open) faces stay covered.
            if s.skipped {
                let own = body.planes[s.part]
                    .iter()
                    .enumerate()
                    .filter(|&(k, _)| k != s.solid)
                    .map(|(_, pl)| depth_in_planes(pl, s.local))
                    .fold(-1.0, f32::max);
                let cover = (0..n)
                    .filter(|&q| q != s.part && body.judges(s.part, q))
                    .map(|q| body.depth(m, q, w))
                    .fold(own, f32::max);
                note_breach(rep, 3, key, -cover - rules.hole_tol, || {
                    format!(
                        "{label}: open face of {} shows {:.3} m (solid {} at {:.3},{:.3},{:.3})",
                        p.name, -cover, s.solid, s.local.x, s.local.y, s.local.z
                    )
                });
                continue;
            }

            if self.hidden[si] {
                continue;
            }

            // 4. Visible surface never sinks into another part.
            for q in 0..n {
                let pq = &body.parts[q];
                if pq.joint == p.joint || !body.judges(s.part, q) {
                    continue;
                }
                if body.adjacent(p.joint, pq.joint) {
                    if pq.group == p.group {
                        continue;
                    }
                    let cj = body.child_joint(p.joint, pq.joint);
                    let pivot = m[cj].transform_point(Vec3::ZERO);
                    let z = rules.joint_zones.get(cj).copied().unwrap_or(0.09);
                    if vec_len(w - pivot) <= z {
                        continue;
                    }
                }
                let d = body.depth(m, q, w);
                if d > rules.sink
                    && (0..n)
                        .filter(|&r| r != s.part && r != q && body.judges(s.part, r))
                        .any(|r| body.depth(m, r, w) > rules.buried)
                {
                    continue;
                }
                note_breach(rep, 4, key, d - rules.sink, || {
                    format!("{label}: {} {:.3} m into {}", p.name, d, pq.name)
                });
            }
        }

        // 5. Ground contact.
        note_breach(rep, 5, key, -rules.ground_below - low, || {
            format!("{label}: lowest point {low:.3} m")
        });
        if grounded {
            note_breach(
                rep,
                5,
                &format!("{key} (foot down)"),
                low - rules.ground_above,
                || format!("{label}: lowest point {low:.3} m"),
            );
        }
    }
}
