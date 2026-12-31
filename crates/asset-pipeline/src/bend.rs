//! The deformation test of a baked model (`cargo xtask model bend`, issue
//! #393): poses it through a range of motion, all of its clips and the
//! crossfades between them, with the engine's own skinning and the weights
//! that platform's bake has, and measures what breaks: limbs that thin,
//! triangles that fold, borders that part, parts that cross, feet that leave
//! the ground. It reads a model and never changes one.
//!
//! **The floor.** Halfway between two joints an angle `t` apart, linear
//! blending leaves a point at `cos(t / 2)` of its distance from the axis:
//! 71 % at 90 degrees, nothing at a 180 degree twist. Every width is reported
//! beside it. A limb at its floor gains nothing from more loops.

pub mod fit;
mod measure;
mod rom;
pub mod sheet;
mod skeleton;

use std::collections::HashMap;
use std::path::Path;
use std::time::Instant;

use serde::{Deserialize, Serialize};
use trino_core::render3d::POSE_JOINTS;
use trino_core::{AnimBlend, AnimRef, ClipId, Mat34, Mesh, Vec3};

use crate::{ModelOptions, par};
use measure::{Measures, Pair, Part, Picture, RestMesh, Subject};
pub use rom::{MotionKind, RomAxis, RomCombo, RomJointRange, RomJointTarget, RomSpec};
use sheet::{Sheet, Tile};
use skeleton::{BodyFrame, Limb, SkelRest, derive_axis, room_to_up};

const NOTE: &str = "poses made by game code (IK, look-at, ragdolls: `push_joint_pose`) are not \
                    tested here";

/// Wrapper for [`ModelDecl::bend`](crate::manifest::ModelDecl) whose `Debug`
/// output is constant so adding or editing `[models.<name>] bend = { .. }`
/// never changes baked bytes or invalidates the bake record.
#[derive(Clone, Default, Deserialize, PartialEq)]
#[serde(transparent)]
pub struct InspectBend(pub Option<BendDecl>);

impl InspectBend {
    pub fn as_ref(&self) -> Option<&BendDecl> {
        self.0.as_ref()
    }

    pub fn is_some(&self) -> bool {
        self.0.is_some()
    }
}

impl std::fmt::Debug for InspectBend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InspectBend")
    }
}

/// A model's own settings (`[models.<name>] bend = { .. }`). The bake never
/// reads them: they change no baked byte.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BendDecl {
    /// Named part pairs to check for interpenetration (`[["coat", "legs"]]`).
    /// A part is a submesh's glTF material (or `#index`), a joint, or a glob
    /// of either (`*Leg`): the first must not go into the second.
    #[serde(default)]
    pub pairs: Vec<[String; 2]>,
    /// Parts whose open borders lie on each other and must stay so (a sleeve
    /// and a glove). Borders within 5 mm of each other are found without it.
    #[serde(default)]
    pub border_pairs: Vec<[String; 2]>,
    /// The model's own range of motion, a `.rom.ron` under `assets/`, in
    /// place of `bend/humanoid.rom.ron`.
    #[serde(default)]
    pub range: Option<String>,
    /// Clips that leave the ground (a jump, a run's flight): they may not
    /// sink, but they may float.
    #[serde(default)]
    pub airborne: Vec<String>,
    /// Optional per-model limit overrides; requires a non-empty `reason`.
    #[serde(default)]
    pub limits: Option<BendLimitsOverride>,
}

/// Per-model limit overrides with a mandatory justification `reason`.
#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct BendLimitsOverride {
    pub reason: String,
    #[serde(default)]
    pub min_width_ratio: Option<f32>,
    #[serde(default)]
    pub min_area_ratio: Option<f32>,
    #[serde(default)]
    pub min_tri_area_ratio: Option<f32>,
    #[serde(default)]
    pub max_tri_area_ratio: Option<f32>,
    #[serde(default)]
    pub min_tri_angle_deg: Option<f32>,
    #[serde(default)]
    pub max_flipped_tris: Option<usize>,
    #[serde(default)]
    pub max_bad_tris: Option<usize>,
    #[serde(default)]
    pub max_tear: Option<f32>,
    #[serde(default)]
    pub max_penetration: Option<f32>,
    #[serde(default)]
    pub ground_sink: Option<f32>,
    #[serde(default)]
    pub ground_float: Option<f32>,
}

impl BendDecl {
    pub fn validate(&self) -> Result<(), String> {
        for [a, b] in self.pairs.iter().chain(&self.border_pairs) {
            if a.trim().is_empty() || b.trim().is_empty() {
                return Err("pair names cannot be empty".into());
            }
        }
        if let Some(lim) = &self.limits {
            if lim.reason.trim().is_empty() {
                return Err(
                    "limits override requires a non-empty `reason` explaining why defaults are relaxed"
                        .into(),
                );
            }
            let check_pos = |name: &str, v: Option<f32>| -> Result<(), String> {
                if let Some(x) = v
                    && !(x.is_finite() && x >= 0.0)
                {
                    return Err(format!("limits.{name} must be finite and >= 0 (got {x})"));
                }
                Ok(())
            };
            check_pos("min_width_ratio", lim.min_width_ratio)?;
            check_pos("min_area_ratio", lim.min_area_ratio)?;
            check_pos("min_tri_area_ratio", lim.min_tri_area_ratio)?;
            check_pos("max_tri_area_ratio", lim.max_tri_area_ratio)?;
            check_pos("min_tri_angle_deg", lim.min_tri_angle_deg)?;
            check_pos("max_tear", lim.max_tear)?;
            check_pos("max_penetration", lim.max_penetration)?;
            check_pos("ground_sink", lim.ground_sink)?;
            check_pos("ground_float", lim.ground_float)?;
        }
        Ok(())
    }
}

/// What a pose is held to. A model that has to go past one says so in the
/// manifest, with the reason ([`BendLimitsOverride`]).
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct BendLimits {
    /// Narrowest width across a bent limb, of the same cut's at rest.
    pub min_width_ratio: f32,
    /// Smallest area of a cut across a bent or twisted limb.
    pub min_area_ratio: f32,
    /// A triangle's area, of its own at rest.
    pub min_tri_area_ratio: f32,
    pub max_tri_area_ratio: f32,
    /// A triangle's sharpest corner, unless modelled sharper (degrees).
    pub min_tri_angle_deg: f32,
    /// Triangles turned inside out in one pose.
    pub max_flipped_tris: usize,
    /// Triangles out of the three ranges above in one pose.
    pub max_bad_tris: usize,
    /// How far what touches at rest may part (m).
    pub max_tear: f32,
    /// How deep a named part may go into the other (m).
    pub max_penetration: f32,
    /// How far under the ground a clip may go, and over it (m).
    pub ground_sink: f32,
    pub ground_float: f32,
}

impl Default for BendLimits {
    fn default() -> Self {
        BendLimits {
            min_width_ratio: 0.5,
            min_area_ratio: 0.4,
            min_tri_area_ratio: 0.1,
            max_tri_area_ratio: 4.0,
            min_tri_angle_deg: 5.0,
            max_flipped_tris: 0,
            max_bad_tris: 0,
            max_tear: 0.002,
            max_penetration: 0.002,
            ground_sink: 0.01,
            ground_float: 0.03,
        }
    }
}

impl BendLimits {
    pub fn with_override(mut self, o: &BendLimitsOverride) -> Self {
        macro_rules! take {
            ($($f:ident),* $(,)?) => {
                $(if let Some(v) = o.$f { self.$f = v; })*
            };
        }
        take!(
            min_width_ratio,
            min_area_ratio,
            min_tri_area_ratio,
            max_tri_area_ratio,
            min_tri_angle_deg,
            max_flipped_tris,
            max_bad_tris,
            max_tear,
            max_penetration,
            ground_sink,
            ground_float,
        );
        self
    }
}

/// Which poses to try.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BendMode {
    /// The range of motion, every clip and the crossfades.
    All,
    RangeOnly,
    /// One clip, by name.
    ClipOnly(String),
}

/// A baked model and the names its blob leaves out.
#[derive(Clone, Debug)]
pub struct BendInput {
    pub tmdl: Vec<u8>,
    /// In TMDL order ([`crate::joint_names`]).
    pub joint_names: Vec<String>,
    pub clip_names: Vec<String>,
    /// Each submesh's glTF material.
    pub submesh_names: Vec<String>,
    pub platform: String,
}

impl BendInput {
    /// Bake `path` as the pipeline does with `opts`, whose budget is the
    /// platform's: its bake has the weights that platform draws with.
    pub fn bake(path: &Path, opts: &ModelOptions) -> Result<BendInput, String> {
        let tmdl = crate::bake_model(path, opts)?;
        let materials = crate::material_names(path);
        let submesh_names = match Mesh::from_tmdl(&tmdl) {
            Ok(mesh) => (0..mesh.submesh_count())
                .filter_map(|i| mesh.submesh(i))
                .map(|s| {
                    materials
                        .get(s.material as usize)
                        .cloned()
                        .unwrap_or_default()
                })
                .collect(),
            Err(_) => Vec::new(),
        };
        Ok(BendInput {
            joint_names: crate::joint_names(path, opts)?,
            clip_names: crate::clip_names(path),
            submesh_names,
            platform: opts.budget.platform.into(),
            tmdl,
        })
    }
}

#[derive(Clone, Debug)]
pub struct BendOptions {
    pub mode: BendMode,
    pub rom: RomSpec,
    pub pairs: Vec<[String; 2]>,
    pub border_pairs: Vec<[String; 2]>,
    pub airborne: Vec<String>,
    pub limits: BendLimits,
    pub threads: u32,
    /// Steps from rest to a range's end.
    pub rom_steps: usize,
    /// A longer clip is stepped over evenly, and the report says the step.
    pub max_frames_per_clip: usize,
    /// Past it, crossfades are left out evenly, and the report says how many.
    pub max_crossfades: usize,
    /// Draw the worst poses ([`BendReport::sheet`]).
    pub sheet: bool,
}

impl Default for BendOptions {
    fn default() -> Self {
        BendOptions {
            mode: BendMode::All,
            rom: RomSpec::humanoid(),
            pairs: Vec::new(),
            border_pairs: Vec::new(),
            airborne: Vec::new(),
            limits: BendLimits::default(),
            threads: par::default_threads(),
            rom_steps: 4,
            max_frames_per_clip: 300,
            max_crossfades: 240,
            sheet: false,
        }
    }
}

impl BendOptions {
    /// With a model's own settings from the manifest (its `range` file is the
    /// caller's to read).
    pub fn with_decl(mut self, decl: &BendDecl) -> Self {
        self.pairs.extend(decl.pairs.iter().cloned());
        self.border_pairs.extend(decl.border_pairs.iter().cloned());
        self.airborne.extend(decl.airborne.iter().cloned());
        if let Some(o) = &decl.limits {
            self.limits = self.limits.with_override(o);
        }
        self
    }
}

/// The worst pose of one joint (or of one of the range's combined poses).
#[derive(Clone, Debug, Serialize)]
pub struct JointBend {
    /// The joint, or the combined pose's name.
    pub joint: String,
    pub axis: String,
    pub kind: MotionKind,
    pub angle_deg: f32,
    /// The narrowest cut, of the same one at rest. `None` where the limb has
    /// no closed section to cut (a shoulder inside the chest's mesh).
    pub width_ratio: Option<f32>,
    pub area_ratio: Option<f32>,
    /// What linear blending leaves at best halfway between the two joints.
    pub floor: f32,
    /// The mean area of the cuts around the joint: how far the thinning goes.
    pub kept: Option<f32>,
    pub flipped_tris: usize,
    pub bad_tris: usize,
    pub tear: f32,
    pub penetration: f32,
    /// The widest angle on this side that breaks nothing.
    pub fits_to_deg: f32,
    pub failures: Vec<String>,
    pub advice: String,
}

#[derive(Clone, Debug, Serialize)]
pub struct ClipBend {
    pub name: String,
    pub frames: usize,
    /// One frame in `step` was tested.
    pub step: usize,
    pub flipped_tris: usize,
    pub bad_tris: usize,
    pub tear: f32,
    /// The lowest point: the deepest it gets and when, the highest and when.
    pub lowest: (f32, f32),
    pub highest: (f32, f32),
    /// Each kind of fault once, at its worst time.
    pub failures: Vec<String>,
}

/// The deepest one named part went into another.
#[derive(Clone, Debug, Serialize)]
pub struct PairBend {
    pub part: String,
    pub into: String,
    pub depth: f32,
    /// How deep already as modelled.
    pub at_rest: f32,
    pub crossing_tris: usize,
    /// Tested poses in which it goes past the limit.
    pub poses: usize,
    pub pose: String,
    /// The clip and its time, when a clip is where.
    pub clip: Option<String>,
    pub time: Option<f32>,
    pub ok: bool,
}

/// The widest gap between what touches at rest.
#[derive(Clone, Debug, Serialize)]
pub struct Tear {
    /// `seam` (one point of the surface, two sets of weights) or `border`.
    pub kind: &'static str,
    pub gap: f32,
    pub pose: String,
    pub ok: bool,
}

#[derive(Clone, Debug, Serialize)]
pub struct BendReport {
    pub ok: bool,
    pub platform: String,
    /// Weights per vertex this bake has.
    pub weights: usize,
    pub vertices: usize,
    pub triangles: usize,
    pub joints_total: usize,
    pub poses: usize,
    pub elapsed_ms: u64,
    pub limits: BendLimits,
    /// Worst first.
    pub joints: Vec<JointBend>,
    /// Names in the range of motion this skeleton has not.
    pub not_in_skeleton: Vec<String>,
    pub clips: Vec<ClipBend>,
    pub crossfades: usize,
    pub crossfades_skipped: usize,
    pub crossfade_failures: Vec<String>,
    pub pairs: Vec<PairBend>,
    pub tears: Vec<Tear>,
    pub warnings: Vec<String>,
    pub note: String,
    #[serde(skip)]
    pub sheet: Option<Sheet>,
}

fn verdict(ok: bool) -> &'static str {
    if ok { "ok  " } else { "FAIL" }
}

fn mat_moved(a: &Mat34, b: &Mat34) -> bool {
    a.m.iter()
        .zip(&b.m)
        .any(|(ra, rb)| ra.iter().zip(rb).any(|(x, y)| (x - y).abs() > 1e-5))
}

impl BendReport {
    pub fn text(&self) -> String {
        let mut s = format!(
            "bend on {}: {} weight(s) per vertex, {} triangles, {} joints, {} poses in {:.1} s\n",
            self.platform,
            self.weights,
            self.triangles,
            self.joints_total,
            self.poses,
            self.elapsed_ms as f32 / 1000.0
        );
        for j in &self.joints {
            let size = match (j.kind, j.width_ratio, j.area_ratio) {
                (MotionKind::Bend, Some(w), _) => format!("width {w:.2}"),
                (MotionKind::Twist, _, Some(a)) => format!("area  {a:.2}"),
                _ => "width   - ".into(),
            };
            s += &format!(
                "  {} {:<16} {:<7} {:>4.0} deg  {size} (floor {:.2}, keeps {})",
                verdict(j.failures.is_empty()),
                j.joint,
                j.axis,
                j.angle_deg,
                j.floor,
                j.kept.map_or("-".into(), |k| format!("{k:.2}")),
            );
            if !j.failures.is_empty() {
                s += &format!("  {} -> {}", j.failures.join(", "), j.advice);
            }
            s.push('\n');
        }
        for c in &self.clips {
            s += &format!(
                "  {} clip `{}`: {} frames",
                verdict(c.failures.is_empty()),
                c.name,
                c.frames
            );
            if c.step > 1 {
                s += &format!(" (1 in {} tested)", c.step);
            }
            if !c.failures.is_empty() {
                s += &format!("  {}", c.failures.join(", "));
            }
            s.push('\n');
        }
        if self.crossfades + self.crossfades_skipped > 0 {
            s += &format!(
                "  {} crossfades: {} tested, {} skipped, {} broken\n",
                verdict(self.crossfade_failures.is_empty()),
                self.crossfades,
                self.crossfades_skipped,
                self.crossfade_failures.len()
            );
            for f in self.crossfade_failures.iter().take(3) {
                s += &format!("       {f}\n");
            }
        }
        for p in &self.pairs {
            s += &format!("  {} `{}` into `{}`: ", verdict(p.ok), p.part, p.into);
            s += &if p.depth > 0.0 {
                format!(
                    "{:.1} mm ({} triangles) in {}, {} poses past the limit",
                    p.depth * 1000.0,
                    p.crossing_tris,
                    p.pose,
                    p.poses
                )
            } else {
                "never".to_string()
            };
            if p.at_rest > 0.0 {
                s += &format!("; {:.1} mm as modelled", p.at_rest * 1000.0);
            }
            s.push('\n');
        }
        for t in &self.tears {
            s += &format!(
                "  {} {} opens {:.1} mm in {}\n",
                verdict(t.ok),
                t.kind,
                t.gap * 1000.0,
                t.pose
            );
        }
        if !self.not_in_skeleton.is_empty() {
            s += &format!(
                "  not in this skeleton: {}\n",
                self.not_in_skeleton.join(", ")
            );
        }
        for w in &self.warnings {
            s += &format!("  warning: {w}\n");
        }
        s += &format!("  note: {}\n", self.note);
        s += if self.ok { "  OK\n" } else { "  FAIL\n" };
        s
    }
}

/// One pose to try.
enum Pose {
    /// Joints turned from rest, for a row of the report.
    Turn {
        row: usize,
        turns: Vec<(usize, Vec3, f32)>,
        axis: &'static str,
        kind: MotionKind,
        deg: f32,
    },
    Clip {
        clip: usize,
        id: ClipId,
        time: f32,
    },
    Fade(AnimRef),
}

struct Try {
    pose: Pose,
    label: String,
}

/// The steps from rest to each end of a range.
fn steps(min: f32, max: f32, n: usize) -> impl Iterator<Item = f32> {
    let n = n.max(1);
    [max, min]
        .into_iter()
        .filter(|e| e.abs() > 1e-3)
        .flat_map(move |end| (1..=n).map(move |k| end * k as f32 / n as f32))
}

/// Rows of the report and their poses, and the range's names that are no
/// joint here.
fn range_poses(
    opts: &BendOptions,
    names: &[String],
    subject: &Subject,
    rows: &mut Vec<String>,
    out: &mut Vec<Try>,
) -> Vec<String> {
    let mut missing = Vec::new();
    let mut joint = |name: &str| {
        let found = names.iter().position(|n| n == name);
        if found.is_none() && !missing.iter().any(|m| m == name) {
            missing.push(name.to_string());
        }
        found
    };
    let body = BodyFrame::of(&subject.skel, names);
    let axis_of =
        |j: usize, a: RomAxis| derive_axis(j, a, names, &subject.skel, &subject.limbs[j], &body);
    let mut row_of = |name: &str| {
        rows.iter().position(|r| r == name).unwrap_or_else(|| {
            rows.push(name.to_string());
            rows.len() - 1
        })
    };
    for r in &opts.rom.joints {
        let Some(j) = joint(&r.joint) else { continue };
        let row = row_of(&r.joint);
        let axis = axis_of(j, r.axis);
        // Up ends at straight up, however the arm was drawn.
        let max = match r.axis {
            RomAxis::SwingUp => r.max_deg.min(room_to_up(&subject.limbs[j], &body)),
            _ => r.max_deg,
        };
        for deg in steps(r.min_deg, max, opts.rom_steps) {
            out.push(Try {
                label: format!("{} {} {deg:.0} deg", r.joint, r.axis.label()),
                pose: Pose::Turn {
                    row,
                    turns: vec![(j, axis, deg)],
                    axis: r.axis.label(),
                    kind: r.kind,
                    deg,
                },
            });
        }
    }
    for c in &opts.rom.combos {
        let turns: Vec<(usize, Vec3, f32)> = c
            .poses
            .iter()
            .filter_map(|p| Some((joint(&p.joint)?, p)))
            .map(|(j, p)| (j, axis_of(j, p.axis), p.deg))
            .collect();
        if turns.is_empty() {
            continue;
        }
        let row = row_of(&c.name);
        let deg = turns.iter().map(|t| t.2.abs()).fold(0.0, f32::max);
        for k in steps(0.0, 1.0, opts.rom_steps) {
            out.push(Try {
                label: format!("{} {:.0} %", c.name, k * 100.0),
                pose: Pose::Turn {
                    row,
                    turns: turns.iter().map(|&(j, a, d)| (j, a, d * k)).collect(),
                    axis: "all",
                    kind: c.kind,
                    deg: deg * k,
                },
            });
        }
    }
    missing
}

struct Clip {
    name: String,
    id: ClipId,
    fps: f32,
    frames: usize,
}

/// The crossfades between every two clips: a quarter, half and three quarters
/// of the way, at four phases. `a` over `b` at 0.25 is `b` over `a` at 0.75,
/// so each two are taken once. Returns how many were left out.
fn fade_poses(clips: &[Clip], cap: usize, out: &mut Vec<Try>) -> usize {
    let mut all = Vec::new();
    for (i, a) in clips.iter().enumerate() {
        for b in &clips[i + 1..] {
            for phase in [0.0, 0.25, 0.5, 0.75] {
                for weight in [0.25, 0.5, 0.75] {
                    let at = |c: &Clip| phase * c.frames.saturating_sub(1) as f32 / c.fps;
                    all.push((a, b, at(a), at(b), weight));
                }
            }
        }
    }
    let total = all.len();
    let take = total.min(cap);
    // A stride with no factor in common with the count visits every clip,
    // phase and weight before it comes back.
    let gcd = |mut a: usize, mut b: usize| {
        while b != 0 {
            (a, b) = (b, a % b);
        }
        a
    };
    let mut stride = (total * 5 / 8).max(1);
    while gcd(stride, total) > 1 {
        stride += 1;
    }
    let mut picked: Vec<usize> = (0..take).map(|k| k * stride % total).collect();
    picked.sort_unstable();
    for (a, b, ta, tb, weight) in picked.into_iter().map(|i| &all[i]) {
        let mut anim = AnimRef::new(a.id, *ta);
        anim.blend = Some(AnimBlend {
            clip: b.id,
            time: *tb,
            weight: *weight,
        });
        out.push(Try {
            pose: Pose::Fade(anim),
            label: format!(
                "`{}` at {ta:.2} s, {:.0} % into `{}` at {tb:.2} s",
                a.name,
                weight * 100.0,
                b.name
            ),
        });
    }
    total - take
}

/// What a pose breaks, and how badly (0 = nothing).
fn faults(m: &Measures, kind: Option<MotionKind>, l: &BendLimits) -> (Vec<String>, f32) {
    let mut why = Vec::new();
    let mut bad = 0.0;
    let mut add = |over: f32, s: String| {
        why.push(s);
        bad += 1.0 + over;
    };
    if let (Some(kind), Some(t)) = (kind, m.thin) {
        if kind == MotionKind::Bend && t.width < l.min_width_ratio {
            add(
                (l.min_width_ratio - t.width) * 4.0,
                format!("width under {:.2}", l.min_width_ratio),
            );
        }
        if t.area < l.min_area_ratio {
            add(
                (l.min_area_ratio - t.area) * 4.0,
                format!("area {:.2} under {:.2}", t.area, l.min_area_ratio),
            );
        }
    }
    if m.flipped > l.max_flipped_tris {
        add(
            m.flipped as f32 * 0.05,
            format!("{} triangles inside out", m.flipped),
        );
    }
    if m.bad_area + m.bad_angle > l.max_bad_tris {
        add(
            (m.bad_area + m.bad_angle) as f32 * 0.02,
            format!(
                "{} triangles squashed or stretched",
                m.bad_area + m.bad_angle
            ),
        );
    }
    if m.tear() > l.max_tear {
        add(
            m.tear() * 100.0,
            format!("opens {:.1} mm", m.tear() * 1000.0),
        );
    }
    if m.depth() > l.max_penetration {
        add(
            m.depth() * 100.0,
            format!("parts cross {:.1} mm", m.depth() * 1000.0),
        );
    }
    (why, bad)
}

/// What would help: more loops, other weights, a helper joint or less range.
fn advice(j: &JointBend, l: &BendLimits, weights: usize) -> String {
    let mut out: Vec<String> = Vec::new();
    let got = match j.kind {
        MotionKind::Bend => j.width_ratio,
        MotionKind::Twist => j.area_ratio,
    };
    let thin = j
        .width_ratio
        .is_some_and(|w| w < l.min_width_ratio && j.kind == MotionKind::Bend)
        || j.area_ratio.is_some_and(|a| a < l.min_area_ratio);
    let least = match j.kind {
        MotionKind::Bend => l.min_width_ratio,
        MotionKind::Twist => l.min_area_ratio,
    };
    let mut helper_advised = false;
    if let Some(got) = got.filter(|_| thin) {
        out.push(if weights == 1 {
            "smooth weights (this bake has one per vertex)".into()
        } else if got < j.floor - 0.05 {
            "weights: thinner than an even blend, spread them along the limb".into()
        } else if j.floor < least {
            helper_advised = true;
            "helper joint: the floor is under the limit, loops can't pass it".into()
        } else {
            "more loops".into()
        });
    }
    if j.flipped_tris > l.max_flipped_tris || j.bad_tris > l.max_bad_tris {
        if weights == 1 {
            out.push("a rigid part per bone, or smooth weights".into());
        } else if !helper_advised {
            out.push("more loops at the crease, or softer weights".into());
        }
    }
    if j.tear > l.max_tear {
        out.push("the same weights on both sides of the seam".into());
    }
    if j.penetration > l.max_penetration {
        out.push("more room between the parts, or the weights of what is under".into());
    }
    if !out.is_empty() {
        out.push(format!("or a range to {:.0} deg", j.fits_to_deg));
    }
    out.join("; ")
}

/// Bend a baked model and measure it.
pub fn analyze(input: &BendInput, opts: &BendOptions) -> Result<BendReport, String> {
    let start = Instant::now();
    let mesh = Mesh::from_tmdl(&input.tmdl).map_err(|e| format!("not a baked model: {e:?}"))?;
    let skel = SkelRest::read(&input.tmdl, &mesh)
        .ok_or("the model has no skeleton: there is nothing to bend")?;
    let count = mesh.joint_count();
    let weights = match (mesh.has_wide_skin(), mesh.has_blend()) {
        (true, _) => 4,
        (_, true) => 2,
        _ => 1,
    };
    let names: Vec<String> = (0..count)
        .map(|j| match input.joint_names.get(j) {
            Some(n) if !n.is_empty() => n.clone(),
            _ => format!("joint{j}"),
        })
        .collect();
    let mut warnings = Vec::new();

    let rest = RestMesh::of(&mesh);
    let part = |n: &str| Part::find(n, &mesh, &rest, &names, &input.submesh_names);
    let mut pairs = Vec::new();
    for [a, b] in &opts.pairs {
        pairs.push(Pair::new(part(a)?, part(b)?, &rest));
    }
    let mut named = Vec::new();
    for [a, b] in &opts.border_pairs {
        let found = Subject::name_borders(&rest, &part(a)?, &part(b)?);
        if found.0.is_empty() {
            warnings.push(format!("no border of `{a}` lies on one of `{b}` at rest"));
        }
        named.push(found);
    }
    let joints: Vec<usize> = (0..count).collect();
    let limbs = par::map_ordered(opts.threads, &joints, |&j| Limb::of(j, &skel, &rest));
    let subject = Subject {
        rest,
        skel,
        limbs,
        pairs,
        named,
        limits: &opts.limits,
    };

    let clips: Vec<Clip> = (0..mesh.clip_count())
        .filter_map(|i| mesh.clip(i))
        .map(|c| Clip {
            name: (input.clip_names.iter())
                .find(|n| ClipId::from_name(n) == c.id)
                .cloned()
                .unwrap_or_else(|| format!("{:#010x}", c.id.0)),
            id: c.id,
            fps: c.fps.max(1e-3),
            frames: c.frame_count.max(1),
        })
        .collect();

    // The poses.
    let mut tries: Vec<Try> = Vec::new();
    let mut rows: Vec<String> = Vec::new();
    let mut not_in_skeleton = Vec::new();
    if matches!(opts.mode, BendMode::All | BendMode::RangeOnly) {
        not_in_skeleton = range_poses(opts, &names, &subject, &mut rows, &mut tries);
        if rows.is_empty() {
            warnings.push(
                "no joint of the range of motion is in this skeleton: name them as in \
                 crates/asset-pipeline/src/bend/humanoid.rom.ron, or give the model a range of its own (--range)"
                    .into(),
            );
        }
    }
    let mut clip_rows: Vec<ClipBend> = Vec::new();
    for c in &clips {
        match &opts.mode {
            BendMode::RangeOnly => continue,
            BendMode::ClipOnly(name) if *name != c.name => continue,
            _ => {}
        }
        let step = c.frames.div_ceil(opts.max_frames_per_clip.max(1));
        for f in (0..c.frames).step_by(step) {
            let time = f as f32 / c.fps;
            tries.push(Try {
                label: format!("clip `{}` at {time:.2} s", c.name),
                pose: Pose::Clip {
                    clip: clip_rows.len(),
                    id: c.id,
                    time,
                },
            });
        }
        clip_rows.push(ClipBend {
            name: c.name.clone(),
            frames: c.frames,
            step,
            flipped_tris: 0,
            bad_tris: 0,
            tear: 0.0,
            lowest: (f32::MAX, 0.0),
            highest: (f32::MIN, 0.0),
            failures: Vec::new(),
        });
    }
    if let BendMode::ClipOnly(name) = &opts.mode
        && clip_rows.is_empty()
    {
        let has: Vec<&str> = clips.iter().map(|c| c.name.as_str()).collect();
        return Err(format!("no clip `{name}` (it has: {})", has.join(", ")));
    }
    for name in opts
        .airborne
        .iter()
        .filter(|n| !clips.iter().any(|c| c.name == **n))
    {
        warnings.push(format!("`airborne` names `{name}`, which is no clip here"));
    }
    let before = tries.len();
    let crossfades_skipped = match opts.mode {
        BendMode::All => fade_poses(&clips, opts.max_crossfades, &mut tries),
        _ => 0,
    };
    let crossfades = tries.len() - before;

    let sphere = mesh.bounds().unwrap_or((Vec3::ZERO, 10.0));
    let run = |t: &Try, picture: bool| -> (Measures, Option<Picture>) {
        let mut world = [Mat34::IDENTITY; POSE_JOINTS];
        let mut skin = [Mat34::IDENTITY; POSE_JOINTS];
        match &t.pose {
            Pose::Turn { turns, .. } => {
                subject.skel.turned(turns, &mut world);
                mesh.apply_helpers(&mut world[..count]);
                let joints: Vec<usize> = turns.iter().map(|t| t.0).collect();
                let mut active = subject.skel.under(&joints);
                for (j, on) in active.iter_mut().enumerate().take(count) {
                    if !*on && mat_moved(&world[j], &subject.skel.world[j]) {
                        *on = true;
                    }
                }
                let moving = subject.rest.moved_by(&active);
                mesh.with_joints(&world[..count], sphere)
                    .pose(None, &mut skin);
                subject.measure(&mesh, &skin, &joints, Some(&moving), picture)
            }
            Pose::Clip { .. } | Pose::Fade(_) => {
                let anim = Some(match &t.pose {
                    Pose::Clip { id, time, .. } => AnimRef::new(*id, *time),
                    Pose::Fade(a) => *a,
                    Pose::Turn { .. } => unreachable!("handled above"),
                });
                mesh.pose_world(anim, &mut world);
                mesh.pose(anim, &mut skin);
                subject.measure(&mesh, &skin, &[], None, picture)
            }
        }
    };
    let measured = par::map_ordered(opts.threads, &tries, |t| run(t, false).0);

    // The worst of each row.
    let mut worst: Vec<Option<(f32, usize)>> = vec![None; rows.len()];
    let mut worst_of_clip: Vec<HashMap<&'static str, (f32, f32, usize)>> =
        vec![HashMap::new(); clip_rows.len()];
    let mut crossfade_failures = Vec::new();
    let mut pair_rows: Vec<PairBend> = subject
        .pairs
        .iter()
        .map(|p| PairBend {
            part: p.a.name.clone(),
            into: p.b.name.clone(),
            depth: 0.0,
            at_rest: p.at_rest,
            crossing_tris: 0,
            poses: 0,
            pose: String::new(),
            clip: None,
            time: None,
            ok: true,
        })
        .collect();
    let mut pair_try = vec![None; pair_rows.len()];
    let mut tears = [("seam", 0.0f32, 0usize), ("border", 0.0, 0)];
    let limits = &opts.limits;
    for (i, (t, m)) in tries.iter().zip(&measured).enumerate() {
        for (tear, gap) in tears.iter_mut().zip([m.seam, m.border]) {
            if gap > tear.1 {
                (tear.1, tear.2) = (gap, i);
            }
        }
        for (p, c) in m.crossings.iter().enumerate() {
            let row = &mut pair_rows[p];
            row.poses += (c.depth > limits.max_penetration) as usize;
            if c.depth > row.depth {
                row.depth = c.depth;
                row.crossing_tris = c.tris;
                pair_try[p] = Some(i);
            }
        }
        match &t.pose {
            Pose::Turn { row, kind, deg, .. } => {
                let (_, bad) = faults(m, Some(*kind), limits);
                let left = m.thin.map_or(0.0, |t| match kind {
                    MotionKind::Bend => 1.0 - t.width,
                    MotionKind::Twist => 1.0 - t.area,
                });
                // Among poses as bad, the thinner, then the wider angle.
                let score = bad + left * 0.1 + deg.abs() * 1e-6;
                if worst[*row].is_none_or(|w| score > w.0) {
                    worst[*row] = Some((score, i));
                }
            }
            Pose::Clip { clip, time, .. } => {
                let c = &mut clip_rows[*clip];
                if m.lowest < c.lowest.0 {
                    c.lowest = (m.lowest, *time);
                }
                if m.lowest > c.highest.0 {
                    c.highest = (m.lowest, *time);
                }
                let mut note = |what: &'static str, amount: f32| {
                    let w = worst_of_clip[*clip].entry(what).or_insert((0.0, 0.0, 0));
                    if amount > w.0 {
                        *w = (amount, *time, i);
                    }
                };
                note("flipped", m.flipped as f32);
                note("bad", (m.bad_area + m.bad_angle) as f32);
                note("tear", m.tear());
                note("depth", m.depth());
            }
            Pose::Fade(_) => {
                let (why, _) = faults(m, None, limits);
                if !why.is_empty() {
                    crossfade_failures.push(format!("{}: {}", t.label, why.join(", ")));
                }
            }
        }
    }

    let mut joints: Vec<(f32, usize, JointBend)> = Vec::new();
    for (name, w) in rows.iter().zip(&worst) {
        let Some((score, i)) = *w else { continue };
        let Pose::Turn {
            row,
            turns,
            axis,
            kind,
            deg,
        } = &tries[i].pose
        else {
            continue;
        };
        let m = &measured[i];
        // The floor of the joint that is narrowest, by its own angle.
        let own = |j: usize| turns.iter().find(|t| t.0 == j).map(|t| t.2);
        let angle = m.thin.and_then(|t| own(t.joint)).unwrap_or(*deg);
        // How far the same way holds: up to the first angle that breaks.
        let mut same: Vec<(f32, bool)> = tries
            .iter()
            .zip(&measured)
            .filter_map(|(t, m)| match &t.pose {
                Pose::Turn {
                    row: r,
                    axis: a,
                    deg: d,
                    kind,
                    ..
                } if r == row && a == axis && d.signum() == deg.signum() => {
                    Some((d.abs(), faults(m, Some(*kind), limits).0.is_empty()))
                }
                _ => None,
            })
            .collect();
        same.sort_by(|a, b| a.0.total_cmp(&b.0));
        let fits = same.iter().take_while(|s| s.1).last().map_or(0.0, |s| s.0);
        let mut j = JointBend {
            joint: name.clone(),
            axis: axis.to_string(),
            kind: *kind,
            angle_deg: *deg,
            width_ratio: m.thin.map(|t| t.width),
            area_ratio: m.thin.map(|t| t.area),
            floor: kind.floor(angle),
            kept: m.thin.map(|t| t.kept),
            flipped_tris: m.flipped,
            bad_tris: m.bad_area + m.bad_angle,
            tear: m.tear(),
            penetration: m.depth(),
            fits_to_deg: fits,
            failures: faults(m, Some(*kind), limits).0,
            advice: String::new(),
        };
        j.advice = advice(&j, limits, weights);
        joints.push((score, i, j));
    }
    joints.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)));

    let stands = subject.rest.lowest().abs() <= 0.05;
    if !stands && !clip_rows.is_empty() {
        warnings.push(format!(
            "the model does not stand on y = 0 at rest (its lowest point is {:.2} m): contact \
             with the ground was not tested",
            subject.rest.lowest()
        ));
    }
    for (c, w) in clip_rows.iter_mut().zip(&worst_of_clip) {
        let at = |what: &str| w.get(what).copied().unwrap_or((0.0, 0.0, 0));
        let (flipped, bad, tear, depth) = (at("flipped"), at("bad"), at("tear"), at("depth"));
        c.flipped_tris = flipped.0 as usize;
        c.bad_tris = bad.0 as usize;
        c.tear = tear.0;
        if c.flipped_tris > limits.max_flipped_tris {
            c.failures.push(format!(
                "{} triangles inside out at {:.2} s",
                flipped.0, flipped.1
            ));
        }
        if c.bad_tris > limits.max_bad_tris {
            c.failures.push(format!(
                "{} triangles squashed or stretched at {:.2} s",
                bad.0, bad.1
            ));
        }
        if tear.0 > limits.max_tear {
            c.failures.push(format!(
                "opens {:.1} mm at {:.2} s",
                tear.0 * 1000.0,
                tear.1
            ));
        }
        if depth.0 > limits.max_penetration {
            c.failures.push(format!(
                "parts cross {:.1} mm at {:.2} s",
                depth.0 * 1000.0,
                depth.1
            ));
        }
        if stands && c.lowest.0 < -limits.ground_sink {
            c.failures.push(format!(
                "sinks {:.1} mm into the ground at {:.2} s",
                -c.lowest.0 * 1000.0,
                c.lowest.1
            ));
        }
        if stands && c.highest.0 > limits.ground_float && !opts.airborne.contains(&c.name) {
            c.failures.push(format!(
                "floats {:.1} mm over the ground at {:.2} s (`airborne` if it should)",
                c.highest.0 * 1000.0,
                c.highest.1
            ));
        }
    }
    for (p, i) in pair_rows.iter_mut().zip(&pair_try) {
        p.ok = p.depth <= limits.max_penetration;
        if let Some(i) = *i {
            p.pose = tries[i].label.clone();
            if let Pose::Clip { clip, time, .. } = &tries[i].pose {
                p.clip = Some(clip_rows[*clip].name.clone());
                p.time = Some(*time);
            }
        }
    }
    let tears: Vec<Tear> = tears
        .into_iter()
        .filter(|t| t.1 > 1e-4)
        .map(|(kind, gap, i)| Tear {
            kind,
            gap,
            pose: tries[i].label.clone(),
            ok: gap <= limits.max_tear,
        })
        .collect();

    let sheet = opts.sheet.then(|| {
        let mut tiles = Vec::new();
        for (_, i, j) in &joints {
            let (_, picture) = run(&tries[*i], true);
            let Pose::Turn { turns, .. } = &tries[*i].pose else {
                continue;
            };
            let size = match (j.kind, j.width_ratio, j.area_ratio) {
                (MotionKind::Bend, Some(w), _) => format!("width {w:.2}  floor {:.2}", j.floor),
                (MotionKind::Twist, _, Some(a)) => format!("area {a:.2}  floor {:.2}", j.floor),
                _ => "no section".into(),
            };
            let mut focus: Vec<usize> = turns
                .iter()
                .flat_map(|t| subject.limbs[t.0].verts.iter().copied())
                .collect();
            focus.sort_unstable();
            focus.dedup();
            tiles.extend(picture.map(|p| Tile {
                title: format!("{} {} {:.0} deg", j.joint, j.axis, j.angle_deg),
                value: format!("{size}  {} bad", j.flipped_tris + j.bad_tris),
                ok: j.failures.is_empty(),
                fix: j.advice.clone(),
                positions: p.positions,
                bad: p.bad,
                focus,
                side: turns[0].1,
            }));
        }
        // What a range cannot show: where a clip or a fade crosses two parts,
        // and the worst frame of a broken clip.
        for (n, (p, i)) in pair_rows.iter().zip(&pair_try).enumerate() {
            let Some(i) = i.filter(|_| !p.ok) else {
                continue;
            };
            tiles.extend(run(&tries[i], true).1.map(|pic| Tile {
                title: format!("{} into {}", p.part, p.into),
                value: format!("{:.1} mm  {}", p.depth * 1000.0, p.pose),
                ok: false,
                fix: String::new(),
                positions: pic.positions,
                bad: pic.bad,
                focus: subject.pairs[n].a.verts.clone(),
                side: Vec3::new(1.0, 0.0, 0.0),
            }));
        }
        for (c, w) in clip_rows.iter().zip(&worst_of_clip) {
            let of = |k: &str| w.get(k).copied().filter(|x| x.0 > 0.0);
            let Some(worst) = of("flipped").or(of("tear")).or(of("bad")) else {
                continue;
            };
            if c.failures.is_empty() {
                continue;
            }
            tiles.extend(run(&tries[worst.2], true).1.map(|pic| Tile {
                title: format!("clip {} {:.2} s", c.name, worst.1),
                value: format!("{} bad", c.flipped_tris + c.bad_tris),
                ok: false,
                fix: c.failures.join(", "),
                positions: pic.positions,
                bad: pic.bad,
                focus: Vec::new(),
                side: Vec3::new(1.0, 0.0, 0.0),
            }));
        }
        Sheet {
            tris: subject.rest.tris.clone(),
            tiles,
        }
    });

    let joints: Vec<JointBend> = joints.into_iter().map(|j| j.2).collect();
    let ok = joints.iter().all(|j| j.failures.is_empty())
        && clip_rows.iter().all(|c| c.failures.is_empty())
        && crossfade_failures.is_empty()
        && pair_rows.iter().all(|p| p.ok)
        && tears.iter().all(|t| t.ok);
    Ok(BendReport {
        ok,
        platform: input.platform.clone(),
        weights,
        vertices: mesh.vertex_count,
        triangles: mesh.index_count / 3,
        joints_total: count,
        poses: tries.len(),
        elapsed_ms: start.elapsed().as_millis() as u64,
        limits: opts.limits.clone(),
        joints,
        not_in_skeleton,
        clips: clip_rows,
        crossfades,
        crossfades_skipped,
        crossfade_failures,
        pairs: pair_rows,
        tears,
        warnings,
        note: NOTE.into(),
        sheet,
    })
}
