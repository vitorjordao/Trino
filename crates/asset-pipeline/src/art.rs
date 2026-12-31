//! Art plans as data (`art/<name>/plan.ron`), part dumps, fingerprints,
//! gate results and surgical RON editing (issue #389).
//!
//! Plans live under `<project>/art/<name>/plan.ron` — outside `assets/` —
//! so they never enter a bake or a release package. Generated part dumps and
//! gate results live under `<project>/target/art/<name>/`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};

use crate::manifest::Platform;

// ---------------------------------------------------------------------------
// Paths (one source of truth)
// ---------------------------------------------------------------------------

/// `<root>/art/<name>`
pub fn art_dir(root: &Path, name: &str) -> PathBuf {
    root.join("art").join(name)
}

/// `<root>/art/<name>/plan.ron`
pub fn plan_path(root: &Path, name: &str) -> PathBuf {
    art_dir(root, name).join("plan.ron")
}

/// `<root>/target/art/<name>/parts/<part>.part.json`
pub fn part_dump_path(root: &Path, name: &str, part: &str) -> PathBuf {
    root.join("target")
        .join("art")
        .join(name)
        .join("parts")
        .join(format!("{part}.part.json"))
}

/// `<root>/target/art/<name>/<part>`
pub fn part_out_dir(root: &Path, name: &str, part: &str) -> PathBuf {
    root.join("target").join("art").join(name).join(part)
}

/// `<root>/target/art/<name>/<part>/<gate>.json`
pub fn gate_result_path(root: &Path, name: &str, part: &str, gate: Gate) -> PathBuf {
    part_out_dir(root, name, part).join(format!("{}.json", gate.slug()))
}

/// `<root>/target/art/<name>/<part>/check.json`
pub fn check_summary_path(root: &Path, name: &str, part: &str) -> PathBuf {
    part_out_dir(root, name, part).join("check.json")
}

// ---------------------------------------------------------------------------
// Bare optional serde helpers
// ---------------------------------------------------------------------------

fn bare<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

fn bare_ser<S: serde::Serializer, T: Serialize>(v: &Option<T>, s: S) -> Result<S::Ok, S::Error> {
    match v {
        Some(x) => x.serialize(s),
        None => s.serialize_none(),
    }
}

// ---------------------------------------------------------------------------
// Plan data model
// ---------------------------------------------------------------------------

/// `art/<name>/plan.ron`: the parts of a model, their budgets, contracts,
/// gates and human approvals.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArtPlan {
    pub model: String,
    pub brief: String,
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub sheet: Option<String>,
    #[serde(default)]
    pub targets: BTreeMap<String, TierBudget>,
    pub parts: Vec<Part>,
    #[serde(default)]
    pub origin: Origin,
}

/// Per-platform triangle and joint budget.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TierBudget {
    pub triangles: u32,
    #[serde(default)]
    pub joints: u32,
}

/// One part of a model plan.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Part {
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<String>,
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub triangles: Option<u32>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub borders: BTreeMap<String, u32>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub gates: Vec<Gate>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub needs: Vec<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mirrored: bool,
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub tier: Option<String>,
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub object: Option<String>,
    #[serde(default)]
    pub state: PartState,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent_may_approve: bool,
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub approval: Option<Approval>,
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub note: Option<String>,
}

/// Lifecycle state of a part.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum PartState {
    #[default]
    Todo,
    Doing,
    Review,
    Approved,
}

impl PartState {
    pub fn as_str(self) -> &'static str {
        match self {
            PartState::Todo => "Todo",
            PartState::Doing => "Doing",
            PartState::Review => "Review",
            PartState::Approved => "Approved",
        }
    }
}

impl fmt::Display for PartState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Recorded human (or explicitly permitted) approval of a part.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Approval {
    pub by: String,
    /// ISO 8601 date (`YYYY-MM-DD`).
    pub at: String,
    /// Hex FNV-1a 128-bit fingerprint of the canonical part dump.
    pub fingerprint: String,
    #[serde(
        default,
        deserialize_with = "bare",
        serialize_with = "bare_ser",
        skip_serializing_if = "Option::is_none"
    )]
    pub reason: Option<String>,
}

/// Quality gate a part must pass before approval.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Gate {
    Topology,
    Silhouette,
    Bend,
    Weights,
    Inspect,
    Symmetry,
    Clearance,
}

impl Gate {
    pub fn name(self) -> &'static str {
        match self {
            Gate::Topology => "Topology",
            Gate::Silhouette => "Silhouette",
            Gate::Bend => "Bend",
            Gate::Weights => "Weights",
            Gate::Inspect => "Inspect",
            Gate::Symmetry => "Symmetry",
            Gate::Clearance => "Clearance",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Gate::Topology => "topology",
            Gate::Silhouette => "silhouette",
            Gate::Bend => "bend",
            Gate::Weights => "weights",
            Gate::Inspect => "inspect",
            Gate::Symmetry => "symmetry",
            Gate::Clearance => "clearance",
        }
    }
}

impl fmt::Display for Gate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Provenance of the model (matching issue #403's intake fields).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Origin {
    #[default]
    Original,
    Generated {
        tool: String,
        #[serde(
            default,
            deserialize_with = "bare",
            serialize_with = "bare_ser",
            skip_serializing_if = "Option::is_none"
        )]
        date: Option<String>,
        #[serde(
            default,
            deserialize_with = "bare",
            serialize_with = "bare_ser",
            skip_serializing_if = "Option::is_none"
        )]
        plan: Option<String>,
        #[serde(
            default,
            deserialize_with = "bare",
            serialize_with = "bare_ser",
            skip_serializing_if = "Option::is_none"
        )]
        prompt: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        inputs: Vec<String>,
    },
    Downloaded {
        author: String,
        source: String,
        license: String,
    },
}

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ArtError {
    Io {
        path: PathBuf,
        message: String,
    },
    Parse {
        path: PathBuf,
        line: usize,
        col: usize,
        message: String,
    },
    Validation {
        path: PathBuf,
        errors: Vec<String>,
    },
    Edit(String),
    ConcurrentChange {
        path: PathBuf,
    },
}

impl fmt::Display for ArtError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ArtError::Io { path, message } => write!(f, "{}: {message}", path.display()),
            ArtError::Parse {
                path,
                line,
                col,
                message,
            } => write!(f, "{}:{line}:{col}: {message}", path.display()),
            ArtError::Validation { path, errors } => {
                writeln!(f, "{}: invalid art plan:", path.display())?;
                for e in errors {
                    writeln!(f, "  - {e}")?;
                }
                Ok(())
            }
            ArtError::Edit(msg) => write!(f, "{msg}"),
            ArtError::ConcurrentChange { path } => write!(
                f,
                "{}: file changed on disk since it was read; refusing to overwrite",
                path.display()
            ),
        }
    }
}

impl std::error::Error for ArtError {}

// ---------------------------------------------------------------------------
// Parsing and validation
// ---------------------------------------------------------------------------

/// A plan together with the exact source bytes read from disk (used for
/// surgical edits and concurrent-change checks).
#[derive(Clone, Debug)]
pub struct LoadedPlan {
    pub path: PathBuf,
    pub source: String,
    pub plan: ArtPlan,
}

impl ArtPlan {
    /// Parse a plan from RON text, formatting syntax/schema errors with
    /// `file:line:col`.
    pub fn parse(text: &str, path: &Path) -> Result<Self, ArtError> {
        ron::from_str::<ArtPlan>(text).map_err(|e| ArtError::Parse {
            path: path.to_path_buf(),
            line: e.span.start.line,
            col: e.span.start.col,
            message: e.code.to_string(),
        })
    }

    /// Read, parse and validate a plan file from disk.
    pub fn load(path: &Path) -> Result<LoadedPlan, ArtError> {
        let source = std::fs::read_to_string(path).map_err(|e| ArtError::Io {
            path: path.to_path_buf(),
            message: e.to_string(),
        })?;
        let plan = Self::parse(&source, path)?;
        plan.validate().map_err(|errors| ArtError::Validation {
            path: path.to_path_buf(),
            errors,
        })?;
        Ok(LoadedPlan {
            path: path.to_path_buf(),
            source,
            plan,
        })
    }

    /// Look up a part by name.
    pub fn part(&self, name: &str) -> Option<&Part> {
        self.parts.iter().find(|p| p.name == name)
    }

    /// Validate structural invariants of the plan.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();

        if self.model.trim().is_empty() {
            errors.push("`model` must not be empty".into());
        }

        // Known target platforms.
        for target in self.targets.keys() {
            if Platform::parse(target).is_none() {
                errors.push(format!(
                    "unknown target platform `{target}` (expected pc, n64, 3ds or web)"
                ));
            }
        }

        // Duplicate part names and per-part checks.
        let mut seen_names = BTreeSet::new();
        let mut part_names = BTreeSet::new();
        for p in &self.parts {
            if p.name.trim().is_empty() {
                errors.push("part name must not be empty".into());
                continue;
            }
            if !seen_names.insert(p.name.as_str()) {
                errors.push(format!("duplicate part name `{}`", p.name));
            }
            part_names.insert(p.name.as_str());
        }

        // Borders contract: border name -> (first part name, count).
        let mut border_owners: BTreeMap<&str, (&str, u32)> = BTreeMap::new();

        for p in &self.parts {
            if let Some(tier) = &p.tier
                && Platform::parse(tier).is_none()
            {
                errors.push(format!(
                    "part `{}`: unknown target platform tier `{tier}` (expected pc, n64, 3ds or web)",
                    p.name
                ));
            }

            for dep in &p.needs {
                if !part_names.contains(dep.as_str()) {
                    errors.push(format!(
                        "part `{}`: `needs` references unknown part `{dep}`",
                        p.name
                    ));
                }
            }

            for (border, &count) in &p.borders {
                if border.trim().is_empty() {
                    errors.push(format!("part `{}`: border name must not be empty", p.name));
                    continue;
                }
                if count == 0 {
                    errors.push(format!(
                        "part `{}`: border `{border}` must have a positive edge count",
                        p.name
                    ));
                    continue;
                }
                if let Some(&(other_part, other_count)) = border_owners.get(border.as_str()) {
                    if other_count != count {
                        errors.push(format!(
                            "border `{border}` count mismatch: part `{other_part}` expects {other_count}, part `{}` expects {count}",
                            p.name
                        ));
                    }
                } else {
                    border_owners.insert(border.as_str(), (p.name.as_str(), count));
                }
            }

            if p.state == PartState::Approved && p.approval.is_none() {
                errors.push(format!(
                    "part `{}`: state is Approved without an `approval` record",
                    p.name
                ));
            }

            if let Some(a) = &p.approval {
                if a.by.trim().is_empty() {
                    errors.push(format!(
                        "part `{}`: `approval.by` must not be empty",
                        p.name
                    ));
                }
                if a.at.trim().is_empty() {
                    errors.push(format!(
                        "part `{}`: `approval.at` must not be empty",
                        p.name
                    ));
                }
                if a.fingerprint.is_empty() {
                    if a.reason.as_deref().unwrap_or("").trim().is_empty() {
                        errors.push(format!(
                            "part `{}`: `approval.fingerprint` must not be empty without a reason",
                            p.name
                        ));
                    }
                } else if !a.fingerprint.bytes().all(|b| b.is_ascii_hexdigit()) {
                    errors.push(format!(
                        "part `{}`: `approval.fingerprint` must be hexadecimal",
                        p.name
                    ));
                }
            }
        }

        // Cycles in `needs` (3-color DFS). Merge needs if a duplicate name
        // exists so a later duplicate never hides a cycle on the earlier one.
        let mut deps_by_name: BTreeMap<&str, Vec<&str>> = BTreeMap::new();
        for p in &self.parts {
            deps_by_name
                .entry(p.name.as_str())
                .or_default()
                .extend(p.needs.iter().map(String::as_str));
        }
        let mut color: BTreeMap<&str, u8> = BTreeMap::new(); // 0=unvisited, 1=visiting, 2=done
        let mut stack: Vec<&str> = Vec::new();
        for p in &self.parts {
            if color.get(p.name.as_str()).copied().unwrap_or(0) == 0 {
                detect_needs_cycle(
                    p.name.as_str(),
                    &deps_by_name,
                    &mut color,
                    &mut stack,
                    &mut errors,
                );
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

fn detect_needs_cycle<'a>(
    node: &'a str,
    deps_by_name: &BTreeMap<&'a str, Vec<&'a str>>,
    color: &mut BTreeMap<&'a str, u8>,
    stack: &mut Vec<&'a str>,
    errors: &mut Vec<String>,
) {
    color.insert(node, 1);
    stack.push(node);
    if let Some(deps) = deps_by_name.get(node) {
        for &dep in deps {
            if !deps_by_name.contains_key(dep) {
                continue;
            }
            match color.get(dep).copied().unwrap_or(0) {
                0 => detect_needs_cycle(dep, deps_by_name, color, stack, errors),
                1 => {
                    let start = stack.iter().position(|&n| n == dep).unwrap_or(0);
                    let mut cycle: Vec<&str> = stack[start..].to_vec();
                    cycle.push(dep);
                    errors.push(format!("cycle in `needs`: {}", cycle.join(" -> ")));
                }
                _ => {}
            }
        }
    }
    stack.pop();
    color.insert(node, 2);
}

// ---------------------------------------------------------------------------
// Part dumps and canonical FNV-1a 128-bit fingerprinting
// ---------------------------------------------------------------------------

const FNV1A_128_OFFSET: u128 = 0x6c62_272e_07bb_0142_62b8_2175_6295_c58d;
const FNV1A_128_PRIME: u128 = 0x0000_0000_0100_0000_0000_0000_0000_013b;

/// 128-bit FNV-1a hash as 32 lowercase hex digits.
pub fn fnv1a_128_hex(bytes: &[u8]) -> String {
    let mut hash = FNV1A_128_OFFSET;
    for &b in bytes {
        hash ^= b as u128;
        hash = hash.wrapping_mul(FNV1A_128_PRIME);
    }
    format!("{hash:032x}")
}

/// Write a `serde_json::Value` in canonical form (object keys sorted
/// lexicographically, no insignificant whitespace, `-0.0` normalized to `0.0`).
pub fn canonical_json(value: &serde_json::Value) -> String {
    let mut out = String::new();
    write_canonical_json(value, &mut out);
    out
}

fn write_canonical_json(value: &serde_json::Value, out: &mut String) {
    use std::fmt::Write as _;
    match value {
        serde_json::Value::Null => out.push_str("null"),
        serde_json::Value::Bool(true) => out.push_str("true"),
        serde_json::Value::Bool(false) => out.push_str("false"),
        serde_json::Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                let _ = write!(out, "{i}");
            } else if let Some(u) = n.as_u64() {
                let _ = write!(out, "{u}");
            } else if let Some(f) = n.as_f64() {
                let f = if f == 0.0 { 0.0 } else { f };
                let _ = write!(out, "{f}");
            } else {
                out.push_str(&n.to_string());
            }
        }
        serde_json::Value::String(s) => {
            out.push_str(&serde_json::to_string(s).expect("string to json"));
        }
        serde_json::Value::Array(arr) => {
            out.push('[');
            for (i, item) in arr.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                write_canonical_json(item, out);
            }
            out.push(']');
        }
        serde_json::Value::Object(map) => {
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            out.push('{');
            for (i, k) in keys.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                out.push_str(&serde_json::to_string(k).expect("key to json"));
                out.push(':');
                write_canonical_json(&map[*k], out);
            }
            out.push('}');
        }
    }
}

/// Fingerprint a JSON document canonically (insensitive to key order and
/// whitespace, sensitive to every value and array order).
pub fn fingerprint_json_str(text: &str) -> Result<String, String> {
    let val: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("invalid JSON: {e}"))?;
    Ok(fnv1a_128_hex(canonical_json(&val).as_bytes()))
}

/// Summary counts written by `tools/blender/art_tools.py::part_dump`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DumpCounts {
    #[serde(default)]
    pub vertices: u32,
    #[serde(default)]
    pub faces: u32,
    #[serde(default)]
    pub triangles: u32,
    #[serde(default)]
    pub quads: u32,
    #[serde(default)]
    pub ngons: u32,
    /// Sorted list of boundary-loop edge counts found in the mesh.
    #[serde(default)]
    pub border_loops: Vec<u32>,
    /// Named boundary loops (from `border:<name>` or matching vertex groups).
    #[serde(default)]
    pub borders: BTreeMap<String, u32>,
}

/// Subset of a `.part.json` dump inspected by Rust (the entire JSON document
/// contributes to the fingerprint).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct PartDump {
    #[serde(default)]
    pub object: Option<String>,
    #[serde(default)]
    pub counts: DumpCounts,
}

/// A part dump loaded from disk with its canonical fingerprint.
#[derive(Clone, Debug)]
pub struct LoadedDump {
    pub path: PathBuf,
    pub fingerprint: String,
    pub dump: PartDump,
}

/// Load a part dump if present on disk. Returns `Ok(None)` when the dump file
/// does not exist ("not built here").
pub fn load_part_dump(path: &Path) -> Result<Option<LoadedDump>, String> {
    if !path.is_file() {
        return Ok(None);
    }
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let val: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| format!("{}: invalid JSON: {e}", path.display()))?;
    let fingerprint = fnv1a_128_hex(canonical_json(&val).as_bytes());
    let dump: PartDump = serde_json::from_value(val)
        .map_err(|e| format!("{}: invalid part dump shape: {e}", path.display()))?;
    Ok(Some(LoadedDump {
        path: path.to_path_buf(),
        fingerprint,
        dump,
    }))
}

// ---------------------------------------------------------------------------
// Gate results and runner registry
// ---------------------------------------------------------------------------

/// Stored gate output under `target/art/<name>/<part>/<gate>.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GateResult {
    pub ok: bool,
    pub summary: String,
    pub fingerprint: String,
    #[serde(default)]
    pub numbers: BTreeMap<String, serde_json::Value>,
    #[serde(default)]
    pub pictures: Vec<String>,
}

/// Evaluation state of a single gate during `check` or `approve`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateStatus {
    Pass,
    Fail,
    Stale,
    NotRun,
}

impl GateStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            GateStatus::Pass => "pass",
            GateStatus::Fail => "fail",
            GateStatus::Stale => "stale",
            GateStatus::NotRun => "not run",
        }
    }
}

/// Evaluated gate entry written to `check.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct GateOutcome {
    pub gate: String,
    pub status: GateStatus,
    pub ok: bool,
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub numbers: BTreeMap<String, serde_json::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pictures: Vec<String>,
}

/// Summary stored at `target/art/<name>/<part>/check.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CheckSummary {
    pub plan: String,
    pub part: String,
    pub state: String,
    pub reopened: bool,
    pub dump_present: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fingerprint: Option<String>,
    pub ok: bool,
    pub gates: Vec<GateOutcome>,
}

/// Inputs available to a gate runner.
pub struct GateContext<'a> {
    pub root: &'a Path,
    pub plan_name: &'a str,
    pub plan: &'a ArtPlan,
    pub part: &'a Part,
    pub dump: Option<&'a LoadedDump>,
}

/// Implement this trait to plug a gate check into `art check` and `art approve`.
pub trait GateRunner {
    fn gate(&self) -> Gate;
    fn run(&self, ctx: &GateContext<'_>) -> Result<GateResult, String>;
}

/// Table of registered gate runners. Future issues (#390, #392, #393) add one
/// `reg.register(...)` line in [`GateRegistry::default_runners`].
pub struct GateRegistry {
    runners: BTreeMap<Gate, Box<dyn GateRunner>>,
}

impl Default for GateRegistry {
    fn default() -> Self {
        Self::default_runners()
    }
}

impl GateRegistry {
    pub fn new() -> Self {
        Self {
            runners: BTreeMap::new(),
        }
    }

    pub fn register<R: GateRunner + 'static>(&mut self, runner: R) {
        self.runners.insert(runner.gate(), Box::new(runner));
    }

    /// Built-in runners available today.
    pub fn default_runners() -> Self {
        let mut reg = Self::new();
        reg.register(InspectRunner);
        reg
    }

    /// Evaluate one gate: run its registered runner if present (writing the
    /// result file), otherwise read the stored `<gate>.json` and check its
    /// fingerprint against the current dump.
    pub fn evaluate(&self, gate: Gate, ctx: &GateContext<'_>) -> GateOutcome {
        let path = gate_result_path(ctx.root, ctx.plan_name, &ctx.part.name, gate);
        if let Some(runner) = self.runners.get(&gate) {
            if ctx.dump.is_none() {
                return GateOutcome {
                    gate: gate.slug().into(),
                    status: GateStatus::NotRun,
                    ok: false,
                    summary: "not built here (missing part dump)".into(),
                    fingerprint: None,
                    numbers: BTreeMap::new(),
                    pictures: Vec::new(),
                };
            }
            match runner.run(ctx) {
                Ok(res) => {
                    let _ = write_json_atomic(&path, &res);
                    let status = if res.ok {
                        GateStatus::Pass
                    } else {
                        GateStatus::Fail
                    };
                    GateOutcome {
                        gate: gate.slug().into(),
                        status,
                        ok: res.ok,
                        summary: res.summary,
                        fingerprint: Some(res.fingerprint),
                        numbers: res.numbers,
                        pictures: res.pictures,
                    }
                }
                Err(err) => GateOutcome {
                    gate: gate.slug().into(),
                    status: GateStatus::Fail,
                    ok: false,
                    summary: err,
                    fingerprint: ctx.dump.map(|d| d.fingerprint.clone()),
                    numbers: BTreeMap::new(),
                    pictures: Vec::new(),
                },
            }
        } else {
            read_stored_gate(gate, &path, ctx.dump)
        }
    }
}

fn read_stored_gate(gate: Gate, path: &Path, dump: Option<&LoadedDump>) -> GateOutcome {
    if !path.is_file() {
        return GateOutcome {
            gate: gate.slug().into(),
            status: GateStatus::NotRun,
            ok: false,
            summary: format!("not run (missing {})", path.display()),
            fingerprint: None,
            numbers: BTreeMap::new(),
            pictures: Vec::new(),
        };
    }
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => {
            return GateOutcome {
                gate: gate.slug().into(),
                status: GateStatus::Fail,
                ok: false,
                summary: format!("failed to read {}: {e}", path.display()),
                fingerprint: None,
                numbers: BTreeMap::new(),
                pictures: Vec::new(),
            };
        }
    };
    let res: GateResult = match serde_json::from_str(&text) {
        Ok(r) => r,
        Err(e) => {
            return GateOutcome {
                gate: gate.slug().into(),
                status: GateStatus::Fail,
                ok: false,
                summary: format!("invalid gate JSON in {}: {e}", path.display()),
                fingerprint: None,
                numbers: BTreeMap::new(),
                pictures: Vec::new(),
            };
        }
    };
    if let Some(d) = dump
        && res.fingerprint != d.fingerprint
    {
        return GateOutcome {
            gate: gate.slug().into(),
            status: GateStatus::Stale,
            ok: false,
            summary: format!(
                "stale (result fingerprint {}, current dump {})",
                short_fp(&res.fingerprint),
                short_fp(&d.fingerprint)
            ),
            fingerprint: Some(res.fingerprint),
            numbers: res.numbers,
            pictures: res.pictures,
        };
    }
    let status = if res.ok {
        GateStatus::Pass
    } else {
        GateStatus::Fail
    };
    GateOutcome {
        gate: gate.slug().into(),
        status,
        ok: res.ok,
        summary: res.summary,
        fingerprint: Some(res.fingerprint),
        numbers: res.numbers,
        pictures: res.pictures,
    }
}

fn short_fp(fp: &str) -> &str {
    fp.get(..12).unwrap_or(fp)
}

/// Built-in `Inspect` gate: checks triangle budget and border loop contracts
/// from the part dump.
pub struct InspectRunner;

impl GateRunner for InspectRunner {
    fn gate(&self) -> Gate {
        Gate::Inspect
    }

    fn run(&self, ctx: &GateContext<'_>) -> Result<GateResult, String> {
        let dump = ctx
            .dump
            .ok_or_else(|| "not built here (missing part dump)".to_string())?;
        let counts = &dump.dump.counts;
        let mut problems = Vec::new();
        let mut numbers: BTreeMap<String, serde_json::Value> = BTreeMap::new();
        numbers.insert("vertices".into(), counts.vertices.into());
        numbers.insert("faces".into(), counts.faces.into());
        numbers.insert("triangles".into(), counts.triangles.into());
        numbers.insert("quads".into(), counts.quads.into());
        numbers.insert("ngons".into(), counts.ngons.into());

        if let Some(budget) = ctx.part.triangles {
            numbers.insert("triangle_budget".into(), budget.into());
            if counts.triangles > budget {
                problems.push(format!(
                    "triangles {} exceeds budget {}",
                    counts.triangles, budget
                ));
            }
        }

        // Check declared border contracts: named borders first, else match
        // unnamed boundary loops as a multiset.
        let mut remaining_loops = counts.border_loops.clone();
        for (border_name, &expected) in &ctx.part.borders {
            if let Some(&actual) = counts.borders.get(border_name) {
                if actual != expected {
                    problems.push(format!(
                        "border `{border_name}`: expected {expected} edges, got {actual}"
                    ));
                }
                if let Some(pos) = remaining_loops.iter().position(|&v| v == actual) {
                    remaining_loops.remove(pos);
                }
            } else if let Some(pos) = remaining_loops.iter().position(|&v| v == expected) {
                remaining_loops.remove(pos);
            } else {
                problems.push(format!(
                    "border `{border_name}`: expected loop of {expected} edges (dump loops: {:?})",
                    counts.border_loops
                ));
            }
        }
        numbers.insert("borders_checked".into(), ctx.part.borders.len().into());

        let ok = problems.is_empty();
        let summary = if ok {
            let tri_str = match ctx.part.triangles {
                Some(b) => format!("{}/{b} tris", counts.triangles),
                None => format!("{} tris", counts.triangles),
            };
            if ctx.part.borders.is_empty() {
                format!("{tri_str} ok")
            } else {
                format!("{tri_str}, {} border(s) ok", ctx.part.borders.len())
            }
        } else {
            problems.join("; ")
        };

        Ok(GateResult {
            ok,
            summary,
            fingerprint: dump.fingerprint.clone(),
            numbers,
            pictures: Vec::new(),
        })
    }
}

/// Write pretty JSON with `\n` line endings atomically.
pub fn write_json_atomic<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let mut text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    text.push('\n');
    write_bytes_atomic(path, text.as_bytes()).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Surgical RON editor (keeps comments, formatting and field order)
// ---------------------------------------------------------------------------

/// Requested state/metadata change on one part of a plan.
#[derive(Clone, Debug)]
pub struct PartEdit {
    pub state: PartState,
    /// `None` leaves `approval` unchanged; `Some(None)` removes it;
    /// `Some(Some(a))` sets or replaces it.
    pub approval: Option<Option<Approval>>,
    /// `None` leaves `note` unchanged; `Some(None)` removes it;
    /// `Some(Some(n))` sets or replaces it.
    pub note: Option<Option<String>>,
}

impl PartEdit {
    fn apply_to_part(&self, part: &mut Part) {
        part.state = self.state;
        if let Some(a) = &self.approval {
            part.approval = a.clone();
        }
        if let Some(n) = &self.note {
            part.note = n.clone();
        }
    }
}

/// Apply one or more part edits surgically to RON source text, preserving all
/// comments, formatting and order outside the modified fields. Re-parses the
/// result and verifies it matches the intended model before returning.
pub fn edit_parts_in_text(
    source: &str,
    path: &Path,
    edits: &[(&str, PartEdit)],
) -> Result<String, ArtError> {
    let mut expected = ArtPlan::parse(source, path)?;
    let mut text = source.to_string();

    for (part_name, edit) in edits {
        let Some(p) = expected.parts.iter_mut().find(|p| p.name == *part_name) else {
            return Err(ArtError::Edit(format!(
                "part `{part_name}` not found in {}",
                path.display()
            )));
        };
        edit.apply_to_part(p);

        text = edit_field_in_part(&text, part_name, "state", Some(edit.state.as_str()))?;
        if let Some(approval) = &edit.approval {
            let formatted = approval.as_ref().map(format_approval_ron);
            text = edit_field_in_part(&text, part_name, "approval", formatted.as_deref())?;
        }
        if let Some(note) = &edit.note {
            let formatted = note.as_ref().map(|s| format_ron_string(s));
            text = edit_field_in_part(&text, part_name, "note", formatted.as_deref())?;
        }
    }

    let reparsed = ArtPlan::parse(&text, path).map_err(|e| {
        ArtError::Edit(format!(
            "surgical RON edit produced unparseable text (nothing written): {e}"
        ))
    })?;
    if reparsed != expected {
        return Err(ArtError::Edit(
            "surgical RON edit diverged from intended model (nothing written)".into(),
        ));
    }

    Ok(text)
}

/// Apply edits to a loaded plan and save atomically, refusing if the file
/// changed on disk since `loaded` was read.
pub fn save_edits_atomic(
    loaded: &LoadedPlan,
    edits: &[(&str, PartEdit)],
) -> Result<String, ArtError> {
    let new_text = edit_parts_in_text(&loaded.source, &loaded.path, edits)?;

    // Check the file on disk has not changed since we read it.
    let current = std::fs::read_to_string(&loaded.path).map_err(|e| ArtError::Io {
        path: loaded.path.clone(),
        message: e.to_string(),
    })?;
    if current != loaded.source {
        return Err(ArtError::ConcurrentChange {
            path: loaded.path.clone(),
        });
    }

    write_bytes_atomic(&loaded.path, new_text.as_bytes())?;
    Ok(new_text)
}

static TMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<(), ArtError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|e| ArtError::Io {
            path: parent.to_path_buf(),
            message: e.to_string(),
        })?;
    }
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    let stem = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("plan.ron");
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dir.join(format!(".{stem}.tmp.{}.{seq}", std::process::id()));
    std::fs::write(&tmp, bytes).map_err(|e| ArtError::Io {
        path: tmp.clone(),
        message: e.to_string(),
    })?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(ArtError::Io {
            path: path.to_path_buf(),
            message: e.to_string(),
        });
    }
    Ok(())
}

fn format_ron_string(s: &str) -> String {
    ron::ser::to_string(s).expect("ron string serialization")
}

fn format_approval_ron(a: &Approval) -> String {
    let mut out = format!(
        "(by: {}, at: {}, fingerprint: {}",
        format_ron_string(&a.by),
        format_ron_string(&a.at),
        format_ron_string(&a.fingerprint)
    );
    if let Some(reason) = &a.reason {
        out.push_str(", reason: ");
        out.push_str(&format_ron_string(reason));
    }
    out.push(')');
    out
}

// ---------------------------------------------------------------------------
// Minimal RON tokenizer & span parser for surgical edits
// ---------------------------------------------------------------------------

const MAX_DEPTH: usize = 128;

struct RonNode {
    start: usize,
    end: usize,
    group: Option<RonGroup>,
}

struct RonGroup {
    open_pos: usize,
    close_pos: usize,
    items: Vec<RonItem>,
}

struct RonItem {
    key: Option<String>,
    key_start: usize,
    val: RonNode,
    comma_pos: Option<usize>,
}

struct RonLexer<'a> {
    text: &'a str,
    at: usize,
}

impl<'a> RonLexer<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, at: 0 }
    }

    fn bytes(&self) -> &'a [u8] {
        self.text.as_bytes()
    }

    fn peek(&self) -> Option<u8> {
        self.bytes().get(self.at).copied()
    }

    /// Skip whitespace, `//` line comments and nested `/* ... */` block comments.
    fn skip_trivia(&mut self) -> Option<()> {
        loop {
            let rest = &self.text[self.at..];
            let trimmed = rest.trim_start();
            self.at += rest.len() - trimmed.len();
            if trimmed.starts_with("//") {
                self.at += trimmed.find('\n').unwrap_or(trimmed.len());
            } else if trimmed.starts_with("/*") {
                let mut depth = 0usize;
                loop {
                    let b = &self.bytes()[self.at..];
                    if b.starts_with(b"/*") {
                        depth += 1;
                        self.at += 2;
                    } else if b.starts_with(b"*/") {
                        depth -= 1;
                        self.at += 2;
                        if depth == 0 {
                            break;
                        }
                    } else if b.is_empty() {
                        return None;
                    } else {
                        self.at += 1;
                    }
                }
            } else {
                return Some(());
            }
        }
    }

    /// Skip optional `#![enable(...)]` headers at start of file.
    fn skip_headers(&mut self) -> Option<()> {
        self.skip_trivia()?;
        while self.text[self.at..].starts_with("#!") {
            self.at += self.text[self.at..].find(']')? + 1;
            self.skip_trivia()?;
        }
        Some(())
    }

    /// Scan a string, raw string, byte string, raw byte string or char literal.
    /// Returns `Ok(true)` if one was consumed, `Ok(false)` if none starts here,
    /// or `Err(())` on an unterminated literal.
    fn scan_literal(&mut self) -> Result<bool, ()> {
        let b = &self.bytes()[self.at..];
        if b.is_empty() {
            return Ok(false);
        }

        // Raw string: `r"..."`, `r#"..."#`, or raw byte string: `br"..."`, `br#"..."#`.
        let raw_prefix = if b.starts_with(b"br") {
            Some(2)
        } else if b[0] == b'r' {
            Some(1)
        } else {
            None
        };
        if let Some(p) = raw_prefix {
            let hashes = b[p..].iter().take_while(|&&c| c == b'#').count();
            if b.get(p + hashes) == Some(&b'"') {
                let body = self.at + p + hashes + 1;
                let close = format!("\"{}", "#".repeat(hashes));
                let rel_end = self.text[body..].find(&close).ok_or(())?;
                self.at = body + rel_end + close.len();
                return Ok(true);
            }
        }

        // Byte string: `b"..."`
        if b.starts_with(b"b\"") {
            return self.scan_quoted(self.at + 1, b'"').map(|()| true);
        }

        // Normal string `"..."` or char literal `'...'`
        if b[0] == b'"' || b[0] == b'\'' {
            return self.scan_quoted(self.at, b[0]).map(|()| true);
        }

        Ok(false)
    }

    fn scan_quoted(&mut self, start_quote: usize, quote: u8) -> Result<(), ()> {
        let b = self.bytes();
        let mut i = start_quote + 1;
        while i < b.len() {
            let c = b[i];
            if c == b'\\' {
                i += 2;
                if i > b.len() {
                    return Err(());
                }
            } else if c == quote {
                self.at = i + 1;
                return Ok(());
            } else {
                i += 1;
            }
        }
        Err(())
    }

    fn scan_word(&mut self) -> &'a str {
        let from = self.at;
        let b = &self.bytes()[from..];
        if b.starts_with(b"r#")
            && b.get(2)
                .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
        {
            self.at += 2;
        }
        while self
            .peek()
            .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'+' | b'-' | b'.'))
        {
            self.at += 1;
        }
        &self.text[from..self.at]
    }

    fn try_field_key(&mut self) -> Option<String> {
        let saved = self.at;
        let word = self.scan_word();
        if !word.is_empty() {
            let name = word.to_string();
            if self.skip_trivia().is_some() && self.peek() == Some(b':') {
                self.at += 1;
                return Some(name);
            }
        }
        self.at = saved;
        None
    }

    fn parse_value(&mut self, depth: usize) -> Option<RonNode> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.skip_trivia()?;
        let start = self.at;

        if self.scan_literal().ok()? {
            return Some(RonNode {
                start,
                end: self.at,
                group: None,
            });
        }

        let word = self.scan_word();
        let word_end = self.at;
        if !word.is_empty() {
            self.skip_trivia()?;
            if self.peek() != Some(b'(') {
                self.at = word_end;
                return Some(RonNode {
                    start,
                    end: word_end,
                    group: None,
                });
            }
        }

        let open = self.peek()?;
        let close = match open {
            b'(' => b')',
            b'[' => b']',
            b'{' => b'}',
            _ => return None,
        };
        let open_pos = self.at;
        self.at += 1;
        let mut items = Vec::new();
        loop {
            self.skip_trivia()?;
            if self.peek()? == close {
                let close_pos = self.at;
                self.at += 1;
                return Some(RonNode {
                    start,
                    end: self.at,
                    group: Some(RonGroup {
                        open_pos,
                        close_pos,
                        items,
                    }),
                });
            }
            let key_start = self.at;
            let key = match open {
                b'(' => self.try_field_key(),
                b'{' => {
                    let k = self.parse_value(depth + 1)?;
                    self.skip_trivia()?;
                    if self.peek()? != b':' {
                        return None;
                    }
                    self.at += 1;
                    Some(self.text[k.start..k.end].to_string())
                }
                _ => None,
            };
            let val = self.parse_value(depth + 1)?;
            self.skip_trivia()?;
            let comma_pos = match self.peek()? {
                b',' => {
                    let pos = self.at;
                    self.at += 1;
                    Some(pos)
                }
                b if b == close => None,
                _ => return None,
            };
            items.push(RonItem {
                key,
                key_start,
                val,
                comma_pos,
            });
        }
    }
}

fn find_part_group<'a>(text: &'a str, root: &'a RonNode, part_name: &str) -> Option<&'a RonGroup> {
    let root_group = root.group.as_ref()?;
    let parts_item = root_group
        .items
        .iter()
        .find(|i| i.key.as_deref() == Some("parts"))?;
    let parts_list = parts_item.val.group.as_ref()?;
    for item in &parts_list.items {
        let Some(g) = item.val.group.as_ref() else {
            continue;
        };
        let Some(name_item) = g.items.iter().find(|f| f.key.as_deref() == Some("name")) else {
            continue;
        };
        let raw_name = &text[name_item.val.start..name_item.val.end];
        if let Ok(parsed) = ron::from_str::<String>(raw_name)
            && parsed == part_name
        {
            return Some(g);
        }
    }
    None
}

fn edit_field_in_part(
    text: &str,
    part_name: &str,
    field: &str,
    new_val: Option<&str>,
) -> Result<String, ArtError> {
    let mut lexer = RonLexer::new(text);
    lexer
        .skip_headers()
        .ok_or_else(|| ArtError::Edit("failed to scan RON header".into()))?;
    let root = lexer
        .parse_value(0)
        .ok_or_else(|| ArtError::Edit("failed to scan RON structure".into()))?;
    let group = find_part_group(text, &root, part_name)
        .ok_or_else(|| ArtError::Edit(format!("part `{part_name}` tuple not found in RON")))?;

    if let Some((idx, item)) = group
        .items
        .iter()
        .enumerate()
        .find(|(_, i)| i.key.as_deref() == Some(field))
    {
        match new_val {
            Some(val) => {
                // Replace only the value span; surrounding comments stay untouched.
                let mut out = String::with_capacity(text.len() + val.len());
                out.push_str(&text[..item.val.start]);
                out.push_str(val);
                out.push_str(&text[item.val.end..]);
                Ok(out)
            }
            None => Ok(remove_item(text, group, idx)),
        }
    } else if let Some(val) = new_val {
        Ok(insert_field(text, group, field, val))
    } else {
        Ok(text.to_string())
    }
}

fn remove_item(text: &str, group: &RonGroup, idx: usize) -> String {
    let item = &group.items[idx];
    let after_item = item.comma_pos.map_or(item.val.end, |c| c + 1);

    // Check if the item occupies its own line with no other tokens/comments on it.
    let line_start = text[..item.key_start].rfind('\n').map_or(0, |i| i + 1);
    let prefix_ws = text[line_start..item.key_start]
        .bytes()
        .all(|b| matches!(b, b' ' | b'\t'));
    let rest_after = &text[after_item..];
    let nl_rel = rest_after.find('\n');
    let line_tail = match nl_rel {
        Some(n) => &rest_after[..n],
        None => rest_after,
    };
    let suffix_ws = line_tail.bytes().all(|b| matches!(b, b' ' | b'\t' | b'\r'));

    if prefix_ws && suffix_ws {
        let cut_end = match nl_rel {
            Some(n) => after_item + n + 1,
            None => text.len(),
        };
        let mut out = String::with_capacity(text.len());
        out.push_str(&text[..line_start]);
        out.push_str(&text[cut_end..]);
        return out;
    }

    // Inline removal.
    if let Some(c) = item.comma_pos {
        let mut cut_end = c + 1;
        while text
            .as_bytes()
            .get(cut_end)
            .is_some_and(|b| matches!(b, b' ' | b'\t'))
        {
            cut_end += 1;
        }
        let mut out = String::with_capacity(text.len());
        out.push_str(&text[..item.key_start]);
        out.push_str(&text[cut_end..]);
        out
    } else if idx > 0
        && let Some(prev_comma) = group.items[idx - 1].comma_pos
    {
        let mut out = String::with_capacity(text.len());
        out.push_str(&text[..prev_comma]);
        out.push_str(&text[item.val.end..]);
        out
    } else {
        let mut out = String::with_capacity(text.len());
        out.push_str(&text[..item.key_start]);
        out.push_str(&text[item.val.end..]);
        out
    }
}

fn insert_field(text: &str, group: &RonGroup, field: &str, val: &str) -> String {
    let multiline = text[group.open_pos..group.close_pos].contains('\n');
    let Some(last) = group.items.last() else {
        let mut out = String::with_capacity(text.len() + field.len() + val.len() + 4);
        out.push_str(&text[..group.open_pos + 1]);
        out.push_str(field);
        out.push_str(": ");
        out.push_str(val);
        out.push_str(&text[group.open_pos + 1..]);
        return out;
    };

    if !multiline {
        let mut out = String::with_capacity(text.len() + field.len() + val.len() + 8);
        if let Some(c) = last.comma_pos {
            out.push_str(&text[..c + 1]);
            out.push(' ');
            out.push_str(field);
            out.push_str(": ");
            out.push_str(val);
            out.push(',');
            out.push_str(&text[c + 1..]);
        } else {
            out.push_str(&text[..last.val.end]);
            out.push_str(", ");
            out.push_str(field);
            out.push_str(": ");
            out.push_str(val);
            out.push_str(&text[last.val.end..]);
        }
        return out;
    }

    // Multiline tuple: pick indentation of an existing field on its own line,
    // else the opening paren's indent + 4 spaces.
    let indent = group
        .items
        .iter()
        .rev()
        .find_map(|i| {
            let ls = text[..i.key_start].rfind('\n').map_or(0, |p| p + 1);
            let pre = &text[ls..i.key_start];
            pre.bytes()
                .all(|b| matches!(b, b' ' | b'\t'))
                .then(|| pre.to_string())
        })
        .unwrap_or_else(|| {
            let ls = text[..group.open_pos].rfind('\n').map_or(0, |p| p + 1);
            let base: String = text[ls..group.open_pos]
                .chars()
                .take_while(|c| *c == ' ' || *c == '\t')
                .collect();
            format!("{base}    ")
        });

    let after_last = last.comma_pos.map_or(last.val.end, |c| c + 1);
    let tail_to_close = &text[after_last..group.close_pos];
    if let Some(nl) = tail_to_close.find('\n') {
        let insert_at = after_last + nl + 1;
        let mut out =
            String::with_capacity(text.len() + indent.len() + field.len() + val.len() + 8);
        if last.comma_pos.is_some() {
            out.push_str(&text[..insert_at]);
        } else {
            out.push_str(&text[..last.val.end]);
            out.push(',');
            out.push_str(&text[last.val.end..insert_at]);
        }
        out.push_str(&indent);
        out.push_str(field);
        out.push_str(": ");
        out.push_str(val);
        out.push_str(",\n");
        out.push_str(&text[insert_at..]);
        out
    } else {
        // Last item and closing `)` share a line.
        let mut out = String::with_capacity(text.len() + field.len() + val.len() + 8);
        if let Some(c) = last.comma_pos {
            out.push_str(&text[..c + 1]);
            out.push(' ');
            out.push_str(field);
            out.push_str(": ");
            out.push_str(val);
            out.push(',');
            out.push_str(&text[c + 1..]);
        } else {
            out.push_str(&text[..last.val.end]);
            out.push_str(", ");
            out.push_str(field);
            out.push_str(": ");
            out.push_str(val);
            out.push_str(&text[last.val.end..]);
        }
        out
    }
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE_PLAN: &str = r###"// Top-of-file comment
(
    model: "models/lamplighter",
    brief: "A lamplighter; the camera gets to half a metre in dialogue",
    sheet: "art/lamplighter/sheet.png",
    targets: {
        "pc": (triangles: 12000, joints: 90),
        "n64": (triangles: 500, joints: 12),
    },
    parts: [
        // Head part — keep this comment!
        (
            name: "head",
            refs: ["art/lamplighter/ref/head.png"],
            triangles: 2600,
            borders: { "neck": 16 },
            gates: [Topology, Silhouette],
            /* Nested /* block comment with state: Todo and ) */ */
            state: Approved, // inline comment on state
            approval: (by: "vitor", at: "2026-12-30", fingerprint: "0123456789abcdef0123456789abcdef"),
        ),
        (
            name: "torso",
            refs: [r#"literal with "quotes", ) and state: Todo"#],
            triangles: 3200,
            borders: { "neck": 16, "wrist": 12 },
            gates: [Inspect],
            state: Todo,
        ),
        (name: "hand", mirrored: true, triangles: 900, borders: { "wrist": 12 }, needs: ["torso"], state: Review),
    ],
    origin: Original,
)
"###;

    #[test]
    fn parses_valid_plan_with_bare_optionals_and_round_trips() {
        let plan = ArtPlan::parse(SAMPLE_PLAN, Path::new("plan.ron")).unwrap();
        plan.validate().unwrap();
        assert_eq!(plan.model, "models/lamplighter");
        assert_eq!(plan.sheet.as_deref(), Some("art/lamplighter/sheet.png"));
        assert_eq!(plan.parts.len(), 3);
        assert_eq!(plan.parts[0].state, PartState::Approved);
        assert_eq!(plan.parts[1].triangles, Some(3200));
        assert!(plan.parts[2].mirrored);
        assert_eq!(plan.origin, Origin::Original);

        // Round-trip through serde (proves bare_ser matches bare).
        let ser = ron::ser::to_string(&plan).unwrap();
        let back = ArtPlan::parse(&ser, Path::new("roundtrip.ron")).unwrap();
        assert_eq!(back, plan);
    }

    #[test]
    fn unknown_field_and_syntax_error_report_file_line_and_column() {
        let bad = "(\n    model: \"m\",\n    brief: \"b\",\n    bogus: 1,\n    parts: [],\n)\n";
        let err = ArtPlan::parse(bad, Path::new("art/x/plan.ron")).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("art/x/plan.ron:4:"), "{msg}");

        let syntax = "(\n    model: \"m\",\n    brief: \"b\",\n    parts: [\n        (name: \"a\" state: Todo),\n    ],\n)\n";
        let err = ArtPlan::parse(syntax, Path::new("art/x/plan.ron")).unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("art/x/plan.ron:5:"), "{msg}");
    }

    #[test]
    fn validate_catches_every_contract_violation() {
        let bad = r#"(
            model: "models/bad",
            brief: "broken plan",
            targets: { "dreamcast": (triangles: 1000, joints: 10) },
            parts: [
                (name: "a", borders: { "neck": 16 }, needs: ["b", "ghost"], state: Approved),
                (name: "b", borders: { "neck": 12 }, needs: ["a"], state: Todo),
                (name: "a", state: Todo),
            ],
            origin: Downloaded(author: "X", source: "https://example.com", license: "CC0-1.0"),
        )"#;
        let plan = ArtPlan::parse(bad, Path::new("bad.ron")).unwrap();
        let errs = plan.validate().unwrap_err();
        let joined = errs.join("\n");
        assert!(
            joined.contains("unknown target platform `dreamcast`"),
            "{joined}"
        );
        assert!(joined.contains("duplicate part name `a`"), "{joined}");
        assert!(joined.contains("unknown part `ghost`"), "{joined}");
        assert!(joined.contains("border `neck` count mismatch"), "{joined}");
        assert!(joined.contains("cycle in `needs`"), "{joined}");
        assert!(
            joined.contains("Approved without an `approval` record"),
            "{joined}"
        );
    }

    #[test]
    fn fingerprint_ignores_key_order_and_whitespace_but_detects_moved_vertex() {
        let a = r#"{"counts":{"triangles":12,"quads":6},"faces":[[0,1,2,3]],"vertices":[[0.0,0.0,0.0],[1.0,0.0,0.0]]}"#;
        let b = "{\n  \"vertices\": [ [0.0, 0.0, 0.0], [1.0, 0.0, 0.0] ],\n  \"faces\": [[0, 1, 2, 3]],\n  \"counts\": {\n    \"quads\": 6,\n    \"triangles\": 12\n  }\n}\n";
        let c = r#"{"counts":{"triangles":12,"quads":6},"faces":[[0,1,2,3]],"vertices":[[0.00001,0.0,0.0],[1.0,0.0,0.0]]}"#;

        let fp_a = fingerprint_json_str(a).unwrap();
        let fp_b = fingerprint_json_str(b).unwrap();
        let fp_c = fingerprint_json_str(c).unwrap();
        assert_eq!(fp_a, fp_b);
        assert_eq!(fp_a.len(), 32);
        assert_ne!(fp_a, fp_c);
    }

    #[test]
    fn surgical_edit_preserves_comments_strings_and_other_parts_byte_for_byte() {
        let tricky = r###"// header comment
(
    model: "models/tricky",
    brief: "a string with state: Todo, ), /* not a comment */ and 'x'",
    parts: [
        // part one: untouched
        (
            name: "alpha",
            refs: [r##"raw string with "state: Todo", ) and /*"##],
            /* outer /* inner with state: Todo and ) */ still comment */
            state: Todo, // keep alpha comment
        ),
        // part two: edited
        (
            name: "beta",
            refs: ["ok"],
            state: Todo, // keep beta inline comment
        ),
        (name: "gamma", state: Approved, approval: (by: "vitor", at: "2026-12-30", fingerprint: "aaaa")),
    ],
    origin: Original,
)
"###;
        let edited = edit_parts_in_text(
            tricky,
            Path::new("tricky.ron"),
            &[(
                "beta",
                PartEdit {
                    state: PartState::Approved,
                    approval: Some(Some(Approval {
                        by: "vitor".into(),
                        at: "2026-12-30".into(),
                        fingerprint: "deadbeef".into(),
                        reason: Some("looks right".into()),
                    })),
                    note: None,
                },
            )],
        )
        .unwrap();

        // Everything before `beta` and everything after `beta` is byte-for-byte identical.
        let beta_pos = tricky.find("// part two: edited").unwrap();
        let gamma_pos_orig = tricky.find("(name: \"gamma\"").unwrap();
        let gamma_pos_new = edited.find("(name: \"gamma\"").unwrap();
        assert_eq!(&edited[..beta_pos], &tricky[..beta_pos]);
        assert_eq!(&edited[gamma_pos_new..], &tricky[gamma_pos_orig..]);
        assert!(edited.contains("state: Approved, // keep beta inline comment"));
        assert!(edited.contains("reason: \"looks right\""));

        // Inline removal on gamma also preserves alpha and beta byte-for-byte.
        let reopened = edit_parts_in_text(
            &edited,
            Path::new("tricky.ron"),
            &[(
                "gamma",
                PartEdit {
                    state: PartState::Todo,
                    approval: Some(None),
                    note: None,
                },
            )],
        )
        .unwrap();
        assert_eq!(&reopened[..gamma_pos_new], &edited[..gamma_pos_new]);
        assert!(reopened.contains("(name: \"gamma\", state: Todo),"));
    }

    #[test]
    fn concurrent_change_on_disk_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("plan.ron");
        std::fs::write(&p, SAMPLE_PLAN).unwrap();
        let loaded = ArtPlan::load(&p).unwrap();

        // Simulate another writer modifying the file after we read it.
        let mutated = SAMPLE_PLAN.replace("// Top-of-file comment", "// Someone else edited this");
        std::fs::write(&p, &mutated).unwrap();

        let err = save_edits_atomic(
            &loaded,
            &[(
                "torso",
                PartEdit {
                    state: PartState::Review,
                    approval: None,
                    note: Some(Some("ready".into())),
                },
            )],
        )
        .unwrap_err();
        assert!(matches!(err, ArtError::ConcurrentChange { .. }), "{err}");
        // File still holds the other writer's content.
        assert_eq!(std::fs::read_to_string(&p).unwrap(), mutated);
    }
}
