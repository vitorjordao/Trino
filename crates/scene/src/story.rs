//! Illustrated story scenes as text (issue #380, ADR 0136):
//! `stories/<name>.story.ron`, read by the tools and the bake, played by
//! `trino_core::story`.
//!
//! ```ron
//! (
//!     panels: [
//!         (
//!             layers: [
//!                 (image: "sprites/ch1_sky", depth: 1.0),
//!                 (image: "sprites/ch1_city", depth: 0.6),
//!                 (image: "sprites/ch1_hero", depth: 0.2),
//!             ],
//!             camera: [(t: 0.0, at: (0.0, 0.1), zoom: 1.0), (t: 7.0, at: (0.1, 0.0), zoom: 1.15)],
//!             text: "story.ch1.p1",
//!             voice: Some("sounds/ch1_p1"),
//!             hold: Voice,
//!             enter: Fade(0.6),
//!         ),
//!     ],
//!     music: Some("music/recap"),
//!     skippable: true,
//! )
//! ```
//!
//! Layers are listed far to near; `depth` 1 is at infinity and 0 at the
//! lens. A layer's `visible_on: [N64]` keeps it to those targets (a merged
//! background for a console with room for two layers). `at` is how many
//! screens the camera is right and down of the panel's center, `zoom` how
//! much closer. `hold` is `Time(seconds)`, `Voice` (the voice's length, the
//! default when there is one, else five seconds) or `Input`. `voices` gives a language its own
//! recording: `voices: [("pt-BR", "sounds/ch1_p1_pt")]`; the others play
//! `voice`. `group` names the asset group that holds the panel's layers,
//! which the player loads before the panel and frees after it.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use trino_core::story::tsto;
use trino_core::story::{MAX_KEYS, MAX_LAYERS, MAX_PANELS, MAX_VOICES};

use crate::ui::Platform;

/// The default voices' language when neither the story nor the project says
/// (the bake of a project fills the project's).
pub const DEFAULT_VOICE_LANGUAGE: &str = "en-US";

/// The story format's version.
pub const STORY_VERSION: u32 = 1;
/// Stories live in `<project>/stories/`.
pub const STORY_DIR: &str = "stories";
/// The caption font of a story that names none: the one every project has,
/// as UI screens use.
pub const DEFAULT_FONT: &str = "fonts/trino5x7";
/// What a voiced panel lasts past its voice.
pub const VOICE_TAIL: f32 = 0.6;
/// The layers a panel may draw on the N64.
pub const N64_LAYERS: usize = 2;
/// A panel with no voice and no `hold` lasts this.
pub const DEFAULT_SECONDS: f32 = 5.0;

/// The blob a story bakes into.
pub fn blob_path(name: &str) -> String {
    format!("stories/{name}")
}

/// A story's name: the file's, without `.story.ron`.
pub fn story_name(path: &Path) -> String {
    let file = path.file_name().and_then(|f| f.to_str()).unwrap_or("");
    file.strip_suffix(".story.ron")
        .or_else(|| file.strip_suffix(".ron"))
        .unwrap_or(file)
        .to_string()
}

/// The project's `stories/*.story.ron`, sorted.
pub fn story_files(root: &Path) -> Vec<PathBuf> {
    let Ok(dir) = std::fs::read_dir(root.join(STORY_DIR)) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = dir
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|f| f.to_str())
                .is_some_and(|f| f.ends_with(".story.ron"))
        })
        .collect();
    files.sort();
    files
}

fn version() -> u32 {
    STORY_VERSION
}

fn yes() -> bool {
    true
}

fn font() -> String {
    DEFAULT_FONT.into()
}

fn is_font(f: &String) -> bool {
    f == DEFAULT_FONT
}

fn one() -> f32 {
    1.0
}

/// How a panel ends.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
pub enum HoldDef {
    /// `Voice` with a voice, [`DEFAULT_SECONDS`] without (the default).
    #[default]
    Auto,
    Time(f32),
    Voice,
    Input,
}

/// How a panel begins.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
pub enum EnterDef {
    #[default]
    Cut,
    /// From black, over this many seconds.
    Fade(f32),
}

impl HoldDef {
    fn is_auto(&self) -> bool {
        *self == HoldDef::Auto
    }
}

impl EnterDef {
    fn is_cut(&self) -> bool {
        *self == EnterDef::Cut
    }
}

/// How the camera leaves the previous key.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum EaseDef {
    #[default]
    Smooth,
    Linear,
}

impl EaseDef {
    fn is_smooth(&self) -> bool {
        *self == EaseDef::Smooth
    }
}

/// One layer.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct LayerDef {
    /// `sprites/<name>`.
    pub image: String,
    /// 1 = far, 0 = near.
    pub depth: f32,
    /// Empty = every target.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub visible_on: Vec<Platform>,
}

impl LayerDef {
    pub fn on(&self, platform: Platform) -> bool {
        self.visible_on.is_empty() || self.visible_on.contains(&platform)
    }
}

/// One camera key.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct KeyDef {
    pub t: f32,
    #[serde(default)]
    pub at: (f32, f32),
    #[serde(default = "one")]
    pub zoom: f32,
    #[serde(default, skip_serializing_if = "EaseDef::is_smooth")]
    pub ease: EaseDef,
}

/// One panel.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PanelDef {
    pub layers: Vec<LayerDef>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub camera: Vec<KeyDef>,
    /// The caption's string key.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
    /// A language's own recording: `(tag, sound)`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub voices: Vec<(String, String)>,
    #[serde(default, skip_serializing_if = "HoldDef::is_auto")]
    pub hold: HoldDef,
    #[serde(default, skip_serializing_if = "EnterDef::is_cut")]
    pub enter: EnterDef,
    /// The asset group its layers are in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<String>,
}

impl PanelDef {
    /// The hold it ends by (`Auto` resolved).
    pub fn resolved_hold(&self) -> HoldDef {
        match self.hold {
            HoldDef::Auto if self.voice.is_some() => HoldDef::Voice,
            HoldDef::Auto => HoldDef::Time(DEFAULT_SECONDS),
            h => h,
        }
    }

    /// The layers this target draws, far to near.
    pub fn layers_on(&self, platform: Platform) -> impl Iterator<Item = &LayerDef> {
        self.layers.iter().filter(move |l| l.on(platform))
    }

    /// Every voice the panel names (the default first).
    pub fn sounds(&self) -> impl Iterator<Item = &str> {
        self.voice
            .iter()
            .map(String::as_str)
            .chain(self.voices.iter().map(|(_, s)| s.as_str()))
    }
}

/// A story: `stories/<name>.story.ron`. Unknown fields are errors.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct StoryDef {
    #[serde(default = "version")]
    pub version: u32,
    /// Defaults to the file's stem.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// The captions' font.
    #[serde(default = "font", skip_serializing_if = "is_font")]
    pub font: String,
    /// The language the default `voice`s speak (`en-US`): a player of a
    /// language with no recording reads the caption. Left out, the project's
    /// default language.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub voice_language: String,
    pub panels: Vec<PanelDef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub music: Option<String>,
    #[serde(default = "yes")]
    pub skippable: bool,
}

impl StoryDef {
    pub fn from_ron(text: &str) -> Result<StoryDef, String> {
        let def: StoryDef = ron::from_str(text).map_err(|e| format!("story parse error: {e}"))?;
        if def.version > STORY_VERSION {
            return Err(format!(
                "story version {} is newer than this engine's ({STORY_VERSION})",
                def.version
            ));
        }
        Ok(def)
    }

    pub fn to_ron(&self) -> String {
        crate::to_ron_pretty(self) + "\n"
    }

    /// Loads `path`; an empty `name` becomes the file's stem.
    pub fn load(path: &Path) -> Result<StoryDef, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let mut def = StoryDef::from_ron(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        if def.name.is_empty() {
            def.name = story_name(path);
        }
        Ok(def)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        crate::write_text(path, &self.to_ron())
    }

    /// Every caption key, in panel order.
    pub fn keys(&self) -> Vec<&str> {
        self.panels
            .iter()
            .map(|p| p.text.as_str())
            .filter(|t| !t.is_empty())
            .collect()
    }
}

/// `panel 2` (panels are counted from 1 in messages).
fn panel_name(i: usize) -> String {
    format!("panel {}", i + 1)
}

/// What makes a story unusable, whatever the project: one message each,
/// naming the panel.
pub fn validate(def: &StoryDef) -> Vec<String> {
    let mut out = Vec::new();
    if def.panels.is_empty() || def.panels.len() > MAX_PANELS {
        out.push(format!(
            "a story has 1 to {MAX_PANELS} panels, not {}",
            def.panels.len()
        ));
    }
    if def.name.len() > trino_core::story::MAX_NAME {
        out.push(format!(
            "name `{}` is over {} bytes",
            def.name,
            trino_core::story::MAX_NAME
        ));
    }
    if !def.font.starts_with("fonts/") {
        out.push(format!("font `{}` is not `fonts/<name>`", def.font));
    }
    if let Some(m) = &def.music
        && !m.starts_with("music/")
    {
        out.push(format!("music `{m}` is not `music/<name>`"));
    }
    for (i, p) in def.panels.iter().enumerate() {
        let at = panel_name(i);
        let mut bad = |m: String| out.push(format!("{at}: {m}"));
        if p.layers.is_empty() {
            bad("has no layer".into());
        }
        for (j, l) in p.layers.iter().enumerate() {
            if !l.image.starts_with("sprites/") {
                bad(format!(
                    "layer {}: `{}` is not `sprites/<name>`",
                    j + 1,
                    l.image
                ));
            }
            if !(0.0..=1.0).contains(&l.depth) {
                bad(format!("layer {}: depth {} is not in 0..1", j + 1, l.depth));
            }
        }
        for &platform in Platform::ALL {
            let n = p.layers_on(platform).count();
            if n > MAX_LAYERS {
                bad(format!("{n} layers on {platform:?}: at most {MAX_LAYERS}"));
            }
            if n == 0 && !p.layers.is_empty() {
                bad(format!("no layer on {platform:?}"));
            }
        }
        if p.camera.len() > MAX_KEYS {
            bad(format!(
                "{} camera keys: at most {MAX_KEYS}",
                p.camera.len()
            ));
        }
        let mut last = None;
        for (j, k) in p.camera.iter().enumerate() {
            if !(0.0..=tsto::MAX_SECONDS).contains(&k.t)
                || !(-4.0..=4.0).contains(&k.at.0)
                || !(-4.0..=4.0).contains(&k.at.1)
                || !(0.25..=8.0).contains(&k.zoom)
            {
                bad(format!(
                    "camera key {}: t in 0..{}, at in -4..4, zoom in 0.25..8",
                    j + 1,
                    tsto::MAX_SECONDS
                ));
            }
            if last.is_some_and(|t| k.t <= t) {
                bad(format!("camera key {}: t must increase", j + 1));
            }
            last = Some(k.t);
        }
        for s in p.sounds() {
            if !s.starts_with("sounds/") {
                bad(format!("voice `{s}` is not `sounds/<name>`"));
            }
        }
        if p.voice.is_none() && !p.voices.is_empty() {
            bad("`voices` without a default `voice`".into());
        }
        if p.voices.len() > MAX_VOICES {
            bad(format!("{} voices: at most {MAX_VOICES}", p.voices.len()));
        }
        let mut seen = BTreeSet::new();
        for (lang, _) in &p.voices {
            if !seen.insert(lang.as_str()) {
                bad(format!("two voices for {lang}"));
            }
        }
        match p.resolved_hold() {
            HoldDef::Time(s) if !(s > 0.0 && s <= tsto::MAX_SECONDS) => {
                bad(format!(
                    "hold Time({s}): seconds in 0..{}",
                    tsto::MAX_SECONDS
                ));
            }
            HoldDef::Voice if p.voice.is_none() => bad("hold Voice without a voice".into()),
            _ => {}
        }
        if let EnterDef::Fade(s) = p.enter
            && !(s > 0.0 && s <= tsto::MAX_FADE)
        {
            bad(format!("enter Fade({s}): seconds in 0..{}", tsto::MAX_FADE));
        }
        if let Some(g) = &p.group
            && (g.is_empty()
                || !g
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-'))
        {
            bad(format!(
                "group `{g}`: lowercase letters, digits, `_` and `-`"
            ));
        }
    }
    // A language with its own voice in one panel has it in every voiced one.
    let langs: BTreeSet<&str> = def
        .panels
        .iter()
        .flat_map(|p| p.voices.iter().map(|(l, _)| l.as_str()))
        .collect();
    for lang in langs {
        for (i, p) in def.panels.iter().enumerate() {
            if p.voice.is_some() && !p.voices.iter().any(|(l, _)| l == lang) {
                out.push(format!(
                    "{}: no voice for {lang}, which other panels have",
                    panel_name(i)
                ));
            }
        }
    }
    out
}

/// What `def` asks of `platform` that its console cannot do. Only that
/// platform's bake and check refuse it: a game that never ships there keeps
/// its layers.
pub fn console_errors(def: &StoryDef, platform: Platform) -> Vec<String> {
    let mut out = Vec::new();
    if platform != Platform::N64 {
        return out;
    }
    for (i, p) in def.panels.iter().enumerate() {
        let n = p.layers_on(platform).count();
        if n > N64_LAYERS {
            out.push(format!(
                "{}: {n} layers on N64: the console draws {N64_LAYERS} \
                 (`visible_on` a merged one)",
                panel_name(i)
            ));
        }
    }
    out
}

/// Bake `def` for `platform`: layers of other targets left out, sprite sizes
/// and voice lengths taken from `size` and `seconds` (a sprite or sound the
/// project lacks is an error naming the panel). Errors are every problem.
pub fn to_tsto(
    def: &StoryDef,
    platform: Platform,
    size: &dyn Fn(&str) -> Option<(u16, u16)>,
    seconds: &dyn Fn(&str) -> Option<f32>,
) -> Result<Vec<u8>, Vec<String>> {
    let mut errors = validate(def);
    errors.extend(console_errors(def, platform));
    if !errors.is_empty() {
        return Err(errors);
    }
    let id = trino_core::asset_id;
    let mut panels = Vec::new();
    let mut layers = Vec::new();
    let mut keys = Vec::new();
    let mut voices = Vec::new();
    let mut pool = String::new();
    let mut layer_count = 0u16;
    let mut key_count = 0u16;
    let mut voice_count = 0u16;
    for (i, p) in def.panels.iter().enumerate() {
        let at = panel_name(i);
        let layer_first = layer_count;
        for l in p.layers_on(platform) {
            let Some((w, h)) = size(&l.image) else {
                errors.push(format!("{at}: image {} is not in the project", l.image));
                continue;
            };
            let stereo = ((0.5 - l.depth) * 12.0).round() as i8;
            layers.extend_from_slice(&id(&l.image).to_le_bytes());
            layers.extend_from_slice(&w.max(1).to_le_bytes());
            layers.extend_from_slice(&h.max(1).to_le_bytes());
            layers.extend_from_slice(&l.depth.to_bits().to_le_bytes());
            layers.extend_from_slice(&[stereo as u8, 0, 0, 0]);
            layer_count += 1;
        }
        let key_first = key_count;
        for k in &p.camera {
            for v in [k.t, k.at.0, k.at.1, k.zoom] {
                keys.extend_from_slice(&v.to_bits().to_le_bytes());
            }
            keys.extend_from_slice(&[(k.ease == EaseDef::Linear) as u8, 0, 0, 0]);
            key_count += 1;
        }
        // A voiced panel lasts as long as its longest language's voice, so
        // every language has the same timeline.
        let mut voice_seconds = 0.0f32;
        for s in p.sounds() {
            match seconds(s) {
                Some(n) => voice_seconds = voice_seconds.max(n),
                None => errors.push(format!("{at}: voice {s} is not in the project")),
            }
        }
        let voice_first = voice_count;
        for (lang, sound) in &p.voices {
            voices.extend_from_slice(&id(lang).to_le_bytes());
            voices.extend_from_slice(&id(sound).to_le_bytes());
            voice_count += 1;
        }
        let (hold, secs) = match p.resolved_hold() {
            HoldDef::Time(s) => (0u8, s),
            HoldDef::Voice | HoldDef::Auto => (1, voice_seconds + VOICE_TAIL),
            HoldDef::Input => (2, p.camera.last().map_or(0.0, |k| k.t)),
        };
        let (enter, fade) = match p.enter {
            EnterDef::Cut => (0u8, 0.0f32),
            EnterDef::Fade(s) => (1, s),
        };
        panels.extend_from_slice(&layer_first.to_le_bytes());
        panels.push((layer_count - layer_first) as u8);
        panels.push(hold);
        panels.extend_from_slice(&key_first.to_le_bytes());
        panels.push((key_count - key_first) as u8);
        panels.push(enter);
        panels.extend_from_slice(&secs.to_bits().to_le_bytes());
        panels.extend_from_slice(&fade.to_bits().to_le_bytes());
        panels.extend_from_slice(&p.voice.as_deref().map_or(0, id).to_le_bytes());
        panels.extend_from_slice(&voice_first.to_le_bytes());
        panels.push((voice_count - voice_first) as u8);
        panels.push(0);
        let off = pool.len();
        pool.push_str(&p.text);
        if pool.len() > u16::MAX as usize {
            errors.push(format!("{at}: the captions' keys are too long"));
        }
        panels.extend_from_slice(&(off as u16).to_le_bytes());
        panels.extend_from_slice(&(p.text.len() as u16).to_le_bytes());
        panels.extend_from_slice(
            &p.group
                .as_deref()
                .map_or(0, trino_core::bundle::group_id)
                .to_le_bytes(),
        );
    }
    if !errors.is_empty() {
        return Err(errors);
    }
    let mut out = Vec::new();
    out.extend_from_slice(tsto::TSTO_MAGIC);
    out.extend_from_slice(&tsto::TSTO_VERSION.to_le_bytes());
    out.extend_from_slice(&(def.skippable as u16).to_le_bytes());
    for n in [def.panels.len() as u16, layer_count, key_count, voice_count] {
        out.extend_from_slice(&n.to_le_bytes());
    }
    out.extend_from_slice(&def.music.as_deref().map_or(0, id).to_le_bytes());
    out.extend_from_slice(&id(&def.font).to_le_bytes());
    out.extend_from_slice(&(pool.len() as u32).to_le_bytes());
    let voiced = def.panels.iter().any(|p| p.voice.is_some());
    let voice_lang = match def.voice_language.as_str() {
        _ if !voiced => 0,
        "" => id(DEFAULT_VOICE_LANGUAGE),
        tag => id(tag),
    };
    out.extend_from_slice(&voice_lang.to_le_bytes());
    out.extend(panels);
    out.extend(layers);
    out.extend(keys);
    out.extend(voices);
    out.extend_from_slice(pool.as_bytes());
    Ok(out)
}
