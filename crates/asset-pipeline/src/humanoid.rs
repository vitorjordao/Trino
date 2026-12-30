//! Standard humanoid skeleton reader and checker (issue #395).
//!
//! Reads `crates/asset-pipeline/src/humanoid.skeleton.ron` — VRM 1.0 humanoid names,
//! parents, rest pose, local-axis convention, joint limits, extension
//! prefixes (`twist_`, `help_`, `hair_`, `cloth_`, `face_`), and per-tier
//! joint swallowing rules (`full`, `low`, `parts`).
//!
//! This is an authoring/tooling specification only: it is never baked into
//! any platform target and never changes baked TMDL bytes.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

use serde::{Deserialize, Serialize};

/// Canonical path to the standard humanoid skeleton specification.
pub const SKELETON_PATH: &str = "crates/asset-pipeline/src/humanoid.skeleton.ron";

const BUILTIN_RON: &str = include_str!("humanoid.skeleton.ron");

/// Standard humanoid skeleton specification (`crates/asset-pipeline/src/humanoid.skeleton.ron`).
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HumanoidSkeleton {
    pub version: u32,
    pub space: String,
    pub axes: AxesConvention,
    pub prefixes: Vec<String>,
    #[serde(default)]
    pub helpers: Vec<HelperJoint>,
    pub joints: Vec<JointSpec>,
    pub tiers: BTreeMap<String, TierSpec>,
}

/// Local bone axis convention (Blender armature & exported glTF joints).
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct AxesConvention {
    pub along: String,
    pub bend: String,
    pub roll: String,
    pub notes: String,
}

/// Kind of auxiliary (non-VRM) deformation bone.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum HelperKind {
    Twist,
    Help,
}

/// Canonical helper or twist joint placed along a parent limb segment.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct HelperJoint {
    pub name: String,
    pub parent: String,
    pub kind: HelperKind,
    pub along: f32,
    pub z_hint: (f32, f32, f32),
}

/// VRM 1.0 bone category.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub enum JointCategory {
    /// Core body bones (22 total: 15 required + 7 optional).
    Core,
    /// Hand finger bones (30 total: 15 left + 15 right).
    Finger,
    /// Optional facial bones (3 total: jaw, leftEye, rightEye).
    Face,
}

/// Per-axis rotation limits in degrees `(min, max)`.
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct LimitsDeg {
    pub x: (f32, f32),
    pub y: (f32, f32),
    pub z: (f32, f32),
}

/// Specification of one VRM 1.0 humanoid bone.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct JointSpec {
    pub name: String,
    pub parent: Option<String>,
    pub category: JointCategory,
    pub required: bool,
    pub rest_head: (f32, f32, f32),
    pub rest_tail: (f32, f32, f32),
    pub z_hint: (f32, f32, f32),
    pub limits_deg: LimitsDeg,
}

/// Per-tier skeleton budget and joint-swallowing map.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TierSpec {
    pub max_joints: usize,
    pub max_weights: usize,
    /// Maps a joint name or prefix pattern (e.g. `"help_*"`) to the joint
    /// that absorbs it, or `"parent"` for its direct parent in the rig.
    pub swallow: BTreeMap<String, String>,
}

/// Result of checking a model's joint names against the standard humanoid.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HumanoidReport {
    /// True when all 15 VRM 1.0 required bones are present.
    pub is_humanoid: bool,
    /// True when the skeleton has at least `hips` + `spine` or any VRM 1.0
    /// humanoid bone name (used by `model inspect` to decide whether to show
    /// the humanoid line).
    pub looks_humanoid: bool,
    pub core_present: usize,
    pub core_total: usize,
    pub required_present: usize,
    pub required_total: usize,
    pub fingers_present: usize,
    pub fingers_total: usize,
    pub face_present: usize,
    pub face_total: usize,
    pub missing_required: Vec<String>,
    pub missing_optional_core: Vec<String>,
    pub extras_prefixed: Vec<String>,
    pub extras_unknown: Vec<String>,
}

impl HumanoidReport {
    /// Human-readable one-line summary for `cargo xtask model inspect`.
    pub fn summary(&self) -> String {
        if self.is_humanoid {
            if self.missing_optional_core.is_empty() {
                format!(
                    "humanoid: yes, {} of {}, fingers {} of {}",
                    self.core_present, self.core_total, self.fingers_present, self.fingers_total
                )
            } else {
                format!(
                    "humanoid: yes, {} of {}, fingers {} of {} (missing optional: {})",
                    self.core_present,
                    self.core_total,
                    self.fingers_present,
                    self.fingers_total,
                    self.missing_optional_core.join(", ")
                )
            }
        } else {
            format!(
                "humanoid: no, {} of {}, fingers {} of {} (missing required: {})",
                self.core_present,
                self.core_total,
                self.fingers_present,
                self.fingers_total,
                self.missing_required.join(", ")
            )
        }
    }
}

/// Load a humanoid skeleton specification from a `.skeleton.ron` file on disk.
pub fn load(path: &Path) -> Result<HumanoidSkeleton, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse(&text).map_err(|e| format!("{}: {e}", path.display()))
}

/// Parse a humanoid skeleton specification from RON text.
pub fn parse(text: &str) -> Result<HumanoidSkeleton, String> {
    let skel: HumanoidSkeleton = ron::from_str(text).map_err(|e| format!("humanoid ron: {e}"))?;
    validate(&skel)?;
    Ok(skel)
}

/// The engine's built-in standard humanoid specification
/// (`crates/asset-pipeline/src/humanoid.skeleton.ron`).
pub fn standard() -> &'static HumanoidSkeleton {
    static SPEC: OnceLock<HumanoidSkeleton> = OnceLock::new();
    SPEC.get_or_init(|| parse(BUILTIN_RON).expect("built-in humanoid.skeleton.ron is valid"))
}

/// Check `joints` against the built-in standard humanoid specification.
pub fn check<S: AsRef<str>>(joints: &[S]) -> HumanoidReport {
    standard().check(joints)
}

fn validate(skel: &HumanoidSkeleton) -> Result<(), String> {
    if skel.version != 1 {
        return Err(format!("unsupported skeleton version {}", skel.version));
    }
    let mut names = HashSet::new();
    for j in &skel.joints {
        if !names.insert(j.name.as_str()) {
            return Err(format!("duplicate joint `{}`", j.name));
        }
    }
    for j in &skel.joints {
        if let Some(p) = &j.parent
            && !names.contains(p.as_str())
        {
            return Err(format!("joint `{}` names unknown parent `{p}`", j.name));
        }
    }
    for h in &skel.helpers {
        if !names.contains(h.parent.as_str()) {
            return Err(format!(
                "helper `{}` names unknown parent `{}`",
                h.name, h.parent
            ));
        }
    }
    Ok(())
}

impl HumanoidSkeleton {
    /// Look up a VRM 1.0 joint by name.
    pub fn joint(&self, name: &str) -> Option<&JointSpec> {
        self.joints.iter().find(|j| j.name == name)
    }

    /// True when `name` starts with one of the allowed non-VRM prefixes.
    pub fn is_prefixed(&self, name: &str) -> bool {
        self.prefixes.iter().any(|p| name.starts_with(p))
    }

    /// Check a model's joint names against this skeleton specification.
    pub fn check<S: AsRef<str>>(&self, joints: &[S]) -> HumanoidReport {
        let present: HashSet<&str> = joints.iter().map(AsRef::as_ref).collect();
        let known: HashSet<&str> = self.joints.iter().map(|j| j.name.as_str()).collect();

        let mut core_total = 0usize;
        let mut core_present = 0usize;
        let mut required_total = 0usize;
        let mut required_present = 0usize;
        let mut fingers_total = 0usize;
        let mut fingers_present = 0usize;
        let mut face_total = 0usize;
        let mut face_present = 0usize;
        let mut missing_required = Vec::new();
        let mut missing_optional_core = Vec::new();

        for j in &self.joints {
            let has = present.contains(j.name.as_str());
            if j.required {
                required_total += 1;
                if has {
                    required_present += 1;
                } else {
                    missing_required.push(j.name.clone());
                }
            }
            match j.category {
                JointCategory::Core => {
                    core_total += 1;
                    if has {
                        core_present += 1;
                    } else if !j.required {
                        missing_optional_core.push(j.name.clone());
                    }
                }
                JointCategory::Finger => {
                    fingers_total += 1;
                    if has {
                        fingers_present += 1;
                    }
                }
                JointCategory::Face => {
                    face_total += 1;
                    if has {
                        face_present += 1;
                    }
                }
            }
        }

        let mut extras_prefixed = Vec::new();
        let mut extras_unknown = Vec::new();
        let mut any_vrm = false;
        for name in joints.iter().map(AsRef::as_ref) {
            if known.contains(name) {
                any_vrm = true;
            } else if self.is_prefixed(name) {
                extras_prefixed.push(name.to_string());
            } else {
                extras_unknown.push(name.to_string());
            }
        }
        let looks_humanoid = any_vrm || (present.contains("hips") && present.contains("spine"));

        HumanoidReport {
            is_humanoid: missing_required.is_empty() && required_total > 0,
            looks_humanoid,
            core_present,
            core_total,
            required_present,
            required_total,
            fingers_present,
            fingers_total,
            face_present,
            face_total,
            missing_required,
            missing_optional_core,
            extras_prefixed,
            extras_unknown,
        }
    }

    /// Resolve which kept joint swallows `joint` on `tier`, or `None` if `joint`
    /// is kept on `tier`. Follows chains until reaching a kept joint.
    pub fn swallow_target<'a>(
        &'a self,
        tier: &str,
        joint: &str,
        parent_of: impl Fn(&str) -> Option<&'a str>,
    ) -> Option<String> {
        let spec = self.tiers.get(tier)?;
        let direct = |name: &str| -> Option<String> {
            if let Some(target) = spec.swallow.get(name) {
                return Some(target.clone());
            }
            for (pat, target) in &spec.swallow {
                if let Some(prefix) = pat.strip_suffix('*')
                    && name.starts_with(prefix)
                {
                    return Some(target.clone());
                }
            }
            None
        };
        let mut cur = joint.to_string();
        let mut moved = false;
        for _ in 0..32 {
            let Some(next) = direct(&cur) else {
                break;
            };
            moved = true;
            if next == "parent" {
                let p = parent_of(&cur).or_else(|| {
                    self.joint(&cur)
                        .and_then(|j| j.parent.as_deref())
                        .or_else(|| {
                            self.helpers
                                .iter()
                                .find(|h| h.name == cur)
                                .map(|h| h.parent.as_str())
                        })
                })?;
                cur = p.to_string();
            } else {
                cur = next;
            }
        }
        moved.then_some(cur)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_skeleton_loads_and_counts_match_vrm_1_0() {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .join(SKELETON_PATH);
        let skel = load(&path).expect("load humanoid.skeleton.ron");
        assert_eq!(skel.version, 1);
        assert_eq!(skel.joints.iter().filter(|j| j.required).count(), 15);
        assert_eq!(
            skel.joints
                .iter()
                .filter(|j| j.category == JointCategory::Core)
                .count(),
            22
        );
        assert_eq!(
            skel.joints
                .iter()
                .filter(|j| j.category == JointCategory::Finger)
                .count(),
            30
        );
        assert_eq!(
            skel.joints
                .iter()
                .filter(|j| j.category == JointCategory::Face)
                .count(),
            3
        );
        assert_eq!(skel.helpers.len(), 12);
        // Full 55-joint check.
        let all: Vec<&str> = skel.joints.iter().map(|j| j.name.as_str()).collect();
        let rep = skel.check(&all);
        assert!(rep.is_humanoid && rep.looks_humanoid);
        assert_eq!(rep.summary(), "humanoid: yes, 22 of 22, fingers 30 of 30");
    }

    #[test]
    fn check_reports_missing_required_and_recognizes_prefixes() {
        let skel = standard();
        // Missing leftHand and rightFoot.
        let partial: Vec<&str> = skel
            .joints
            .iter()
            .filter(|j| {
                j.category == JointCategory::Core && j.name != "leftHand" && j.name != "rightFoot"
            })
            .map(|j| j.name.as_str())
            .chain(["twist_forearm_l", "help_elbow_l", "weapon_root"])
            .collect();
        let rep = skel.check(&partial);
        assert!(!rep.is_humanoid && rep.looks_humanoid);
        assert_eq!(rep.missing_required, vec!["leftHand", "rightFoot"]);
        assert_eq!(rep.extras_prefixed, vec!["twist_forearm_l", "help_elbow_l"]);
        assert_eq!(rep.extras_unknown, vec!["weapon_root"]);
        assert!(rep.summary().contains("humanoid: no"));
        assert!(rep.summary().contains("leftHand, rightFoot"));

        // Non-humanoid rig (robot).
        let robot = skel.check(&["body", "arm_l", "arm_r", "leg_l", "leg_r"]);
        assert!(!robot.is_humanoid && !robot.looks_humanoid);
    }

    #[test]
    fn tier_swallow_resolves_fingers_helpers_and_n64_parts() {
        let skel = standard();
        assert_eq!(
            skel.swallow_target("full", "leftIndexDistal", |_| None),
            None
        );
        assert_eq!(
            skel.swallow_target("low", "leftIndexDistal", |_| None)
                .as_deref(),
            Some("leftHand")
        );
        assert_eq!(
            skel.swallow_target("low", "twist_forearm_l", |_| None)
                .as_deref(),
            Some("leftLowerArm")
        );
        assert_eq!(
            skel.swallow_target("low", "help_elbow_l", |_| None)
                .as_deref(),
            Some("leftUpperArm")
        );
        assert_eq!(
            skel.swallow_target("low", "face_brow_l", |_| None)
                .as_deref(),
            Some("head")
        );
        assert_eq!(
            skel.swallow_target("parts", "leftToes", |_| None)
                .as_deref(),
            Some("leftFoot")
        );
        assert_eq!(
            skel.swallow_target("parts", "leftShoulder", |_| None)
                .as_deref(),
            Some("chest")
        );
        assert_eq!(
            skel.swallow_target("parts", "help_shoulder_l", |_| None)
                .as_deref(),
            Some("chest")
        );
    }
}
