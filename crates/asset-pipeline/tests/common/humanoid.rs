//! A standard humanoid (issue #395) of any proportions as a glTF fixture:
//! a box per joint, one skin, and a walk whose feet are solved here, planted
//! at one speed and rolling over the ball.

use std::path::Path;

use trino_core::anim::{AnimGraph, AnimGraphInstance};
use trino_core::render3d::{Mesh, POSE_JOINTS};
use trino_core::{AnimRef, Caps, ClipId, Mat34};
use trino_scene::anim::{self, AnimGraphDef, BoundModel, Joint};

use super::Gltf;

type V = [f32; 3];
/// xyzw.
type Q = [f32; 4];

pub const NONE: Q = [0.0, 0.0, 0.0, 1.0];
pub const FRAMES: usize = 30;
pub const FPS: f32 = 30.0;

/// Joints, parents first.
const JOINTS: [(&str, &str); 17] = [
    ("hips", ""),
    ("spine", "hips"),
    ("head", "spine"),
    ("leftUpperArm", "spine"),
    ("leftLowerArm", "leftUpperArm"),
    ("leftHand", "leftLowerArm"),
    ("rightUpperArm", "spine"),
    ("rightLowerArm", "rightUpperArm"),
    ("rightHand", "rightLowerArm"),
    ("leftUpperLeg", "hips"),
    ("leftLowerLeg", "leftUpperLeg"),
    ("leftFoot", "leftLowerLeg"),
    ("leftToes", "leftFoot"),
    ("rightUpperLeg", "hips"),
    ("rightLowerLeg", "rightUpperLeg"),
    ("rightFoot", "rightLowerLeg"),
    ("rightToes", "rightFoot"),
];

#[derive(Clone)]
pub struct Humanoid {
    pub thigh: f32,
    pub shin: f32,
    /// Ankle over the ground.
    pub ankle: f32,
    /// Heel to toe tip.
    pub foot: f32,
    /// How far in front of the hip and the ankle the knee rests.
    pub knee: f32,
    /// Half of the hips.
    pub pelvis: f32,
    pub toes: bool,
    /// Arms out at rest instead of down.
    pub arms_out: bool,
    /// Every joint's own axes, in model space.
    pub axes: Q,
    /// The turn and the scale of a node over the joints that is none.
    pub armature: Option<(Q, f32)>,
    /// Joints left out.
    pub without: Vec<&'static str>,
    /// How low the hips walk, as a share of the leg.
    pub drop: f32,
    pub walk: bool,
    /// A clip of another name, that holds still.
    pub still: bool,
}

pub fn tall() -> Humanoid {
    Humanoid {
        thigh: 0.45,
        shin: 0.43,
        ankle: 0.08,
        foot: 0.26,
        knee: 0.0,
        pelvis: 0.09,
        toes: true,
        arms_out: false,
        axes: NONE,
        armature: None,
        without: Vec::new(),
        drop: 0.06,
        walk: true,
        still: false,
    }
}

/// Shorter, with other shares: more shin than thigh, a long foot.
pub fn short() -> Humanoid {
    Humanoid {
        thigh: 0.18,
        shin: 0.32,
        ankle: 0.06,
        foot: 0.19,
        pelvis: 0.07,
        walk: false,
        still: true,
        ..tall()
    }
}

pub fn about(axis: V, degrees: f32) -> Q {
    let (s, c) = (degrees.to_radians() * 0.5).sin_cos();
    [axis[0] * s, axis[1] * s, axis[2] * s, c]
}
fn mul(a: Q, b: Q) -> Q {
    [
        a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
        a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
        a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
        a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
    ]
}
fn inv(q: Q) -> Q {
    [-q[0], -q[1], -q[2], q[3]]
}
fn rot(q: Q, v: V) -> V {
    let r = mul(mul(q, [v[0], v[1], v[2], 0.0]), inv(q));
    [r[0], r[1], r[2]]
}

impl Humanoid {
    /// Hip to knee to ankle.
    pub fn leg(&self) -> f32 {
        self.thigh.hypot(self.knee) + self.shin.hypot(self.knee)
    }

    fn hip(&self) -> f32 {
        self.ankle + self.shin + self.thigh
    }

    pub fn joints(&self) -> Vec<&'static str> {
        JOINTS
            .iter()
            .map(|j| j.0)
            .filter(|n| self.toes || !n.ends_with("Toes"))
            .filter(|n| !self.without.contains(n))
            .collect()
    }

    fn ball(&self) -> f32 {
        0.45 * self.foot
    }

    fn at(&self, joint: &str) -> V {
        let hip = self.hip();
        let s = if joint.starts_with("right") {
            -1.0
        } else {
            1.0
        };
        let arm = |d: f32| {
            let top = hip + 0.45;
            if self.arms_out {
                [s * (0.18 + d), top, 0.0]
            } else {
                [s * 0.18, top - d, 0.0]
            }
        };
        match joint.trim_start_matches("left").trim_start_matches("right") {
            "hips" => [0.0, hip, 0.0],
            "spine" => [0.0, hip + 0.1, 0.0],
            "head" => [0.0, hip + 0.55, 0.0],
            "UpperArm" => arm(0.0),
            "LowerArm" => arm(0.25),
            "Hand" => arm(0.48),
            "UpperLeg" => [s * self.pelvis, hip, 0.0],
            "LowerLeg" => [s * self.pelvis, self.ankle + self.shin, self.knee],
            "Foot" => [s * self.pelvis, self.ankle, 0.0],
            "Toes" => [s * self.pelvis, 0.02, self.ball()],
            other => panic!("{other}"),
        }
    }

    /// The box that follows `joint`: (min, max).
    fn piece(&self, joint: &str) -> (V, V) {
        let p = self.at(joint);
        let around = |lo: V, hi: V| ([p[0] + lo[0], lo[1], lo[2]], [p[0] + hi[0], hi[1], hi[2]]);
        let back = -0.25 * self.foot;
        match joint.trim_start_matches("left").trim_start_matches("right") {
            "Foot" => {
                let front = if self.toes {
                    self.ball()
                } else {
                    0.75 * self.foot
                };
                around([-0.03, 0.0, back], [0.03, self.ankle, front])
            }
            "Toes" => around([-0.03, 0.0, self.ball()], [0.03, 0.03, 0.75 * self.foot]),
            _ => (
                [p[0] - 0.03, p[1] - 0.04, p[2] - 0.03],
                [p[0] + 0.03, p[1] + 0.04, p[2] + 0.03],
            ),
        }
    }

    /// The walk's turn of `joint` in frame `f` and, for the hips, their way.
    pub fn walk_at(&self, joint: &str, f: usize) -> (Q, V) {
        let u = (f % FRAMES) as f32 / FRAMES as f32;
        let wave = (u * std::f32::consts::TAU).cos();
        let x = |d: f32| about([1.0, 0.0, 0.0], d);
        let (stance, stride) = (0.6, 0.9 * self.leg());
        let drop = self.drop * self.leg();
        match joint {
            "hips" => return (NONE, [0.0, -drop, 0.0]),
            "spine" => return (about([0.0, 1.0, 0.0], 6.0 * wave), [0.0; 3]),
            "leftUpperArm" => return (x(20.0 * wave), [0.0; 3]),
            "rightUpperArm" => return (x(-20.0 * wave), [0.0; 3]),
            _ => {}
        }
        let Some(part) = ["UpperLeg", "LowerLeg", "Foot", "Toes"]
            .iter()
            .position(|p| joint.ends_with(p))
        else {
            return (NONE, [0.0; 3]);
        };
        let p = if joint.starts_with("left") {
            u
        } else {
            (u + 0.5) % 1.0
        };
        // The foot: back at one speed, heel up from 0.35 to the push, and a
        // swing that starts and ends at the ground's own speed.
        let along = (0.5 * stance - p) * stride;
        let smooth = |t: f32| {
            let t = t.clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let (z, y, pitch) = if p <= stance {
            (along, 0.0, 35.0 * smooth((p - 0.35) / 0.25))
        } else {
            let s = (p - stance) / (1.0 - stance);
            let gain = s * s * s * (10.0 - 15.0 * s + 6.0 * s * s);
            (
                along + stride * gain,
                0.1 * self.leg() * (std::f32::consts::PI * s).sin(),
                35.0 * (1.0 - smooth(s / 0.7)),
            )
        };
        let turn = x(pitch);
        // Over the ball, on the ground.
        let up = rot(turn, [0.0, self.ankle, -self.ball()]);
        let ankle = [z + self.ball() + up[2], y + up[1]];
        let hip = self.hip() - drop;
        let (dy, dz) = (ankle[1] - hip, ankle[0]);
        let d = dy.hypot(dz);
        let (l1, l2) = (self.thigh.hypot(self.knee), self.shin.hypot(self.knee));
        assert!(d < l1 + l2, "the walk overreaches: {d} of {}", l1 + l2);
        let way = (-dz).atan2(-dy);
        let thigh = way - ((l1 * l1 + d * d - l2 * l2) / (2.0 * l1 * d)).acos();
        let shin = way + ((l2 * l2 + d * d - l1 * l1) / (2.0 * l2 * d)).acos();
        // From where they point at rest.
        let thigh = thigh + self.knee.atan2(self.thigh);
        let shin = shin - self.knee.atan2(self.shin);
        let q = match part {
            0 => x(thigh.to_degrees()),
            1 => x((shin - thigh).to_degrees()),
            2 => x(pitch - shin.to_degrees()),
            // Flat on the ground until the push is over.
            _ => x(-pitch),
        };
        (q, [0.0; 3])
    }

    pub fn write(&self, path: &Path) {
        let names = self.joints();
        let find = |n: &str| names.iter().position(|x| *x == n);
        let (root, scale) = self.armature.unwrap_or((NONE, 1.0));
        let parents: Vec<Option<usize>> = names
            .iter()
            .map(|n| {
                let mut up = JOINTS.iter().find(|j| j.0 == *n).unwrap().1;
                while !up.is_empty() && find(up).is_none() {
                    up = JOINTS.iter().find(|j| j.0 == up).unwrap().1;
                }
                find(up)
            })
            .collect();

        let mut g = Gltf::new();
        let (mut pos, mut nrm, mut of, mut idx) = (vec![], vec![], vec![], vec![]);
        for (j, n) in names.iter().enumerate() {
            let (lo, hi) = self.piece(n);
            let base = (pos.len() / 3) as u16;
            for c in 0..8 {
                for k in 0..3 {
                    pos.push(if c >> k & 1 == 1 { hi[k] } else { lo[k] });
                }
                nrm.extend([0.0, 1.0, 0.0]);
                of.extend([j as u16, 0, 0, 0]);
            }
            for q in [
                [0, 2, 3, 1],
                [4, 5, 7, 6],
                [0, 1, 5, 4],
                [2, 6, 7, 3],
                [0, 4, 6, 2],
                [1, 3, 7, 5],
            ] {
                idx.extend([q[0], q[1], q[2], q[0], q[2], q[3]].map(|i: u16| base + i));
            }
        }
        let verts = pos.len() / 3;
        let weights: Vec<f32> = (0..verts).flat_map(|_| [1.0, 0.0, 0.0, 0.0]).collect();
        let mut ibm = Vec::new();
        for n in &names {
            // Inverse of (axes, scale, place), by columns.
            let back = inv(self.axes);
            let p = rot(back, self.at(n));
            for e in [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]] {
                ibm.extend(rot(back, e).map(|v| v / scale));
                ibm.push(0.0);
            }
            ibm.extend(p.map(|v| -v / scale));
            ibm.push(1.0);
        }
        let p = g.f32s("VEC3", &pos);
        let n = g.f32s("VEC3", &nrm);
        let j = g.u16s("VEC4", &of);
        let w = g.f32s("VEC4", &weights);
        let i = g.u16s("SCALAR", &idx);
        let ibm = g.f32s("MAT4", &ibm);

        // Nodes: the armature, the mesh, then the joints.
        let list = |v: Vec<usize>| {
            let v: Vec<String> = v.iter().map(|i| (i + 2).to_string()).collect();
            v.join(",")
        };
        let kids =
            |of: Option<usize>| list((0..names.len()).filter(|&k| parents[k] == of).collect());
        // Local transform: the parent's frame is the joints' shared axes, or
        // the armature's for the first.
        let local = |j: usize| -> (V, Q) {
            let at = self.at(names[j]);
            match parents[j] {
                Some(u) => {
                    let up = self.at(names[u]);
                    let d = [at[0] - up[0], at[1] - up[1], at[2] - up[2]];
                    (rot(inv(self.axes), d).map(|v| v / scale), NONE)
                }
                None => (
                    rot(inv(root), at).map(|v| v / scale),
                    mul(inv(root), self.axes),
                ),
            }
        };
        let mut nodes = vec![
            format!(
                r#"{{"name": "Armature", "rotation": {root:?}, "scale": {:?}, "children": [{}]}}"#,
                [scale; 3],
                kids(None)
            ),
            r#"{"name": "body", "mesh": 0, "skin": 0}"#.to_string(),
        ];
        for (j, n) in names.iter().enumerate() {
            let (t, r) = local(j);
            let own = kids(Some(j));
            let own = if own.is_empty() {
                own
            } else {
                format!(r#", "children": [{own}]"#)
            };
            nodes.push(format!(
                r#"{{"name": "{n}", "translation": {t:?}, "rotation": {r:?}{own}}}"#
            ));
        }

        let mut clips = Vec::new();
        let mut clip = |name: &str, g: &mut Gltf, turn: &dyn Fn(&str, usize) -> (Q, V)| {
            assert!(self.axes == NONE && self.armature.is_none() || name == "still");
            let times: Vec<f32> = (0..=FRAMES).map(|f| f as f32 / FPS).collect();
            let input = g.f32s("SCALAR", &times);
            let (mut samplers, mut channels) = (Vec::new(), Vec::new());
            let mut add = |node: usize, what: &str, output: usize| {
                channels.push(format!(
                    r#"{{"sampler": {}, "target": {{"node": {}, "path": "{what}"}}}}"#,
                    samplers.len(),
                    node + 2
                ));
                samplers.push(format!(r#"{{"input": {input}, "output": {output}}}"#));
            };
            for (j, n) in names.iter().enumerate() {
                let (t, r) = local(j);
                let turns: Vec<f32> = (0..=FRAMES).flat_map(|f| mul(r, turn(n, f).0)).collect();
                add(j, "rotation", g.f32s("VEC4", &turns));
                if *n == "hips" {
                    let way: Vec<f32> = (0..=FRAMES)
                        .flat_map(|f| {
                            let m = turn(n, f).1;
                            [t[0] + m[0], t[1] + m[1], t[2] + m[2]]
                        })
                        .collect();
                    add(j, "translation", g.f32s("VEC3", &way));
                }
            }
            clips.push(format!(
                r#"{{"name": "{name}", "samplers": [{}], "channels": [{}]}}"#,
                samplers.join(","),
                channels.join(",")
            ));
        };
        if self.walk {
            clip("walk", &mut g, &|n, f| self.walk_at(n, f));
        }
        if self.still {
            clip("still", &mut g, &|_, _| (NONE, [0.0; 3]));
        }
        let clips = if clips.is_empty() {
            String::new()
        } else {
            format!(",\n\"animations\": [{}]", clips.join(","))
        };
        g.write(
            path,
            &format!(
                r#""scene": 0, "scenes": [{{"nodes": [0, 1]}}],
"nodes": [{}],
"meshes": [{{"primitives": [{{"attributes": {{"POSITION": {p}, "NORMAL": {n}, "JOINTS_0": {j}, "WEIGHTS_0": {w}}}, "indices": {i}}}]}}],
"skins": [{{"joints": [{}], "inverseBindMatrices": {ibm}}}]{clips}"#,
                nodes.join(",\n"),
                list((0..names.len()).collect())
            ),
        );
    }
}

/// A baked body: its logical path, its TMDL and its joints.
pub struct Body {
    pub path: String,
    pub tmdl: Vec<u8>,
    pub joints: Vec<Joint>,
}

/// One animation graph, `base` with `upper` on `from` and everything below it,
/// played by every body: the joints under the mask turn as `upper` alone turns
/// them, the others stand where `base` alone puts them.
pub fn upper_body_graph(bodies: &[Body], base: &str, upper: &str, from: &str) {
    let others: Vec<&str> = bodies[1..].iter().map(|b| b.path.as_str()).collect();
    let graph = format!(
        r#"AnimGraph(
    version: 3,
    model: "{}",
    models: {others:?},
    states: {{ "base": Clip(clip: "{base}") }},
    layers: [(name: "upper", mask: ["{from}/*"], states: {{ "upper": Clip(clip: "{upper}") }})],
)"#,
        bodies[0].path
    );
    let def = AnimGraphDef::from_ron(&graph).unwrap();
    let facts: Vec<_> = bodies
        .iter()
        .map(|b| anim::clip_facts(&b.tmdl).unwrap())
        .collect();
    let binds: Vec<BoundModel> = bodies
        .iter()
        .zip(&facts)
        .skip(1)
        .map(|(b, clips)| BoundModel {
            path: b.path.clone(),
            clips,
            joints: Some(&b.joints),
        })
        .collect();
    let own = Some(&bodies[0].joints[..]);
    let tang = anim::to_tang_bound(&def, &facts[0], own, &binds, &|_| true).unwrap();
    let graph = AnimGraph::parse(&tang).unwrap();

    for body in bodies {
        let g = graph.for_model(trino_core::asset_id(&body.path)).unwrap();
        let mesh = Mesh::from_tmdl(&body.tmdl).unwrap();
        let mut play = AnimGraphInstance::new(&g);
        for _ in 0..23 {
            play.update(&g, 1.0 / 60.0);
        }
        let (anim, kept) = play.pose(&g).table_entry(Caps::N3DS.anim_layers, 0);
        let table = [kept.expect("a pose with a layer")];
        let pose = |mesh: Mesh, a: AnimRef| {
            let mut out = [Mat34::IDENTITY; POSE_JOINTS];
            mesh.pose(Some(a), &mut out);
            out
        };
        let one = |clip: &str, t: f32| AnimRef::new(ClipId::from_name(clip), t);
        let both = pose(mesh.with_poses(&table), anim);
        let low = pose(mesh, one(base, play.clock()));
        let high = pose(mesh, one(upper, play.layer_clock(1)));

        // A joint's turn in its parent's frame.
        let turn = |p: &[Mat34], j: usize| {
            let (m, up) = (p[j].m, body.joints[j].parent.map(|u| p[u].m));
            let mut r = [[0.0f32; 3]; 3];
            for (a, row) in r.iter_mut().enumerate() {
                for (b, v) in row.iter_mut().enumerate() {
                    *v = up.map_or(m[a][b], |u| (0..3).map(|k| u[k][a] * m[k][b]).sum());
                }
            }
            r
        };
        let apart = |a: [[f32; 3]; 3], b: [[f32; 3]; 3]| {
            let (a, b) = (a.as_flattened(), b.as_flattened());
            a.iter()
                .zip(b)
                .map(|(a, b)| (a - b).abs())
                .fold(0.0, f32::max)
        };
        let (mut masked, mut differ) = (0, 0);
        for (j, joint) in body.joints.iter().enumerate() {
            let mut up = Some(j);
            while up.is_some_and(|u| body.joints[u].name != from) {
                up = body.joints[up.unwrap()].parent;
            }
            let name = format!("{} of {}", joint.name, body.path);
            if up.is_none() {
                // (Its matrices are multiplied in another order: the last bit.)
                let (a, b) = (both[j].m.as_flattened(), low[j].m.as_flattened());
                let same = a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-5);
                assert!(same, "{name} left the base: {a:?} {b:?}");
                continue;
            }
            masked += 1;
            let off = apart(turn(&both, j), turn(&high, j));
            assert!(off < 1e-4, "{name} is {off} off the layer's clip");
            differ += usize::from(apart(turn(&high, j), turn(&low, j)) > 0.02);
        }
        assert!(masked > 0 && differ > 0, "{}: nothing to see", body.path);
        assert!(masked < body.joints.len());
    }
}
