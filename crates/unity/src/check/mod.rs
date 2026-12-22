//! The validator (§12.2): eleven groups of checks, run in order. The first
//! group with an error ends the run, since later groups rely on what the
//! earlier ones proved (references on ids, meshes on binaries).

mod data;
mod schema;
mod structure;
mod text;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::export::Export;
use crate::json::{self, Value, n, obj, s};

/// The groups, in the order they run.
pub const GROUPS: [&str; 11] = [
    "manifest",
    "text",
    "ids",
    "transforms",
    "references",
    "prefabs",
    "binaries",
    "meshes",
    "animation",
    "media",
    "determinism",
];

/// One finding.
#[derive(Clone, Debug, PartialEq)]
pub struct Issue {
    /// One of [`GROUPS`].
    pub group: &'static str,
    /// The failure's name (`"dangling_reference"`, `"hash_mismatch"`…).
    pub code: &'static str,
    /// The file, relative to the export.
    pub file: String,
    /// The id, or the place inside the file; empty for the whole file.
    pub at: String,
    pub message: String,
}

impl Issue {
    fn line(&self) -> String {
        let place = if self.at.is_empty() {
            self.file.clone()
        } else {
            format!("{}#{}", self.file, self.at)
        };
        format!(
            "[{}] {}: {}: {}",
            self.group, self.code, place, self.message
        )
    }

    fn json(&self) -> Value {
        obj([
            ("at", s(&self.at)),
            ("code", s(self.code)),
            ("file", s(&self.file)),
            ("group", s(self.group)),
            ("message", s(&self.message)),
        ])
    }
}

/// What to check beyond the export itself.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// A second export of the same project: every file must be the same
    /// bytes (group 11).
    pub against: Option<PathBuf>,
}

/// What an export holds, counted.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Summary {
    pub exporter_version: String,
    pub unity_version: String,
    pub product_name: String,
    pub scenes: usize,
    /// Asset documents by kind (`"models"`, `"prefabs"`…).
    pub documents: BTreeMap<String, usize>,
    pub external: usize,
    pub objects: usize,
    pub components: usize,
    pub components_by_kind: BTreeMap<String, usize>,
    /// By C# full name.
    pub components_by_type: BTreeMap<String, usize>,
    pub prefab_instances: usize,
    pub modifications: usize,
    /// Mesh entries; several can share one binary.
    pub meshes: usize,
    pub skinned_meshes: usize,
    pub submeshes: usize,
    pub vertices: u64,
    pub indices: u64,
    pub materials: usize,
    pub textures: usize,
    pub sprites: usize,
    pub clips: usize,
    pub clip_samples: usize,
    pub sampled_frames: u64,
    pub controllers: usize,
    pub audio: usize,
    pub scriptable_objects: usize,
    /// References by form: `"local"`, `"asset"`, `"external"`, `"missing"`.
    pub references: BTreeMap<String, usize>,
    pub bins: usize,
    pub bin_bytes: u64,
    pub files: usize,
    pub bytes: u64,
    /// The manifest's diagnostics by severity.
    pub diagnostics: BTreeMap<String, usize>,
}

/// The result of [`check`].
#[derive(Clone, Debug)]
pub struct Report {
    pub dir: PathBuf,
    /// The groups that ran and had no error.
    pub passed: Vec<&'static str>,
    /// The group that ended the run.
    pub failed: Option<&'static str>,
    pub errors: Vec<Issue>,
    pub warnings: Vec<Issue>,
    /// Present once the text of every file parsed.
    pub summary: Option<Summary>,
}

impl Report {
    pub fn ok(&self) -> bool {
        self.failed.is_none()
    }

    /// True when an error has this code.
    pub fn has(&self, code: &str) -> bool {
        self.errors.iter().any(|e| e.code == code)
    }

    /// The report for people.
    pub fn text(&self) -> String {
        let mut out = format!("unity export: {}\n", self.dir.display());
        if let Some(sum) = &self.summary {
            let map = |m: &BTreeMap<String, usize>| {
                m.iter()
                    .map(|(k, v)| format!("{k} {v}"))
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            out += &format!(
                "  exporter {}, Unity {}, product {:?}\n",
                sum.exporter_version, sum.unity_version, sum.product_name
            );
            out += &format!(
                "  documents: scenes {}, {}; external {}\n",
                sum.scenes,
                map(&sum.documents),
                sum.external
            );
            out += &format!(
                "  objects: {} ({} prefab instances, {} modifications)\n",
                sum.objects, sum.prefab_instances, sum.modifications
            );
            out += &format!(
                "  components: {} ({})\n",
                sum.components,
                map(&sum.components_by_kind)
            );
            for (ty, count) in &sum.components_by_type {
                out += &format!("    {count:>6}  {ty}\n");
            }
            out += &format!(
                "  meshes: {} ({} skinned, {} submeshes), {} vertices, {} indices\n",
                sum.meshes, sum.skinned_meshes, sum.submeshes, sum.vertices, sum.indices
            );
            out += &format!(
                "  clips: {} ({} samples, {} sampled frames); controllers: {}\n",
                sum.clips, sum.clip_samples, sum.sampled_frames, sum.controllers
            );
            out += &format!(
                "  materials: {}; textures: {}; sprites: {}; audio: {}; scriptable objects: {}\n",
                sum.materials, sum.textures, sum.sprites, sum.audio, sum.scriptable_objects
            );
            out += &format!("  references: {}\n", map(&sum.references));
            out += &format!(
                "  bytes: {} in {} files ({} in {} binaries)\n",
                sum.bytes, sum.files, sum.bin_bytes, sum.bins
            );
            if !sum.diagnostics.is_empty() {
                out += &format!("  diagnostics: {}\n", map(&sum.diagnostics));
            }
        }
        if !self.passed.is_empty() {
            out += &format!("checked: {}\n", self.passed.join(", "));
        }
        if !self.warnings.is_empty() {
            // A real scene has thousands of scaled objects: one line a code.
            let mut by_code: BTreeMap<&str, Vec<&Issue>> = BTreeMap::new();
            for w in &self.warnings {
                by_code.entry(w.code).or_default().push(w);
            }
            out += &format!("warnings: {}\n", self.warnings.len());
            for (code, list) in by_code {
                out += &format!("  {code} x {}\n", list.len());
                for w in list.iter().take(3) {
                    out += &format!("    {}\n", w.line());
                }
                if list.len() > 3 {
                    out += &format!("    ... and {} more (--json lists them)\n", list.len() - 3);
                }
            }
        }
        match self.failed {
            None => out += "ok\n",
            Some(group) => {
                out += &format!(
                    "FAILED in group `{group}`: {} error(s)\n",
                    self.errors.len()
                );
                for e in self.errors.iter().take(50) {
                    out += &format!("  {}\n", e.line());
                }
                if self.errors.len() > 50 {
                    out += &format!("  ... and {} more\n", self.errors.len() - 50);
                }
            }
        }
        out
    }

    /// The report as canonical JSON, for `--json`.
    pub fn json(&self) -> String {
        let count_map =
            |m: &BTreeMap<String, usize>| obj(m.iter().map(|(k, v)| (k.clone(), n(*v as u64))));
        let summary = match &self.summary {
            None => Value::Null,
            Some(sum) => obj([
                ("audio", n(sum.audio as u64)),
                ("bin_bytes", n(sum.bin_bytes)),
                ("bins", n(sum.bins as u64)),
                ("bytes", n(sum.bytes)),
                ("clip_samples", n(sum.clip_samples as u64)),
                ("clips", n(sum.clips as u64)),
                ("components", n(sum.components as u64)),
                ("components_by_kind", count_map(&sum.components_by_kind)),
                ("components_by_type", count_map(&sum.components_by_type)),
                ("controllers", n(sum.controllers as u64)),
                ("diagnostics", count_map(&sum.diagnostics)),
                ("documents", count_map(&sum.documents)),
                ("exporter_version", s(&sum.exporter_version)),
                ("external", n(sum.external as u64)),
                ("files", n(sum.files as u64)),
                ("indices", n(sum.indices)),
                ("materials", n(sum.materials as u64)),
                ("meshes", n(sum.meshes as u64)),
                ("modifications", n(sum.modifications as u64)),
                ("objects", n(sum.objects as u64)),
                ("prefab_instances", n(sum.prefab_instances as u64)),
                ("product_name", s(&sum.product_name)),
                ("references", count_map(&sum.references)),
                ("sampled_frames", n(sum.sampled_frames)),
                ("scenes", n(sum.scenes as u64)),
                ("scriptable_objects", n(sum.scriptable_objects as u64)),
                ("skinned_meshes", n(sum.skinned_meshes as u64)),
                ("sprites", n(sum.sprites as u64)),
                ("submeshes", n(sum.submeshes as u64)),
                ("textures", n(sum.textures as u64)),
                ("unity_version", s(&sum.unity_version)),
                ("vertices", n(sum.vertices)),
            ]),
        };
        let report = obj([
            ("dir", s(self.dir.display().to_string())),
            (
                "errors",
                Value::Arr(self.errors.iter().map(Issue::json).collect()),
            ),
            ("failed", self.failed.map_or(Value::Null, s)),
            ("ok", Value::Bool(self.ok())),
            (
                "passed",
                Value::Arr(self.passed.iter().map(|g| s(*g)).collect()),
            ),
            ("summary", summary),
            (
                "warnings",
                Value::Arr(self.warnings.iter().map(Issue::json).collect()),
            ),
        ]);
        json::to_canonical(&report)
    }
}

/// The issues of a run, collected group by group.
#[derive(Default)]
struct Cx {
    group: &'static str,
    errors: Vec<Issue>,
    warnings: Vec<Issue>,
}

impl Cx {
    fn err(&mut self, code: &'static str, file: &str, at: &str, message: impl Into<String>) {
        self.errors.push(Issue {
            group: self.group,
            code,
            file: file.to_string(),
            at: at.to_string(),
            message: message.into(),
        });
    }

    fn warn(&mut self, code: &'static str, file: &str, at: &str, message: impl Into<String>) {
        self.warnings.push(Issue {
            group: self.group,
            code,
            file: file.to_string(),
            at: at.to_string(),
            message: message.into(),
        });
    }
}

/// Validates the export in `dir`.
pub fn check(dir: &Path, options: &Options) -> Report {
    let mut cx = Cx::default();
    let mut report = Report {
        dir: dir.to_path_buf(),
        passed: Vec::new(),
        failed: None,
        errors: Vec::new(),
        warnings: Vec::new(),
        summary: None,
    };

    // Each step returns false when its group found errors.
    let mut export: Option<Export> = None;
    let mut loaded: Option<text::Loaded> = None;
    for group in GROUPS {
        cx.group = group;
        match group {
            "manifest" => loaded = text::manifest(&mut cx, dir),
            "text" => {
                if let Some(l) = loaded.take() {
                    export = text::text(&mut cx, dir, l);
                    if let Some(e) = &export {
                        report.summary = Some(data::summary(e));
                    }
                }
            }
            "determinism" => {
                let Some(other) = &options.against else {
                    continue;
                };
                data::determinism(&mut cx, dir, other);
            }
            _ => {
                let Some(e) = &export else { break };
                match group {
                    "ids" => structure::ids(&mut cx, e),
                    "transforms" => structure::transforms(&mut cx, e),
                    "references" => {
                        let counts = structure::references(&mut cx, e);
                        if let Some(sum) = &mut report.summary {
                            sum.references = counts;
                        }
                    }
                    "prefabs" => structure::prefabs(&mut cx, e),
                    "binaries" => data::binaries(&mut cx, e),
                    "meshes" => data::meshes(&mut cx, e),
                    "animation" => data::animation(&mut cx, e),
                    _ => data::media(&mut cx, e),
                }
            }
        }
        if !cx.errors.is_empty() {
            report.failed = Some(group);
            break;
        }
        report.passed.push(group);
    }
    report.errors = cx.errors;
    report.warnings = cx.warnings;
    report
}
