//! The skeleton at rest: its bones, the axes a range of motion turns them
//! about, the limb around each joint, and a pose made of joint rotations.

use trino_core::render3d::tmdl_section;
use trino_core::{Mat34, Mesh, Quat, Vec3};

use super::RomAxis;
use super::measure::{Cut, RestMesh};

pub(super) const X: Vec3 = Vec3::new(1.0, 0.0, 0.0);
pub(super) const Y: Vec3 = Vec3::new(0.0, 1.0, 0.0);
pub(super) const Z: Vec3 = Vec3::new(0.0, 0.0, 1.0);

pub(super) fn vlen(v: Vec3) -> f32 {
    v.dot(v).sqrt()
}

/// `v` at length 1, by std's root (the core's own is a few parts in a million
/// off); `None` for a vector too short to have a direction.
pub(super) fn vnorm(v: Vec3) -> Option<Vec3> {
    let l = vlen(v);
    (l > 1e-6).then(|| v * (1.0 / l))
}

pub(super) fn origin(m: &Mat34) -> Vec3 {
    Vec3::new(m.m[0][3], m.m[1][3], m.m[2][3])
}

fn column(m: &Mat34, c: usize) -> Vec3 {
    Vec3::new(m.m[0][c], m.m[1][c], m.m[2][c])
}

/// Model direction `d` in the axes of `m` (its scale left out).
fn dir_to_frame(m: &Mat34, d: Vec3) -> Vec3 {
    let [x, y, z] = [(0, X), (1, Y), (2, Z)].map(|(c, f)| vnorm(column(m, c)).unwrap_or(f));
    vnorm(Vec3::new(x.dot(d), y.dot(d), z.dot(d))).unwrap_or(d)
}

/// `SKEL` as an authoring tool needs it: parents, children and each joint's
/// own translation, rotation and scale at rest.
pub(super) struct SkelRest {
    pub parents: Vec<Option<usize>>,
    trs: Vec<(Vec3, Quat, Vec3)>,
    children: Vec<Vec<usize>>,
    pub world: Vec<Mat34>,
}

impl SkelRest {
    pub fn read(tmdl: &[u8], mesh: &Mesh) -> Option<SkelRest> {
        const JOINT_BYTES: usize = 4 + 12 * 4 + 10 * 4;
        let count = mesh.joint_count();
        let body = tmdl_section(tmdl, b"SKEL")?.get(4 + mesh.vertex_count..)?;
        if count == 0 || body.len() < count * JOINT_BYTES {
            return None;
        }
        let u =
            |at: usize| u32::from_le_bytes([body[at], body[at + 1], body[at + 2], body[at + 3]]);
        let f = |at: usize| f32::from_bits(u(at));
        let v3 = |at: usize| Vec3::new(f(at), f(at + 4), f(at + 8));
        let mut s = SkelRest {
            parents: Vec::with_capacity(count),
            trs: Vec::with_capacity(count),
            children: vec![Vec::new(); count],
            world: vec![Mat34::IDENTITY; count],
        };
        for j in 0..count {
            let at = j * JOINT_BYTES;
            // -1 is a root; parents always come before their children.
            let parent = Some(u(at) as usize).filter(|&p| p < j);
            if let Some(p) = parent {
                s.children[p].push(j);
            }
            s.parents.push(parent);
            let at = at + 4 + 48;
            let q = Quat::new(f(at + 12), f(at + 16), f(at + 20), f(at + 24));
            s.trs.push((v3(at), q, v3(at + 28)));
        }
        mesh.pose_world(None, &mut s.world);
        Some(s)
    }

    /// The bone that goes on from `j`: its farthest child's, in `world`.
    fn bone_out(&self, j: usize, world: &[Mat34]) -> Option<(Vec3, f32)> {
        self.children[j]
            .iter()
            .map(|&c| origin(&world[c]) - origin(&world[j]))
            .max_by(|a, b| vlen(*a).total_cmp(&vlen(*b)))
            .and_then(|v| Some((vnorm(v)?, vlen(v))))
    }

    /// `j` and everything under any of `roots`.
    pub fn under(&self, roots: &[usize]) -> Vec<bool> {
        let mut on = vec![false; self.parents.len()];
        for j in 0..on.len() {
            on[j] = roots.contains(&j) || self.parents[j].is_some_and(|p| on[p]);
        }
        on
    }

    /// Where every joint is with `turns` made from rest: `(joint, axis in
    /// model space at rest, degrees)`, each in its parent's turned frame.
    pub fn turned(&self, turns: &[(usize, Vec3, f32)], out: &mut [Mat34]) {
        let mut q: Vec<Quat> = self.trs.iter().map(|t| t.1).collect();
        for &(j, axis, deg) in turns {
            let axis = match self.parents[j] {
                Some(p) => dir_to_frame(&self.world[p], axis),
                None => axis,
            };
            q[j] = (Quat::angle_axis(deg.to_radians(), axis) * q[j]).normalized();
        }
        for j in 0..q.len() {
            let (t, _, s) = self.trs[j];
            let local = Mat34::from_trs(t, q[j], s);
            out[j] = match self.parents[j] {
                Some(p) => out[p].mul(&local),
                None => local,
            };
        }
    }
}

/// Which way is up, left and forward for this character at rest, by where its
/// named joints are; Trino's own axes for a rig without them. A rotation by a
/// positive angle about `a.cross(b)` takes `a` toward `b` in either
/// handedness, so every axis below is written as such a product.
pub(super) struct BodyFrame {
    pub up: Vec3,
    pub left: Vec3,
    pub forward: Vec3,
}

impl BodyFrame {
    pub fn of(skel: &SkelRest, names: &[String]) -> BodyFrame {
        let at = |n: &str| {
            let j = names.iter().position(|x| x == n)?;
            Some(origin(&skel.world[j]))
        };
        let toward = |a: &str, b: &str| vnorm(at(b)? - at(a)?);
        let up = ["head", "neck", "chest", "spine"]
            .iter()
            .find_map(|t| toward("hips", t))
            .unwrap_or(Y);
        let left = toward("rightUpperArm", "leftUpperArm")
            .or_else(|| toward("rightUpperLeg", "leftUpperLeg"))
            .and_then(|l| vnorm(l - up * l.dot(up)))
            .unwrap_or(X);
        let mut forward = vnorm(left.cross(up)).unwrap_or(Z);
        // A mirrored rig turns the product around: the toes say the truth.
        let front = toward("leftFoot", "leftToes")
            .or_else(|| toward("rightFoot", "rightToes"))
            .unwrap_or(Z);
        if front.dot(forward) < 0.0 {
            forward = -forward;
        }
        BodyFrame { up, left, forward }
    }

    /// The way a palm faces: away from the back of the hand, by the fingers
    /// (`along`) and the line from the index to the little finger.
    fn palm(&self, left_hand: bool, along: Vec3, index_to_little: Vec3) -> Option<Vec3> {
        let n = vnorm(along.cross(index_to_little))?;
        let right_handed = self.left.cross(self.up).dot(self.forward) > 0.0;
        Some(if left_hand == right_handed { -n } else { n })
    }
}

/// One cut across the limb, and its size at rest.
pub(super) struct RestSection {
    pub cut: Cut,
    pub area: f32,
    pub width: f32,
}

/// The mesh around one joint, at rest.
pub(super) struct Limb {
    pub bone_in: Vec3,
    pub bone_out: Vec3,
    has_in: bool,
    has_out: bool,
    /// The triangles that the joint moves and a ring of its parent's, one
    /// list per connected piece: a sleeve is measured apart from its arm.
    pub islands: Vec<Vec<usize>>,
    /// The vertices of those triangles: what a picture of the joint frames.
    pub verts: Vec<usize>,
    pub sections: Vec<RestSection>,
}

impl Limb {
    pub fn of(j: usize, skel: &SkelRest, rest: &RestMesh) -> Limb {
        let pivot = origin(&skel.world[j]);
        let parent = skel.parents[j];
        let into = parent.and_then(|p| {
            let v = pivot - origin(&skel.world[p]);
            Some((vnorm(v)?, vlen(v)))
        });
        let out = skel.bone_out(j, &skel.world).or_else(|| {
            // The last joint of a chain points at the middle of what it moves.
            let own: Vec<Vec3> = (0..rest.positions.len())
                .filter(|&v| rest.weight(v, j) > 0.25)
                .map(|v| rest.positions[v] - pivot)
                .collect();
            let mean = own.iter().fold(Vec3::ZERO, |a, &b| a + b) * (1.0 / own.len().max(1) as f32);
            Some((vnorm(mean)?, vlen(mean) * 2.0))
        });
        let any = into.or(out).map_or(Y, |b| b.0);
        let bone_in = into.map_or(any, |b| b.0);
        let bone_out = out.map_or(any, |b| b.0);

        let moved: Vec<bool> = (0..rest.positions.len())
            .map(|v| rest.weight(v, j) > 0.01)
            .collect();
        let mut near = moved.clone();
        let mut take = vec![false; rest.tris.len()];
        for (t, tri) in rest.tris.iter().enumerate() {
            if tri.iter().any(|&v| moved[v]) {
                take[t] = true;
                tri.iter().for_each(|&v| near[rest.weld[v]] = true);
            }
        }
        // One more ring on the parent: a rigid joint has nothing of its own
        // on the near side of the cut.
        for (t, tri) in rest.tris.iter().enumerate() {
            let parents = |v: usize| parent.is_some_and(|p| rest.weight(v, p) > 0.01);
            take[t] |= tri.iter().any(|&v| near[rest.weld[v]])
                && tri.iter().all(|&v| parents(v) || moved[v]);
        }
        let mut islands: Vec<Vec<usize>> = Vec::new();
        let mut slot = vec![usize::MAX; rest.islands];
        let mut on = vec![false; rest.positions.len()];
        for t in (0..take.len()).filter(|&t| take[t]) {
            let s = &mut slot[rest.island[t]];
            if *s == usize::MAX {
                *s = islands.len();
                islands.push(Vec::new());
            }
            islands[*s].push(t);
            rest.tris[t].iter().for_each(|&v| on[v] = true);
        }
        let verts: Vec<usize> = (0..on.len()).filter(|&v| on[v]).collect();

        // How far the bend may be looked for: the shorter bone's length, or
        // the mesh's own where it ends before.
        let reach = verts
            .iter()
            .map(|&v| (rest.positions[v] - pivot).dot(bone_out).abs())
            .fold(0.0f32, f32::max);
        let bone = into
            .map_or(f32::MAX, |b| b.1)
            .min(out.map_or(f32::MAX, |b| b.1));
        let span = bone.min(reach);

        let mut limb = Limb {
            bone_in,
            bone_out,
            has_in: into.is_some(),
            has_out: out.is_some(),
            islands,
            verts,
            sections: Vec::new(),
        };
        const CUTS: [f32; 11] = [
            -0.30, -0.20, -0.12, -0.06, -0.03, 0.0, 0.03, 0.06, 0.12, 0.20, 0.30,
        ];
        for offset in CUTS.map(|f| f * span) {
            let (at, n) = plane(pivot, bone_in, bone_out, offset);
            let found: Vec<RestSection> = (limb.islands.iter())
                .filter_map(|tris| Cut::of(rest, tris, at, n))
                .map(|cut| {
                    let (area, width) = cut.size(&rest.positions);
                    RestSection { cut, area, width }
                })
                .filter(|s| s.width > 1e-4)
                .collect();
            let most = found.iter().map(|s| s.area).fold(0.0f32, f32::max);
            // A button or a buckle is not the limb.
            limb.sections
                .extend(found.into_iter().filter(|s| s.area >= most * 0.25));
        }
        limb
    }
}

/// The plane across the limb at `offset` along it. At the joint itself it
/// halves the angle between the two bones, like a mitre.
fn plane(pivot: Vec3, bone_in: Vec3, bone_out: Vec3, offset: f32) -> (Vec3, Vec3) {
    if offset == 0.0 {
        (pivot, vnorm(bone_in + bone_out).unwrap_or(bone_out))
    } else if offset < 0.0 {
        (pivot + bone_in * offset, bone_in)
    } else {
        (pivot + bone_out * offset, bone_out)
    }
}

/// The unit axis, in model space at rest, that `axis` means for joint `j`
/// (`crates/asset-pipeline/src/bend/humanoid.rom.ron` says the rules).
pub(super) fn derive_axis(
    j: usize,
    axis: RomAxis,
    names: &[String],
    skel: &SkelRest,
    limb: &Limb,
    body: &BodyFrame,
) -> Vec3 {
    let name = names[j].as_str();
    let left = !name.starts_with("right");
    let (up, forward) = (body.up, body.forward);
    let inward = if left { -body.left } else { body.left };
    let out = limb.bone_out;
    let own = |c: usize, f: Vec3| vnorm(column(&skel.world[j], c)).unwrap_or(f);
    // The turn that takes the limb toward `to`; none when it points there.
    let toward = |to: Vec3| vnorm(out.cross(to)).filter(|_| out.dot(to).abs() < 0.995);
    match axis {
        RomAxis::Custom([x, y, z]) => vnorm(Vec3::new(x, y, z)).unwrap_or(X),
        RomAxis::LocalX => own(0, X),
        RomAxis::LocalY => own(1, Y),
        RomAxis::LocalZ => own(2, Z),
        RomAxis::Twist => out,
        RomAxis::Pitch => up.cross(forward),
        RomAxis::Yaw => forward.cross(body.left),
        RomAxis::Roll => up.cross(body.left),
        RomAxis::SwingUp => toward(up).unwrap_or(up.cross(inward)),
        RomAxis::SwingForward => toward(forward).unwrap_or(up.cross(forward)),
        // An arm goes across in front of the chest, a leg past the other.
        RomAxis::SwingAcross if name.contains("Arm") => forward.cross(inward),
        RomAxis::SwingAcross => toward(inward).unwrap_or(forward.cross(inward)),
        RomAxis::Hinge => {
            let finger = ["Thumb", "Index", "Middle", "Ring", "Little"]
                .iter()
                .any(|f| name.contains(f));
            if finger || name.ends_with("Hand") {
                let side = if left { "left" } else { "right" };
                let at = |part: &str| {
                    let j = names.iter().position(|n| *n == format!("{side}{part}"))?;
                    Some(origin(&skel.world[j]))
                };
                let bend = || {
                    let (i, l) = (at("IndexProximal")?, at("LittleProximal")?);
                    let fingers = vnorm((i + l) * 0.5 - at("Hand")?)?;
                    let palm = body.palm(left, fingers, l - i)?;
                    if name.contains("Thumb") {
                        toward(vnorm(vnorm(l - i)? + palm)?)
                    } else {
                        toward(palm)
                    }
                };
                if let Some(a) = bend() {
                    return a;
                }
            }
            if name == "jaw" {
                return up.cross(forward);
            }
            // A limb drawn bent bends further in the same plane.
            if limb.has_in && limb.has_out {
                let n = limb.bone_in.cross(out);
                if vlen(n) > 0.05 {
                    return n * (1.0 / vlen(n));
                }
            }
            if name.contains("LowerLeg") {
                toward(-forward).unwrap_or(own(0, X))
            } else if name.starts_with("left") || name.starts_with("right") {
                toward(forward).unwrap_or(own(0, X))
            } else {
                own(0, X)
            }
        }
    }
}

/// How far a limb can swing up before it points straight up: an arm drawn at
/// 45 degrees and one drawn level do not have the same way to go.
pub(super) fn room_to_up(limb: &Limb, body: &BodyFrame) -> f32 {
    limb.bone_out
        .dot(body.up)
        .clamp(-1.0, 1.0)
        .acos()
        .to_degrees()
}
