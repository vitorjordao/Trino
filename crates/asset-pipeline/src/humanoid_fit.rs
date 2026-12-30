//! A clip of one humanoid on another's proportions (issue #395): `cargo xtask
//! anim fit`. Both files use the standard joint names
//! ([`crate::humanoid`]); nothing is retargeted at run time, the result is an
//! ordinary clip of the second file.
//!
//! - Every joint both have turns from its bind pose as it does in the source.
//! - The hips move by the ratio of the legs.
//! - Each foot's heel, ball and toe tip follow the source's own points, by the
//!   same ratio, the one nearest the ground deciding, and two-bone IK puts the
//!   leg there. So a foot that stands still on the source's ground stands
//!   still on this one's, and one that rolls over its heel or its ball rolls
//!   over its own.
//! - The hips sink, all through the clip, by what the legs lack to reach a
//!   planted foot.

use std::collections::HashMap;

use crate::humanoid;
use crate::model::{ClipData, JointData, MeshData, Trs, affine_inverse};

type V = [f64; 3];
/// Unit quaternion, xyzw.
type Q = [f64; 4];

/// The bones whose direction at rest must agree for turns to carry over.
const LIMBS: [(&str, &str); 8] = [
    ("leftUpperArm", "leftLowerArm"),
    ("leftLowerArm", "leftHand"),
    ("rightUpperArm", "rightLowerArm"),
    ("rightLowerArm", "rightHand"),
    ("leftUpperLeg", "leftLowerLeg"),
    ("leftLowerLeg", "leftFoot"),
    ("rightUpperLeg", "rightLowerLeg"),
    ("rightLowerLeg", "rightFoot"),
];

/// How much of the leg a planted foot may ask for.
const REACH: f64 = 0.9995;

/// A clip made for another skeleton.
#[derive(Clone, Debug)]
pub struct Fitted {
    /// Local transforms of every joint of the destination, frame by frame.
    pub clip: ClipData,
    /// The joints the clip turns (the hips move too); the others rest.
    pub driven: Vec<bool>,
    /// The hips' joint in the destination.
    pub hips: usize,
    /// Destination's legs over the source's.
    pub leg_scale: f32,
    /// How far the hips had to sink for the feet to reach (meters).
    pub sink: f32,
    pub warnings: Vec<String>,
}

fn add(a: V, b: V) -> V {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn sub(a: V, b: V) -> V {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}
fn mul(a: V, k: f64) -> V {
    [a[0] * k, a[1] * k, a[2] * k]
}
fn dot(a: V, b: V) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: V, b: V) -> V {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn len(a: V) -> f64 {
    dot(a, a).sqrt()
}
fn unit(a: V) -> Option<V> {
    let l = len(a);
    (l > 1e-9).then(|| mul(a, 1.0 / l))
}

fn q_unit(q: Q) -> Q {
    let l = q.iter().map(|v| v * v).sum::<f64>().sqrt();
    if l > 1e-12 {
        q.map(|v| v / l)
    } else {
        [0.0, 0.0, 0.0, 1.0]
    }
}
fn q_mul(a: Q, b: Q) -> Q {
    let (av, bv) = ([a[0], a[1], a[2]], [b[0], b[1], b[2]]);
    let v = add(add(mul(bv, a[3]), mul(av, b[3])), cross(av, bv));
    [v[0], v[1], v[2], a[3] * b[3] - dot(av, bv)]
}
fn q_inv(q: Q) -> Q {
    [-q[0], -q[1], -q[2], q[3]]
}
fn q_rot(q: Q, v: V) -> V {
    let u = [q[0], q[1], q[2]];
    let t = mul(cross(u, v), 2.0);
    add(add(v, mul(t, q[3])), cross(u, t))
}
/// The smallest turn that takes direction `a` to `b`.
fn q_between(a: V, b: V) -> Q {
    let (Some(a), Some(b)) = (unit(a), unit(b)) else {
        return [0.0, 0.0, 0.0, 1.0];
    };
    let d = dot(a, b);
    if d < -0.999_999 {
        let side = unit(cross(a, [1.0, 0.0, 0.0]))
            .or_else(|| unit(cross(a, [0.0, 1.0, 0.0])))
            .unwrap_or([0.0, 0.0, 1.0]);
        return [side[0], side[1], side[2], 0.0];
    }
    let c = cross(a, b);
    q_unit([c[0], c[1], c[2], 1.0 + d])
}
fn wide<const N: usize>(v: [f32; N]) -> [f64; N] {
    v.map(f64::from)
}
fn narrow<const N: usize>(v: [f64; N]) -> [f32; N] {
    v.map(|x| x as f32)
}

/// Every joint in model space.
#[derive(Clone)]
struct Pose {
    r: Vec<Q>,
    p: Vec<V>,
    s: Vec<f64>,
}

impl Pose {
    /// The pose the mesh is bound at.
    fn bind(joints: &[JointData]) -> Pose {
        let mut out = Pose {
            r: Vec::new(),
            p: Vec::new(),
            s: Vec::new(),
        };
        for j in joints {
            let m = &j.inverse_bind;
            let col = |c: usize, last: f32| [m[0][c], m[1][c], m[2][c], last];
            let t = Trs::from_matrix(&affine_inverse(&[
                col(0, 0.0),
                col(1, 0.0),
                col(2, 0.0),
                col(3, 1.0),
            ]));
            out.r.push(q_unit(wide(t.r)));
            out.p.push(wide(t.t));
            out.s.push(wide(t.s).iter().sum::<f64>() / 3.0);
        }
        out
    }

    /// Joint `j` (its parent already there) at `local`.
    fn place(&mut self, joints: &[JointData], j: usize, local: &Trs) {
        let (r, t) = (wide(local.r), wide(local.t));
        let s = wide(local.s).iter().sum::<f64>() / 3.0;
        let (r, p, s) = match usize::try_from(joints[j].parent) {
            Ok(up) => (
                q_mul(self.r[up], r),
                add(self.p[up], q_rot(self.r[up], mul(t, self.s[up]))),
                self.s[up] * s,
            ),
            Err(_) => (r, t, s),
        };
        self.r[j] = q_unit(r);
        self.p[j] = p;
        self.s[j] = s;
    }

    fn of(joints: &[JointData], locals: &[Trs]) -> Pose {
        let n = joints.len();
        let mut out = Pose {
            r: vec![[0.0, 0.0, 0.0, 1.0]; n],
            p: vec![[0.0; 3]; n],
            s: vec![1.0; n],
        };
        for (j, l) in locals.iter().enumerate().take(n) {
            out.place(joints, j, l);
        }
        out
    }
}

/// One leg and what its foot stands on, at the bind pose.
struct Leg {
    upper: usize,
    lower: usize,
    foot: usize,
    toes: Option<usize>,
    /// Heel, ball and toe tip on the ground.
    points: [V; 3],
    /// (joint, bind position) of the vertices under the ankle.
    sole: Vec<(usize, V)>,
    floor: f64,
    length: f64,
}

impl Leg {
    fn new(
        data: &MeshData,
        joints: &[JointData],
        names: &HashMap<&str, usize>,
        bind: &Pose,
        side: &str,
    ) -> Result<Leg, String> {
        let find = |n: &str| names.get(format!("{side}{n}").as_str()).copied();
        // `check` found the required ones.
        let need = |n: &str| find(n).ok_or_else(|| format!("no joint `{side}{n}`"));
        let (upper, lower, foot) = (need("UpperLeg")?, need("LowerLeg")?, need("Foot")?);
        let toes = find("Toes");
        let of_vertex = data
            .skeleton
            .as_ref()
            .map_or(&[][..], |s| &s.joint_of_vertex);
        // A vertex of the foot, or of something hanging from it (toes, a
        // buckle), and whether it goes with the toes.
        let owner = |mut j: usize| loop {
            if Some(j) == toes || j == foot {
                return Some(j);
            }
            j = usize::try_from(joints.get(j)?.parent).ok()?;
        };
        let ankle = bind.p[foot];
        let mut sole: Vec<(usize, V)> = data
            .positions
            .iter()
            .zip(of_vertex)
            .filter_map(|(p, &j)| Some((owner(j as usize)?, wide(*p))))
            .filter(|(_, p)| p[1] < ankle[1])
            .collect();
        if sole.is_empty() {
            return Err(format!("no vertex follows `{side}Foot` below the ankle"));
        }
        let floor = sole.iter().fold(f64::MAX, |lo, (_, p)| lo.min(p[1]));
        let near = floor + 0.12 * (ankle[1] - floor);
        let ground = |v: V| [v[0] - ankle[0], 0.0, v[2] - ankle[2]];
        let ahead = match toes {
            Some(t) => unit(ground(bind.p[t])),
            None => sole
                .iter()
                .map(|(_, p)| ground(*p))
                .max_by(|a, b| len(*a).total_cmp(&len(*b)))
                .and_then(unit),
        }
        .unwrap_or([0.0, 0.0, 1.0]);
        let (mut back, mut front) = (f64::MAX, f64::MIN);
        for (_, p) in sole.iter().filter(|(_, p)| p[1] <= near) {
            let a = dot(ground(*p), ahead);
            back = back.min(a);
            front = front.max(a);
        }
        let ball = match toes {
            Some(t) => dot(ground(bind.p[t]), ahead),
            None => back + 0.72 * (front - back),
        };
        let at = |a: f64| {
            let p = add(ankle, mul(ahead, a));
            [p[0], floor, p[2]]
        };
        sole.shrink_to_fit();
        Ok(Leg {
            upper,
            lower,
            foot,
            toes,
            points: [at(back), at(ball), at(front)],
            sole,
            floor,
            length: len(sub(bind.p[lower], bind.p[upper])) + len(sub(ankle, bind.p[lower])),
        })
    }

    /// From the ankle to something of the foot (`with_toes`: that goes with
    /// the toes) at bind position `p`, once the foot and the toes turned.
    fn arm(&self, bind: &Pose, p: V, with_toes: bool, foot: Q, toes: Q) -> V {
        match self.toes.filter(|_| with_toes) {
            Some(t) => add(
                q_rot(foot, sub(bind.p[t], bind.p[self.foot])),
                q_rot(toes, sub(p, bind.p[t])),
            ),
            None => q_rot(foot, sub(p, bind.p[self.foot])),
        }
    }

    /// How low the sole goes under the ankle, with the foot turned so.
    fn lowest(&self, bind: &Pose, foot: Q, toes: Q) -> f64 {
        self.sole
            .iter()
            .map(|(j, p)| self.arm(bind, *p, Some(*j) == self.toes, foot, toes)[1])
            .fold(f64::MAX, f64::min)
    }
}

/// One of the two files, read for fitting.
struct Body<'a> {
    joints: &'a [JointData],
    names: HashMap<&'a str, usize>,
    bind: Pose,
    legs: [Leg; 2],
    hips: usize,
}

impl<'a> Body<'a> {
    fn new(data: &'a MeshData) -> Result<Body<'a>, String> {
        let report = humanoid::check(&data.joint_names);
        if !report.is_humanoid {
            return Err(format!(
                "not a standard humanoid, it has no {} (crates/asset-pipeline/src/humanoid.skeleton.ron)",
                report.missing_required.join(", ")
            ));
        }
        let joints = &data.skeleton.as_ref().ok_or("no skeleton")?.joints[..];
        let names: HashMap<&str, usize> = data
            .joint_names
            .iter()
            .enumerate()
            .filter(|(j, _)| *j < joints.len())
            .map(|(j, n)| (n.as_str(), j))
            .collect();
        let bind = Pose::bind(joints);
        let legs = [
            Leg::new(data, joints, &names, &bind, "left")?,
            Leg::new(data, joints, &names, &bind, "right")?,
        ];
        let hips = names["hips"];
        Ok(Body {
            joints,
            names,
            bind,
            legs,
            hips,
        })
    }
}

/// `clip` of `from` for the skeleton of `to`. Both are loaded without
/// `mirror_x`, at the frame rate the result should have.
pub fn fit(from: &MeshData, to: &MeshData, clip: &str) -> Result<Fitted, String> {
    let a = Body::new(from).map_err(|e| format!("--from: {e}"))?;
    let b = Body::new(to).map_err(|e| format!("--to: {e}"))?;
    let clips = &from.skeleton.as_ref().ok_or("--from: no skeleton")?.clips;
    let source = clips.iter().find(|c| c.name == clip).ok_or_else(|| {
        let has: Vec<&str> = clips.iter().map(|c| c.name.as_str()).collect();
        format!("--from has no clip `{clip}` (it has: {})", has.join(", "))
    })?;
    let mean = |x: &Body| (x.legs[0].length + x.legs[1].length) * 0.5;
    if mean(&a) <= 1e-6 || mean(&b) <= 1e-6 {
        return Err("a leg has no length at rest".into());
    }
    let k = mean(&b) / mean(&a);

    let mut warnings = Vec::new();
    for (bone, child) in LIMBS {
        let way = |x: &Body| {
            let (j, c) = (x.names[bone], x.names[child]);
            unit(sub(x.bind.p[c], x.bind.p[j])).unwrap_or([0.0, 1.0, 0.0])
        };
        let off = dot(way(&a), way(&b)).clamp(-1.0, 1.0).acos().to_degrees();
        if off > 10.0 {
            warnings.push(format!(
                "`{bone}` rests {off:.0} degrees apart in the two files: turns are copied from \
                 rest, so the clip keeps that difference"
            ));
        }
    }

    // The source's joint for each of the destination's. What is above the hips
    // rests: the hips' own place in the model says it all.
    let mut above = vec![false; b.joints.len()];
    let mut up = b.joints[b.hips].parent;
    while let Ok(j) = usize::try_from(up) {
        above[j] = true;
        up = b.joints[j].parent;
    }
    let mut of = vec![None; b.joints.len()];
    for (n, &j) in &b.names {
        of[j] = a.names.get(n).copied().filter(|_| !above[j]);
    }

    // One frame of the source, as the destination needs it.
    struct Want {
        /// Each joint's turn from its bind pose, in model space.
        turn: Vec<Option<Q>>,
        hips: V,
        ankles: [V; 2],
        /// The source's foot is on its ground.
        down: [bool; 2],
    }
    let still = [0.0, 0.0, 0.0, 1.0];
    let mut wants = Vec::with_capacity(source.frames.len());
    for locals in &source.frames {
        let pose = Pose::of(a.joints, locals);
        let turn_a = |j: usize| q_mul(pose.r[j], q_inv(a.bind.r[j]));
        let turn: Vec<Option<Q>> = of.iter().map(|j| j.map(turn_a)).collect();
        let hips = add(
            b.bind.p[b.hips],
            mul(sub(pose.p[a.hips], a.bind.p[a.hips]), k),
        );
        let mut ankles = [[0.0; 3]; 2];
        let mut down = [false; 2];
        for (i, (la, lb)) in a.legs.iter().zip(&b.legs).enumerate() {
            let foot_a = turn_a(la.foot);
            let toes_a = la.toes.map_or(foot_a, turn_a);
            let foot_b = turn[lb.foot].unwrap_or(foot_a);
            let toes_b = lb.toes.and_then(|t| turn[t]).unwrap_or(foot_b);
            // Where the heel, the ball and the tip are, by the source.
            let at: [V; 3] = std::array::from_fn(|c| {
                add(
                    pose.p[la.foot],
                    la.arm(&a.bind, la.points[c], c == 2, foot_a, toes_a),
                )
            });
            let low = at.iter().fold(f64::MAX, |lo, p| lo.min(p[1]));
            down[i] = low - la.floor < 0.02 * la.length;
            let soft = 0.005 * la.length;
            let (mut sum, mut total) = ([0.0; 3], 0.0);
            for (c, p) in at.iter().enumerate() {
                // A foot that lost its toes rolls over their tip.
                if c == 1 && la.toes.is_some() && lb.toes.is_none() {
                    continue;
                }
                let weight = (-(p[1] - low) / soft).exp();
                let target = add(lb.points[c], mul(sub(*p, la.points[c]), k));
                let ankle = sub(
                    target,
                    lb.arm(&b.bind, lb.points[c], c == 2, foot_b, toes_b),
                );
                sum = add(sum, mul(ankle, weight));
                total += weight;
            }
            let mut ankle = mul(sum, 1.0 / total);
            // Its sole has its own shape: no deeper than the source's goes.
            let depth =
                (pose.p[la.foot][1] + la.lowest(&a.bind, foot_a, toes_a) - la.floor).min(0.0);
            let under = lb.floor + k * depth;
            ankle[1] = ankle[1].max(under - lb.lowest(&b.bind, foot_b, toes_b));
            ankles[i] = ankle;
        }
        wants.push(Want {
            turn,
            hips,
            ankles,
            down,
        });
    }

    let rest: Vec<Trs> = b.joints.iter().map(|j| j.rest).collect();
    // The turns alone, with the hips `sink` lower.
    let copy = |w: &Want, sink: f64| -> Pose {
        let mut pose = Pose::of(b.joints, &rest);
        for (j, own) in rest.iter().enumerate() {
            pose.place(b.joints, j, own);
            if let Some(t) = w.turn[j] {
                pose.r[j] = q_unit(q_mul(t, b.bind.r[j]));
            }
            if j == b.hips {
                pose.p[j] = sub(w.hips, [0.0, sink, 0.0]);
            }
        }
        pose
    };

    let mut sink = 0.0f64;
    let mut short = false;
    for w in &wants {
        let pose = copy(w, 0.0);
        for (i, leg) in b.legs.iter().enumerate().filter(|(i, _)| w.down[*i]) {
            let way = sub(pose.p[leg.upper], w.ankles[i]);
            let flat = way[0].hypot(way[2]);
            let reach = REACH * leg.length;
            if flat >= reach {
                short = true;
            } else {
                sink = sink.max(way[1] - (reach * reach - flat * flat).sqrt());
            }
        }
    }
    if short {
        warnings.push("a leg is too short for the step: its planted foot will slide".into());
    }

    let mut frames = Vec::with_capacity(wants.len());
    let mut before: Vec<Option<Q>> = vec![None; b.joints.len()];
    for w in &wants {
        let mut pose = copy(w, sink);
        // The legs again, bent to reach their ankles in the plane they had.
        let mut turned = vec![None; b.joints.len()];
        for (i, leg) in b.legs.iter().enumerate() {
            let (hip, knee, ankle) = (pose.p[leg.upper], pose.p[leg.lower], pose.p[leg.foot]);
            let (l1, l2) = (len(sub(knee, hip)), len(sub(ankle, knee)));
            let way = sub(w.ankles[i], hip);
            let d = len(way).clamp((l1 - l2).abs() + 1e-6, (l1 + l2) * 0.999_99);
            let axis = unit(way).unwrap_or([0.0, -1.0, 0.0]);
            let off = |v: V, n: V| sub(v, mul(n, dot(v, n)));
            let was = unit(sub(ankle, hip)).unwrap_or(axis);
            let bent = off(sub(knee, hip), was);
            // A straight leg bends to its front.
            let front = q_rot(w.turn[leg.upper].unwrap_or(still), [0.0, 0.0, 1.0]);
            let side = if len(bent) > 1e-3 * leg.length {
                bent
            } else {
                front
            };
            let side = unit(off(side, axis)).unwrap_or([0.0, 0.0, 1.0]);
            let c = ((l1 * l1 + d * d - l2 * l2) / (2.0 * l1 * d)).clamp(-1.0, 1.0);
            let to_knee = add(mul(axis, l1 * c), mul(side, l1 * (1.0 - c * c).sqrt()));
            let to_ankle = sub(mul(axis, d), to_knee);
            turned[leg.upper] = Some(q_mul(q_between(sub(knee, hip), to_knee), pose.r[leg.upper]));
            turned[leg.lower] = Some(q_mul(
                q_between(sub(ankle, knee), to_ankle),
                pose.r[leg.lower],
            ));
        }
        let mut locals = rest.clone();
        for (j, local) in locals.iter_mut().enumerate() {
            let way = turned[j].or_else(|| {
                w.turn[j]
                    .is_some()
                    .then(|| q_mul(w.turn[j].unwrap_or(still), b.bind.r[j]))
            });
            let parent = usize::try_from(b.joints[j].parent).ok();
            if let Some(r) = way {
                let r = q_mul(parent.map_or(still, |p| q_inv(pose.r[p])), r);
                let mut r = q_unit(r);
                // The short way between frames, for whoever interpolates.
                if before[j]
                    .is_some_and(|l| l.iter().zip(&r).map(|(x, y)| x * y).sum::<f64>() < 0.0)
                {
                    r = r.map(|v| -v);
                }
                before[j] = Some(r);
                local.r = narrow(r);
            }
            if j == b.hips {
                let at = sub(w.hips, [0.0, sink, 0.0]);
                local.t = narrow(match parent {
                    Some(p) => mul(
                        q_rot(q_inv(pose.r[p]), sub(at, pose.p[p])),
                        1.0 / pose.s[p].max(1e-9),
                    ),
                    None => at,
                });
            }
            pose.place(b.joints, j, local);
        }
        frames.push(locals);
    }
    Ok(Fitted {
        clip: ClipData {
            name: clip.to_string(),
            fps: source.fps,
            looping: source.looping,
            frames,
            events: Vec::new(),
            root: None,
        },
        driven: of.iter().map(Option::is_some).collect(),
        hips: b.hips,
        leg_scale: k as f32,
        sink: sink as f32,
        warnings,
    })
}
