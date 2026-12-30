//! Faces as text (issue #397, ADR 0117): `assets/art/<name>.face.ron`, one
//! list of expressions for every target.
//!
//! ```ron
//! (
//!     model: "models/hero",
//!     // PC and Web. Turns are rotation vectors in degrees and moves are
//!     // centimetres, in the model's rest space as exported (glTF: Y up, the
//!     // character faces +Z), about the joint's own rest position.
//!     poses: {
//!         "blink_l": { "face_lid_up_l": (turn: (38, 0, 0)), "face_lid_low_l": (turn: (-6, 0, 0)) },
//!         "joy": { "face_lip_corner_l": (move: (0.3, 0.5, -0.1)) },
//!     },
//!     gaze: (left: "leftEye", right: "rightEye", yaw: 28, pitch: 20, lids: 0.35,
//!            lid_up: ["face_lid_up_l", "face_lid_up_r"]),
//!     // 3DS and N64: one sprite per drawing.
//!     eyes: { "neutral": "sprites/hero_eyes", "blink": "sprites/hero_eyes_blink" },
//!     mouth: { "neutral": "sprites/hero_mouth", "a": "sprites/hero_mouth_a" },
//!     life: (blink: (2.0, 6.0), close: 0.07, open: 0.11, glance: (0.8, 3.0), glance_deg: 3.0),
//!     distance: 14.0,
//! )
//! ```
//!
//! [`check`] finds what is wrong (`cargo xtask face check` adds what is
//! missing, [`missing`]); [`to_tfac`] bakes the `TFAC` blob
//! [`trino_core::FaceRig`] reads, joint names resolved against the model.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use trino_core::anim::face as f;
use trino_core::{Mat34, Vec3, asset_id};

use crate::anim::{bare, bare_ser, ordered};

/// Where faces live, under the project root.
pub const DIR: &str = "assets/art";

/// The standard expressions every face should hold (issue #397).
pub const STANDARD: [&str; 13] = [
    "brow_up",
    "brow_down",
    "joy",
    "anger",
    "sorrow",
    "surprise",
    "blink_l",
    "blink_r",
    "a",
    "i",
    "u",
    "e",
    "o",
];

/// The blob a face bakes to: `face/<name>`.
pub fn blob_path(name: &str) -> String {
    format!("face/{name}")
}

/// `assets/art/<name>.face.ron` under `root`.
pub fn face_file(root: &Path, name: &str) -> PathBuf {
    root.join(DIR).join(format!("{name}.face.ron"))
}

/// Every face of a project: (name, file), sorted.
pub fn face_files(root: &Path) -> Vec<(String, PathBuf)> {
    let mut out = Vec::new();
    if let Ok(dir) = std::fs::read_dir(root.join(DIR)) {
        for e in dir.flatten() {
            let p = e.path();
            if let Some(name) = p
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_suffix(".face.ron"))
            {
                out.push((name.to_string(), p.clone()));
            }
        }
    }
    out.sort();
    out
}

/// One joint's part of a pose.
#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct JointPose {
    /// Rotation vector, degrees.
    pub turn: [f32; 3],
    /// Centimetres.
    #[serde(rename = "move")]
    pub shift: [f32; 3],
}

/// Which joints are the eyes, how far they turn and which lids follow.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GazeDef {
    pub left: String,
    pub right: String,
    /// Degrees each way.
    #[serde(default = "yaw")]
    pub yaw: f32,
    #[serde(default = "pitch")]
    pub pitch: f32,
    /// The share of the eyes' pitch the upper lids take.
    #[serde(default = "lids")]
    pub lids: f32,
    #[serde(default)]
    pub lid_up: Vec<String>,
}

fn yaw() -> f32 {
    28.0
}
fn pitch() -> f32 {
    20.0
}
fn lids() -> f32 {
    0.35
}

/// The automatic blinks and glances.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct LifeDef {
    /// Seconds between blinks.
    pub blink: (f32, f32),
    pub close: f32,
    pub open: f32,
    /// Seconds between small eye movements.
    pub glance: (f32, f32),
    pub glance_deg: f32,
}

impl Default for LifeDef {
    fn default() -> Self {
        LifeDef {
            blink: (2.0, 6.0),
            close: 0.07,
            open: 0.11,
            glance: (0.8, 3.0),
            glance_deg: 3.0,
        }
    }
}

fn distance() -> f32 {
    14.0
}

/// Pose name → joint name → its part, as written.
pub type Poses = Vec<(String, Vec<(String, JointPose)>)>;

/// A face file.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct FaceDef {
    pub model: String,
    /// The head joint (the eyes' parent without it).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "bare",
        serialize_with = "bare_ser"
    )]
    pub head: Option<String>,
    #[serde(default, with = "poses", skip_serializing_if = "Vec::is_empty")]
    pub poses: Poses,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "bare",
        serialize_with = "bare_ser"
    )]
    pub gaze: Option<GazeDef>,
    #[serde(default, with = "ordered", skip_serializing_if = "Vec::is_empty")]
    pub eyes: Vec<(String, String)>,
    #[serde(default, with = "ordered", skip_serializing_if = "Vec::is_empty")]
    pub mouth: Vec<(String, String)>,
    #[serde(default)]
    pub life: LifeDef,
    /// World units from the camera past which nothing is evaluated.
    #[serde(default = "distance")]
    pub distance: f32,
}

/// `{ "joy": { "joint": (..) } }`, both maps keeping their order.
mod poses {
    use super::{JointPose, Poses};
    use crate::anim::ordered;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Deserialize, Serialize)]
    #[serde(transparent)]
    struct Joints(#[serde(with = "ordered")] Vec<(String, JointPose)>);

    pub fn serialize<S: Serializer>(v: &Poses, s: S) -> Result<S::Ok, S::Error> {
        let wrapped: Vec<(String, Joints)> = v
            .iter()
            .map(|(k, j)| (k.clone(), Joints(j.clone())))
            .collect();
        ordered::serialize(&wrapped, s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Poses, D::Error> {
        let v: Vec<(String, Joints)> = ordered::deserialize(d)?;
        Ok(v.into_iter().map(|(k, j)| (k, j.0)).collect())
    }
}

impl FaceDef {
    pub fn from_ron(text: &str) -> Result<Self, String> {
        ron::Options::default()
            .with_default_extension(ron::extensions::Extensions::UNWRAP_NEWTYPES)
            .from_str(text)
            .map_err(|e| e.to_string())
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Self::from_ron(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn to_ron(&self) -> String {
        ron::ser::to_string_pretty(self, ron::ser::PrettyConfig::default())
            .expect("a face serializes")
    }

    /// The model's logical path (`models/x`).
    pub fn model_path(&self) -> String {
        if self.model.starts_with("models/") {
            self.model.clone()
        } else {
            format!("models/{}", self.model)
        }
    }

    /// Joint names the face turns, in the order written.
    fn named_joints(&self) -> Vec<&str> {
        let mut out: Vec<&str> = self
            .poses
            .iter()
            .flat_map(|(_, j)| j.iter().map(|(n, _)| n.as_str()))
            .collect();
        if let Some(g) = &self.gaze {
            out.extend([g.left.as_str(), g.right.as_str()]);
            out.extend(g.lid_up.iter().map(String::as_str));
        }
        out.extend(self.head.as_deref());
        out
    }

    /// Sprites the drawings name, each once.
    pub fn sprites(&self) -> Vec<&str> {
        let mut out: Vec<&str> = self
            .eyes
            .iter()
            .chain(&self.mouth)
            .map(|(_, s)| s.as_str())
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }
}

/// One joint of the face's model, as the bake poses it.
#[derive(Clone, Debug, PartialEq)]
pub struct FaceJoint {
    pub name: String,
    pub parent: Option<usize>,
    /// The bind matrix's inverse, rows, as baked in `SKEL`.
    pub inverse_bind: [[f32; 4]; 3],
}

/// The model a face is on.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FaceModel {
    /// Joints in TMDL order (parents first).
    pub joints: Vec<FaceJoint>,
    /// Baked with `mirror_x`: the authored poses are mirrored too.
    pub mirror_x: bool,
}

/// A problem, and whether the bake stops at it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    pub error: bool,
    pub text: String,
}

impl std::fmt::Display for Issue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let level = if self.error { "error" } else { "warning" };
        write!(f, "{level}: {}", self.text)
    }
}

/// Edits from `a` to `b` (Levenshtein).
fn edits(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diag = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let up = row[j + 1];
            row[j + 1] = (diag + usize::from(ca != *cb)).min(up + 1).min(row[j] + 1);
            diag = up;
        }
    }
    row[b.len()]
}

/// The candidates nearest to `name`: at most three, as ` (near: a, b)`, or
/// nothing when none is near.
pub fn near<'a>(name: &str, candidates: impl IntoIterator<Item = &'a str>) -> String {
    let lower = name.to_lowercase();
    let mut found: Vec<(usize, &str)> = candidates
        .into_iter()
        .filter_map(|c| {
            let low = c.to_lowercase();
            let d = edits(&lower, &low);
            let close =
                d <= (lower.len().max(3) / 2) || low.contains(&lower) || lower.contains(&low);
            close.then_some((d, c))
        })
        .collect();
    found.sort();
    if found.is_empty() {
        return String::new();
    }
    let list: Vec<&str> = found.iter().take(3).map(|(_, c)| *c).collect();
    format!(" (near: {})", list.join(", "))
}

/// What is wrong with a face. `model`: its joints, when the model is in the
/// manifest and baked; `sprites`: the manifest's sprite names (`sprites/x`);
/// `events`: the project's `face:` clip event names.
pub fn check(
    def: &FaceDef,
    model: Option<&FaceModel>,
    sprites: Option<&[String]>,
    events: &[String],
) -> Vec<Issue> {
    let mut errors: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    let mut error = |text: String| errors.push(text);
    if def.model.is_empty() {
        error("model: empty".into());
    }
    let finite = |v: &[f32]| v.iter().all(|x| x.is_finite() && x.abs() < 1.0e6);
    let dup = |list: &mut dyn Iterator<Item = &str>| {
        let mut seen: Vec<&str> = Vec::new();
        for n in list {
            if seen.contains(&n) {
                return Some(n.to_string());
            }
            seen.push(n);
        }
        None
    };
    if let Some(n) = dup(&mut def.poses.iter().map(|(n, _)| n.as_str())) {
        error(format!("poses: `{n}` is written twice"));
    }
    for (pose, joints) in &def.poses {
        if pose.is_empty() {
            error("poses: an expression with no name".into());
        }
        if let Some(n) = dup(&mut joints.iter().map(|(n, _)| n.as_str())) {
            error(format!("poses.{pose}: `{n}` is written twice"));
        }
        for (joint, p) in joints {
            if !finite(&p.turn) || !finite(&p.shift) {
                error(format!("poses.{pose}.{joint}: a number out of range"));
            }
        }
    }
    for (part, cells) in [("eyes", &def.eyes), ("mouth", &def.mouth)] {
        if let Some(n) = dup(&mut cells.iter().map(|(n, _)| n.as_str())) {
            error(format!("{part}: `{n}` is written twice"));
        }
        if cells.len() > f::MAX_CELLS {
            error(format!("{part}: more than {} drawings", f::MAX_CELLS));
        }
        for (name, sprite) in cells {
            if let Some(all) = sprites
                && !all.iter().any(|s| s == sprite)
            {
                error(format!(
                    "{part}.{name}: no sprite `{sprite}` in the manifest{}",
                    near(sprite, all.iter().map(String::as_str))
                ));
            }
        }
    }
    let l = def.life;
    let range = |r: (f32, f32)| finite(&[r.0, r.1]) && r.0 >= 0.0 && r.0 <= r.1;
    if !range(l.blink) || !range(l.glance) {
        error("life: a range must be (least, most), from 0 up".into());
    }
    if !finite(&[l.close, l.open, l.glance_deg]) || l.close < 0.0 || l.open < 0.0 {
        error("life: close, open and glance_deg must not be negative".into());
    }
    if let Some(g) = &def.gaze {
        let angle = |a: f32| (0.0..=90.0).contains(&a);
        if !angle(g.yaw) || !angle(g.pitch) || !finite(&[g.lids]) {
            error("gaze: yaw and pitch are 0..90 degrees, lids a number".into());
        }
    }
    if !def.distance.is_finite() || def.distance < 0.0 {
        error("distance: from 0 up".into());
    }
    if def.poses.len() > f::MAX_EXPRS {
        error(format!("more than {} expressions", f::MAX_EXPRS));
    }
    let n_entries: usize = def.poses.iter().map(|(_, j)| j.len()).sum();
    if n_entries > f::MAX_ENTRIES {
        error(format!("more than {} joint poses", f::MAX_ENTRIES));
    }
    if events.len() > f::MAX_EVENTS {
        error(format!("more than {} `face:` events", f::MAX_EVENTS));
    }
    if let Some(m) = model {
        let names = || m.joints.iter().map(|j| j.name.as_str());
        let mut said: Vec<&str> = Vec::new();
        for n in def.named_joints() {
            if !names().any(|x| x == n) && !said.contains(&n) {
                said.push(n);
                error(format!(
                    "no joint `{n}` in {}{}",
                    def.model_path(),
                    near(n, names())
                ));
            }
        }
        if said.is_empty()
            && let Err(e) = face_joints(def, m)
        {
            error(e);
        }
    }
    for name in events {
        match f::parse_event(name) {
            None => error(format!(
                "event `{name}`: expected face:<expression>:<weight>[:<seconds>]"
            )),
            Some((id, ..)) => {
                let known = def
                    .poses
                    .iter()
                    .map(|(n, _)| n)
                    .chain(def.eyes.iter().chain(&def.mouth).map(|(n, _)| n))
                    .map(|n| f::ExprId::from_name(n))
                    .chain(STANDARD.map(f::ExprId::from_name))
                    .any(|k| k == id);
                if !known {
                    warnings.push(format!("event `{name}`: this face has no such expression"));
                }
            }
        }
    }
    if def.poses.is_empty() {
        warnings.push("no poses: the PC and the Web show nothing".into());
    }
    if def.eyes.is_empty() && def.mouth.is_empty() {
        warnings.push("no drawings: the consoles show nothing".into());
    }
    let level = |error| move |text| Issue { error, text };
    errors
        .into_iter()
        .map(level(true))
        .chain(warnings.into_iter().map(level(false)))
        .collect()
}

/// What a whole face needs and this one lacks: the standard expressions'
/// poses, and the drawings the consoles fall back to.
pub fn missing(def: &FaceDef) -> Vec<String> {
    let mut out = Vec::new();
    if !def.poses.is_empty() {
        for name in STANDARD {
            if !def.poses.iter().any(|(n, _)| n == name) {
                out.push(format!("poses: no `{name}`"));
            }
        }
    }
    let lacks = |cells: &[(String, String)], name: &str| {
        !cells.is_empty() && !cells.iter().any(|(n, _)| n == name)
    };
    for (part, cells, needed) in [
        ("eyes", &def.eyes, &["neutral", "blink"][..]),
        ("mouth", &def.mouth, &["neutral"][..]),
    ] {
        for name in needed {
            if lacks(cells, name) {
                out.push(format!("{part}: no `{name}`"));
            }
        }
    }
    out
}

struct JointRecord {
    joint: usize,
    parent: u8,
    flags: u8,
    /// Rest space to the joint's: rotation, then the inverse of its scale.
    turn: [f32; 9],
    inverse_scale: f32,
}

/// The joints the face turns (those named and every joint under them), in
/// model order, each with its rest-to-joint rotation.
fn face_joints(def: &FaceDef, m: &FaceModel) -> Result<Vec<JointRecord>, String> {
    if m.joints.is_empty() {
        if def.poses.is_empty() && def.gaze.is_none() {
            return Ok(Vec::new());
        }
        return Err(format!("{} has no skeleton", def.model_path()));
    }
    if m.joints.len() > trino_core::render3d::MAX_JOINTS_WIDE {
        return Err(format!("{} has too many joints", def.model_path()));
    }
    let index = |n: &str| m.joints.iter().position(|j| j.name == n);
    let posed: Vec<usize> = def
        .poses
        .iter()
        .flat_map(|(_, j)| j.iter())
        .filter_map(|(n, _)| index(n))
        .collect();
    let (left, right, lid_up): (Option<usize>, Option<usize>, Vec<usize>) = match &def.gaze {
        Some(g) => (
            index(&g.left),
            index(&g.right),
            g.lid_up.iter().filter_map(|n| index(n)).collect(),
        ),
        None => (None, None, Vec::new()),
    };
    let named: Vec<usize> = posed
        .iter()
        .copied()
        .chain(left)
        .chain(right)
        .chain(lid_up.iter().copied())
        .collect();
    let mut inside = vec![false; m.joints.len()];
    for (i, j) in m.joints.iter().enumerate() {
        inside[i] = named.contains(&i) || j.parent.is_some_and(|p| p < i && inside[p]);
    }
    let list: Vec<usize> = (0..m.joints.len()).filter(|&i| inside[i]).collect();
    if list.len() > f::MAX_FACE_JOINTS {
        return Err(format!(
            "{} face joints (with the joints under them), over the limit of {}",
            list.len(),
            f::MAX_FACE_JOINTS
        ));
    }
    list.iter()
        .map(|&i| {
            let joint = &m.joints[i];
            let parent = joint
                .parent
                .and_then(|p| list.iter().position(|&x| x == p))
                .map_or(f::NO_PARENT, |s| s as u8);
            let mut flags = 0;
            if Some(i) == left {
                flags |= f::EYE_LEFT;
            }
            if Some(i) == right {
                flags |= f::EYE_RIGHT;
            }
            if lid_up.contains(&i) {
                flags |= f::LID_UP;
            }
            // The inverse bind's linear part is (1/s) times the rotation
            // from rest space to the joint's.
            let l = |r: usize, c: usize| joint.inverse_bind[r][c];
            let column = |c: usize| (0..3).map(|r| l(r, c) * l(r, c)).sum::<f32>().sqrt();
            let k = column(0);
            // Only a joint a pose or the gaze turns needs it.
            let turned = posed.contains(&i) || Some(i) == left || Some(i) == right;
            let turned = turned || lid_up.contains(&i);
            let similar = k > 1.0e-6
                && (0..3).all(|a| {
                    (0..3).all(|b| {
                        let dot: f32 = (0..3).map(|r| l(r, a) * l(r, b)).sum();
                        let want = if a == b { k * k } else { 0.0 };
                        (dot - want).abs() <= 2.0e-3 * k * k
                    })
                });
            if turned && !similar {
                return Err(format!(
                    "joint `{}`: its bind matrix is sheared or scaled unevenly; apply the \
                     scale before exporting",
                    joint.name
                ));
            }
            let mut turn = [0.0; 9];
            for r in 0..3 {
                for c in 0..3 {
                    turn[r * 3 + c] = if similar {
                        l(r, c) / k
                    } else {
                        f32::from(r == c)
                    };
                }
            }
            Ok(JointRecord {
                joint: i,
                parent,
                flags,
                turn,
                inverse_scale: if similar { k } else { 1.0 },
            })
        })
        .collect()
}

/// Which parts a bake writes: the joint poses (the PC, the Web) and the
/// drawings (the consoles, and the PC for its console profiles).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parts {
    pub poses: bool,
    pub cells: bool,
}

/// Bake a face to `TFAC`. `events`: the project's `face:` clip event names
/// (the rig looks them up by their id, [`trino_core::Face::clip_event`]).
/// Fails on what [`check`] calls an error.
pub fn to_tfac(
    def: &FaceDef,
    model: Option<&FaceModel>,
    events: &[String],
    parts: Parts,
) -> Result<Vec<u8>, String> {
    let errors: Vec<String> = check(def, model, None, events)
        .into_iter()
        .filter(|i| i.error)
        .map(|i| i.text)
        .collect();
    if !errors.is_empty() {
        return Err(errors.join("\n"));
    }
    let empty = FaceModel::default();
    let m = model.unwrap_or(&empty);
    let joints = if parts.poses {
        face_joints(def, m)?
    } else {
        Vec::new()
    };

    // The head: named, else the left eye's parent, else the first posed
    // joint's, else the root.
    let index = |n: &str| m.joints.iter().position(|j| j.name == n);
    let parent = |n: &str| index(n).and_then(|i| m.joints[i].parent);
    let head = def
        .head
        .as_deref()
        .and_then(index)
        .or_else(|| def.gaze.as_ref().and_then(|g| parent(&g.left)))
        .or_else(|| {
            def.poses
                .first()
                .and_then(|(_, j)| j.first())
                .and_then(|(n, _)| parent(n))
        })
        .unwrap_or(0);
    let identity = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
    ];
    let head_inverse = Mat34 {
        m: m.joints.get(head).map_or(identity, |j| j.inverse_bind),
    };
    let position = |j: usize| {
        let ibm = Mat34 {
            m: m.joints.get(j).map_or(identity, |j| j.inverse_bind),
        };
        let b = f::affine_inverse(&ibm).unwrap_or(Mat34::IDENTITY);
        Vec3::new(b.m[0][3], b.m[1][3], b.m[2][3])
    };
    let head_position = position(head);
    let eyes: Vec<Vec3> = def
        .gaze
        .iter()
        .flat_map(|g| [&g.left, &g.right])
        .filter_map(|n| index(n))
        .map(position)
        .collect();
    let eye_center = if eyes.is_empty() {
        head_position
    } else {
        eyes.iter().fold(Vec3::ZERO, |a, &b| a + b) * (1.0 / eyes.len() as f32)
    };

    // Poses in rest space: radians and model units, mirrored like the model.
    let mirror = if m.mirror_x { -1.0 } else { 1.0 };
    let mut exprs: Vec<(u32, u16, u16)> = Vec::new();
    let mut entries: Vec<(u8, [f32; 6])> = Vec::new();
    if parts.poses {
        let mut poses: Vec<&(String, Vec<(String, JointPose)>)> = def.poses.iter().collect();
        poses.sort_by_key(|p| &p.0);
        for (name, list) in poses {
            let first = entries.len() as u16;
            for (joint, p) in list {
                let Some(i) = index(joint) else { continue };
                let Some(slot) = joints.iter().position(|r| r.joint == i) else {
                    continue;
                };
                let t = p.turn.map(f32::to_radians);
                let s = p.shift.map(|c| c * 0.01);
                entries.push((
                    slot as u8,
                    [
                        t[0],
                        t[1] * mirror,
                        t[2] * mirror,
                        s[0] * mirror,
                        s[1],
                        s[2],
                    ],
                ));
            }
            exprs.push((asset_id(name), first, entries.len() as u16 - first));
        }
    }
    let cells = |list: &[(String, String)]| -> Vec<(u32, u32)> {
        if !parts.cells {
            return Vec::new();
        }
        let mut list: Vec<&(String, String)> = list.iter().collect();
        list.sort();
        list.iter()
            .map(|(n, s)| (asset_id(n), asset_id(s)))
            .collect()
    };
    let (eye_cells, mouth_cells) = (cells(&def.eyes), cells(&def.mouth));
    let mut known: Vec<(u32, u32, f32, f32)> = events
        .iter()
        .filter_map(|n| {
            let (e, w, s) = f::parse_event(n)?;
            Some((asset_id(n), e.0, w, s))
        })
        .collect();
    known.sort_by_key(|e| e.0);
    known.dedup_by_key(|e| e.0);

    let mut flags = 0;
    if parts.poses && !def.poses.is_empty() {
        flags |= f::HAS_POSES;
    }
    if parts.cells && !(def.eyes.is_empty() && def.mouth.is_empty()) {
        flags |= f::HAS_CELLS;
    }
    if m.mirror_x {
        flags |= f::MIRRORED;
    }
    let gaze = def.gaze.as_ref();
    let mut out = Vec::new();
    out.extend_from_slice(&f::MAGIC);
    out.extend_from_slice(&f::VERSION.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&asset_id(&def.model_path()).to_le_bytes());
    let l = def.life;
    let mut floats = vec![
        def.distance,
        l.blink.0,
        l.blink.1,
        l.close,
        l.open,
        l.glance.0,
        l.glance.1,
        l.glance_deg.to_radians(),
        gaze.map_or(yaw(), |g| g.yaw).to_radians(),
        gaze.map_or(pitch(), |g| g.pitch).to_radians(),
        gaze.map_or(0.0, |g| g.lids),
    ];
    floats.extend(head_inverse.m.as_flattened());
    floats.extend([head_position.x, head_position.y, head_position.z]);
    floats.extend([eye_center.x, eye_center.y, eye_center.z]);
    for v in floats {
        out.extend_from_slice(&v.to_le_bytes());
    }
    let joint_count = if parts.poses { m.joints.len() } else { 0 };
    for n in [
        joint_count,
        joints.len(),
        exprs.len(),
        entries.len(),
        eye_cells.len(),
        mouth_cells.len(),
        known.len(),
        head,
    ] {
        out.extend_from_slice(&(n as u16).to_le_bytes());
    }
    debug_assert_eq!(out.len(), f::HEADER_BYTES);
    for r in &joints {
        out.extend_from_slice(&(r.joint as u16).to_le_bytes());
        out.extend_from_slice(&[r.parent, r.flags]);
        for v in r.turn.iter().chain([&r.inverse_scale]) {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
    for (id, first, count) in exprs {
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&first.to_le_bytes());
        out.extend_from_slice(&count.to_le_bytes());
    }
    for (slot, v) in entries {
        out.extend_from_slice(&[slot, 0, 0, 0]);
        for x in v {
            out.extend_from_slice(&x.to_le_bytes());
        }
    }
    for (name, sprite) in eye_cells.into_iter().chain(mouth_cells) {
        out.extend_from_slice(&name.to_le_bytes());
        out.extend_from_slice(&sprite.to_le_bytes());
    }
    for (id, expr, w, s) in known {
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&expr.to_le_bytes());
        out.extend_from_slice(&w.to_le_bytes());
        out.extend_from_slice(&s.to_le_bytes());
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"(
        model: "models/hero",
        poses: {
            "blink_l": { "face_lid_up_l": (turn: (38, 0, 0)), "face_lid_low_l": (turn: (-6, 0, 0)) },
            "blink_r": { "face_lid_up_r": (turn: (38, 0, 0)) },
            "joy": { "face_lip_corner_l": (turn: (0, 0, 0), move: (0.3, 0.5, -0.1)) },
        },
        gaze: (
            left: "leftEye",
            right: "rightEye",
            yaw: 28,
            pitch: 20,
            lids: 0.35,
            lid_up: ["face_lid_up_l", "face_lid_up_r"],
        ),
        eyes: { "neutral": "sprites/hero_eyes", "blink": "sprites/hero_eyes_blink", "joy": "sprites/hero_eyes_joy" },
        mouth: { "neutral": "sprites/hero_mouth", "joy": "sprites/hero_mouth_joy", "a": "sprites/hero_mouth_a" },
        life: (blink: (2.0, 6.0), close: 0.07, open: 0.11, glance: (0.8, 3.0), glance_deg: 3.0),
        distance: 14.0,
    )"#;

    fn sample_model() -> FaceModel {
        let id = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 1.0, 0.0, -1.5],
            [0.0, 0.0, 1.0, 0.0],
        ];
        let j = |name: &str, parent: Option<usize>| FaceJoint {
            name: name.into(),
            parent,
            inverse_bind: id,
        };
        FaceModel {
            joints: vec![
                j("head", None),
                j("leftEye", Some(0)),
                j("rightEye", Some(0)),
                j("face_lid_up_l", Some(0)),
                j("face_lid_low_l", Some(0)),
                j("face_lid_up_r", Some(0)),
                j("face_lip_corner_l", Some(0)),
            ],
            mirror_x: false,
        }
    }

    #[test]
    fn ron_round_trips_bare_options_and_rejects_unknown_fields() {
        let def = FaceDef::from_ron(SAMPLE).expect("sample parses");
        assert_eq!(def.model_path(), "models/hero");
        assert!(def.gaze.is_some());
        assert_eq!(def.poses.len(), 3);
        let text = def.to_ron();
        assert!(
            !text.contains("Some("),
            "optional fields serialize bare:\n{text}"
        );
        let again = FaceDef::from_ron(&text).expect("round-trips");
        assert_eq!(def, again);

        let bad = r#"(model: "models/hero", unknown_field: 1)"#;
        assert!(FaceDef::from_ron(bad).is_err());
    }

    #[test]
    fn check_flags_bad_joints_sprites_and_lists_near_candidates() {
        let mut def = FaceDef::from_ron(SAMPLE).unwrap();
        def.poses[0].1[0].0 = "face_lid_up_left".into();
        def.eyes[0].1 = "sprites/hero_eye".into();
        let m = sample_model();
        let sprites = vec![
            "sprites/hero_eyes".into(),
            "sprites/hero_eyes_blink".into(),
            "sprites/hero_eyes_joy".into(),
            "sprites/hero_mouth".into(),
            "sprites/hero_mouth_joy".into(),
            "sprites/hero_mouth_a".into(),
        ];
        let issues = check(&def, Some(&m), Some(&sprites), &["face:bad".into()]);
        let errs: Vec<&str> = issues
            .iter()
            .filter(|i| i.error)
            .map(|i| i.text.as_str())
            .collect();
        assert!(
            errs.iter().any(|e| e.contains("face_lid_up_left")
                && e.contains("near:")
                && e.contains("face_lid_up_l")),
            "{errs:?}"
        );
        assert!(
            errs.iter().any(|e| e.contains("sprites/hero_eye")
                && e.contains("near:")
                && e.contains("sprites/hero_eyes")),
            "{errs:?}"
        );
        assert!(errs.iter().any(|e| e.contains("face:bad")), "{errs:?}");
    }

    #[test]
    fn missing_lists_standard_poses_and_fallback_cells() {
        let def = FaceDef::from_ron(SAMPLE).unwrap();
        let miss = missing(&def);
        assert!(miss.iter().any(|m| m.contains("brow_up")));
        assert!(!miss.iter().any(|m| m.contains("`joy`")));
        assert!(!miss.iter().any(|m| m.contains("eyes: no")));
    }

    #[test]
    fn to_tfac_writes_only_requested_parts_and_parses_cleanly() {
        let def = FaceDef::from_ron(SAMPLE).unwrap();
        let m = sample_model();
        let evs = vec!["face:joy:0.7:0.2".to_string()];

        let pc = to_tfac(
            &def,
            Some(&m),
            &evs,
            Parts {
                poses: true,
                cells: true,
            },
        )
        .unwrap();
        let pc_rig = trino_core::FaceRig::parse(&pc).unwrap();
        assert_eq!(pc_rig.flags(), f::HAS_POSES | f::HAS_CELLS);
        assert!(pc_rig.has_pose(trino_core::Expr::JOY));
        assert!(pc_rig.eye_cell(trino_core::Expr::JOY).is_some());
        assert!(
            pc_rig
                .event(trino_core::EventId::from_name("face:joy:0.7:0.2"))
                .is_some()
        );

        let web = to_tfac(
            &def,
            Some(&m),
            &evs,
            Parts {
                poses: true,
                cells: false,
            },
        )
        .unwrap();
        let web_rig = trino_core::FaceRig::parse(&web).unwrap();
        assert_eq!(web_rig.flags(), f::HAS_POSES);
        assert!(web_rig.has_pose(trino_core::Expr::JOY));
        assert!(web_rig.eye_cell(trino_core::Expr::JOY).is_none());

        let n64 = to_tfac(
            &def,
            Some(&m),
            &evs,
            Parts {
                poses: false,
                cells: true,
            },
        )
        .unwrap();
        let n64_rig = trino_core::FaceRig::parse(&n64).unwrap();
        assert_eq!(n64_rig.flags(), f::HAS_CELLS);
        assert_eq!(n64_rig.joint_count(), 0);
        assert!(!n64_rig.has_pose(trino_core::Expr::JOY));
        assert!(n64_rig.eye_cell(trino_core::Expr::JOY).is_some());
        assert!(n64.len() < pc.len());
    }
}
