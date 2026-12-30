//! Spring chains and body colliders of a model (TMDL `SPRG`, issue #399, ADR
//! 0114): the manifest's `[models.<name>.springs]` and
//! `[models.<name>.colliders]`, resolved from joint names against the
//! skeleton.

use std::collections::BTreeMap;

use trino_core::anim::springs::{
    COLLIDER_CAPSULE, COLLIDER_SPHERE, MAX_CHAIN_JOINTS, MAX_SPRING_CHAINS, MAX_SPRING_COLLIDERS,
    NO_JOINT, SPRG_VERSION, SpringCollider,
};
use trino_core::{Mat34, Quat, Vec3};

use crate::model::SkeletonData;

/// `chain = "cloth_back_*"` or `chain = ["tail_1", "tail_2"]`.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(untagged)]
pub enum ChainJoints {
    /// Every joint the pattern matches (`*`: any text). What hangs together is
    /// one chain, so one entry may name a whole skirt.
    Pattern(String),
    /// One chain, root to tip.
    Names(Vec<String>),
}

/// One entry of `[models.<name>.springs]`.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpringDecl {
    pub chain: ChainJoints,
    /// Pull toward the pose, meters per second.
    #[serde(default = "one")]
    pub stiffness: f32,
    /// Pull down, meters per second.
    #[serde(default)]
    pub gravity: f32,
    /// Share of the movement lost each 1/60 s, 0..=1.
    #[serde(default = "half")]
    pub drag: f32,
    /// Of the chain's joints against the colliders, cm.
    #[serde(default)]
    pub radius: f32,
    /// Share of the clip's own movement it goes along with at once, 0..=1:
    /// near 1 for a coat whose clip already carries it over the legs.
    #[serde(default)]
    pub follow: f32,
    /// The groups of `[models.<name>.colliders]` it stays out of.
    #[serde(default)]
    pub collide: Vec<String>,
}

fn one() -> f32 {
    1.0
}

fn half() -> f32 {
    0.5
}

/// A shape of a group in `[models.<name>.colliders]`.
#[derive(Clone, Debug, PartialEq, serde::Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum ColliderDecl {
    /// Between two joints; `radius` in cm.
    Capsule { capsule: [String; 2], radius: f32 },
    /// Around a joint; `radius` and `offset` (along the joint's axes) in cm.
    Sphere {
        sphere: String,
        radius: f32,
        #[serde(default)]
        offset: [f32; 3],
    },
}

/// One chain, resolved.
#[derive(Clone, Debug, PartialEq)]
pub struct ChainData {
    pub mask: u32,
    pub stiffness: f32,
    pub gravity: f32,
    pub drag: f32,
    /// Meters.
    pub radius: f32,
    pub follow: f32,
    /// Joint, the direction of its tail in its space, the distance to it.
    pub joints: Vec<(u8, Vec3, f32)>,
}

/// A model's springs, resolved.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SpringData {
    pub colliders: Vec<SpringCollider>,
    pub chains: Vec<ChainData>,
}

impl SpringData {
    /// See [`crate::model::MeshData::mirror_x`].
    pub(crate) fn mirror_x(&mut self) {
        // (From 0, so that a 0 keeps its bits.)
        for c in &mut self.colliders {
            match c {
                SpringCollider::Sphere { offset, .. } => offset.x = 0.0 - offset.x,
                SpringCollider::Capsule {
                    offset_a, offset_b, ..
                } => {
                    offset_a.x = 0.0 - offset_a.x;
                    offset_b.x = 0.0 - offset_b.x;
                }
            }
        }
        for (_, axis, _) in self.chains.iter_mut().flat_map(|c| &mut c.joints) {
            axis.x = 0.0 - axis.x;
        }
    }

    /// The `SPRG` body ([`trino_core::anim::SpringRig`]).
    pub(crate) fn encode(&self, skel: &SkeletonData) -> Result<Vec<u8>, String> {
        let mut out = vec![
            SPRG_VERSION,
            skel.joints.len() as u8,
            self.colliders.len() as u8,
            self.chains.len() as u8,
        ];
        out.extend(skel.joints.iter().map(|j| match j.parent {
            p if p < 0 => NO_JOINT,
            p => p as u8,
        }));
        let put = |out: &mut Vec<u8>, vals: &[f32]| {
            for v in vals {
                out.extend_from_slice(&v.to_le_bytes());
            }
        };
        for c in &self.colliders {
            let (kind, a, b, radius, at, bt) = match *c {
                SpringCollider::Sphere {
                    joint,
                    offset,
                    radius,
                } => (COLLIDER_SPHERE, joint, NO_JOINT, radius, offset, Vec3::ZERO),
                SpringCollider::Capsule {
                    joint_a,
                    offset_a,
                    joint_b,
                    offset_b,
                    radius,
                } => (
                    COLLIDER_CAPSULE,
                    joint_a,
                    joint_b,
                    radius,
                    offset_a,
                    offset_b,
                ),
            };
            out.extend_from_slice(&[kind, a, b, 0]);
            put(&mut out, &[radius, at.x, at.y, at.z, bt.x, bt.y, bt.z]);
        }
        for c in &self.chains {
            out.extend_from_slice(&[c.joints.len() as u8, (c.follow * 255.0).round() as u8, 0, 0]);
            out.extend_from_slice(&c.mask.to_le_bytes());
            put(&mut out, &[c.stiffness, c.gravity, c.drag, c.radius]);
            out.extend(c.joints.iter().map(|j| j.0));
            for (_, axis, len) in &c.joints {
                put(&mut out, &[axis.x, axis.y, axis.z, *len]);
            }
        }
        // The runtime's own check.
        trino_core::anim::SpringRig::parse(&out, skel.joints.len())
            .map(|_| ())
            .ok_or("springs: the engine refuses these chains")?;
        Ok(out)
    }
}

/// `text` against a pattern whose `*`s are any text.
fn matches(pattern: &str, text: &str) -> bool {
    match pattern.split_once('*') {
        None => pattern == text,
        Some((start, rest)) => text.strip_prefix(start).is_some_and(|text| {
            (0..=text.len())
                .filter(|&i| text.is_char_boundary(i))
                .any(|i| matches(rest, &text[i..]))
        }),
    }
}

/// The chains and colliders the manifest names, on `skel`.
pub(crate) fn resolve(
    skel: &SkeletonData,
    names: &[String],
    springs: &BTreeMap<String, SpringDecl>,
    colliders: &BTreeMap<String, Vec<ColliderDecl>>,
    mirror_x: bool,
) -> Result<SpringData, String> {
    let list = || names.join(", ");
    let find = |who: &str, n: &str| {
        names
            .iter()
            .position(|x| x == n)
            .ok_or_else(|| format!("{who}: no joint `{n}` (joints: {})", list()))
    };
    let parent = |j: usize| usize::try_from(skel.joints[j].parent).ok();
    let mut rest: Vec<Mat34> = Vec::with_capacity(skel.joints.len());
    for j in &skel.joints {
        let (t, r, s) = (j.rest.t, j.rest.r, j.rest.s);
        let local = Mat34::from_trs(
            Vec3::new(t[0], t[1], t[2]),
            Quat::new(r[0], r[1], r[2], r[3]),
            Vec3::new(s[0], s[1], s[2]),
        );
        rest.push(match usize::try_from(j.parent) {
            Ok(p) => rest[p].mul(&local),
            Err(_) => local,
        });
    }
    let at = |j: usize| rest[j].transform_point(Vec3::ZERO);

    let mut data = SpringData::default();
    // Each group's colliders as bits.
    let mut groups: BTreeMap<&str, u32> = BTreeMap::new();
    for (group, shapes) in colliders {
        let who = format!("colliders.{group}");
        let mut mask = 0u32;
        for shape in shapes {
            if data.colliders.len() == MAX_SPRING_COLLIDERS {
                return Err(format!(
                    "{who}: more than {MAX_SPRING_COLLIDERS} colliders on one model"
                ));
            }
            mask |= 1 << data.colliders.len();
            let (ColliderDecl::Capsule { radius, .. } | ColliderDecl::Sphere { radius, .. }) =
                shape;
            if !(radius.is_finite() && *radius > 0.0) {
                return Err(format!("{who}: a radius is a positive number of cm"));
            }
            let radius = radius * 0.01;
            data.colliders.push(match shape {
                ColliderDecl::Capsule {
                    capsule: [a, b], ..
                } => SpringCollider::Capsule {
                    joint_a: find(&who, a)? as u8,
                    offset_a: Vec3::ZERO,
                    joint_b: find(&who, b)? as u8,
                    offset_b: Vec3::ZERO,
                    radius,
                },
                ColliderDecl::Sphere { sphere, offset, .. } => {
                    let j = find(&who, sphere)?;
                    if !offset.iter().all(|v| v.is_finite()) {
                        return Err(format!("{who}: an offset is three numbers of cm"));
                    }
                    // Centimeters of the model, whatever the joint's scale.
                    let local = |i: usize| {
                        let m = &rest[j].m;
                        let len = m[0][i].hypot(m[1][i]).hypot(m[2][i]).max(1e-6);
                        let v = offset[i] * 0.01 / len;
                        if i == 0 && mirror_x { 0.0 - v } else { v }
                    };
                    SpringCollider::Sphere {
                        joint: j as u8,
                        offset: Vec3::new(local(0), local(1), local(2)),
                        radius,
                    }
                }
            });
        }
        groups.insert(group, mask);
    }

    // Whose each moving joint is.
    let mut taken: BTreeMap<usize, &str> = BTreeMap::new();
    for (name, decl) in springs {
        let who = format!("springs.{name}");
        let numbers = [
            ("stiffness", decl.stiffness, 0.0, f32::MAX),
            ("gravity", decl.gravity, f32::MIN, f32::MAX),
            ("drag", decl.drag, 0.0, 1.0),
            ("radius", decl.radius, 0.0, f32::MAX),
            ("follow", decl.follow, 0.0, 1.0),
        ];
        for (field, v, lo, hi) in numbers {
            if !(lo..=hi).contains(&v) {
                return Err(format!("{who}: {field} = {v} is out of range"));
            }
        }
        let mut mask = 0;
        for g in &decl.collide {
            mask |= groups.get(g.as_str()).ok_or_else(|| {
                let known: Vec<&str> = groups.keys().copied().collect();
                format!(
                    "{who}: no colliders `{g}` (colliders: {})",
                    known.join(", ")
                )
            })?;
        }
        for chain in chains_of(&who, &decl.chain, names, &find, &parent)? {
            if chain.len() > MAX_CHAIN_JOINTS {
                return Err(format!(
                    "{who}: {} joints from `{}`; a chain has at most {MAX_CHAIN_JOINTS}",
                    chain.len(),
                    names[chain[0]]
                ));
            }
            if data.chains.len() == MAX_SPRING_CHAINS {
                return Err(format!(
                    "{who}: more than {MAX_SPRING_CHAINS} chains on one model"
                ));
            }
            let mut joints = Vec::new();
            for (k, &j) in chain.iter().enumerate() {
                if let Some(other) = taken.insert(j, name) {
                    return Err(format!(
                        "{who}: `{}` is already in springs.{other}",
                        names[j]
                    ));
                }
                let under: Vec<usize> =
                    (0..names.len()).filter(|&c| parent(c) == Some(j)).collect();
                let tail = match (chain.get(k + 1), &under[..], k) {
                    (Some(&next), ..) => at(next),
                    (None, &[only], _) => at(only),
                    // The tip: as far again as the joint before it.
                    (None, _, 1..) => at(j) + (at(j) - at(chain[k - 1])),
                    (None, ..) => {
                        return Err(format!(
                            "{who}: nothing says where `{}` points; give it one child joint at \
                             its tip",
                            names[j]
                        ));
                    }
                };
                let bone = tail - at(j);
                let length = bone.dot(bone).sqrt();
                let axis = rest[j].inverse().transform_point(tail);
                let axis_len = axis.dot(axis).sqrt();
                if !(length > 1e-5 && axis_len > 0.0) {
                    return Err(format!("{who}: `{}` has no length", names[j]));
                }
                joints.push((j as u8, axis * (1.0 / axis_len), length));
            }
            data.chains.push(ChainData {
                mask,
                stiffness: decl.stiffness,
                gravity: decl.gravity,
                drag: decl.drag,
                radius: decl.radius * 0.01,
                follow: decl.follow,
                joints,
            });
        }
    }
    // A chain that hangs from another would follow where the other was.
    for chain in &data.chains {
        let root = chain.joints[0].0 as usize;
        let mut up = parent(root);
        while let Some(j) = up {
            if let Some(other) = taken.get(&j) {
                return Err(format!(
                    "springs.{}: `{}` hangs from `{}`, which springs.{other} moves",
                    taken[&root], names[root], names[j]
                ));
            }
            up = parent(j);
        }
    }
    Ok(data)
}

/// The chains an entry names, each root to tip.
fn chains_of(
    who: &str,
    decl: &ChainJoints,
    names: &[String],
    find: &dyn Fn(&str, &str) -> Result<usize, String>,
    parent: &dyn Fn(usize) -> Option<usize>,
) -> Result<Vec<Vec<usize>>, String> {
    match decl {
        ChainJoints::Names(list) => {
            let chain: Vec<usize> = list
                .iter()
                .map(|n| find(who, n))
                .collect::<Result<_, _>>()?;
            if chain.is_empty() {
                return Err(format!("{who}: name at least one joint"));
            }
            for w in chain.windows(2) {
                if parent(w[1]) != Some(w[0]) {
                    return Err(format!(
                        "{who}: `{}` is not a child of `{}`; name the chain root to tip",
                        names[w[1]], names[w[0]]
                    ));
                }
            }
            Ok(vec![chain])
        }
        ChainJoints::Pattern(pattern) => {
            let mut chains: Vec<Vec<usize>> = Vec::new();
            // (Parents come before their children.)
            for (j, name) in names.iter().enumerate() {
                if !matches(pattern, name) {
                    continue;
                }
                let above = parent(j).and_then(|p| chains.iter().position(|c| c.contains(&p)));
                match above {
                    None => chains.push(vec![j]),
                    Some(i) if chains[i].last() == parent(j).as_ref() => chains[i].push(j),
                    Some(i) => {
                        let p = chains[i]
                            .iter()
                            .position(|&x| Some(x) == parent(j))
                            .unwrap();
                        return Err(format!(
                            "{who}: `{pattern}` branches at `{}`, into `{}` and `{name}`; name \
                             each chain by itself",
                            names[chains[i][p]],
                            names[chains[i][p + 1]]
                        ));
                    }
                }
            }
            if chains.is_empty() {
                return Err(format!(
                    "{who}: no joint matches `{pattern}` (joints: {})",
                    names.join(", ")
                ));
            }
            Ok(chains)
        }
    }
}
