//! Story scenes as generated blobs (issue #380, ADR 0136): every
//! `stories/<name>.story.ron` of the project → a `TSTO` blob at
//! `stories/<name>`, on every target, with no manifest entry. It rides the
//! UI bake ([`crate::ui::bake`]), so the PC and Web packs and the N64 and 3DS
//! images carry it. A game reads it with
//! [`StoryBlob`](trino_core::story::StoryBlob).

use std::path::{Path, PathBuf};

use trino_core::story::{
    CAPTION_MAX_HEIGHT, StoryCamera, StoryLayer, caption_box, caption_line_height, caption_lines,
    layer_rect,
};
use trino_core::ui::UiStrings;
use trino_core::{FontId, SpriteId, Vec2};
use trino_scene::i18n::Langs;
use trino_scene::story::{DEFAULT_SECONDS, HoldDef, VOICE_TAIL, console_errors, to_tsto, validate};
pub use trino_scene::story::{STORY_DIR, StoryDef, story_files};

use crate::{Manifest, Platform, resolve_source};

/// The families a story's `visible_on` names.
pub fn family(platform: Platform) -> trino_scene::ui::Platform {
    match platform {
        Platform::Pc => trino_scene::ui::Platform::Pc,
        Platform::N64 => trino_scene::ui::Platform::N64,
        Platform::N3ds => trino_scene::ui::Platform::N3ds,
        Platform::Web => trino_scene::ui::Platform::Web,
    }
}

/// A sound's length in seconds, from its WAV master (the PC's resolution, so
/// every target has the same timeline).
pub fn sound_seconds(root: &Path, manifest: &Manifest, logical: &str) -> Option<f32> {
    let name = logical.strip_prefix("sounds/")?;
    let decl = manifest.sounds.get(name)?;
    let path = resolve_source(&root.join("assets"), Platform::Pc, &decl.file).ok()?;
    let reader = hound::WavReader::open(path).ok()?;
    let rate = reader.spec().sample_rate;
    (rate > 0).then(|| reader.duration() as f32 / rate as f32)
}

/// Whether `def` shows or plays one of `assets` (logical paths): a story
/// goes with what a package leaves out, as a model's faces do.
pub(crate) fn names_any(def: &StoryDef, assets: &[String]) -> bool {
    let panels = def.panels.iter().flat_map(|p| {
        let layers = p.layers.iter().map(|l| l.image.as_str());
        layers.chain(p.sounds())
    });
    def.music
        .iter()
        .map(String::as_str)
        .chain([def.font.as_str()])
        .chain(panels)
        .any(|a| assets.iter().any(|x| x == a))
}

/// Every story baked for `platform`, as `(logical path, bytes)`.
pub fn bake(
    root: &Path,
    manifest: &Manifest,
    platform: Platform,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut out: Vec<(String, Vec<u8>)> = Vec::new();
    let mut errors = Vec::new();
    for path in story_files(root) {
        // A story a content profile left out ([`crate::profile`]).
        let left_out = &manifest.left_out.derived;
        if !left_out.is_empty()
            && StoryDef::load(&path)
                .is_ok_and(|d| left_out.contains(&trino_scene::story::blob_path(&d.name)))
        {
            continue;
        }
        match bake_one(root, manifest, platform, &path) {
            Ok(story) if out.iter().any(|(blob, _)| *blob == story.0) => errors.push(format!(
                "{}: another story is already named {}",
                path.display(),
                story.0.trim_start_matches("stories/")
            )),
            Ok(story) => out.push(story),
            Err(e) => errors.push(e),
        }
    }
    if errors.is_empty() {
        Ok(out)
    } else {
        Err(errors.join("\n"))
    }
}

/// One story file baked for `platform`: a tool previews it whatever state the
/// project's other stories are in.
pub fn bake_one(
    root: &Path,
    manifest: &Manifest,
    platform: Platform,
    file: &Path,
) -> Result<(String, Vec<u8>), String> {
    let mut def = StoryDef::load(file)?;
    if def.voice_language.is_empty()
        && let Ok(langs) = crate::ui::langs(root)
        && let Some(lang) = langs.default_lang()
    {
        def.voice_language = lang.to_string();
    }
    let size = |s: &str| crate::ui::sprite_size(root, manifest, platform, s);
    let seconds = |s: &str| sound_seconds(root, manifest, s);
    to_tsto(&def, family(platform), &size, &seconds)
        .map(|bytes| (trino_scene::story::blob_path(&def.name), bytes))
        .map_err(|e| format!("{}:\n  {}", file.display(), e.join("\n  ")))
}

/// A picture a preview uploads under a logical path.
pub struct Picture {
    pub logical: String,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    /// A font's glyph table: upload it under the same id.
    pub font: Option<Vec<u8>>,
}

/// What a preview of `def` on `platform` uploads: the project's fonts and
/// every layer, each from that platform's own master.
pub fn pictures(
    root: &Path,
    manifest: &Manifest,
    def: &StoryDef,
    platform: Platform,
) -> Result<Vec<Picture>, String> {
    let assets = root.join("assets");
    let mut out: Vec<Picture> = Vec::new();
    for (name, decl) in &manifest.fonts {
        let source = resolve_source(&assets, platform, &decl.file)?;
        let font = crate::bake_font(&source, decl)?;
        out.push(Picture {
            logical: format!("fonts/{name}"),
            width: font.width,
            height: font.height,
            rgba: font.rgba,
            font: Some(font.table),
        });
    }
    for layer in def
        .panels
        .iter()
        .flat_map(|p| p.layers_on(family(platform)))
    {
        if out.iter().any(|p| p.logical == layer.image) {
            continue;
        }
        let name = layer.image.strip_prefix("sprites/").unwrap_or_default();
        let Some(decl) = manifest.sprites.get(name) else {
            continue;
        };
        let source = resolve_source(&assets, platform, &decl.file)?;
        let (width, height, rgba) = crate::decode_png(&source)?;
        out.push(Picture {
            logical: layer.image.clone(),
            width,
            height,
            rgba,
            font: None,
        });
    }
    Ok(out)
}

/// Something `story check` has to say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Issue {
    /// A warning is a defect of looks; an error fails the check.
    pub warning: bool,
    pub message: String,
}

impl std::fmt::Display for Issue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let level = if self.warning { "warning" } else { "error" };
        write!(f, "{level}: {}", self.message)
    }
}

/// What [`check`] found about one story.
#[derive(Clone, Debug, Default)]
pub struct Checked {
    pub name: String,
    pub panels: usize,
    /// The whole timeline (a panel that waits for A counts its camera).
    pub seconds: f32,
    pub issues: Vec<Issue>,
    /// Per console, the bytes of texture memory each panel's layers take.
    pub memory: Vec<(Platform, Vec<u64>)>,
}

impl Checked {
    pub fn errors(&self) -> usize {
        self.issues.iter().filter(|i| !i.warning).count()
    }
}

/// How long a preview shows a panel. One that waits for A lasts as long as
/// its camera moves, nothing without one: a preview still has to show it,
/// past its fade.
pub fn preview_seconds(panel: &trino_core::story::StoryPanel<'_>) -> f32 {
    match panel.hold {
        trino_core::story::Hold::Input => panel.seconds.max(2.0 * panel.fade).max(DEFAULT_SECONDS),
        _ => panel.seconds,
    }
}

/// Screen sizes, in pixels.
type Screens = &'static [(f32, f32)];

/// The screens a target shows captions on (3DS: the touch screen), and the
/// screens its layers cover.
fn screens(platform: Platform) -> (Screens, Screens) {
    const CONSOLE: &[(f32, f32)] = &[(320.0, 240.0)];
    const N3DS_TOP: &[(f32, f32)] = &[(400.0, 240.0)];
    const WINDOWS: &[(f32, f32)] = &[(640.0, 480.0), (1280.0, 720.0), (2560.0, 1080.0)];
    // A browser is a phone held upright too.
    const WEB: &[(f32, f32)] = &[
        (360.0, 640.0),
        (640.0, 480.0),
        (1280.0, 720.0),
        (2560.0, 1080.0),
    ];
    match platform {
        Platform::N64 => (CONSOLE, CONSOLE),
        Platform::N3ds => (CONSOLE, N3DS_TOP),
        Platform::Pc => (WINDOWS, WINDOWS),
        Platform::Web => (WEB, WEB),
    }
}

/// The word `--platform` takes for a target.
pub fn key(platform: Platform) -> &'static str {
    family(platform).core().key()
}

/// Everything wrong with the story at `file` for `platforms`: names the
/// project lacks, strings a language lacks, captions past the screen at
/// 200 %, layers the camera leaves, and the texture memory per panel.
pub fn check(root: &Path, manifest: &Manifest, file: &Path, platforms: &[Platform]) -> Checked {
    let mut out = Checked {
        name: trino_scene::story::story_name(file),
        ..Checked::default()
    };
    let def = match StoryDef::load(file) {
        Ok(d) => d,
        Err(e) => {
            out.issues.push(Issue {
                warning: false,
                message: e,
            });
            return out;
        }
    };
    out.name = def.name.clone();
    out.panels = def.panels.len();
    let mut issues = Issues(Vec::new());
    if let Some(other) = namesake(root, file, &def.name) {
        let other = other.file_name().unwrap_or_default().to_string_lossy();
        issues.error(format!("{STORY_DIR}/{other} is also named {}", def.name));
    }
    for m in validate(&def) {
        issues.error(m);
    }
    if !issues.0.is_empty() {
        out.issues = issues.0;
        return out;
    }
    let font = def.font.strip_prefix("fonts/").unwrap_or(&def.font);
    if !manifest.fonts.contains_key(font) {
        issues.error(format!("font {} is not in the project", def.font));
    }
    if let Some(m) = &def.music {
        let name = m.strip_prefix("music/").unwrap_or(m);
        if !manifest
            .music
            .get(name)
            .is_some_and(|d| resolve_source(&root.join("assets"), Platform::Pc, &d.file).is_ok())
        {
            issues.error(format!("music {m} is not in the project"));
        }
    }
    check_voices(root, manifest, &def, &mut issues);
    check_groups(manifest, &def, &mut issues);
    out.seconds = def
        .panels
        .iter()
        .map(|p| match p.resolved_hold() {
            HoldDef::Time(s) => s,
            HoldDef::Input => p.camera.last().map_or(0.0, |k| k.t),
            HoldDef::Voice | HoldDef::Auto => {
                p.sounds()
                    .filter_map(|s| sound_seconds(root, manifest, s))
                    .fold(0.0, f32::max)
                    + VOICE_TAIL
            }
        })
        .sum();
    match crate::ui::langs(root) {
        Ok(langs) => {
            check_strings(&def, &langs, &mut issues);
            for &platform in platforms {
                check_captions(root, manifest, &def, &langs, platform, &mut issues);
            }
        }
        Err(e) => issues.error(e),
    }
    for &platform in platforms {
        for m in console_errors(&def, family(platform)) {
            issues.error(m);
        }
        check_layers(root, manifest, &def, platform, &mut issues);
        // The consoles' texture memory is the budget; measuring the PC's
        // and the Web's formats would take minutes and say nothing.
        if matches!(platform, Platform::N64 | Platform::N3ds) {
            let bytes = memory(root, manifest, &def, platform, &mut issues);
            out.memory.push((platform, bytes));
        }
    }
    out.issues = issues.0;
    out
}

/// Another of the project's stories called `name`, when `file` is one of
/// them (the bake takes one story a name).
fn namesake(root: &Path, file: &Path, name: &str) -> Option<PathBuf> {
    let this = file.canonicalize().ok()?;
    let (own, others): (Vec<_>, Vec<_>) = story_files(root)
        .into_iter()
        .partition(|p| p.canonicalize().is_ok_and(|c| c == this));
    if own.is_empty() {
        return None;
    }
    others
        .into_iter()
        .find(|p| StoryDef::load(p).is_ok_and(|d| d.name == name))
}

struct Issues(Vec<Issue>);

impl Issues {
    fn push(&mut self, warning: bool, message: String) {
        let issue = Issue { warning, message };
        if !self.0.contains(&issue) {
            self.0.push(issue);
        }
    }

    fn error(&mut self, message: String) {
        self.push(false, message);
    }

    fn warn(&mut self, message: String) {
        self.push(true, message);
    }
}

fn check_voices(root: &Path, manifest: &Manifest, def: &StoryDef, issues: &mut Issues) {
    for (i, p) in def.panels.iter().enumerate() {
        for s in p.sounds() {
            if sound_seconds(root, manifest, s).is_none() {
                issues.error(format!(
                    "panel {}: voice {s} is not in the project (a WAV in [sounds])",
                    i + 1
                ));
            }
        }
    }
}

/// A panel's group holds what it draws and says, or `boot` does.
fn check_groups(manifest: &Manifest, def: &StoryDef, issues: &mut Issues) {
    for (i, p) in def.panels.iter().enumerate() {
        let images = p.layers.iter().map(|l| l.image.as_str());
        for logical in images.chain(p.sounds()) {
            let groups = manifest.groups_of(logical);
            let held = groups
                .iter()
                .any(|g| g == crate::groups::BOOT || Some(g) == p.group.as_ref());
            if !held {
                issues.error(match &p.group {
                    Some(g) => format!(
                        "panel {}: {logical} is not in the group {g} (it is in {})",
                        i + 1,
                        groups.join(", ")
                    ),
                    None => format!(
                        "panel {}: {logical} is in the group {}, and the panel names none",
                        i + 1,
                        groups.join(", ")
                    ),
                });
            }
        }
    }
}

fn check_strings(def: &StoryDef, langs: &Langs, issues: &mut Issues) {
    for (i, p) in def.panels.iter().enumerate() {
        if p.text.is_empty() {
            continue;
        }
        if langs.tables.is_empty() {
            issues.error(format!(
                "panel {}: string {} and no assets/i18n/*.ron",
                i + 1,
                p.text
            ));
        }
        for (lang, table) in &langs.tables {
            // Pseudo-locales are made from another table.
            if !lang.starts_with("qps") && !table.entries.contains_key(&p.text) {
                issues.error(format!("panel {}: {lang} has no string {}", i + 1, p.text));
            }
        }
    }
    let spoken = &def.voice_language;
    if !spoken.is_empty() && !langs.tables.is_empty() && !langs.tables.contains_key(spoken) {
        issues.warn(format!(
            "voice_language {spoken}: the project has no assets/i18n/{spoken}.ron, so every \
             player reads the captions"
        ));
    }
    for (i, p) in def.panels.iter().enumerate() {
        for (lang, _) in &p.voices {
            if !langs.tables.contains_key(lang) {
                issues.warn(format!(
                    "panel {}: a voice for {lang}, a language the project lacks",
                    i + 1
                ));
            }
        }
    }
}

/// Every caption, at 200 % text, stays in its box on `platform` and has its
/// glyphs.
fn check_captions(
    root: &Path,
    manifest: &Manifest,
    def: &StoryDef,
    langs: &Langs,
    platform: Platform,
    issues: &mut Issues,
) {
    let fonts = crate::ui::fonts(root, manifest, platform);
    let langs = crate::i18n::with_remaps(langs.clone(), manifest, platform);
    let console = matches!(platform, Platform::N64 | Platform::N3ds);
    let on = key(platform);
    for lang in langs.tables.keys() {
        if console && lang.starts_with("qps") {
            continue;
        }
        let strings = langs.strings(lang);
        for (i, p) in def.panels.iter().enumerate() {
            let Some(text) = strings.get(&p.text) else {
                continue;
            };
            let at = format!("panel {}: {on} {lang}", i + 1);
            for &(w, h) in screens(platform).0 {
                let b = caption_box(Vec2::new(w, h), 2.0);
                let (font, scale) = strings.sized(FontId::from_path(&def.font), b.px);
                let width = |s: &str| fonts.measure(font, s, scale).x;
                let (mut lines, mut widest) = (0, 0.0f32);
                caption_lines(text, b.max_width, &width, &mut |l| {
                    lines += 1;
                    widest = widest.max(width(l));
                });
                let line_h = caption_line_height(fonts.measure(font, "", scale).y, scale);
                let tall = lines as f32 * line_h + 2.0 * b.pad;
                if tall > CAPTION_MAX_HEIGHT * h || widest > b.max_width {
                    issues.error(format!(
                        "{at}: the caption overflows at 200 % on a {w}x{h} screen \
                         ({lines} lines, {tall:.0} px of {:.0})",
                        CAPTION_MAX_HEIGHT * h
                    ));
                }
                if let Some(f) = fonts.get(font)
                    && let Some(ch) = text.chars().find(|&c| c != '\n' && f.glyph(c).is_none())
                {
                    issues.error(format!(
                        "{at}: font {} has no glyph for {ch:?}",
                        fonts.name(font)
                    ));
                }
            }
        }
    }
}

/// The farthest layer covers the screen at every camera key (the camera is
/// linear between keys, so also between them).
fn check_layers(
    root: &Path,
    manifest: &Manifest,
    def: &StoryDef,
    platform: Platform,
    issues: &mut Issues,
) {
    let on = key(platform);
    for (i, p) in def.panels.iter().enumerate() {
        for l in p.layers_on(family(platform)) {
            if crate::ui::sprite_size(root, manifest, platform, &l.image).is_none() {
                issues.error(format!(
                    "panel {}: image {} is not in the project ({on})",
                    i + 1,
                    l.image
                ));
            }
        }
        let Some(far) = p.layers_on(family(platform)).next() else {
            continue;
        };
        let Some((w, h)) = crate::ui::sprite_size(root, manifest, platform, &far.image) else {
            continue;
        };
        let layer = StoryLayer {
            sprite: SpriteId(0),
            width: w,
            height: h,
            depth: far.depth,
            stereo: 0,
        };
        let uncovered = screens(platform).1.iter().any(|&(sw, sh)| {
            p.camera.iter().any(|k| {
                let camera = StoryCamera {
                    x: k.at.0,
                    y: k.at.1,
                    zoom: k.zoom,
                };
                let r = layer_rect(Vec2::new(sw, sh), &layer, camera);
                r.pos.x > 0.5
                    || r.pos.y > 0.5
                    || r.pos.x + r.size.x < sw - 0.5
                    || r.pos.y + r.size.y < sh - 0.5
            })
        });
        if uncovered {
            issues.warn(format!(
                "panel {}: on {on} the camera shows past the edge of {}",
                i + 1,
                far.image
            ));
        }
    }
}

/// Bytes of texture memory each panel's layers take on `platform`.
fn memory(
    root: &Path,
    manifest: &Manifest,
    def: &StoryDef,
    platform: Platform,
    issues: &mut Issues,
) -> Vec<u64> {
    let assets = root.join("assets");
    let mut out = Vec::new();
    for (i, p) in def.panels.iter().enumerate() {
        let mut bytes = 0;
        for l in p.layers_on(family(platform)) {
            let measured = crate::texture::master(&assets, manifest, &l.image, platform).and_then(
                |(settings, m)| {
                    let choice = crate::texture::choose(
                        platform, &l.image, m.source, &settings, m.width, m.height, &m.rgba,
                    )?;
                    Ok(crate::texture::report(platform, choice, m.width, m.height))
                },
            );
            match measured {
                Ok(report) => {
                    bytes += report.memory_bytes;
                    let format = &report.format;
                    if platform == Platform::N64 && !format.to_ascii_uppercase().starts_with("CI") {
                        issues.warn(format!(
                            "panel {}: {} is {format} on the N64, whose layers are 8-bit \
                             palettes (`formats = {{ n64 = \"CI8\" }}`)",
                            i + 1,
                            l.image
                        ));
                    }
                }
                Err(e) => issues.error(format!("panel {}: {}: {e}", i + 1, l.image)),
            }
        }
        out.push(bytes);
    }
    out
}
