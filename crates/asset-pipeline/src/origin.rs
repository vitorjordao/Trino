//! Asset origin, license policy, and credits (issue #403).
//!
//! Every asset entry in `assets/manifest.toml` may carry an `origin` table
//! recording where the asset came from (`original`, `generated`, or
//! `downloaded`), its author, source, SPDX license, and — for generated
//! assets — the tool, date, plan, prompt, and input references.
//!
//! `origin` is read by tools only (`assets check`, `assets credits`,
//! `package pc`): it never affects baked bytes and [`OriginField`]'s `Debug`
//! representation is constant so the bake record (`crate::record`) never
//! rebuilds an asset when only its `origin` changes.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::ops::Deref;
use std::path::Path;

use serde::de::{self, MapAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};

use crate::manifest::{Manifest, Platform};

/// Default allowed SPDX licenses when `[assets] licenses` is omitted from
/// `assets/manifest.toml`. Violations against this default only warn; declaring
/// `[assets] licenses = [...]` turns violations into errors.
pub const DEFAULT_LICENSES: &[&str] = &[
    "CC0-1.0",
    "CC-BY-4.0",
    "CC-BY-3.0",
    "MIT",
    "Apache-2.0",
    "OFL-1.1",
    "Zlib",
    "0BSD",
    "Unlicense",
];

/// `[assets]` in `assets/manifest.toml`: project-wide asset policy.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetsPolicy {
    /// Allowed SPDX license identifiers for outside (`downloaded` /
    /// `generated`) assets.
    #[serde(default)]
    pub licenses: Option<Vec<String>>,
}

/// How an asset came to exist in the project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum OriginKind {
    Original,
    Generated,
    Downloaded,
}

impl OriginKind {
    pub fn as_str(self) -> &'static str {
        match self {
            OriginKind::Original => "original",
            OriginKind::Generated => "generated",
            OriginKind::Downloaded => "downloaded",
        }
    }

    /// Whether the asset came from outside (a download or a generator) and
    /// therefore belongs in credits and license checks.
    pub fn is_outside(self) -> bool {
        matches!(self, OriginKind::Downloaded | OriginKind::Generated)
    }
}

/// One input image or reference fed to a generator, with its own origin text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum OriginInput {
    Text(String),
    Detail(OriginInputDetail),
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OriginInputDetail {
    #[serde(default)]
    pub file: Option<String>,
    pub origin: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    #[serde(default)]
    pub license: Option<String>,
}

impl OriginInput {
    pub fn summary(&self) -> String {
        match self {
            OriginInput::Text(s) => s.clone(),
            OriginInput::Detail(d) => {
                let mut parts = Vec::new();
                if let Some(f) = &d.file {
                    parts.push(f.clone());
                }
                parts.push(d.origin.clone());
                if let Some(a) = &d.author {
                    parts.push(format!("by {a}"));
                }
                if let Some(l) = &d.license {
                    parts.push(format!("({l})"));
                }
                if let Some(s) = &d.source {
                    parts.push(s.clone());
                }
                parts.join(" — ")
            }
        }
    }
}

impl<'de> Deserialize<'de> for OriginInput {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct InputVisitor;
        impl<'de> Visitor<'de> for InputVisitor {
            type Value = OriginInput;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a string describing the input's origin, or a table { origin = ... }")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                Ok(OriginInput::Text(v.to_string()))
            }

            fn visit_string<E: de::Error>(self, v: String) -> Result<Self::Value, E> {
                Ok(OriginInput::Text(v))
            }

            fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
                let d = OriginInputDetail::deserialize(de::value::MapAccessDeserializer::new(map))?;
                Ok(OriginInput::Detail(d))
            }
        }
        deserializer.deserialize_any(InputVisitor)
    }
}

/// `[<section>.<name>.origin]` in `assets/manifest.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct OriginDecl {
    pub kind: OriginKind,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub source: Option<String>,
    /// SPDX license identifier (e.g. `CC0-1.0`, `CC-BY-4.0`, `Apache-2.0`).
    #[serde(default)]
    pub license: Option<String>,
    /// Generator tool name/version (for `kind = "generated"`).
    #[serde(default)]
    pub tool: Option<String>,
    /// Date of generation (ISO-8601 `YYYY-MM-DD`, for `kind = "generated"`).
    #[serde(default)]
    pub date: Option<String>,
    /// Plan/tier terms in effect that day (e.g. `"free"` or `"paid"`).
    #[serde(default)]
    pub plan: Option<String>,
    /// Prompt given to the generator.
    #[serde(default)]
    pub prompt: Option<String>,
    /// Input images/references fed to the generator, each with its own origin.
    #[serde(default)]
    pub inputs: Vec<OriginInput>,
}

/// Wrapper around `Option<OriginDecl>` on manifest asset declarations.
///
/// - `Debug` always formats identically (`Origin(..)`) so `crate::record`
///   never invalidates a cached bake unit when only `origin` changes.
/// - Parse errors (including unknown keys) are held until `Manifest::parse`
///   attaches the asset's logical name to the error message.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct OriginField {
    value: Option<OriginDecl>,
    parse_error: Option<String>,
}

impl OriginField {
    pub fn as_ref(&self) -> Option<&OriginDecl> {
        self.value.as_ref()
    }

    pub fn is_some(&self) -> bool {
        self.value.is_some()
    }

    pub fn is_none(&self) -> bool {
        self.value.is_none()
    }

    /// Surface any deferred parse error for this asset's `origin` table.
    pub(crate) fn check_parsed(&self) -> Result<(), &str> {
        match &self.parse_error {
            Some(e) => Err(e.as_str()),
            None => Ok(()),
        }
    }
}

impl Deref for OriginField {
    type Target = Option<OriginDecl>;

    fn deref(&self) -> &Self::Target {
        &self.value
    }
}

impl fmt::Debug for OriginField {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Origin(..)")
    }
}

impl<'de> Deserialize<'de> for OriginField {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = toml::Value::deserialize(deserializer)?;
        match raw.try_into::<OriginDecl>() {
            Ok(decl) => Ok(OriginField {
                value: Some(decl),
                parse_error: None,
            }),
            Err(e) => Ok(OriginField {
                value: None,
                parse_error: Some(e.message().to_string()),
            }),
        }
    }
}

/// One declared asset of a manifest together with its `origin` metadata.
pub struct AssetEntry<'a> {
    pub logical: String,
    pub section: &'static str,
    pub file: &'a str,
    pub origin: Option<&'a OriginDecl>,
}

/// Every declared asset with its raw `origin` field: section, name, file.
fn declared(m: &Manifest) -> Vec<(&'static str, &str, &str, &OriginField)> {
    let mut out: Vec<(&'static str, &str, &str, &OriginField)> = Vec::new();
    // The sections have different value types, all with `file` and `origin`.
    macro_rules! walk {
        ($($section:ident),*) => {$(
            out.extend(m.$section.iter().map(|(name, d)| {
                (stringify!($section), name.as_str(), d.file.as_str(), &d.origin)
            }));
        )*};
    }
    walk!(
        blobs, fonts, luts, models, music, particles, scenes, sounds, sprites, tuning
    );
    out.extend(
        m.palettes
            .iter()
            .map(|(name, d)| ("palettes", name.as_str(), d.file.as_str(), &d.origin)),
    );
    out
}

/// Every asset declared in `manifest` in deterministic logical-path order,
/// skipping synthesized per-language font atlases (`fonts/<name>@<lang>`).
pub fn manifest_assets(manifest: &Manifest) -> Vec<AssetEntry<'_>> {
    let synth_atlases: BTreeSet<&str> = manifest
        .i18n
        .iter()
        .flat_map(|i| &i.resolved.atlases)
        .map(|(_, _, atlas)| atlas.as_str())
        .collect();
    let mut out: Vec<AssetEntry<'_>> = declared(manifest)
        .into_iter()
        .map(|(section, name, file, origin)| AssetEntry {
            logical: format!("{section}/{name}"),
            section,
            file,
            origin: origin.as_ref(),
        })
        .filter(|e| !synth_atlases.contains(e.logical.as_str()))
        .collect();
    out.sort_by(|a, b| a.logical.cmp(&b.logical));
    out
}

/// Report an `origin` table that did not parse (an unknown key, a wrong
/// kind) with the file and the asset's logical name.
pub(crate) fn validate_parsed(manifest: &Manifest, path: &Path) -> Result<(), String> {
    for (section, name, _, field) in declared(manifest) {
        field
            .check_parsed()
            .map_err(|e| format!("{}: `{section}/{name}`: origin: {e}", path.display()))?;
    }
    Ok(())
}

/// One error or warning from [`check_origins`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OriginIssue {
    pub asset: String,
    pub message: String,
}

/// Result of checking asset origins and license compliance across a project.
#[derive(Debug, Clone, Default, Serialize)]
pub struct OriginCheckReport {
    pub errors: Vec<OriginIssue>,
    pub warnings: Vec<OriginIssue>,
    pub allowed_licenses: Vec<String>,
    /// True when `[assets] licenses` was declared explicitly in the manifest.
    pub explicit_policy: bool,
}

/// Validate `origin` entries and scan unannotated masters for embedded
/// external-origin metadata (glTF generator/copyright/extras, font name
/// tables, PNG text chunks, WAV/Ogg tags).
pub fn check_origins(root: &Path, manifest: &Manifest) -> OriginCheckReport {
    let (allowed, explicit_policy) =
        match manifest.assets.as_ref().and_then(|a| a.licenses.as_ref()) {
            Some(list) => (list.clone(), true),
            None => (
                DEFAULT_LICENSES.iter().map(|s| (*s).to_string()).collect(),
                false,
            ),
        };
    let assets_dir = root.join("assets");
    let mut errors = Vec::new();
    let mut warnings = Vec::new();

    for entry in manifest_assets(manifest) {
        if let Some(origin) = entry.origin {
            if origin.kind.is_outside() {
                let lic = origin
                    .license
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                let src = origin
                    .source
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                if lic.is_none() {
                    errors.push(OriginIssue {
                        asset: entry.logical.clone(),
                        message: format!(
                            "`{}`: {} asset has no `origin.license` (SPDX identifier)",
                            entry.logical,
                            origin.kind.as_str()
                        ),
                    });
                }
                if src.is_none() {
                    errors.push(OriginIssue {
                        asset: entry.logical.clone(),
                        message: format!(
                            "`{}`: {} asset has no `origin.source`",
                            entry.logical,
                            origin.kind.as_str()
                        ),
                    });
                }
                if let Some(lic) = lic
                    && !allowed.iter().any(|a| a == lic)
                {
                    let list = if allowed.is_empty() {
                        "none".to_string()
                    } else {
                        allowed.join(", ")
                    };
                    if explicit_policy {
                        errors.push(OriginIssue {
                            asset: entry.logical.clone(),
                            message: format!(
                                "`{}`: license `{lic}` is not in `[assets] licenses` ({list})",
                                entry.logical
                            ),
                        });
                    } else {
                        warnings.push(OriginIssue {
                            asset: entry.logical.clone(),
                            message: format!(
                                "`{}`: license `{lic}` is not in the default allowed list \
                                 ({list}); set `[assets] licenses = [...]` in assets/manifest.toml \
                                 to enforce a project list",
                                entry.logical
                            ),
                        });
                    }
                }
            }
            continue;
        }

        // No `origin` declared: inspect factual embedded metadata to warn on
        // files that clearly came from outside.
        let path = if entry.section == "scenes" {
            root.join(entry.file)
        } else if entry.section == "palettes" {
            assets_dir.join(entry.file)
        } else {
            match crate::resolve_source(&assets_dir, Platform::Pc, entry.file) {
                Ok(p) => p,
                Err(_) => continue,
            }
        };
        for clue in detect_outside_clues(&path, entry.section) {
            warnings.push(OriginIssue {
                asset: entry.logical.clone(),
                message: format!(
                    "`{}` has no `origin`, and looks like an outside asset ({clue})",
                    entry.logical
                ),
            });
        }
    }

    OriginCheckReport {
        errors,
        warnings,
        allowed_licenses: allowed,
        explicit_policy,
    }
}

/// Known third-party generators, marketplaces, and asset publishers whose
/// mention in embedded metadata strongly indicates an outside asset. Matched
/// as whole words: "tripo" is not in "tripod".
const KNOWN_EXTERNAL_MARKERS: &[&str] = &[
    "sketchfab",
    "meshy",
    "tripo",
    "rodin",
    "hyper3d",
    "lumalabs",
    "luma ai",
    "kaedim",
    "csm.ai",
    "hunyuan",
    "instantmesh",
    "mixamo",
    "kaykit",
    "kenney",
    "poly haven",
    "polyhaven",
    "poly.pizza",
    "quixel",
    "megascans",
    "turbosquid",
    "cgtrader",
    "fab.com",
    "cgaxis",
    "midjourney",
    "dall-e",
    "stable diffusion",
    "comfyui",
    "freesound",
];

fn contains_external_marker(text: &str) -> Option<&'static str> {
    let lower = text.to_ascii_lowercase();
    let word = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
    KNOWN_EXTERNAL_MARKERS.iter().copied().find(|m| {
        lower.match_indices(m).any(|(at, _)| {
            !word(lower[..at].chars().next_back()) && !word(lower[at + m.len()..].chars().next())
        })
    })
}

/// Return factual metadata clues suggesting `path` came from outside.
fn detect_outside_clues(path: &Path, section: &str) -> Vec<String> {
    let mut clues = Vec::new();
    // Sibling license file (e.g. `foo.LICENSE.txt` beside `foo.glb`).
    if let Some(stem) = path.file_stem().and_then(|s| s.to_str())
        && let Some(parent) = path.parent()
    {
        for suffix in [".LICENSE.txt", ".license.txt", ".LICENSE", ".license"] {
            let candidate = parent.join(format!("{stem}{suffix}"));
            if candidate.is_file() {
                clues.push(format!("sibling license file `{stem}{suffix}`"));
                break;
            }
        }
    }

    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    match (section, ext.as_str()) {
        ("models", "glb" | "gltf") => clues.extend(gltf_outside_clues(path)),
        ("fonts", "ttf" | "otf") => clues.extend(font_outside_clues(path)),
        ("sprites" | "luts", "png") => clues.extend(png_outside_clues(path)),
        ("sounds" | "music", "wav") => clues.extend(wav_outside_clues(path)),
        ("sounds" | "music", "ogg") => clues.extend(ogg_outside_clues(path)),
        _ => {}
    }
    clues
}

fn gltf_outside_clues(path: &Path) -> Vec<String> {
    let Ok(bytes) = std::fs::read(path) else {
        return Vec::new();
    };
    let json_bytes: std::borrow::Cow<'_, [u8]> = if bytes.starts_with(b"glTF") {
        let Ok(glb) = gltf::Glb::from_slice(&bytes) else {
            return Vec::new();
        };
        glb.json
    } else {
        std::borrow::Cow::Borrowed(&bytes)
    };
    let Ok(root) = gltf::json::Root::from_slice(&json_bytes) else {
        return Vec::new();
    };

    let mut clues = Vec::new();
    if let Some(c) = root
        .asset
        .copyright
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        clues.push(format!("glTF `asset.copyright` says \"{c}\""));
    }
    if let Some(g) = root
        .asset
        .generator
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let lower = g.to_ascii_lowercase();
        let is_ours_or_blender =
            lower.starts_with("khronos gltf blender") || lower.starts_with("trino");
        if !is_ours_or_blender {
            clues.push(format!("glTF `asset.generator` says \"{g}\""));
        }
    }
    if let Some(raw) = &root.asset.extras {
        let raw_str = raw.get().trim();
        if !raw_str.is_empty() && raw_str != "{}" && raw_str != "null" {
            let lower = raw_str.to_ascii_lowercase();
            let has_attr_key = [
                "\"author\"",
                "\"creator\"",
                "\"license\"",
                "\"source\"",
                "\"credit\"",
                "\"title\"",
                "\"url\"",
            ]
            .iter()
            .any(|k| lower.contains(k));
            if has_attr_key || contains_external_marker(raw_str).is_some() {
                let snippet = truncate(raw_str, 120);
                clues.push(format!("glTF `asset.extras` contains {snippet}"));
            }
        }
    }
    clues
}

/// Read copyright / designer / license entries from an OpenType/TrueType `name`
/// table (platform 3 Windows Unicode BMP, English US 0x0409, or platform 1 Mac
/// Roman English 0).
fn font_outside_clues(path: &Path) -> Vec<String> {
    let Ok(data) = std::fs::read(path) else {
        return Vec::new();
    };
    if data.len() < 12 {
        return Vec::new();
    }
    let num_tables = u16::from_be_bytes([data[4], data[5]]) as usize;
    let mut name_table = None;
    for i in 0..num_tables {
        let off = 12 + i * 16;
        if off + 16 > data.len() {
            break;
        }
        if &data[off..off + 4] == b"name" {
            let t_off =
                u32::from_be_bytes([data[off + 8], data[off + 9], data[off + 10], data[off + 11]])
                    as usize;
            let t_len = u32::from_be_bytes([
                data[off + 12],
                data[off + 13],
                data[off + 14],
                data[off + 15],
            ]) as usize;
            if t_off
                .checked_add(t_len)
                .is_some_and(|end| end <= data.len())
            {
                name_table = Some(&data[t_off..t_off + t_len]);
            }
            break;
        }
    }
    let Some(t) = name_table else {
        return Vec::new();
    };
    if t.len() < 6 {
        return Vec::new();
    }
    let count = u16::from_be_bytes([t[2], t[3]]) as usize;
    let str_off = u16::from_be_bytes([t[4], t[5]]) as usize;
    let mut found: BTreeMap<u16, String> = BTreeMap::new();
    for j in 0..count {
        let r = 6 + j * 12;
        if r + 12 > t.len() {
            break;
        }
        let pid = u16::from_be_bytes([t[r], t[r + 1]]);
        let lid = u16::from_be_bytes([t[r + 4], t[r + 5]]);
        let nid = u16::from_be_bytes([t[r + 6], t[r + 7]]);
        let len = u16::from_be_bytes([t[r + 8], t[r + 9]]) as usize;
        let soff = u16::from_be_bytes([t[r + 10], t[r + 11]]) as usize;
        if !matches!(nid, 0 | 9 | 13) {
            continue;
        }
        let Some(end) = str_off.checked_add(soff).and_then(|s| s.checked_add(len)) else {
            continue;
        };
        if end > t.len() {
            continue;
        }
        let raw = &t[str_off + soff..end];
        let decoded = if pid == 3 && lid == 0x0409 && len % 2 == 0 {
            let units: Vec<u16> = raw
                .as_chunks::<2>()
                .0
                .iter()
                .map(|&c| u16::from_be_bytes(c))
                .collect();
            String::from_utf16_lossy(&units)
        } else if pid == 1 && lid == 0 && !found.contains_key(&nid) {
            String::from_utf8_lossy(raw).into_owned()
        } else {
            continue;
        };
        let trimmed = decoded.trim();
        if !trimmed.is_empty() {
            found.insert(nid, truncate(trimmed, 120));
        }
    }
    let mut clues = Vec::new();
    if let Some(c) = found.get(&0) {
        clues.push(format!("font `copyright` says \"{c}\""));
    } else if let Some(d) = found.get(&9) {
        clues.push(format!("font `designer` says \"{d}\""));
    } else if let Some(l) = found.get(&13) {
        clues.push(format!("font `license` says \"{l}\""));
    }
    clues
}

/// Inspect PNG `tEXt` / `iTXt` chunks for authorship/copyright/external tool metadata.
fn png_outside_clues(path: &Path) -> Vec<String> {
    let Ok(data) = std::fs::read(path) else {
        return Vec::new();
    };
    if !data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Vec::new();
    }
    let mut clues = Vec::new();
    let mut pos = 8;
    while pos + 12 <= data.len() {
        let len =
            u32::from_be_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
        let kind = &data[pos + 4..pos + 8];
        let body_start = pos + 8;
        let Some(body_end) = body_start.checked_add(len) else {
            break;
        };
        if body_end + 4 > data.len() {
            break;
        }
        let body = &data[body_start..body_end];
        if kind == b"tEXt"
            && let Some(nul) = body.iter().position(|&b| b == 0)
        {
            let key = String::from_utf8_lossy(&body[..nul]);
            let val = String::from_utf8_lossy(&body[nul + 1..]).trim().to_string();
            check_png_text(&key, &val, &mut clues);
        } else if kind == b"iTXt"
            && let Some(nul) = body.iter().position(|&b| b == 0)
        {
            let key = String::from_utf8_lossy(&body[..nul]);
            // iTXt: keyword \0 comp_flag comp_method lang \0 translated \0 text
            if nul + 3 <= body.len() && body[nul + 1] == 0 {
                let rest = &body[nul + 3..];
                if let Some(n1) = rest.iter().position(|&b| b == 0)
                    && let Some(n2) = rest[n1 + 1..].iter().position(|&b| b == 0)
                {
                    let val = String::from_utf8_lossy(&rest[n1 + 1 + n2 + 1..])
                        .trim()
                        .to_string();
                    check_png_text(&key, &val, &mut clues);
                }
            }
        }
        pos = body_end + 4;
        if kind == b"IEND" {
            break;
        }
    }
    clues
}

fn check_png_text(key: &str, val: &str, clues: &mut Vec<String>) {
    if val.is_empty() {
        return;
    }
    let k = key.to_ascii_lowercase();
    if matches!(k.as_str(), "author" | "copyright" | "source" | "license")
        || (k == "software" && contains_external_marker(val).is_some())
    {
        clues.push(format!("PNG `{key}` says \"{}\"", truncate(val, 120)));
    }
}

/// Inspect WAV `LIST`/`INFO` chunks (`IART`, `ICOP`, `ISRC`, `ISFT`).
fn wav_outside_clues(path: &Path) -> Vec<String> {
    let Ok(data) = std::fs::read(path) else {
        return Vec::new();
    };
    if data.len() < 12 || &data[0..4] != b"RIFF" || &data[8..12] != b"WAVE" {
        return Vec::new();
    }
    let mut clues = Vec::new();
    let mut pos = 12;
    while pos + 8 <= data.len() {
        let id = &data[pos..pos + 4];
        let size = u32::from_le_bytes([data[pos + 4], data[pos + 5], data[pos + 6], data[pos + 7]])
            as usize;
        let body_start = pos + 8;
        let Some(body_end) = body_start.checked_add(size) else {
            break;
        };
        if body_end > data.len() {
            break;
        }
        if id == b"LIST" && size >= 4 && &data[body_start..body_start + 4] == b"INFO" {
            let mut p = body_start + 4;
            while p + 8 <= body_end {
                let tag = &data[p..p + 4];
                let tlen = u32::from_le_bytes([data[p + 4], data[p + 5], data[p + 6], data[p + 7]])
                    as usize;
                let ts = p + 8;
                let Some(te) = ts.checked_add(tlen) else {
                    break;
                };
                if te > body_end {
                    break;
                }
                if matches!(tag, b"IART" | b"ICOP" | b"ISRC") {
                    let val = String::from_utf8_lossy(&data[ts..te])
                        .trim_end_matches('\0')
                        .trim()
                        .to_string();
                    if !val.is_empty() {
                        let tag_s = String::from_utf8_lossy(tag);
                        clues.push(format!(
                            "WAV `INFO/{tag_s}` says \"{}\"",
                            truncate(&val, 120)
                        ));
                    }
                }
                p = te + (tlen & 1);
            }
        }
        pos = body_end + (size & 1);
    }
    clues
}

/// Inspect Ogg Vorbis comment header for `ARTIST`, `COPYRIGHT`, `LICENSE`, `ORGANIZATION`.
fn ogg_outside_clues(path: &Path) -> Vec<String> {
    let Ok(data) = std::fs::read(path) else {
        return Vec::new();
    };
    let needle = b"\x03vorbis";
    let Some(at) = data.windows(needle.len()).position(|w| w == needle) else {
        return Vec::new();
    };
    let mut pos = at + needle.len();
    if pos + 4 > data.len() {
        return Vec::new();
    }
    let vendor_len =
        u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
    pos = match pos.checked_add(4).and_then(|p| p.checked_add(vendor_len)) {
        Some(p) if p + 4 <= data.len() => p,
        _ => return Vec::new(),
    };
    let count =
        u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
    pos += 4;
    let mut clues = Vec::new();
    for _ in 0..count.min(64) {
        if pos + 4 > data.len() {
            break;
        }
        let len =
            u32::from_le_bytes([data[pos], data[pos + 1], data[pos + 2], data[pos + 3]]) as usize;
        pos += 4;
        if pos.checked_add(len).is_none_or(|e| e > data.len()) {
            break;
        }
        let comment = String::from_utf8_lossy(&data[pos..pos + len]);
        pos += len;
        if let Some((k, v)) = comment.split_once('=') {
            let ku = k.to_ascii_uppercase();
            let v = v.trim();
            if !v.is_empty()
                && matches!(
                    ku.as_str(),
                    "ARTIST" | "COPYRIGHT" | "LICENSE" | "ORGANIZATION"
                )
            {
                clues.push(format!("Ogg `{ku}` says \"{}\"", truncate(v, 120)));
            }
        }
    }
    clues
}

fn truncate(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// One outside asset listed in a credits group.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CreditAsset {
    pub logical: String,
    pub kind: OriginKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tool: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prompt: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub inputs: Vec<String>,
}

/// Outside assets grouped by `(author, source, license)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CreditGroup {
    pub author: String,
    pub source: String,
    pub license: String,
    pub assets: Vec<CreditAsset>,
}

/// Deterministic credits built from a manifest's outside (`downloaded` and
/// `generated`) origins.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Credits {
    pub groups: Vec<CreditGroup>,
    pub asset_count: usize,
}

impl Credits {
    /// Collect every outside asset in `manifest` once, grouped deterministically
    /// by `(author, source, license)`.
    pub fn from_manifest(manifest: &Manifest) -> Credits {
        let mut map: BTreeMap<(String, String, String), Vec<CreditAsset>> = BTreeMap::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();

        for entry in manifest_assets(manifest) {
            let Some(origin) = entry.origin else {
                continue;
            };
            if !origin.kind.is_outside() {
                continue;
            }
            if !seen.insert(entry.logical.clone()) {
                continue;
            }
            let author = origin
                .author
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    (origin.kind == OriginKind::Generated)
                        .then(|| {
                            origin
                                .tool
                                .as_deref()
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                        })
                        .flatten()
                })
                .unwrap_or("Unknown")
                .to_string();
            let source = origin
                .source
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            let license = origin
                .license
                .as_deref()
                .map(str::trim)
                .unwrap_or("")
                .to_string();
            map.entry((author, source, license))
                .or_default()
                .push(CreditAsset {
                    logical: entry.logical,
                    kind: origin.kind,
                    tool: origin.tool.clone(),
                    date: origin.date.clone(),
                    plan: origin.plan.clone(),
                    prompt: origin.prompt.clone(),
                    inputs: origin.inputs.iter().map(OriginInput::summary).collect(),
                });
        }

        let mut asset_count = 0;
        let groups: Vec<CreditGroup> = map
            .into_iter()
            .map(|((author, source, license), mut assets)| {
                assets.sort_by(|a, b| a.logical.cmp(&b.logical));
                asset_count += assets.len();
                CreditGroup {
                    author,
                    source,
                    license,
                    assets,
                }
            })
            .collect();

        Credits {
            groups,
            asset_count,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.asset_count == 0
    }

    /// Render deterministic Markdown with `\n` line endings.
    pub fn markdown(&self) -> String {
        let mut out = String::from("# Credits\n\n");
        if self.groups.is_empty() {
            out.push_str("No outside assets declared in `assets/manifest.toml`.\n");
            return out;
        }
        for group in &self.groups {
            let lic = if group.license.is_empty() {
                "unspecified license"
            } else {
                &group.license
            };
            out.push_str(&format!("## {} ({lic})\n\n", group.author));
            if !group.source.is_empty() {
                out.push_str(&format!("- Source: {}\n", group.source));
            }
            out.push_str(&format!("- License: {lic}\n"));
            out.push_str("- Assets:\n");
            for a in &group.assets {
                let mut meta = Vec::new();
                if a.kind == OriginKind::Generated {
                    meta.push("generated".to_string());
                    if let Some(t) = &a.tool {
                        meta.push(format!("tool: {t}"));
                    }
                    if let Some(p) = &a.plan {
                        meta.push(format!("plan: {p}"));
                    }
                    if let Some(d) = &a.date {
                        meta.push(format!("date: {d}"));
                    }
                }
                if meta.is_empty() {
                    out.push_str(&format!("  - `{}`\n", a.logical));
                } else {
                    out.push_str(&format!("  - `{}` ({})\n", a.logical, meta.join(", ")));
                }
            }
            out.push('\n');
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_marker_is_a_whole_word() {
        assert_eq!(contains_external_marker("Made with Meshy 4"), Some("meshy"));
        assert_eq!(
            contains_external_marker("https://sketchfab.com/x"),
            Some("sketchfab")
        );
        assert_eq!(contains_external_marker("a tripod by the wall"), None);
    }
}
