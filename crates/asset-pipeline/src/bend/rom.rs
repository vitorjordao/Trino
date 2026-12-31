//! The range of motion a rig is bent through (`crates/asset-pipeline/src/bend/humanoid.rom.ron`):
//! parsing and validation.

use std::path::Path;

use serde::{Deserialize, Serialize};

/// The engine's own range, for rigs with VRM 1.0 joint names.
const HUMANOID: &str = include_str!("humanoid.rom.ron");

/// Which way a joint turns, worked out from the skeleton at rest: which way
/// its bones point, and which way is up, left and forward by the joints'
/// names. `crates/asset-pipeline/src/bend/humanoid.rom.ron` says each rule.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum RomAxis {
    /// The way the joint folds.
    Hinge,
    /// About its own bone.
    Twist,
    SwingUp,
    SwingForward,
    SwingAcross,
    Pitch,
    Yaw,
    Roll,
    /// The joint's own axes at rest.
    LocalX,
    LocalY,
    LocalZ,
    /// A direction in the model's space.
    Custom([f32; 3]),
}

impl RomAxis {
    pub fn label(self) -> &'static str {
        match self {
            RomAxis::Hinge => "hinge",
            RomAxis::Twist => "twist",
            RomAxis::SwingUp => "up",
            RomAxis::SwingForward => "forward",
            RomAxis::SwingAcross => "across",
            RomAxis::Pitch => "pitch",
            RomAxis::Yaw => "yaw",
            RomAxis::Roll => "roll",
            RomAxis::LocalX => "local_x",
            RomAxis::LocalY => "local_y",
            RomAxis::LocalZ => "local_z",
            RomAxis::Custom(_) => "custom",
        }
    }
}

/// Whether a range bends the joint or twists it: they thin differently.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MotionKind {
    /// Analytic LBS width/area floor: `cos(theta / 2)`.
    Bend,
    /// Analytic LBS cross-section area floor: `cos(theta / 2)^2`.
    Twist,
}

impl MotionKind {
    /// What linear blending leaves halfway between two joints this far
    /// apart: every section with equal weights is that much smaller.
    pub fn floor(self, angle_deg: f32) -> f32 {
        let c = (angle_deg.abs().to_radians() * 0.5).cos().max(0.0);
        match self {
            MotionKind::Bend => c,
            MotionKind::Twist => c * c,
        }
    }
}

/// One single-joint range entry in a ROM file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RomJointRange {
    pub joint: String,
    pub axis: RomAxis,
    pub min_deg: f32,
    pub max_deg: f32,
    pub kind: MotionKind,
}

/// One target joint rotation inside a multi-joint combo pose.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RomJointTarget {
    pub joint: String,
    pub axis: RomAxis,
    pub deg: f32,
}

/// Multi-joint combined pose (e.g. fist, combined forearm + upper-arm twist).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RomCombo {
    pub name: String,
    pub kind: MotionKind,
    pub poses: Vec<RomJointTarget>,
}

/// Parsed range-of-motion specification.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct RomSpec {
    pub version: u32,
    pub joints: Vec<RomJointRange>,
    #[serde(default)]
    pub combos: Vec<RomCombo>,
}

impl RomSpec {
    /// Parse and validate a RON range-of-motion file. Any syntax or range
    /// error names the offending joint (or combo) whenever identifiable.
    pub fn parse(text: &str) -> Result<RomSpec, String> {
        let spec: RomSpec = ron::from_str(text).map_err(|e| {
            let line = e.span.start.line;
            let ctx = find_enclosing_joint(text, line);
            match ctx {
                Some(j) => format!("ROM parse error near joint `{j}` (line {line}): {e}"),
                None => format!("ROM parse error (line {line}): {e}"),
            }
        })?;
        spec.validate()?;
        Ok(spec)
    }

    pub fn load(path: &Path) -> Result<RomSpec, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("{}: cannot read ROM file: {e}", path.display()))?;
        Self::parse(&text).map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn humanoid() -> RomSpec {
        Self::parse(HUMANOID).expect("embedded humanoid.rom.ron must be valid")
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.version != 1 {
            return Err(format!(
                "unsupported ROM version {} (expected 1)",
                self.version
            ));
        }
        for r in &self.joints {
            if r.joint.trim().is_empty() {
                return Err("ROM entry has an empty joint name".into());
            }
            if !r.min_deg.is_finite() || !r.max_deg.is_finite() {
                return Err(format!("joint `{}`: angle must be finite", r.joint));
            }
            if r.min_deg > r.max_deg {
                return Err(format!(
                    "joint `{}`: min_deg ({}) exceeds max_deg ({})",
                    r.joint, r.min_deg, r.max_deg
                ));
            }
            if r.min_deg.abs() > 360.0 || r.max_deg.abs() > 360.0 {
                return Err(format!(
                    "joint `{}`: angle range [{}, {}] exceeds +/-360 deg",
                    r.joint, r.min_deg, r.max_deg
                ));
            }
            if r.min_deg.abs() < 1e-4 && r.max_deg.abs() < 1e-4 {
                return Err(format!("joint `{}`: empty angle range [0, 0]", r.joint));
            }
            if let RomAxis::Custom(v) = r.axis {
                let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                if !len.is_finite() || len < 1e-6 {
                    return Err(format!(
                        "joint `{}`: Custom axis vector must be non-zero",
                        r.joint
                    ));
                }
            }
        }
        for c in &self.combos {
            if c.name.trim().is_empty() {
                return Err("ROM combo has an empty name".into());
            }
            if c.poses.is_empty() {
                return Err(format!("combo `{}`: poses list is empty", c.name));
            }
            for p in &c.poses {
                if p.joint.trim().is_empty() {
                    return Err(format!("combo `{}`: pose has empty joint name", c.name));
                }
                if !p.deg.is_finite() || p.deg.abs() > 360.0 {
                    return Err(format!(
                        "combo `{}` joint `{}`: invalid angle {}",
                        c.name, p.joint, p.deg
                    ));
                }
                if let RomAxis::Custom(v) = p.axis {
                    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
                    if !len.is_finite() || len < 1e-6 {
                        return Err(format!(
                            "combo `{}` joint `{}`: Custom axis vector must be non-zero",
                            c.name, p.joint
                        ));
                    }
                }
            }
        }
        Ok(())
    }
}

/// Scan the line of a RON parse error (and up to 6 lines above it) to find the
/// nearest `joint: "..."` or `name: "..."` label for actionable error messages.
fn find_enclosing_joint(text: &str, line_1based: usize) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    if lines.is_empty() {
        return None;
    }
    let idx = line_1based.saturating_sub(1).min(lines.len() - 1);
    let start = idx.saturating_sub(6);
    for l in lines[start..=idx].iter().rev() {
        for key in ["joint:", "name:"] {
            if let Some(pos) = l.find(key) {
                let after = l[pos + key.len()..].trim_start();
                if let Some(rest) = after.strip_prefix('"')
                    && let Some(end) = rest.find('"')
                {
                    return Some(rest[..end].to_string());
                }
            }
        }
    }
    None
}
